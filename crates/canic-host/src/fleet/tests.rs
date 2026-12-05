use super::*;
use crate::{
    PlanInput, Receipt, create_plan,
    tests::{directory, input},
};

#[tokio::test(flavor = "current_thread")]
async fn partial_inventory_keeps_uncertain_work_without_exporting_attempts() {
    let root = directory();
    let wasm = root.join("app.wasm");
    std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
    let (id, _) = create_plan(&root, &wasm, input()).unwrap();
    std::fs::create_dir(root.join(&id).join("create")).unwrap();
    let signed = root.join(&id).join("create/signed.json");
    std::fs::write(&signed, "PRIVATE_SIGNED_ATTEMPT_SENTINEL").unwrap();
    std::fs::create_dir(root.join("f".repeat(64))).unwrap();
    let snapshot = fleet(&root).await.unwrap();
    assert!(snapshot.canisters.is_empty());
    assert_eq!(snapshot.operations.len(), 1);
    assert_eq!(snapshot.issues.len(), 1);
    assert_eq!(
        snapshot.operations[0].effects["create"],
        crate::AttemptState::SignedAttemptRetainedOutcomeUnknown
    );
    assert!(snapshot.operations[0].canister.is_none());
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("PRIVATE_SIGNED_ATTEMPT_SENTINEL")
    );
    assert_eq!(
        std::fs::read_to_string(signed).unwrap(),
        "PRIVATE_SIGNED_ATTEMPT_SENTINEL"
    );
    let forged = Receipt {
        operation: id.clone(),
        canister: "aaaaa-aa".into(),
        module_hash: snapshot.operations[0].approved_module.clone(),
        controller: snapshot.operations[0].approved_controller.clone(),
    };
    store::put_json(&root.join(&id).join("receipt.json"), &forged).unwrap();
    let snapshot = fleet(&root).await.unwrap();
    assert!(snapshot.operations.is_empty());
    assert_eq!(snapshot.issues.len(), 2);
}

#[test]
fn replicas_with_equal_principals_keep_separate_trust_bindings() {
    let root = directory();
    let wasm = root.join("app.wasm");
    std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
    let mut projections = Vec::new();
    for byte in ["aa", "bb"] {
        let network = Network::Local {
            url: "http://127.0.0.1:8080/".into(),
            root_key: byte.repeat(133),
            root_subnet: None,
            routing_canister: "aaaaa-aa".into(),
        };
        let (mut plan, bytes) = crate::plan::prepare(
            &wasm,
            PlanInput { network, ..input() },
            Some(crate::DeploymentName {
                app: "demo".into(),
                fleet: "local".into(),
                canister: "root".into(),
            }),
            None,
            crate::now().unwrap(),
        )
        .unwrap();
        plan.action = crate::maintenance::tests::action();
        let (id, plan) =
            crate::plan::publish_locked(&crate::store::Store::open(&root).unwrap(), plan, &bytes)
                .unwrap();
        projections.push(
            local_operation(&root, &id, plan.expires_at_ns + 1)
                .unwrap()
                .0,
        );
    }
    assert_eq!(projections[0].canister, projections[1].canister);
    assert_ne!(projections[0].network_id, projections[1].network_id);
    assert!(projections.iter().all(|item| item.approval_expired));
}

pub(super) fn root_operation(network: Network) -> FleetOperation {
    let directory = directory();
    let wasm = directory.join("app.wasm");
    std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
    let (id, _) = crate::plan::retain(
        &directory,
        &wasm,
        PlanInput { network, ..input() },
        Some(crate::DeploymentName {
            app: "starter".into(),
            fleet: "demo".into(),
            canister: "app".into(),
        }),
        Some(crate::ManagedOwner {
            service_cycles: None,
            child_evidence_only: false,
            arguments: Vec::new(),
            upgrade_hooks: false,
            reserved_child: None,
            upgrade_attempt: None,
            source: crate::tests::stored_source("app", b"\0asm\x01\0\0\0"),
            slot: canic_management_protocol::children::ChildId::FIRST,
            root: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
            root_module: "01".repeat(32),
            execute_at_ns: crate::now().unwrap() + 600_000_000_000,
        }),
        crate::now().unwrap(),
    )
    .unwrap();
    local_operation(&directory, &id, crate::now().unwrap())
        .unwrap()
        .0
}

#[test]
fn automatic_root_observations_keep_exact_networks_and_deduplicate_configured_roots() {
    let first = Network::Mainnet;
    let second = Network::Local {
        url: "http://localhost:8000/".into(),
        root_key: "aa".repeat(133),
        root_subnet: None,
        routing_canister: "aaaaa-aa".into(),
    };
    let operations = [
        root_operation(first.clone()),
        root_operation(second.clone()),
    ];
    let root = operations[0].creation().unwrap().manager.clone();
    let targets = BTreeMap::from([
        ((operations[0].network_id.clone(), root.clone()), first),
        ((operations[1].network_id.clone(), root), second),
    ]);

    assert_eq!(
        select_managers(&operations, &targets, Default::default()).unwrap(),
        targets
    );
    assert_eq!(
        select_managers(&operations, &targets, targets.clone()).unwrap(),
        targets
    );
}

