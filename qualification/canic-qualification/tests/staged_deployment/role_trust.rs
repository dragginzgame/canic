//! Installed cross-subnet role grants, local delivery and expiry.
use super::{CanisterId, Duration, PathBuf};

pub(super) async fn exercise(
    pic: &ic_testkit::pocket_ic::nonblocking::PocketIc,
    coordinator: CanisterId,
    operator: CanisterId,
    (west, caller): (CanisterId, CanisterId),
    (east, receiver): (CanisterId, CanisterId),
    (ledger, hub, shard): (CanisterId, CanisterId, CanisterId),
    grant_access: impl FnOnce(),
) {
    use canic::{
        method::Contract,
        topology::attestation::{
            Issue, Proof,
            trust::{RoleGrant, RoleTrustPolicy, SetRoleTrust},
        },
    };
    let principal = |id: CanisterId| id.to_text().parse().unwrap();
    let policy = async |next| {
        let bytes = pic
            .update_call(
                east,
                operator,
                SetRoleTrust::NAME,
                SetRoleTrust::encode_request(&next).unwrap(),
            )
            .await
            .unwrap();
        SetRoleTrust::decode_reply(&bytes).unwrap()
    };
    let frame = |method: &str, direction| canic::method::Frame {
        method: ic_wire::method_id(method),
        direction,
    };
    let limits = canic::method::LIMITS;
    let refresh_from = async |target, installer, source| {
        let args = canic::method::encode_frame(
            &principal(source),
            frame("refresh_foreign_role", ic_wire::Direction::Request),
            limits,
        )
        .unwrap();
        let bytes = pic
            .update_call(target, installer, "refresh_foreign_role", args)
            .await
            .unwrap();
        canic::method::decode_frame::<Result<u64, String>>(
            &bytes,
            frame("refresh_foreign_role", ic_wire::Direction::Response),
            limits,
        )
        .unwrap()
    };
    let refresh = async |target| refresh_from(target, east, west).await;
    let warm = async || refresh(receiver).await;
    let proof = async |target| {
        let bytes = pic
            .update_call(
                west,
                caller,
                Issue::NAME,
                Issue::encode_request(&principal(target)).unwrap(),
            )
            .await
            .unwrap();
        Issue::decode_reply(&bytes).unwrap().unwrap()
    };
    let deliver = async |sender, proof: &Proof| {
        let args = canic::method::encode_frame(
            &(proof, ()),
            frame("receive_registry_hint", ic_wire::Direction::Request),
            limits,
        )
        .unwrap();
        pic.update_call(receiver, sender, "receive_registry_hint", args)
            .await
    };
    let send = async || {
        let args = canic::method::encode_frame(
            &principal(receiver),
            frame("send_registry_hint", ic_wire::Direction::Request),
            limits,
        )
        .unwrap();
        let reply = pic
            .update_call(caller, west, "send_registry_hint", args)
            .await
            .unwrap();
        canic::method::decode_frame::<Result<u64, String>>(
            &reply,
            frame("send_registry_hint", ic_wire::Direction::Response),
            limits,
        )
        .unwrap()
    };
    let bound = proof(receiver).await;
    assert!(warm().await.is_err());
    assert!(deliver(caller, &bound).await.is_err());
    let approval = RoleTrustPolicy {
        revision: 1,
        grants: vec![RoleGrant {
            group: "users".into(),
            caller_type: "registry".into(),
            receiver_type: "registry".into(),
        }],
    };
    let wallet = operator;
    let relay = async || {
        let args = canic::method::encode_frame(
            &(hub, wallet),
            frame("relay_ledger_hint", ic_wire::Direction::Request),
            limits,
        )
        .unwrap();
        let bytes = pic
            .update_call(ledger, west, "relay_ledger_hint", args)
            .await
            .unwrap();
        canic::method::decode_frame::<Result<(), String>>(
            &bytes,
            frame("relay_ledger_hint", ic_wire::Direction::Response),
            limits,
        )
        .unwrap()
    };
    let read = async || {
        let args = canic::method::encode_frame(
            &(),
            frame("discovery_hint", ic_wire::Direction::Request),
            limits,
        )
        .unwrap();
        let bytes = pic
            .query_call(shard, CanisterId::anonymous(), "discovery_hint", args)
            .await
            .unwrap();
        canic::method::decode_frame::<Option<CanisterId>>(
            &bytes,
            frame("discovery_hint", ic_wire::Direction::Response),
            limits,
        )
        .unwrap()
    };
    assert!(relay().await.is_err());
    assert_eq!(read().await, None);
    grant_access();
    // Both Roots have approved source keys. The destination grant is directional.
    assert!(refresh_from(caller, west, east).await.is_err());
    assert!(refresh_from(hub, east, ledger).await.is_err());
    refresh(hub).await.unwrap();
    assert!(relay().await.is_err());
    assert_eq!(read().await, None);
    refresh(shard).await.unwrap();
    relay().await.unwrap();
    assert_eq!(read().await, Some(wallet));
    // Even an authorized Ledger must acquire a separate proof for the Shard.
    let bytes = pic
        .update_call(
            west,
            ledger,
            Issue::NAME,
            Issue::encode_request(&principal(hub)).unwrap(),
        )
        .await
        .unwrap();
    let hub_proof = Issue::decode_reply(&bytes).unwrap().unwrap();
    let args = canic::method::encode_frame(
        &(hub_proof, wallet),
        frame("ledger_hint", ic_wire::Direction::Request),
        limits,
    )
    .unwrap();
    assert!(
        pic.update_call(shard, ledger, "ledger_hint", args)
            .await
            .is_err()
    );
    let deadline = warm().await.unwrap();
    assert_eq!(send().await.unwrap(), 1);
    assert!(deliver(operator, &bound).await.is_err());
    assert!(deliver(caller, &proof(caller).await).await.is_err());
    let withdrawn = RoleTrustPolicy {
        revision: 2,
        grants: vec![],
    };
    assert_eq!(policy(withdrawn).await, Ok(()));
    assert!(policy(approval.clone()).await.is_err());
    pic.stop_canister(coordinator, Some(operator))
        .await
        .unwrap();
    assert!(deliver(caller, &bound).await.is_ok());
    use ic_testkit::held::{Catalog, Fixture, Limits, Reply};
    pic.stop_progress().await;
    let gate = pic.create_canister().await;
    let catalog = Catalog::new(
        &[Reply {
            method: "hold",
            bytes: &[],
        }],
        Limits {
            slots: 1,
            name_bytes: 8,
            reply_bytes: 0,
        },
    )
    .unwrap();
    let mut held = Fixture::new(
        pic,
        gate.to_text().parse().unwrap(),
        &catalog,
        100_000_000_000,
        8192,
    )
    .await
    .unwrap();
    pic.add_cycles(gate, 1_000_000_000_000).await;
    pic.install_canister(gate, held.wasm().to_vec(), vec![], None)
        .await;
    // Run the handler close to expiry so the held transport remains live when
    // trust expires. Only the authorization deadline should reject the effect.
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    pic.advance_time(Duration::from_nanos(deadline - 10_000_000_000 - now))
        .await;
    let request = canic::method::encode_frame(
        &(&bound, gate),
        frame("deferred_visit", ic_wire::Direction::Request),
        limits,
    )
    .unwrap();
    let msg = pic
        .submit_call(receiver, caller, "deferred_visit", request)
        .await
        .unwrap();
    let mut token = None;
    for _ in 0..40 {
        pic.tick().await;
        token = held.pending(pic).await.unwrap().pop();
        if token.is_some() {
            break;
        }
    }
    let token = token.expect("remote role admitted before await");
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    pic.advance_time(Duration::from_nanos(deadline - now)).await;
    held.release(pic, &token).await.unwrap();
    let result = pic.await_call(msg).await.unwrap();
    let result = canic::method::decode_frame::<Result<u64, String>>(
        &result,
        frame("deferred_visit", ic_wire::Direction::Response),
        limits,
    )
    .unwrap();
    assert_eq!(result, Err("role trust expired".into()));

    assert!(deliver(caller, &bound).await.is_err());
    assert!(warm().await.is_err());
    pic.start_canister(coordinator, Some(operator))
        .await
        .unwrap();
    let mut restored = approval;
    restored.revision = 3;
    assert_eq!(policy(restored).await, Ok(()));
    warm().await.unwrap();
    let assets = PathBuf::from(std::env::var_os("CANIC_PUBLICATION_ARTIFACTS").unwrap());
    canic_qualification::upgrade_stopped(
        pic,
        receiver,
        std::fs::read(assets.join("registry.wasm")).unwrap(),
        vec![],
        Some(east),
    )
    .await
    .unwrap();
    assert!(deliver(caller, &bound).await.is_err());
    warm().await.unwrap();
    assert!(deliver(caller, &bound).await.is_ok());
    assert_eq!(
        policy(RoleTrustPolicy {
            revision: 4,
            grants: vec![]
        })
        .await,
        Ok(())
    );
    assert!(warm().await.is_err());
    assert!(deliver(caller, &bound).await.is_err());
    let mismatched = |group: &str, caller_type: &str, receiver_type: &str| RoleGrant {
        group: group.into(),
        caller_type: caller_type.into(),
        receiver_type: receiver_type.into(),
    };
    assert_eq!(
        policy(RoleTrustPolicy {
            revision: 5,
            grants: vec![
                mismatched("other", "registry", "registry"),
                mismatched("users", "registry", "unrelated"),
                mismatched("users", "user_shard", "registry")
            ]
        })
        .await,
        Ok(())
    );
    warm().await.unwrap();
    assert!(deliver(caller, &bound).await.is_err());
    assert_eq!(
        policy(RoleTrustPolicy {
            revision: 6,
            grants: vec![]
        })
        .await,
        Ok(())
    );
    pic.auto_progress().await;
}
