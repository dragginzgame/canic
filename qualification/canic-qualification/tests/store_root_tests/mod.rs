//! Actual Root is the Store caller and sole child controller, not an impersonated ingress sender.
mod admission_tests;
mod db_client;
mod db_role_tests;
mod db_role_tests_browse;
mod db_role_tests_singleton;
mod directory_tests;
mod dispatch_tests;
mod maintenance_history_tests;
mod maintenance_tests;
mod miner_pool;
mod preservation_limits_tests;
mod publication_tests;
mod quiescence_tests;
mod readiness_tests;
mod relay;
mod removal_tests;
mod root_custody_tests;
mod sharding_tests;
mod user_directory_tests;

use super::{Client, store, support};
use canic_management_protocol::{
    self as management,
    children::{self, ChildId, Request},
    store_maintenance, stored, upgrade,
};
use ic_testkit::pocket_ic::{CanisterId, CanisterSettings, nonblocking::PocketIc};
use std::{path::PathBuf, time::Duration};

// Public PKCS#8 fixture identity derived from the deterministic [1; 32] seed.
const FIXTURE_QUERY_PEM: &str = "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB\n-----END PRIVATE KEY-----\n"; // gitleaks:allow

fn artifacts() -> PathBuf {
    PathBuf::from(std::env::var_os("CANIC_STORE_APP_DIRECTORY").expect("make store-test"))
}

async fn recover_store(
    root: &Client<'_>,
    approval: &store_maintenance::Approval,
) -> store_maintenance::Status {
    root.update(
        "recover_store_maintenance",
        store_maintenance::RECOVER,
        approval,
        store_maintenance::LIMITS,
    )
    .await
}

async fn settle(pic: &PocketIc) {
    for _ in 0..100 {
        pic.advance_time(Duration::from_millis(100)).await;
        pic.tick().await;
    }
}

async fn custody(root: &Client<'_>) -> stored::Custody {
    project(root_custody(root).await).current.stored
}

// Compare individual Store receipts with the corresponding fields of full Root custody.
fn project(value: management::application::Custody) -> management::custody::RootHistory {
    let (children, sources) = value
        .children
        .into_iter()
        .enumerate()
        .map(|(i, child)| {
            assert_eq!(Some(child.slot), ChildId::service(i));
            (child.journal, child.sources)
        })
        .unzip();
    management::custody::RootHistory {
        current: management::custody::Root {
            stored: stored::Custody { children, sources },
            store_operation: value.store_operation,
        },
        store_history: value.store_history,
    }
}

async fn root_custody(root: &Client<'_>) -> management::application::Custody {
    root.update(
        "observe_root_custody",
        management::application::CUSTODY,
        &None::<canic_management_protocol::application::DeploymentSelector>,
        management::application::LIMITS,
    )
    .await
}

async fn inject(root: &Client<'_>, point: u8) {
    root.update::<_, ()>(
        "inject_child_fault",
        children::INJECT,
        &Request {
            slot: ChildId::FIRST,
            value: point,
        },
        management::LIMITS,
    )
    .await;
}

async fn maintain(root: &Client<'_>) {
    root.pic
        .stop_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    root.pic
        .upgrade_canister(
            root.id,
            std::fs::read(artifacts().join("root-maintenance.wasm")).unwrap(),
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap();
    root.pic
        .start_canister(root.id, Some(root.operator))
        .await
        .unwrap();
}

/// A rejected layout transition must leave the original executable and all records intact.
async fn refuse_old_backing(root: &Client<'_>) {
    let before = root.pic.get_stable_memory(root.id).await;
    let status = || root.pic.canister_status(root.id, Some(root.operator));
    let module = status().await.unwrap().module_hash.unwrap();
    let error = canic_qualification::upgrade_stopped(
        root.pic,
        root.id,
        std::fs::read(artifacts().join("root-maintenance.wasm")).unwrap(),
        vec![],
        Some(root.operator),
    )
    .await
    .expect_err("fresh Root cannot reopen the old allocator");
    // Optimized builds may expose a Wasm trap without Rust panic symbols.
    assert!(
        matches!(
            error.error_code,
            ic_testkit::pocket_ic::ErrorCode::CanisterTrapped
                | ic_testkit::pocket_ic::ErrorCode::CanisterCalledTrap
        ),
        "{error:?}"
    );
    assert_eq!(status().await.unwrap().module_hash, Some(module));
    assert_eq!(root.pic.get_stable_memory(root.id).await, before);
}

fn padded(mut wasm: Vec<u8>) -> Vec<u8> {
    // A valid custom section makes the actual executable larger than Root's former byte limit.
    let payload = 1_048_577_u32;
    wasm.push(0);
    let mut length = payload;
    loop {
        let byte = (length & 127) as u8;
        length >>= 7;
        wasm.push(byte | if length == 0 { 0 } else { 128 });
        if length == 0 {
            break;
        }
    }
    wasm.push(0); // Empty custom-section name.
    wasm.resize(wasm.len() + payload as usize - 1, 42);
    wasm
}

async fn fixture<'a>(
    pic: &'a PocketIc,
    fault: bool,
) -> (
    Client<'a>,
    Client<'a>,
    stored::Stage<management::Approval>,
    store::Manifest,
) {
    fixture_with_module(
        pic,
        if fault {
            "root-faults.wasm"
        } else {
            "root.wasm"
        },
    )
    .await
}