fn slot_operations<'a>(
    operations: &'a [FleetOperation],
    network: &str,
    manager: &str,
    slot: ChildId,
) -> Vec<&'a FleetOperation> {
    operation_index(operations)
        .get_mut(network)
        .and_then(|owners| owners.remove(manager))
        .and_then(|mut slots| slots.remove(&slot))
        .unwrap_or_default()
}

fn matching_upgrades<'a>(
    operations: &'a [FleetOperation],
    network: &str,
    manager: &str,
    slot: ChildId,
) -> SlotUpgrades<'a> {
    slot_upgrades(&slot_operations(operations, network, manager, slot))
}
fn check_slot_report(
    operations: &[FleetOperation],
    network: &str,
    manager: &str,
    slot: ChildId,
    report: &canic_management_protocol::Status,
) -> Result<()> {
    let operations = slot_operations(operations, network, manager, slot);
    check_report(&operations, manager, &slot_upgrades(&operations), report)
}

#[test]
fn root_reports_cannot_substitute_another_approval_or_a_self_child() {
    let operation = root_operation(Network::Mainnet);
    let network = operation.network_id.clone();
    let approval = operation.creation().unwrap().clone();
    let root = approval.manager.clone();
    let operations = [operation];
    let before = serde_json::to_value(&operations).unwrap();
    let mut report = canic_management_protocol::Status::default();
    assert!(check_slot_report(&operations, &network, &root, ChildId::FIRST, &report).is_ok());
    report.phase = canic_management_protocol::Phase::Scheduled;
    assert!(check_slot_report(&operations, &network, &root, ChildId::FIRST, &report).is_err());
    report.approval = Some(approval.clone());
    assert!(check_slot_report(&operations, &network, &root, ChildId::FIRST, &report).is_ok());
    report.approval.as_mut().unwrap().module_hash = [9; 32];
    assert!(check_slot_report(&operations, &network, &root, ChildId::FIRST, &report).is_err());
    report.approval = Some(approval);
    report.worker = Some(root.clone());
    assert!(check_slot_report(&operations, &network, &root, ChildId::FIRST, &report).is_err());
    report.worker = Some("ryjl3-tyaaa-aaaaa-aaaba-cai".into());
    assert!(check_slot_report(&operations, &network, &root, ChildId::FIRST, &report).is_ok());
    assert_eq!(serde_json::to_value(&operations).unwrap(), before);
    assert!(operations[0].canister.is_none());
    assert!(!operations[0].receipt_retained);
}

#[test]
fn single_slot_root_reports_check_the_explicit_first_slot() {
    for operation in [
        root_operation(Network::Mainnet),
        upgrade_operation(Network::Mainnet),
    ] {
        let manager = operation.management_owner().unwrap().to_owned();
        let network = operation.network_id.clone();
        let report = canic_management_protocol::Status {
            phase: canic_management_protocol::Phase::Ready,
            worker: Some("r7inp-6aaaa-aaaaa-aaabq-cai".into()),
            approval: Some(canic_management_protocol::Approval {
                manager: manager.clone(),
                module_hash: [8; 32],
                creation_cycles: canic_management_protocol::CREATION_CYCLES,
                execute_at_ns: 1,
                expires_at_ns: 2,
            }),
            ..Default::default()
        };
        {
            let operations = std::slice::from_ref(&operation);
            let before = serde_json::to_value(operations).unwrap();
            assert!(
                check_slot_report(operations, &network, &manager, ChildId::FIRST, &report).is_err()
            );
            assert!(
                check_slot_report(operations, &network, &manager, ChildId::SECOND, &report).is_ok()
            );
            assert_eq!(serde_json::to_value(operations).unwrap(), before);
        }
    }
}

#[test]
fn manager_observation_budget_includes_every_network_bound_owner() {
    let targets: BTreeMap<_, _> = (1..=17)
        .map(|value| {
            (
                (
                    Network::Mainnet.binding_id().unwrap(),
                    ic_platform_types::Principal::from_slice(&[value]).to_text(),
                ),
                Network::Mainnet,
            )
        })
        .collect();
    assert!(matches!(
        select_managers(&[], &targets, targets.clone()),
        Err(Error::Invalid(_))
    ));
}

