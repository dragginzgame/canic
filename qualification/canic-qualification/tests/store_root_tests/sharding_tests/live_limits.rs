//! Fork only the Hub at settled boundaries to compare operator choices on the same reservations.
use super::*;
use canic::method::Contract;
use sharding::{CloseShardAdmissions, ObserveShard, PoolLimit, RaiseShardPoolLimit, ShardError};

const POOL: &str = "user_shard";

async fn restore_hub(pic: &PocketIc, hub: CanisterId, snapshot: Vec<u8>) {
    pic.stop_canister(hub, None).await.unwrap();
    pic.load_canister_snapshot(hub, None, snapshot)
        .await
        .unwrap();
    pic.start_canister(hub, None).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn full_pool_choices_and_offline_admissions_preserve_the_original_reservations() {
    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, store) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let (hub, mut grant) = grant_with_child(&root, &store, "hub.wasm").await;
    grant.creation_budget = 3 * management::CREATION_CYCLES;
    let ceiling = async |max_children| {
        root.update::<_, Result<(), management::Refusal>>(
            "configure_subnet_capacity",
            stored::CONFIGURE_SUBNET_CAPACITY,
            &stored::SubnetCapacity {
                root: root.id.to_text(),
                max_children,
                allow_large_subnet: max_children > stored::DEFAULT_SUBNET_CHILD_LIMIT,
            },
            stored::LIMITS,
        )
        .await
        .unwrap();
    };
    ceiling(1).await;
    super::super::open_pool(&root, hub, POOL).await.unwrap();
    configure(&root, &grant).await.unwrap();
    let raise = async |limit| {
        super::super::raise_limit(&root, hub, POOL, limit)
            .await
            .unwrap()
    };
    let signup = async |subject| user(pic, hub, subject, "signup").await;
    let subject = |n: u8| CanisterId::self_authenticating([n]);
    let alice = subject(0);
    let bob = subject(101);
    let next = subject(100);
    assert!(matches!(signup(alice).await, Placement::Pending(_)));
    settle(pic).await;
    let a = signup(alice).await;
    let a_id = a.assigned_target().unwrap().unwrap().1;
    let status = async |id| {
        super::super::hub_method::<ObserveShard>(&root, hub, &id)
            .await
            .unwrap()
    };
    let stop_root = async || {
        pic.stop_canister(root.id, Some(root.operator))
            .await
            .unwrap()
    };
    let start_root = async || {
        pic.start_canister(root.id, Some(root.operator))
            .await
            .unwrap()
    };
    stop_root().await;
    for n in 1..100 {
        assert_eq!(signup(subject(n)).await, a);
    }
    let local_reply = async |caller, method: &str, args| {
        let ingress = pic.submit_call(hub, caller, method, args).await.unwrap();
        pic.tick().await;
        pic.ingress_status(ingress)
            .await
            .expect("Hub must reply without waiting for Root")
            .unwrap()
    };
    assert_eq!(
        decode_placement(&local_reply(next, "signup", vec![]).await),
        Placement::Full
    );
    let full = pic.take_canister_snapshot(hub, None, None).await.unwrap();
    raise(PoolLimit::Seats(150)).await;
    assert_eq!(signup(next).await, a);
    assert_eq!(status(a_id).await.live_placements, 101);
    restore_hub(pic, hub, full.id.clone()).await;
    raise(PoolLimit::Shards(2)).await;
    assert!(
        pic.update_call(hub, next, "signup", vec![])
            .await
            .unwrap_err()
            .reject_message
            .contains("shard capacity reply unavailable")
    );
    start_root().await;
    assert_eq!(signup(next).await, Placement::GrowthRefused);
    ceiling(stored::DEFAULT_SUBNET_CHILD_LIMIT + 1).await;
    // Lose the first ingress reply and race a second signup for the same last ordinal.
    let balance = pic.cycle_balance(hub).await;
    let _lost = pic.submit_call(hub, next, "signup", vec![]).await.unwrap();
    let contender = signup(bob).await;
    assert!(matches!(
        contender,
        Placement::Pending(_) | Placement::Busy | Placement::Assigned(..)
    ));
    settle(pic).await;
    let b = signup(next).await;
    let (allocation, b_id) = b.assigned_target().unwrap().unwrap();
    assert_ne!(a_id, b_id);
    assert_eq!(signup(bob).await, b);
    assert_eq!(signup(alice).await, a);
    let slot = ChildId::placement(allocation.slot as usize).unwrap();
    let spent = balance - pic.cycle_balance(hub).await;
    let creation = root.observe_creation(slot).await;
    assert_eq!(creation.attempts[0], 1);

    // Reopen the full Hub checkpoint. Root still owns B. While B's replayed reply is
    // in flight, the operator opens seats on A. The reservation lands on A, leaving B empty.
    // Take a new checkpoint before the two independent empty-shard decisions.
    restore_hub(pic, hub, full.id.clone()).await;
    raise(PoolLimit::Shards(2)).await;
    use sharding::payment::{AcquirePlacement, Demand};
    let original_reply = pic
        .update_call(
            root.id,
            hub,
            AcquirePlacement::NAME,
            super::super::placement_request(Demand::ShardCapacity(POOL.into(), 1)),
        )
        .await
        .unwrap();
    let sharding::payment::Payment::Placed(recovered, Some(receipt)) =
        AcquirePlacement::decode_reply(&original_reply)
            .unwrap()
            .unwrap()
            .verify_payment(
                hub.to_text().parse().unwrap(),
                &Demand::ShardCapacity(POOL.into(), 1),
            )
            .unwrap()
    else {
        panic!("expected Root's receipt for B")
    };
    assert_eq!(recovered, b);
    let charge = receipt.creation_fee + receipt.working_cycles;
    assert!(
        (charge..2 * charge).contains(&spent),
        "spent {spent} for a {charge} charge"
    );
    let mut held = hold_growth_reply(&root, &original_reply).await;
    let growing = pic.submit_call(hub, next, "signup", vec![]).await.unwrap();
    let token = pending_growth_reply(pic, &held).await;
    raise(PoolLimit::Seats(150)).await;
    held.release(pic, &token).await.unwrap();
    assert_eq!(decode_placement(&pic.await_call(growing).await.unwrap()), a);
    assert_eq!(status(b_id).await.live_placements, 0);
    canic_qualification::upgrade_stopped(pic, root.id, wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    assert_eq!(root.observe_creation(slot).await, creation);
    stop_root().await;
    let empty = pic
        .take_canister_snapshot(hub, None, Some(full.id))
        .await
        .unwrap();
    let target = status(b_id).await.target;
    let close =
        async |target| super::super::hub_method::<CloseShardAdmissions>(&root, hub, &target).await;
    let mut stale = target.clone();
    stale.allocation.generation[0] ^= 1;
    assert_eq!(close(stale).await, Err(ShardError::GenerationChanged));
    let denied = pic
        .update_call(
            hub,
            alice,
            RaiseShardPoolLimit::NAME,
            RaiseShardPoolLimit::encode_request(&(POOL.to_owned(), PoolLimit::Seats(170))).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        RaiseShardPoolLimit::decode_reply(&denied).unwrap(),
        Err(ShardError::Unauthorized)
    );
    let closed_reply = local_reply(
        root.operator,
        CloseShardAdmissions::NAME,
        CloseShardAdmissions::encode_request(&target).unwrap(),
    )
    .await;
    assert_eq!(
        CloseShardAdmissions::decode_reply(&closed_reply).unwrap(),
        Ok(())
    );
    let closed = status(b_id).await;
    assert_eq!(closed.target, target);
    assert_eq!(closed.live_placements, 0);
    assert!(closed.admissions_closed && !closed.draining);
    restore_hub(pic, hub, empty.id).await;

    // Alice has a reservation but no profile write. Stop A to make the write fail.
    let register = async |subject| {
        let frame = |direction| canic::method::Frame {
            method: ic_wire::method_id("register_local"),
            direction,
        };
        let args =
            canic::method::encode_frame(&(), frame(ic_wire::Direction::Request), sharding::LIMITS)
                .unwrap();
        pic.update_call(hub, subject, "register_local", args)
            .await
            .map(|raw| {
                canic::method::decode_frame::<Registration>(
                    &raw,
                    frame(ic_wire::Direction::Response),
                    sharding::LIMITS,
                )
                .unwrap()
                .unwrap()
            })
    };
    let shard = CanisterId::from_slice(a_id.as_slice());
    pic.stop_canister(shard, Some(root.id)).await.unwrap();
    let failed_write = async || {
        let err = register(alice).await.unwrap_err();
        assert_eq!(
            err.error_code,
            ic_testkit::pocket_ic::ErrorCode::CanisterTrapped
        );
        assert_eq!(status(a_id).await.live_placements, 101);
    };
    failed_write().await;
    close(status(a_id).await.target).await.unwrap();
    raise(PoolLimit::Seats(175)).await;
    canic_qualification::upgrade_stopped(
        pic,
        hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        vec![],
        None,
    )
    .await
    .unwrap();
    super::super::open_pool(&root, hub, POOL).await.unwrap();
    failed_write().await;
    assert_eq!(user(pic, hub, alice, "lookup").await, a);
    assert_eq!(register(bob).await.unwrap(), b);
    pic.start_canister(shard, Some(root.id)).await.unwrap();
    assert_eq!(register(alice).await.unwrap(), a);
    let closed = status(a_id).await;
    assert!(closed.admissions_closed && !closed.accepting);
    assert_eq!(closed.live_placements, 101);
    assert_eq!(status(b_id).await.live_placements, 1);
    start_root().await;
    assert_eq!(root.observe_creation(slot).await, creation);
    // Leave a spare approval and subnet slot, then expire the grant before asking for C.
    raise(PoolLimit::Shards(3)).await;
    close(target).await.unwrap();
    pic.advance_time(Duration::from_secs(601)).await;
    pic.tick().await;
    assert_eq!(signup(subject(102)).await, Placement::GrowthRefused);
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test]
async fn predecessor_hub_refuses_upgrade_without_changing_its_stable_image() {
    use ic_testkit::pocket_ic::{ErrorCode, common::rest::BlobCompression};
    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let hub = pic.create_canister().await;
    let inert = b"\0asm\x01\0\0\0";
    pic.install_canister(hub, inert.to_vec(), vec![], None)
        .await;
    let image = include_bytes!("../../../fixtures/user-shard-hub-03042.stable.gz");
    pic.set_stable_memory(hub, image.to_vec(), BlobCompression::Gzip)
        .await;
    let original_module = pic.canister_status(hub, None).await.unwrap().module_hash;
    let before = pic.get_stable_memory(hub).await;
    let wasm = std::fs::read(artifacts().join("hub.wasm")).unwrap();
    let refusal = canic_qualification::upgrade_stopped(pic, hub, wasm, vec![], None)
        .await
        .unwrap_err();
    assert!(
        matches!(
            refusal.error_code,
            ErrorCode::CanisterCalledTrap | ErrorCode::CanisterTrapped
        ),
        "{refusal:?}"
    );
    assert_eq!(pic.get_stable_memory(hub).await, before);
    assert_eq!(
        pic.canister_status(hub, None).await.unwrap().module_hash,
        original_module
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