async fn fixture_with_module<'a>(
    pic: &'a PocketIc,
    module: &str,
) -> (
    Client<'a>,
    Client<'a>,
    stored::Stage<management::Approval>,
    store::Manifest,
) {
    let operator = CanisterId::self_authenticating(b"Root Store fixture");
    let root = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    let store_id = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    pic.add_cycles(root, 10_000_000_000_000).await;
    pic.add_cycles(store_id, 10_000_000_000_000).await;
    pic.install_canister(
        root,
        std::fs::read(artifacts().join(module)).unwrap(),
        vec![],
        Some(operator),
    )
    .await;
    pic.install_canister(
        store_id,
        std::fs::read(artifacts().join("original.wasm")).unwrap(),
        vec![],
        Some(operator),
    )
    .await;
    let supplier = Client {
        pic,
        id: store_id,
        operator,
    };
    let first = supplier
        .publish_bytes(
            "root-1",
            &padded(std::fs::read(artifacts().join("app.wasm")).unwrap()),
        )
        .await;
    let second = supplier
        .publish_bytes(
            "root-2",
            &padded(std::fs::read(artifacts().join("app-v2.wasm")).unwrap()),
        )
        .await;
    // Root alone controls the Store during autonomous work; upload ingress is finished.
    pic.update_canister_settings(
        store_id,
        Some(operator),
        CanisterSettings {
            controllers: Some(vec![root]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let input = stored::Stage {
        approval: management::Approval {
            manager: root.to_text(),
            module_hash: first.hash,
            creation_cycles: management::CREATION_CYCLES,
            execute_at_ns: now + 10_000_000_000,
            expires_at_ns: now + 240_000_000_000,
        },
        reference: stored::Reference {
            upgrade_hooks: false,
            store: store_id.to_text(),
            manifest: first,
        },
    };
    (
        Client {
            pic,
            id: root,
            operator,
        },
        supplier,
        input,
        second,
    )
}

async fn stage(
    root: &Client<'_>,
    input: &stored::Stage<management::Approval>,
) -> Result<management::Status, management::Refusal> {
    root.update(
        "stage_child_creation",
        canic_management_protocol::application::STAGE_CHILD_CREATION,
        &Request {
            slot: ChildId::FIRST,
            value: canic_management_protocol::application::Deployment::<_, ()>::Stored(input),
        },
        stored::LIMITS,
    )
    .await
}

async fn reconcile(
    root: &Client<'_>,
    input: &stored::Stage<management::Approval>,
) -> management::Status {
    root.update(
        "reconcile_child_creation",
        canic_management_protocol::application::RECONCILE_CHILD_CREATION,
        &Request {
            slot: ChildId::FIRST,
            value: canic_management_protocol::application::Deployment::<_, ()>::Stored(input),
        },
        stored::LIMITS,
    )
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn root_creates_upgrades_and_preserves_store_custody_without_retaining_wasm() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (root, supplier, input, second) = fixture(pic, true).await;
    // PocketIC can populate Root's management cache when installing Root itself.
    let root_chunks = async || {
        pic.stored_chunks(root.id, Some(root.operator))
            .await
            .unwrap()
    };
    let bootstrap_chunks = root_chunks().await;
    stage(&root, &input).await.unwrap();
    let staged = custody(&root).await;
    assert_eq!(
        staged.sources[0].as_ref().unwrap().creation.state,
        stored::PinState::Pending
    );
    pic.advance_time(Duration::from_secs(11)).await;
    settle(pic).await; // No operator calls while Root pins, creates, prepares and installs.
    let ready = custody(&root).await;
    assert_eq!(
        ready.children[0].creation.phase,
        management::Phase::Ready,
        "{ready:?}"
    );
    assert_eq!(ready.children[0].creation.attempts, [1; 3]);
    assert_eq!(
        ready.sources[0].as_ref().unwrap().creation.state,
        stored::PinState::Retained
    );
    assert_eq!(root_chunks().await, bootstrap_chunks);
    let worker =
        CanisterId::from_text(ready.children[0].creation.worker.as_ref().unwrap()).unwrap();
    let installed = pic.canister_status(worker, Some(root.id)).await.unwrap();
    assert_eq!(installed.settings.controllers, [root.id]);
    assert_eq!(
        installed.module_hash,
        Some(input.reference.manifest.hash.to_vec())
    );
    assert_eq!(
        pic.get_subnet(worker).await,
        pic.get_subnet(supplier.id).await
    );
    assert!(
        !pic.stored_chunks(supplier.id, Some(root.id))
            .await
            .unwrap()
            .is_empty()
    );
    // Exact replay is observational. Changing the Store under the same old approval is refused.
    assert_eq!(stage(&root, &input).await.unwrap().attempts, [1; 3]);
    let mut changed = input.clone();
    changed.reference.store = worker.to_text();
    assert_eq!(
        stage(&root, &changed).await,
        Err(management::Refusal::Occupied)
    );
    assert!(
        pic.update_call(
            root.id,
            root.operator,
            "observe_children",
            canic::method::encode_frame(
                &(),
                canic::method::Frame {
                    method: children::CUSTODY,
                    direction: ic_wire::Direction::Request
                },
                management::LIMITS
            )
            .unwrap()
        )
        .await
        .is_err()
    );
    assert!(
        pic.update_call(
            root.id,
            root.operator,
            "reconcile_inline_child_creation",
            canic::method::encode_frame(
                &Request {
                    slot: ChildId::FIRST,
                    value: &input.approval
                },
                canic::method::Frame {
                    method: 33,
                    direction: ic_wire::Direction::Request
                },
                management::LIMITS
            )
            .unwrap()
        )
        .await
        .is_err()
    );
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let upgrade = stored::Stage {
        approval: upgrade::Approval {
            manager: root.id.to_text(),
            child: worker.to_text(),
            previous_module: input.approval.module_hash,
            module_hash: second.hash,
            execute_at_ns: now + 5_000_000_000,
            expires_at_ns: now + 200_000_000_000,
        },
        reference: stored::Reference {
            upgrade_hooks: false,
            store: supplier.id.to_text(),
            manifest: second,
        },
    };
    // Lose the cache completion callback, retaining only its original dispatch intent.
    inject(&root, 6).await;
    root.update::<_, Result<upgrade::Status, management::Refusal>>(
        "stage_child_upgrade",
        canic_management_protocol::application::STAGE_CHILD_UPGRADE,
        &Request {
            slot: ChildId::FIRST,
            value: canic_management_protocol::application::Deployment::<_, ()>::Stored(&upgrade),
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    pic.advance_time(Duration::from_secs(6)).await;
    settle(pic).await;
    let interrupted = custody(&root).await;
    assert_eq!(
        interrupted.children[0].upgrades[0].phase,
        upgrade::Phase::UploadIssued
    );
    assert_eq!(root_chunks().await, bootstrap_chunks);
    maintain(&root).await;
    let maintenance_chunks = root_chunks().await;
    assert_eq!(custody(&root).await, interrupted);
    root.update::<_, upgrade::Status>(
        "reconcile_child_upgrade",
        canic_management_protocol::application::RECONCILE_CHILD_UPGRADE,
        &Request {
            slot: ChildId::FIRST,
            value: canic_management_protocol::application::Deployment::<_, ()>::Stored(&upgrade),
        },
        stored::LIMITS,
    )
    .await;
    settle(pic).await;
    let upgraded = custody(&root).await;
    assert_eq!(
        upgraded.children[0].upgrades[0].phase,
        upgrade::Phase::Ready,
        "{upgraded:?}"
    );
    assert_eq!(upgraded.children[0].upgrades[0].attempts, [1; 2]);
    assert_eq!(
        upgraded.sources[0].as_ref().unwrap().upgrades[0].reference,
        upgrade.reference
    );
    assert_eq!(
        pic.canister_status(worker, Some(root.id))
            .await
            .unwrap()
            .module_hash,
        Some(upgrade.approval.module_hash.to_vec())
    );
    assert_eq!(root_chunks().await, maintenance_chunks);
    maintain(&root).await;
    assert_eq!(custody(&root).await, upgraded);
    // A second upgrade retains the first source; an inline sibling still uses its old codec.
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let successor = stored::Stage {
        approval: upgrade::Approval {
            previous_module: upgrade.approval.module_hash,
            module_hash: input.approval.module_hash,
            execute_at_ns: now + 5_000_000_000,
            expires_at_ns: now + 200_000_000_000,
            ..upgrade.approval.clone()
        },
        reference: input.reference.clone(),
    };
    root.update::<_, Result<upgrade::Status, management::Refusal>>(
        "stage_child_upgrade",
        canic_management_protocol::application::STAGE_CHILD_UPGRADE,
        &Request {
            slot: ChildId::FIRST,
            value: canic_management_protocol::application::Deployment::<_, ()>::Stored(&successor),
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    let sibling = stored::Stage {
        approval: management::Approval {
            execute_at_ns: now + 5_000_000_000,
            expires_at_ns: now + 200_000_000_000,
            ..input.approval.clone()
        },
        reference: input.reference.clone(),
    };
    root.update::<_, Result<management::Status, management::Refusal>>(
        "stage_child_creation",
        management::application::STAGE_CHILD_CREATION,
        &Request {
            slot: ChildId::SECOND,
            value: management::application::Deployment::<_, ()>::Stored(&sibling),
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    pic.advance_time(Duration::from_secs(6)).await;
    settle(pic).await;
    let history = custody(&root).await;
    assert_eq!(history.children[0].upgrades.len(), 2);
    assert_eq!(
        history.children[0].upgrades[0],
        upgraded.children[0].upgrades[0]
    );
    assert_eq!(history.children[0].upgrades[1].phase, upgrade::Phase::Ready);
    assert_eq!(
        history.sources[0].as_ref().unwrap().upgrades[0],
        upgraded.sources[0].as_ref().unwrap().upgrades[0]
    );
    assert_eq!(history.children[1].creation.phase, management::Phase::Ready);
    assert_eq!(
        history.sources[1].as_ref().unwrap().creation.reference,
        sibling.reference
    );
    let old = root
        .update::<_, Result<upgrade::Status, management::Refusal>>(
            "stage_child_upgrade",
            canic_management_protocol::application::STAGE_CHILD_UPGRADE,
            &Request {
                slot: ChildId::FIRST,
                value: canic_management_protocol::application::Deployment::<_, ()>::Stored(
                    &upgrade,
                ),
            },
            stored::LIMITS,
        )
        .await
        .unwrap();
    assert_eq!(old, history.children[0].upgrades[0]);
    maintain(&root).await;
    assert_eq!(custody(&root).await, history);
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    let stopped = server.stop().unwrap();
    assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn lost_pin_and_creation_cache_callbacks_recover_without_reissuing_effects() {
    for fault in [11, 4] {
        let (_, binary) = support::inputs();
        let (mut server, owner) = support::instance(&binary).await;
        let pic = owner.client();
        let (root, _, input, _) = fixture(pic, true).await;
        inject(&root, fault).await;
        stage(&root, &input).await.unwrap();
        pic.advance_time(Duration::from_secs(11)).await;
        settle(pic).await;
        let before = custody(&root).await;
        let expected = if fault == 11 {
            management::Phase::Scheduled
        } else {
            management::Phase::UploadIssued
        };
        assert_eq!(before.children[0].creation.phase, expected);
        if fault == 11 {
            assert_eq!(
                before.sources[0].as_ref().unwrap().creation.state,
                stored::PinState::Issued
            );
        }
        maintain(&root).await;
        assert_eq!(custody(&root).await, before);
        reconcile(&root, &input).await;
        settle(pic).await;
        let after = custody(&root).await;
        assert_eq!(
            after.children[0].creation.phase,
            management::Phase::Ready,
            "{after:?}"
        );
        assert_eq!(after.children[0].creation.attempts, [1; 3]);
        assert_eq!(
            after.sources[0].as_ref().unwrap().creation.state,
            stored::PinState::Retained
        );
        assert_eq!(
            owner.close(std::time::Duration::from_secs(10)).await,
            ic_testkit::server::Deletion::Attempted
        );
        let stopped = server.stop().unwrap();
        assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn missing_cache_and_expired_authority_remain_bounded_without_install_replay() {
    for fault in [4, 11] {
        let (_, binary) = support::inputs();
        let (mut server, owner) = support::instance(&binary).await;
        let pic = owner.client();
        let (root, supplier, input, _) = fixture(pic, true).await;
        inject(&root, fault).await;
        stage(&root, &input).await.unwrap();
        pic.advance_time(Duration::from_secs(11)).await;
        settle(pic).await;
        if fault == 4 {
            // Explicit fixture fault in the derived cache, not Root's production control flow.
            pic.clear_chunk_store(supplier.id, Some(root.id))
                .await
                .unwrap();
        }
        maintain(&root).await;
        pic.advance_time(Duration::from_secs(250)).await;
        reconcile(&root, &input).await;
        settle(pic).await;
        let observed = custody(&root).await;
        let journal = &observed.children[0].creation;
        if fault == 4 {
            assert_eq!(journal.phase, management::Phase::UploadIssued);
            assert_eq!(journal.failure, Some(management::Failure::Mismatch));
            assert_eq!(journal.attempts, [1, 1, 0]);
        } else {
            assert_eq!(journal.phase, management::Phase::Expired);
            assert_eq!(journal.attempts, [0; 3]);
        }
        reconcile(&root, &input).await;
        settle(pic).await;
        assert_eq!(custody(&root).await, observed);
        assert_eq!(
            owner.close(std::time::Duration::from_secs(10)).await,
            ic_testkit::server::Deletion::Attempted
        );
        let stopped = server.stop().unwrap();
        assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn unpublished_reference_cannot_authorize_child_creation() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (root, _, mut input, _) = fixture(pic, false).await;
    input.reference.manifest.release.version = "absent".into();
    stage(&root, &input).await.unwrap();
    pic.advance_time(Duration::from_secs(11)).await;
    settle(pic).await;
    let blocked = custody(&root).await;
    assert_eq!(
        blocked.children[0].creation.phase,
        management::Phase::Scheduled
    );
    assert_eq!(blocked.children[0].creation.attempts, [0; 3]);
    assert!(blocked.children[0].creation.worker.is_none());
    assert!(blocked.children[0].creation.failure.is_some());
    maintain(&root).await;
    reconcile(&root, &input).await;
    settle(pic).await;
    assert_eq!(custody(&root).await, blocked);
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    let stopped = server.stop().unwrap();
    assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
}

async fn acquire_fixture(
    root: &Client<'_>,
    payer: CanisterId,
    demand: canic::sharding::payment::Demand,
) -> canic::sharding::Placement {
    let maximum = fixture_maximum(&demand);
    let controller = root.pic.get_controllers(payer).await[0];
    Client {
        pic: root.pic,
        id: payer,
        operator: controller,
    }
    .update(
        "acquire_fixture",
        ic_wire::method_id("acquire_fixture"),
        &(root.id, demand, maximum),
        canic::sharding::LIMITS,
    )
    .await
}

fn placement_request(demand: canic::sharding::payment::Demand) -> Vec<u8> {
    use canic::{method::Contract, sharding::payment::AcquirePlacement};
    let maximum = fixture_maximum(&demand);
    AcquirePlacement::encode_request(&(demand, maximum)).unwrap()
}

async fn hub_method<M: canic::method::Contract>(
    root: &Client<'_>,
    hub: CanisterId,
    input: &M::Input,
) -> M::Output {
    let reply = root
        .pic
        .update_call(
            hub,
            root.operator,
            M::NAME,
            M::encode_request(input).unwrap(),
        )
        .await
        .unwrap();
    M::decode_reply(&reply).unwrap()
}

async fn open_pool(
    root: &Client<'_>,
    hub: CanisterId,
    pool: &str,
) -> Result<(), canic::sharding::ShardError> {
    hub_method::<canic::sharding::OpenShardPool>(root, hub, &pool.to_owned()).await
}

async fn raise_limit(
    root: &Client<'_>,
    hub: CanisterId,
    pool: &str,
    limit: canic::sharding::PoolLimit,
) -> Result<(), canic::sharding::ShardError> {
    hub_method::<canic::sharding::RaiseShardPoolLimit>(root, hub, &(pool.to_owned(), limit)).await
}

async fn close_shard(
    root: &Client<'_>,
    hub: CanisterId,
    shard: canic::sharding::routes::Principal,
) {
    use canic::sharding::{CloseShardAdmissions, ObserveShard};
    let status = hub_method::<ObserveShard>(root, hub, &shard).await.unwrap();
    hub_method::<CloseShardAdmissions>(root, hub, &status.target)
        .await
        .unwrap();
}

fn hub_args(root: &Client<'_>) -> Vec<u8> {
    ic_wire::evolution::encode_closed_core(
        &(root.id, root.operator),
        ic_wire::Encoding::Payload,
        canic::sharding::LIMITS,
    )
    .unwrap()
}

fn placed(bytes: &[u8]) -> canic::sharding::Placement {
    use canic::{
        method::Contract,
        sharding::payment::{AcquirePlacement, Payment},
    };
    match AcquirePlacement::decode_reply(bytes)
        .unwrap()
        .unwrap()
        .value
    {
        Payment::Placed(placement, _) => placement,
        Payment::Quoted(_) => panic!("expected a placement"),
    }
}

fn assert_unauthorized(bytes: &[u8]) {
    use canic::{
        method::Contract,
        sharding::payment::{AcquirePlacement, Refusal},
    };
    assert_eq!(
        AcquirePlacement::decode_reply(bytes).unwrap(),
        Err(Refusal::Unauthorized)
    );
}

fn fixture_maximum(demand: &canic::sharding::payment::Demand) -> u128 {
    match demand {
        canic::sharding::payment::Demand::ShardCapacity(..) => canic::sharding::ACQUISITION_CYCLES,
        _ => 5_000_000_000_000,
    }
}

// Frame IDs exported only by the frozen predecessor Wasms used in refusal tests.
mod predecessor_store {
    use super::{Client, store};
    use serde::{Serialize, de::DeserializeOwned};

    pub(super) const WASM: &[u8] = include_bytes!("../../fixtures/store-0.7.0.wasm");

    impl Client<'_> {
        pub(super) async fn predecessor_reply<T: Serialize>(
            &self,
            method: &str,
            id: u64,
            input: &T,
        ) -> Vec<u8> {
            let frame = crate::positional::request(input, id, LIMITS);
            self.pic
                .update_call(self.id, self.operator, method, frame)
                .await
                .unwrap_or_else(|e| panic!("{method} on {}: {e:?}", self.id))
        }

        pub(super) async fn positional_update<T: Serialize, R: DeserializeOwned>(
            &self,
            method: &str,
            id: u64,
            input: &T,
        ) -> R {
            crate::positional::reply(self.predecessor_reply(method, id, input).await, id, LIMITS)
        }
    }

    // Populate one small release through the frozen Store's original positional ABI.
    pub(super) async fn publish(
        store: &Client<'_>,
        version: &str,
        bytes: &[u8],
    ) -> store::Manifest {
        let hash = store::digest(bytes);
        let manifest = store::Manifest {
            release: store::Release {
                name: "greeting".into(),
                version: version.into(),
            },
            hash,
            bytes: bytes.len() as u64,
            chunks: vec![hash],
        };
        store
            .positional_update::<_, Result<store::Status, store::Error>>(
                "prepare",
                store::PREPARE,
                &manifest,
            )
            .await
            .unwrap();
        store
            .positional_update::<_, Result<store::Status, store::Error>>(
                "put",
                store::PUT,
                &store::Put {
                    release: manifest.release.clone(),
                    index: 0,
                    bytes: bytes.into(),
                },
            )
            .await
            .unwrap();
        store
            .positional_update::<_, Result<store::Status, store::Error>>(
                "publish",
                store::PUBLISH,
                &manifest.release,
            )
            .await
            .unwrap();
        manifest
    }
    const LIMITS: ic_wire::Limits = ic_wire::Limits {
        bytes: 4096,
        allocation: 262_144,
        nodes: 2048,
        depth: 16,
    };
    pub(super) const STAGE: u64 = 50;
    pub(super) const ADVANCE: u64 = 51;
    pub(super) const OBSERVE: u64 = 52;
}