fn upgrade_operation(network: Network) -> FleetOperation {
    let mut operation = root_operation(network);
    let creation = operation.creation().unwrap().clone();
    let child = "ryjl3-tyaaa-aaaaa-aaaba-cai";
    operation.canister = Some(child.into());
    operation.child_approval = Some(ChildApproval::Upgrade(
        canic_management_protocol::upgrade::Approval {
            manager: creation.manager,
            child: child.into(),
            previous_module: creation.module_hash,
            module_hash: [9; 32],
            execute_at_ns: creation.execute_at_ns,
            expires_at_ns: creation.expires_at_ns,
        },
    ));
    operation
}

#[test]
fn fleet_json_exposes_only_the_corresponding_child_approval() {
    let mut operation = root_operation(Network::Mainnet);
    let creation = serde_json::to_value(&operation).unwrap();
    assert_eq!(
        creation["management"],
        serde_json::to_value(operation.creation().unwrap()).unwrap()
    );
    assert!(creation.get("upgrade").is_none());
    operation.child_approval = None;
    let other = serde_json::to_value(operation).unwrap();
    assert!(other.get("management").is_none() && other.get("upgrade").is_none());
    let operation = upgrade_operation(Network::Mainnet);
    let upgrade = serde_json::to_value(&operation).unwrap();
    assert_eq!(
        upgrade["upgrade"],
        serde_json::to_value(operation.upgrade().unwrap()).unwrap()
    );
    assert!(upgrade.get("management").is_none());
}

#[test]
fn upgrade_only_inventory_selects_roots_by_exact_network() {
    let first = Network::Mainnet;
    let second = Network::Local {
        url: "http://localhost:8000".into(),
        root_key: "ab".repeat(133),
        root_subnet: None,
        routing_canister: "aaaaa-aa".into(),
    };
    let operations = [
        upgrade_operation(first.clone()),
        upgrade_operation(second.clone()),
    ];
    let targets = BTreeMap::from([
        (
            (
                operations[0].network_id.clone(),
                operations[0].management_owner().unwrap().into(),
            ),
            first,
        ),
        (
            (
                operations[1].network_id.clone(),
                operations[1].management_owner().unwrap().into(),
            ),
            second,
        ),
    ]);
    assert_eq!(
        select_managers(&operations, &targets, Default::default()).unwrap(),
        targets
    );
    assert!(operations.iter().all(|op| op.creation().is_none()));
}

#[test]
fn upgrade_reports_must_match_the_entire_retained_approval() {
    use canic_management_protocol::upgrade::{Phase, Status};
    let operation = upgrade_operation(Network::Mainnet);
    let expected = operation.upgrade().unwrap();
    assert!(check_upgrade_report(expected, &Status::default()).is_ok());
    let matching = Status {
        approval: Some(expected.clone()),
        phase: Phase::Scheduled,
        ..Default::default()
    };
    assert!(check_upgrade_report(expected, &matching).is_ok());
    for field in 0..7 {
        let mut changed = matching.clone();
        let a = changed.approval.as_mut().unwrap();
        match field {
            0 => a.manager = a.child.clone(),
            1 => a.child = a.manager.clone(),
            2 => a.module_hash[0] ^= 1,
            3 => a.previous_module[0] ^= 1,
            4 => a.execute_at_ns += 1,
            5 => a.expires_at_ns += 1,
            _ => changed.approval = None,
        }
        assert!(
            check_upgrade_report(expected, &changed).is_err(),
            "field {field}"
        );
    }
    assert!(!operation.receipt_retained);
}

