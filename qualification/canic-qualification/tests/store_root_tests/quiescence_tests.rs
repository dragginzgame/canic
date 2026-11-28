//! Only actual Root calls may close and stop its Store. Lost callbacks retain external intent.
use super::{Client, artifacts, inject, maintain, readiness_tests, recover_store, store, support};
use canic_management_protocol::{
    self as management, publication,
    store_maintenance::{self as wire, Approval, Phase, Status},
    stored::{self, STORE_LIMITS},
};
use ic_testkit::pocket_ic::{CanisterId, CanisterSettings};
use std::time::Duration;

pub(super) async fn approval(root: &Client<'_>, supplier: &Client<'_>) -> Approval {
    Approval {
        store: supplier.id.to_text(),
        previous_module: management::digest(
            &std::fs::read(artifacts().join("original.wasm")).unwrap(),
        ),
        module_hash: management::digest(
            &std::fs::read(artifacts().join("candidate.wasm")).unwrap(),
        ),
        attempt: store::MaintenanceAttempt {
            sequence: 1,
            operation: [21; 32],
        },
        expires_at_ns: root.pic.get_time().await.as_nanos_since_unix_epoch() + 240_000_000_000,
    }
}

async fn observe(root: &Client<'_>) -> Option<Status> {
    root.update(
        "observe_store_maintenance",
        wire::READ_ATTEMPT,
        &None::<wire::Approval>,
        wire::LIMITS,
    )
    .await
}

async fn advance(root: &Client<'_>, approval: &Approval) -> Status {
    super::maintenance_tests::advance(root, approval).await
}

pub(super) async fn child_stage(
    root: &Client<'_>,
    supplier: &Client<'_>,
    manifest: &store::Manifest,
) -> Result<management::Status, management::Refusal> {
    let now = root.pic.get_time().await.as_nanos_since_unix_epoch();
    root.update(
        "stage_child_creation",
        management::application::STAGE_CHILD_CREATION,
        &management::children::Request {
            slot: management::children::ChildId::FIRST,
            value: management::application::Deployment::<_, ()>::Stored(stored::Stage {
                approval: management::Approval {
                    manager: root.id.to_text(),
                    module_hash: manifest.hash,
                    creation_cycles: management::CREATION_CYCLES,
                    execute_at_ns: now + 120_000_000_000,
                    expires_at_ns: now + 240_000_000_000,
                },
                reference: stored::Reference {
                    upgrade_hooks: false,
                    store: supplier.id.to_text(),
                    manifest: manifest.clone(),
                },
            }),
        },
        stored::LIMITS,
    )
    .await
}
#[tokio::test(flavor = "current_thread")]
async fn root_retains_closure_and_stop_intent_across_lost_callbacks_and_root_upgrade() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (root, supplier) = readiness_tests::fixture(pic).await;
    let first = supplier.publish_bytes("kept", b"\0asm\x01\0\0\0").await;
    supplier
        .pin(&store::Pin {
            operation: [91; 32],
            manifest: first.clone(),
        })
        .await;
    let pending = store::Manifest {
        release: store::Release {
            name: "unfinished".into(),
            version: "v1".into(),
        },
        hash: store::digest(b"\0asm\x01\0\0\0\0"),
        bytes: 9,
        chunks: vec![store::digest(b"\0asm\x01\0\0\0\0")],
    };
    supplier
        .update::<_, Result<store::Status, store::Error>>(
            "prepare",
            store::PREPARE,
            &pending,
            STORE_LIMITS,
        )
        .await
        .unwrap();
    pic.update_canister_settings(
        supplier.id,
        Some(root.operator),
        CanisterSettings {
            controllers: Some(vec![root.id]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let input = approval(&root, &supplier).await;
    let stage_frame = canic::method::encode_frame(
        &wire::Request::Stage(input.clone()),
        canic::method::Frame {
            method: wire::MAINTAIN,
            direction: ic_wire::Direction::Request,
        },
        wire::LIMITS,
    )
    .unwrap();
    assert!(
        pic.update_call(
            root.id,
            CanisterId::anonymous(),
            "maintain_store",
            stage_frame
        )
        .await
        .is_err()
    );
    let reserved: Result<Status, management::Refusal> = root
        .update(
            "maintain_store",
            wire::MAINTAIN,
            &wire::Request::Stage(input.clone()),
            wire::LIMITS,
        )
        .await;
    let reserved = reserved.unwrap();
    assert_eq!(reserved.phase, Phase::Reserved);
    assert_eq!(recover_store(&root, &input).await, reserved); // Recovery cannot close Store.
    assert_eq!(
        child_stage(&root, &supplier, &first).await,
        Err(management::Refusal::Occupied)
    );
    let raw = publication::AdmissionRequest {
        store: input.store.clone(),
        expires_at_ns: input.expires_at_ns,
        command: publication::AdmissionChange::Activate(input.attempt.clone()),
    };
    assert_eq!(
        root.update::<_, publication::AdmissionReply>(
            "change_store_admission",
            publication::ADMISSION,
            &raw,
            publication::RESPONSE_LIMITS
        )
        .await,
        Err(publication::Error::Maintenance)
    );
    let read = publication::ObservationRequest::Admission(publication::InfoRequest {
        store: input.store.clone(),
        expires_at_ns: input.expires_at_ns,
    });
    let gate = root
        .update::<_, publication::ObservationReply>(
            "observe_store",
            publication::OBSERVATION,
            &read,
            publication::RESPONSE_LIMITS,
        )
        .await
        .unwrap();
    assert!(matches!(gate, publication::Observation::Admission(_)));
    let publication = publication::Request {
        store: input.store.clone(),
        expires_at_ns: input.expires_at_ns,
        command: publication::Command::Publish(store::Release {
            name: "greeting".into(),
            version: "kept".into(),
        }),
    };
    assert_eq!(
        root.update::<_, publication::Reply>(
            "publish_store_artifact",
            publication::EXECUTE,
            &publication,
            publication::REQUEST_LIMITS
        )
        .await,
        Err(publication::Error::Maintenance)
    );
    inject(&root, 13).await;
    let frame = canic::method::encode_frame(
        &wire::Request::Advance(input.clone()),
        canic::method::Frame {
            method: wire::MAINTAIN,
            direction: ic_wire::Direction::Request,
        },
        wire::LIMITS,
    )
    .unwrap();
    assert!(
        pic.update_call(root.id, root.operator, "maintain_store", frame.clone())
            .await
            .is_err()
    );
    assert_eq!(observe(&root).await.unwrap().phase, Phase::Closing);
    inject(&root, 0).await;
    let closed = recover_store(&root, &input).await;
    assert_eq!(closed.phase, Phase::Closed);
    assert_eq!(recover_store(&root, &input).await, closed);
    let first_page = advance(&root, &input).await;
    assert_eq!(first_page.preservation.as_ref().unwrap().observed, 1);
    assert!(!first_page.preservation.as_ref().unwrap().complete);
    maintain(&root).await;
    assert_eq!(observe(&root).await.unwrap(), first_page);
    // Concurrent responses to this same cursor must not double-count or skip an entry.
    let (_, _) = tokio::join!(advance(&root, &input), advance(&root, &input));
    let mut scanned = observe(&root).await.unwrap();
    for _ in 0..3 {
        if scanned.preservation.as_ref().unwrap().complete {
            break;
        }
        scanned = advance(&root, &input).await;
    }
    let preservation = scanned.preservation.as_ref().unwrap();
    assert!(preservation.complete);
    assert_eq!(preservation.observed, 2);
    assert_eq!(preservation.catalog.releases, 2);
    assert_eq!(preservation.catalog.artifacts, 2);
    assert_eq!(preservation.catalog.chunks, 1);
    assert_eq!(recover_store(&root, &input).await, scanned); // Complete pre-scan cannot authorize stop through recovery.
    // The pre-existing maintenance helper installs a non-fault build. Restore the fault build
    // without changing the journal so the stop callback still exercises its failure boundary.
    canic_qualification::upgrade_stopped(
        pic,
        root.id,
        std::fs::read(artifacts().join("root-faults.wasm")).unwrap(),
        vec![],
        Some(root.operator),
    )
    .await
    .unwrap();
    let closed_store = pic.get_stable_memory(supplier.id).await;
    inject(&root, 14).await;
    assert!(
        pic.update_call(root.id, root.operator, "maintain_store", frame)
            .await
            .is_err()
    );
    let issued = observe(&root).await.unwrap();
    assert_eq!(issued.phase, Phase::StopIssued);
    assert!(issued.stop_request.is_some());
    // A Root upgrade must retain the external journal while its Store remains stopped.
    maintain(&root).await;
    assert_eq!(observe(&root).await.unwrap(), issued);
    pic.advance_time(Duration::from_secs(3601)).await;
    let stopped = recover_store(&root, &input).await;
    assert_eq!(stopped.phase, Phase::Stopped);
    assert_eq!(stopped.stop_request, issued.stop_request);
    assert!(stopped.failure.is_none());
    assert_eq!(advance(&root, &input).await, stopped);
    assert_eq!(pic.get_stable_memory(supplier.id).await, closed_store);
    let mut wrong = input.clone();
    wrong.attempt.operation[0] ^= 1;
    let refused: Result<Status, management::Refusal> = root
        .update(
            "maintain_store",
            wire::MAINTAIN,
            &wire::Request::Stage(wrong.clone()),
            wire::LIMITS,
        )
        .await;
    assert_eq!(refused, Err(management::Refusal::Occupied));
    assert!(
        pic.update_call(
            root.id,
            root.operator,
            "observe_stored_children",
            canic::method::encode_frame(
                &(),
                canic::method::Frame {
                    method: management::stored::CUSTODY,
                    direction: ic_wire::Direction::Request
                },
                management::stored::LIMITS
            )
            .unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(observe(&root).await.unwrap(), stopped);
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    let stopped = server.stop().unwrap();
    assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn maintenance_refuses_unfinished_children_and_checks_live_store_authority_before_closure() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (busy, supplier) = readiness_tests::fixture(pic).await;
    let manifest = supplier
        .publish_bytes("scheduled", b"\0asm\x01\0\0\0")
        .await;
    child_stage(&busy, &supplier, &manifest).await.unwrap();
    let input = approval(&busy, &supplier).await;
    let refused: Result<Status, management::Refusal> = busy
        .update(
            "maintain_store",
            wire::MAINTAIN,
            &wire::Request::Stage(input.clone()),
            wire::LIMITS,
        )
        .await;
    assert_eq!(refused, Err(management::Refusal::Occupied));
    assert!(observe(&busy).await.is_none());
    let (root, supplier) = readiness_tests::fixture(pic).await;
    let input = approval(&root, &supplier).await;
    root.update::<_, Result<Status, management::Refusal>>(
        "maintain_store",
        wire::MAINTAIN,
        &wire::Request::Stage(input.clone()),
        wire::LIMITS,
    )
    .await
    .unwrap();
    let before = pic.get_stable_memory(supplier.id).await;
    let refused = advance(&root, &input).await; // Store has not handed authority to Root.
    assert_eq!(refused.phase, Phase::Reserved);
    assert!(refused.failure.is_some());
    assert_eq!(pic.get_stable_memory(supplier.id).await, before);
    pic.update_canister_settings(
        supplier.id,
        Some(root.operator),
        CanisterSettings {
            controllers: Some(vec![root.id]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    pic.advance_time(Duration::from_secs(3601)).await;
    assert_eq!(advance(&root, &input).await.phase, Phase::Reserved); // Expiry grants no new close.
    assert_eq!(pic.get_stable_memory(supplier.id).await, before);
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    let stopped = server.stop().unwrap();
    assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn cuj5_refused_upgrade_preserves_the_original_maintenance_attempt() {
    #[derive(serde::Deserialize)]
    struct Previous {
        approval: Approval,
        operator: String,
        phase: Phase,
        stop_request: Option<[u8; 32]>,
        failure: Option<management::Failure>,
    }
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let predecessor = include_bytes!("../../fixtures/root-store-quiescence.wasm");
    for stopped in [false, true] {
        let (root, supplier) = readiness_tests::fixture_with_code(
            pic,
            predecessor.to_vec(),
            super::predecessor_store::WASM.to_vec(),
        )
        .await;
        pic.update_canister_settings(
            supplier.id,
            Some(root.operator),
            CanisterSettings {
                controllers: Some(vec![root.id]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut input = approval(&root, &supplier).await;
        input.previous_module = store::digest(super::predecessor_store::WASM);
        root.positional_update::<_, Result<Previous, management::Refusal>>(
            "stage_store_maintenance",
            super::predecessor_store::STAGE,
            &input,
        )
        .await
        .unwrap();
        let mut old: Previous = root
            .positional_update(
                "advance_store_maintenance",
                super::predecessor_store::ADVANCE,
                &input,
            )
            .await;
        assert_eq!(old.phase, Phase::Closed);
        if stopped {
            old = root
                .positional_update(
                    "advance_store_maintenance",
                    super::predecessor_store::ADVANCE,
                    &input,
                )
                .await;
            assert_eq!(old.phase, Phase::StopIssued);
            old = root
                .positional_update(
                    "advance_store_maintenance",
                    super::predecessor_store::ADVANCE,
                    &input,
                )
                .await;
            assert_eq!(old.phase, Phase::Stopped);
        }
        super::refuse_old_backing(&root).await;
        let restored: Option<Previous> = root
            .positional_update(
                "observe_store_maintenance",
                super::predecessor_store::OBSERVE,
                &(),
            )
            .await;
        let restored = restored.unwrap();
        assert_eq!(restored.approval, old.approval);
        assert_eq!(restored.operator, old.operator);
        assert_eq!(restored.phase, old.phase);
        assert_eq!(restored.stop_request, old.stop_request);
        assert_eq!(restored.failure, old.failure);
    }
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    let stopped = server.stop().unwrap();
    assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn refused_upgrade_keeps_the_original_single_child_root() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let operator = CanisterId::self_authenticating(b"Root journal predecessor");
    let id = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    pic.add_cycles(id, 10_000_000_000_000).await;
    pic.install_canister(
        id,
        include_bytes!("../../fixtures/root-one-child-history.wasm").to_vec(),
        vec![],
        Some(operator),
    )
    .await;
    let root = Client { pic, id, operator };
    super::refuse_old_backing(&root).await;
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    let stopped = server.stop().unwrap();
    assert!(stopped.process.cleanup.is_empty(), "{stopped:?}");
}