#[test]
fn upgrade_target_also_constrains_creation_report_inventory() {
    let operation = upgrade_operation(Network::Mainnet);
    let expected = operation.upgrade().unwrap();
    let manager = expected.manager.clone();
    let network = operation.network_id.clone();
    let mut report = canic_management_protocol::Status {
        phase: canic_management_protocol::Phase::Ready,
        worker: Some(expected.child.clone()),
        approval: Some(canic_management_protocol::Approval {
            manager: manager.clone(),
            module_hash: expected.previous_module,
            creation_cycles: canic_management_protocol::CREATION_CYCLES,
            execute_at_ns: 1,
            expires_at_ns: 2,
        }),
        ..Default::default()
    };
    let operations = [operation];
    assert!(check_slot_report(&operations, &network, &manager, ChildId::FIRST, &report).is_ok());
    report.approval.as_mut().unwrap().module_hash = [8; 32];
    assert!(check_slot_report(&operations, &network, &manager, ChildId::FIRST, &report).is_err());
    report.approval.as_mut().unwrap().module_hash =
        operations[0].upgrade().unwrap().previous_module;
    report.worker = Some("r7inp-6aaaa-aaaaa-aaabq-cai".into());
    assert!(check_slot_report(&operations, &network, &manager, ChildId::FIRST, &report).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn unselected_exhausted_or_ambiguous_upgrade_observations_never_query() {
    let network = Network::Mainnet;
    let operation = upgrade_operation(network.clone());
    let root = operation.management_owner().unwrap().to_owned();
    let id = operation.network_id.clone();
    let client = network.client().unwrap();
    let future = tokio::time::Instant::now() + Duration::from_secs(5);
    assert!(
        observe_upgrade(
            &matching_upgrades(&[], &id, &root, ChildId::FIRST),
            &root,
            ChildId::FIRST,
            &client,
            future
        )
        .await
        .is_none()
    );
    let operations = [operation];
    assert!(
        observe_upgrade(
            &matching_upgrades(&operations, "another-network", &root, ChildId::FIRST),
            &root,
            ChildId::FIRST,
            &client,
            future
        )
        .await
        .is_none()
    );
    assert!(
        observe_upgrade(
            &matching_upgrades(&operations, &id, "another-root", ChildId::FIRST),
            "another-root",
            ChildId::FIRST,
            &client,
            future
        )
        .await
        .is_none()
    );
    let before = serde_json::to_value(&operations).unwrap();
    let expired = observe_upgrade(
        &matching_upgrades(&operations, &id, &root, ChildId::FIRST),
        &root,
        ChildId::FIRST,
        &client,
        tokio::time::Instant::now(),
    )
    .await
    .unwrap();
    assert!(expired.reported.is_none());
    assert!(
        expired
            .observation_error
            .unwrap()
            .contains("budget exhausted")
    );
    assert_eq!(serde_json::to_value(&operations).unwrap(), before);
    let [operation] = operations;
    let ambiguous = [operation, upgrade_operation(network.clone())];
    let unknown = observe_upgrade(
        &matching_upgrades(&ambiguous, &id, &root, ChildId::FIRST),
        &root,
        ChildId::FIRST,
        &client,
        future,
    )
    .await
    .unwrap();
    assert!(unknown.reported.is_none());
    assert!(unknown.observation_error.is_some());
}

#[tokio::test]
async fn observation_budget_skips_expired_queries_and_bounds_unicode_diagnostics() {
    let now = tokio::time::Instant::now();
    let cap = Duration::from_secs(2);
    let expired: std::result::Result<(), _> =
        budgeted_observation(now, cap, "expired", "late", async {
            panic!("expired query polled")
        })
        .await;
    assert_eq!(
        expired.unwrap_err(),
        Error::Blocked("expired".into()).to_string()
    );
    let result: std::result::Result<(), _> =
        budgeted_observation(now + cap, cap, "expired", "late", async {
            Err(Error::Blocked("界".repeat(800)))
        })
        .await;
    assert_eq!(result.unwrap_err().chars().count(), 500);
}

#[tokio::test(start_paused = true)]
async fn named_subnet_rows_share_one_deadline_and_preserve_installation_evidence() {
    use canic_management_protocol::stored::{RefillStatus, SpareCounts};
    use tokio::time::Instant;

    let row = || SubnetObservation {
        instance: "west".into(),
        subnet: "subnet".into(),
        root: Some("installed-root".into()),
        installed_services: Some(2),
        counts: None,
        error: None,
    };
    let start = Instant::now();
    let deadline = start + Duration::from_secs(3);
    let counts = SpareCounts {
        min_available_spares: 1,
        ready: 1,
        creations_used: 1,
        maximum_creations: 2,
        refill: RefillStatus::AtTarget,
        retiring: 0,
    };
    let mut healthy = row();
    healthy
        .observe_counts(deadline, async { Ok(Some(counts.clone())) })
        .await;
    assert_eq!(healthy.counts, Some(counts));
    assert!(healthy.error.is_none());

    let mut refused = row();
    refused
        .observe_counts(deadline, async { Err(Error::Blocked("界".repeat(600))) })
        .await;
    assert_eq!(refused.error.unwrap().chars().count(), 500);
    assert!(refused.counts.is_none());
    assert_eq!(refused.root.as_deref(), Some("installed-root"));

    for cutoff in [start + Duration::from_secs(2), deadline] {
        let mut slow = row();
        slow.observe_counts(deadline, std::future::pending()).await;
        assert_eq!(Instant::now(), cutoff);
        assert_eq!(
            slow.error.unwrap(),
            Error::Blocked("Root observation timed out".into()).to_string()
        );
        assert!(slow.counts.is_none());
        assert_eq!(slow.root.as_deref(), Some("installed-root"));
        assert_eq!(slow.installed_services, Some(2));
    }

    let mut skipped = row();
    skipped
        .observe_counts(deadline, async {
            panic!("polled Root after snapshot deadline")
        })
        .await;
    assert_eq!(
        skipped.error.unwrap(),
        Error::Blocked("snapshot budget exhausted".into()).to_string()
    );
    assert_eq!(skipped.root.as_deref(), Some("installed-root"));
}
