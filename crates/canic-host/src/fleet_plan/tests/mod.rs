use super::*;
use crate::{
    CanisterConfig, Network,
    tests::{directory, input},
};
use std::collections::BTreeMap;

fn fixture() -> (crate::tests::TestDirectory, SelectedFleet) {
    let dir = directory();
    for file in ["root.wasm", "app.wasm"] {
        std::fs::write(dir.join(file), b"\0asm\x01\0\0\0").unwrap();
    }
    let selected = crate::tests::selected_fleet(
        "demo",
        "local",
        Network::Mainnet,
        BTreeMap::from([
            (
                "root".into(),
                CanisterConfig {
                    canister_type: Some("root".into()),
                    wasm: Some("root.wasm".into()),
                    ..Default::default()
                },
            ),
            (
                "store".into(),
                CanisterConfig {
                    canister_type: Some("wasm-store".into()),
                    parent: Some("root".into()),
                    wasm: Some("root.wasm".into()),
                    ..Default::default()
                },
            ),
            (
                "app".into(),
                CanisterConfig {
                    parent: Some("root".into()),
                    wasm: Some("app.wasm".into()),
                    ..Default::default()
                },
            ),
        ]),
    );
    (dir, selected)
}

fn store_output(fleet: &FleetPlan, root: &Receipt) -> Receipt {
    let plan = fleet.store_plan(root).unwrap();
    Receipt {
        operation: plan.digest().unwrap(),
        module_hash: plan.artifact.sha256,
        controller: root.canister.clone(),
        canister: "r7inp-6aaaa-aaaaa-aaabq-cai".into(),
    }
}

fn create(dir: &Path, selected: &SelectedFleet) -> Result<(String, FleetPlan)> {
    let result = plan_fleet(
        &dir.join("journal"),
        &dir.join("canic.toml"),
        selected,
        &input().signer,
        Some(5_000_000_000_000),
        None,
    )?;
    match result {
        FleetPlanning::Create {
            operation,
            fleet_plan,
        } => Ok((operation, *fleet_plan)),
        _ => panic!("expected creation"),
    }
}

#[test]
fn original_bootstrap_can_be_named_only_with_matching_subnet_and_services() {
    let (dir, mut fleet) = fixture();
    let subnet = "rrkah-fqaaa-aaaaa-aaaaq-cai";
    fleet.config.canisters.get_mut("root").unwrap().subnet = Some(subnet.into());
    let (id, mut original) = create(&dir, &fleet).unwrap();
    fleet.config.policy.subnet_instance = Some("west".into());
    let review = |fleet: &SelectedFleet, signer: &str| {
        crate::deployment::bootstrap(&dir.join("journal"), &dir.join("canic.toml"), fleet, signer)
    };
    assert!(
        matches!(review(&fleet, &input().signer).unwrap(), crate::deployment::BootstrapReview::Create { operation, .. } if operation == id)
    );
    assert!(review(&fleet, "aaaaa-aa").is_err());
    let mut changed = fleet.clone();
    changed.config.canisters.remove("app");
    assert!(!original.belongs(&changed));
    changed = fleet.clone();
    changed.config.canisters.get_mut("root").unwrap().subnet = None;
    assert!(!original.belongs(&changed));
    original.fleet_origin = Some("cd".repeat(32));
    assert!(!original.belongs(&fleet));
    original.subnet_instance = Some("east".into());
    assert!(!original.belongs(&fleet));
    original.subnet_instance = Some("west".into());
    assert!(original.belongs(&fleet));
}

#[test]
fn subnet_service_approval_binds_the_target_and_resumes_the_same_installation() {
    let (dir, mut fleet) = fixture();
    fleet.config.policy.subnet_instance = Some("projects_eu".into());
    let subnet = "rrkah-fqaaa-aaaaa-aaaaq-cai";
    fleet.config.canisters.get_mut("root").unwrap().subnet = Some(subnet.into());
    let journal = dir.join("journal");
    let origin = "cd".repeat(32);
    let review = || {
        plan_subnet(
            &journal,
            &dir.join("canic.toml"),
            &fleet,
            &input().signer,
            &origin,
        )
    };
    let FleetPlanning::Create {
        operation,
        fleet_plan,
    } = review().unwrap()
    else {
        panic!("expected a new subnet installation")
    };
    assert_eq!(
        fleet_plan.contract(),
        "canic:managed-install/subnet-instance.v1"
    );
    assert_eq!(fleet_plan.root.action.root_subnet(), Some(subnet));
    assert_eq!(fleet_plan.children[0].deployment.canister, "app");
    assert_eq!(fleet_plan.fleet_origin.as_deref(), Some(origin.as_str()));
    assert!(fleet_plan.coordinator.is_none());
    let FleetPlanning::Create {
        operation: replay, ..
    } = review().unwrap()
    else {
        panic!("expected the retained approval")
    };
    assert_eq!(replay, operation);
}

#[test]
fn installed_history_only_needs_the_header_of_an_unrelated_call() {
    let (dir, fleet) = fixture();
    let (_, bootstrap) = create(&dir, &fleet).unwrap();
    let journal = dir.join("journal");
    let held = Store::open(&journal).unwrap();
    let (plan, bytes) = crate::application::call_plan(
        &fleet,
        "app",
        "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        input().signer,
        vec!["read".into()],
        crate::application::Request {
            method: "read".into(),
            arguments: vec![1],
        },
    )
    .unwrap();
    let (id, _) = crate::plan::publish_locked(&held, plan, &bytes).unwrap();
    let path = journal.join(&id);
    std::fs::remove_file(path.join("request.bin")).unwrap();
    assert!(history::successors(&held, &bootstrap).unwrap().is_empty());
    assert!(crate::plan::load(&path, &id).is_err());
    std::fs::write(path.join("plan.json"), "{}").unwrap();
    assert!(history::successors(&held, &bootstrap).is_err());
    drop(held);
}

#[test]
fn stored_fleet_admits_full_manifests_and_rejects_retained_inline_delivery() {
    let (dir, mut selected) = fixture();
    selected.config.canisters.insert(
        "store".into(),
        CanisterConfig {
            canister_type: Some("wasm-store".into()),
            parent: Some("root".into()),
            wasm: Some("root.wasm".into()),
            ..Default::default()
        },
    );
    selected
        .config
        .canisters
        .insert("worker".into(), selected.config.canisters["app"].clone());
    let mut bytes = b"\0asm\x01\0\0\0".to_vec();
    bytes.resize(artifact::MAX_ARTIFACT_BYTES, 42);
    std::fs::write(dir.join("app.wasm"), &bytes).unwrap();
    let result = plan_fleet(
        &dir.join("journal"),
        &dir.join("canic.toml"),
        &selected,
        &input().signer,
        None,
        None,
    )
    .unwrap();
    let FleetPlanning::Create {
        operation,
        fleet_plan,
    } = result
    else {
        panic!("creation");
    };
    assert_eq!(
        load(&dir.join("journal").join(&operation), &operation).unwrap(),
        *fleet_plan
    );
    assert!(
        fleet_plan
            .children
            .iter()
            .all(|c| c.release.chunks.len() == ic_wasm_store_protocol::MAX_CHUNKS)
    );
    let record = serde_json::to_value(&fleet_plan).unwrap();
    let mut wrong = fleet_plan.clone();
    wrong.children[0].release.hash[0] ^= 1;
    assert!(wrong.digest().is_err());
    wrong = fleet_plan;
    wrong.children[0].release.release.name = "another-app".into();
    assert!(wrong.digest().is_err());
    cancel_fleet_plan(&dir.join("journal"), &operation).unwrap();

    for key in ["store", "release"] {
        let mut invalid = record.clone();
        let object = if key == "store" {
            &mut invalid
        } else {
            &mut invalid["children"][0]
        };
        object.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<FleetPlan>(invalid).is_err());
    }
}

#[test]
fn fleet_creation_ceiling_includes_every_operator_debit() {
    let (dir, selected) = fixture();
    let FleetPlanning::Create {
        fleet_plan: default,
        ..
    } = plan_fleet(
        &dir.join("journal"),
        &dir.join("canic.toml"),
        &selected,
        &input().signer,
        None,
        None,
    )
    .unwrap()
    else {
        panic!("expected default bootstrap")
    };
    assert_eq!(
        default.root.creation_cycles(),
        3 * canic_management_protocol::CREATION_CYCLES
    );
    let (dir, mut selected) = fixture();
    selected.config.policy.subnet_child_limit = Some(16);
    selected.config.policy.coordinator = Some(crate::CoordinatorConfig {
        cycles: 20_000_000_000_000,
    });
    std::fs::create_dir(dir.join("artifacts")).unwrap();
    std::fs::copy(
        dir.join("root.wasm"),
        dir.join("artifacts/coordinator.wasm"),
    )
    .unwrap();
    let plan = |budget| {
        plan_fleet(
            &dir.join("journal"),
            &dir.join("canic.toml"),
            &selected,
            &input().signer,
            Some(budget),
            None,
        )
    };
    let cap = canic_management_protocol::MAX_CREATION_BUDGET;
    assert!(plan(20_000_000_000_000 + STORE_CYCLES - 1).is_err());
    assert!(plan(cap + 1).unwrap_err().to_string().contains("100T"));
    let FleetPlanning::Create { fleet_plan, .. } = plan(cap).unwrap() else {
        panic!("expected bootstrap")
    };
    assert_eq!(fleet_plan.creation_cycles(), cap);
    assert_eq!(
        fleet_plan.root.creation_cycles(),
        cap - 20_000_000_000_000 - STORE_CYCLES
    );
}

#[test]
fn fleet_store_is_an_independent_output_binding_and_debit() {
    let (dir, mut selected) = fixture();
    selected.config.canisters.insert(
        "store".into(),
        CanisterConfig {
            canister_type: Some("wasm-store".into()),
            parent: Some("root".into()),
            wasm: Some("root.wasm".into()),
            ..Default::default()
        },
    );
    selected
        .config
        .canisters
        .insert("worker".into(), selected.config.canisters["app"].clone());
    let plan = || {
        plan_fleet(
            &dir.join("journal"),
            &dir.join("canic.toml"),
            &selected,
            &input().signer,
            None,
            None,
        )
    };
    let FleetPlanning::Create {
        operation: id,
        fleet_plan: value,
    } = plan().unwrap()
    else {
        panic!("creation");
    };
    assert_eq!(value.children.len(), 2);
    assert_eq!(value.creation_cycles(), 5_000_000_000_000);
    assert_eq!(value.root.creation_cycles(), 4_000_000_000_000);
    let store = &value.store;
    assert_eq!(store.parent.operation, value.root.digest().unwrap());
    assert_eq!(
        plan().unwrap(),
        FleetPlanning::Create {
            operation: id.clone(),
            fleet_plan: value.clone()
        }
    );
    let receipt = Receipt {
        operation: value.root.digest().unwrap(),
        canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        module_hash: value.root.artifact.sha256.clone(),
        controller: value.root.signer.clone(),
    };
    let resolved = value.store_plan(&receipt).unwrap();
    assert!(resolved.management().is_none());
    assert_eq!(resolved.application_controller(), receipt.canister);
    assert_eq!(resolved.creation_cycles(), 1_000_000_000_000);
    let path = dir.join("journal").join(&id);
    assert!(
        permits_upgrade(
            &Store::open(&dir.join("journal")).unwrap(),
            &id,
            &value,
            &mut value.root.clone()
        )
        .unwrap()
        .is_none()
    );
    let store_receipt = Receipt {
        operation: resolved.digest().unwrap(),
        canister: "ryjl3-tyaaa-aaaaa-aaaba-cai".into(),
        module_hash: resolved.artifact.sha256,
        controller: receipt.canister.clone(),
    };
    let child = value
        .child_plan(&receipt, &store_receipt, ChildId::FIRST, None)
        .unwrap();
    assert_eq!(
        child.management().unwrap().source.manifest.release.version,
        child.artifact.sha256
    );
    let mut wrong = store_receipt;
    wrong.operation = "00".repeat(32);
    assert!(
        value
            .child_plan(&receipt, &wrong, ChildId::FIRST, None)
            .is_err()
    );
    assert!(path.join("store/module.wasm").exists());
    assert!(!path.join("store/plan.json").exists());
    let mut invalid = value;
    invalid.store.parent.operation = "00".repeat(32);
    assert!(invalid.digest().is_err());
    // Altering/removing infrastructure cannot be treated as an application upgrade.
    let mut changed = selected.clone();
    changed.config.canisters.remove("store");
    assert!(create(&dir, &changed).is_err());
    std::fs::write(dir.join("store.wasm"), b"\0asm\x01\0\0\0\0\x01\0").unwrap();
    changed = selected.clone();
    changed.config.canisters.get_mut("store").unwrap().wasm = Some("store.wasm".into());
    assert!(matches!(
        plan_fleet(
            &dir.join("journal"),
            &dir.join("canic.toml"),
            &changed,
            &input().signer,
            None,
            None
        ),
        Err(Error::Blocked(_))
    ));
    let prepared = path.join("store/create");
    std::fs::create_dir(&prepared).unwrap();
    assert!(cancel_fleet_plan(&dir.join("journal"), &id).is_err());
    std::fs::remove_dir(prepared).unwrap();
    cancel_fleet_plan(&dir.join("journal"), &id).unwrap();
    assert!(cancelled(&path, &id).unwrap());
}

#[test]
fn fleet_upgrade_requires_completion_and_never_reopens_or_substitutes_authority() {
    use canic_management_protocol::{LIMITS, Phase, Status, children::STATUS};
    let (dir, selected) = fixture();
    let (id, fleet) = create(&dir, &selected).unwrap();
    let journal = dir.join("journal");
    let path = journal.join(&id);
    let root = Receipt {
        operation: fleet.children[0].parent.operation.clone(),
        canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        module_hash: fleet.root.artifact.sha256.clone(),
        controller: fleet.root.signer.clone(),
    };
    std::fs::create_dir(path.join("root/create")).unwrap();
    store::put(
        &path.join("root/create/reply.bin"),
        &crate::tests::wire_fixture("created"),
    )
    .unwrap();
    store::put_json(&path.join("root/receipt.json"), &root).unwrap();
    let child = fleet
        .child_plan(&root, &store_output(&fleet, &root), ChildId::FIRST, None)
        .unwrap();
    store::put_json(&path.join("child-1/plan.json"), &child).unwrap();
    let receipt = Receipt {
        operation: child.digest().unwrap(),
        canister: "ryjl3-tyaaa-aaaaa-aaaba-cai".into(),
        module_hash: child.artifact.sha256.clone(),
        controller: root.canister,
    };
    store::put_json(&path.join("child-1/receipt.json"), &receipt).unwrap();
    // A matching receipt without authenticated Ready evidence cannot authorize an upgrade.
    assert!(create(&dir, &selected).is_err());
    let ready = Status {
        approval: Some(crate::managed::approval(&child).unwrap()),
        phase: Phase::Ready,
        worker: Some(receipt.canister),
        observed_module: Some(crate::unhex(&child.artifact.sha256).unwrap()),
        attempts: [1; 3],
        ..Default::default()
    };
    std::fs::create_dir_all(path.join("child-1/observe/0")).unwrap();
    store::put(
        &path.join("child-1/observe/0/reply.bin"),
        &canic::method::encode_frame(
            &ready,
            canic::method::Frame {
                method: STATUS,
                direction: ic_wire::Direction::Response,
            },
            LIMITS,
        )
        .unwrap(),
    )
    .unwrap();
    let planning = |dispatch| {
        plan_fleet(
            &journal,
            &dir.join("canic.toml"),
            &selected,
            &input().signer,
            None,
            dispatch,
        )
    };
    // A fabricated inline Ready reply cannot substitute for Store and publication custody.
    assert!(planning(None).is_err());
    assert!(!path.join("store/receipt.json").exists());
}

#[test]
fn fleet_authority_is_retained_before_outputs_and_replanning_never_renews_it() {
    let (dir, selected) = fixture();
    let (id, value) = create(&dir, &selected).unwrap();
    assert_eq!(value.children[0].execute_at_ns, value.root.created_at_ns);
    assert_eq!(
        value.root.expires_at_ns - value.root.created_at_ns,
        600_000_000_000
    );
    let journal = dir.join("journal");
    let original = store::read(&journal.join(&id).join("fleet.json"), store::MAX_RECORD).unwrap();
    assert_eq!(
        create(&dir, &selected).unwrap(),
        (id.clone(), value.clone())
    );
    // A requested expired schedule must not replace original authority.
    assert_eq!(
        plan_fleet(
            &journal,
            &dir.join("canic.toml"),
            &selected,
            &input().signer,
            Some(5_000_000_000_000),
            Some(1)
        )
        .unwrap(),
        FleetPlanning::Create {
            operation: id.clone(),
            fleet_plan: Box::new(value.clone())
        }
    );
    assert_eq!(
        original,
        store::read(&journal.join(&id).join("fleet.json"), store::MAX_RECORD).unwrap()
    );
    let state = serde_json::to_value(crate::status(&journal, &id).unwrap()).unwrap();
    assert!(state["children"][0]["state"].is_null());
    assert!(state["root"]["receipt"].is_null());
    assert_eq!(
        value.children[0].parent.operation,
        value.root.digest().unwrap()
    );
    assert!(!journal.join(&id).join("child-1/plan.json").exists());
    let inventory = crate::fleet::inventory(&journal, false, crate::now().unwrap()).unwrap();
    assert!(inventory.issues.is_empty());
    assert_eq!(inventory.records.len(), 1);
    assert_eq!(inventory.records[0].0.operation, id);
    assert!(inventory.records[0].0.canister.is_none());
    {
        let _writer = Store::open(&journal).unwrap();
        let busy = crate::fleet::inventory(&journal, false, crate::now().unwrap()).unwrap();
        assert!(busy.records.is_empty());
        assert_eq!(busy.issues.len(), 1);
        assert!(busy.issues[0].contains(&id));
    }
    let mut other = selected.clone();
    other.fleet = "other".into();
    assert!(other.check_operation(&journal, &id).is_err());
    assert!(
        crate::create_configured_plan(&journal, &dir.join("root.wasm"), input(), &selected, "root")
            .is_err()
    );
    let mut changed = selected.clone();
    changed.config.network = Network::Local {
        url: "http://localhost:8000".into(),
        root_key: "00".repeat(133),
        root_subnet: None,
        routing_canister: "aaaaa-aa".into(),
    };
    assert!(create(&dir, &changed).is_err());
    std::fs::write(dir.join("app.wasm"), b"\0asm\x01\0\0\0\0").unwrap();
    assert!(create(&dir, &selected).is_err());
    assert_eq!(
        serde_json::to_value(crate::status(&journal, &id).unwrap()).unwrap(),
        state
    );
}

#[test]
fn fleet_child_bound_is_explicit_before_artifact_reads_or_journal_creation() {
    for with_store in [false, true] {
        for count in [0, 4] {
            let (dir, mut selected) = fixture();
            selected.config.policy.subnet_child_limit = Some(3);
            let child = selected.config.canisters.remove("app").unwrap();
            for index in 0..count {
                selected
                    .config
                    .canisters
                    .insert(format!("app-{index}"), child.clone());
            }
            if with_store {
                selected.config.canisters.insert(
                    "store".into(),
                    CanisterConfig {
                        canister_type: Some("wasm-store".into()),
                        parent: Some("root".into()),
                        wasm: Some("missing-store.wasm".into()),
                        ..Default::default()
                    },
                );
            }
            std::fs::remove_file(dir.join("app.wasm")).unwrap();
            std::fs::remove_file(dir.join("root.wasm")).unwrap();
            let Err(Error::Invalid(message)) = create(&dir, &selected) else {
                panic!("expected child capacity refusal");
            };
            assert_eq!(
                message,
                format!(
                    "fleet declares {count} direct application children under root; supported range is 1..=3 (Wasm Store is separate)"
                )
            );
            assert!(!dir.join("journal").exists());
        }
    }
}

#[tokio::test]
async fn fleet_refuses_unsupported_trees_conflicts_and_tampered_artifacts() {
    let (dir, selected) = fixture();
    let mut bad = selected.clone();
    bad.config
        .canisters
        .insert("extra".into(), CanisterConfig::default());
    assert!(create(&dir, &bad).is_err());
    assert!(!dir.join("journal").exists());
    bad = selected.clone();
    bad.config.canisters.get_mut("app").unwrap().id = Some("aaaaa-aa".into());
    assert!(create(&dir, &bad).is_err());
    let (id, value) = create(&dir, &selected).unwrap();
    let root = dir.join("journal").join(&id);
    let mut changed = value.clone();
    changed.children[0].parent.operation = "00".repeat(32);
    assert!(changed.digest().is_err());
    let receipt = Receipt {
        operation: value.children[0].parent.operation.clone(),
        canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        module_hash: value.root.artifact.sha256.clone(),
        controller: value.root.signer.clone(),
    };
    let child = value
        .child_plan(
            &receipt,
            &store_output(&value, &receipt),
            ChildId::FIRST,
            None,
        )
        .unwrap();
    store::put_json(&root.join("child-1/plan.json"), &child).unwrap();
    // An invented child plan without Root result custody is never admitted.
    assert!(load(&root, &id).is_err());
    std::fs::remove_file(root.join("child-1/plan.json")).unwrap();
    std::fs::write(root.join("child-1/module.wasm"), b"\0asm\x01\0\0\0\0").unwrap();
    // A retry must re-admit the artifacts even with an existing approval marker.
    store::put(&root.join("bootstrap-approved"), id.as_bytes()).unwrap();
    let admission_error = load(&root, &id).unwrap_err().to_string();
    let retry = crate::deployment::apply_bootstrap(
        &dir.join("journal"),
        &selected,
        &id,
        "operator",
        Path::new("unused-signer"),
    )
    .await;
    assert_eq!(retry.unwrap_err().to_string(), admission_error);
    assert!(crate::status(&dir.join("journal"), &id).is_err());
    assert!(
        !crate::fleet::inventory(&dir.join("journal"), false, crate::now().unwrap())
            .unwrap()
            .issues
            .is_empty()
    );
    assert!(create(&dir, &selected).is_err());
}

#[tokio::test]
async fn expired_unsubmitted_fleet_cannot_start_root_or_renew_its_schedule() {
    for dispatch in [1, 2] {
        let (dir, selected) = fixture();
        let (original_id, mut value) = create(&dir, &selected).unwrap();
        let journal = dir.join("journal");
        value.root.created_at_ns = 1;
        value.children[0].execute_at_ns = dispatch;
        value.root.expires_at_ns = 600_000_000_000 + dispatch;
        value.children[0].parent.operation = value.root.digest().unwrap();
        value.store.parent.operation = value.root.digest().unwrap();
        let id = value.digest().unwrap();
        let path = journal.join(&id);
        for leaf in ["root", "store", "child-1"] {
            std::fs::create_dir_all(path.join(leaf)).unwrap();
            std::fs::copy(
                journal.join(&original_id).join(leaf).join("module.wasm"),
                path.join(leaf).join("module.wasm"),
            )
            .unwrap();
        }
        store::put_json(&path.join("root/plan.json"), &value.root).unwrap();
        store::put_json(&path.join("fleet.json"), &value).unwrap();
        let error = crate::reconcile(&journal, &id, "unused", Path::new("must-not-run"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Root bootstrap has no retained receipt")
        );
        let error = crate::apply(&journal, &id, "unused", Path::new("must-not-run"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no Root creation was signed"));
        assert!(!path.join("root/create").exists());
        assert!(!path.join("child-1/plan.json").exists());
        cancel_fleet_plan(&journal, &original_id).unwrap();
        cancel_fleet_plan(&journal, &id).unwrap();
        assert_ne!(create(&dir, &selected).unwrap().0, id);
    }
}

#[tokio::test]
async fn cancellation_retains_evidence_and_permanently_revokes_only_unprepared_work() {
    let (dir, selected) = fixture();
    let (id, _) = create(&dir, &selected).unwrap();
    let journal = dir.join("journal");
    let path = journal.join(&id);
    let before = std::fs::read(path.join("fleet.json")).unwrap();
    {
        let _writer = Store::open(&journal).unwrap();
        assert!(cancel_fleet_plan(&journal, &id).is_err());
    }
    // Even an interrupted attempt without a completed signature remains reserved.
    std::fs::create_dir(path.join("root/create")).unwrap();
    assert!(cancel_fleet_plan(&journal, &id).is_err());
    assert!(!path.join("cancelled.json").exists());
    std::fs::remove_dir(path.join("root/create")).unwrap();
    let record = cancel_fleet_plan(&journal, &id).unwrap();
    assert_eq!(cancel_fleet_plan(&journal, &id).unwrap(), record);
    assert_eq!(before, std::fs::read(path.join("fleet.json")).unwrap());
    assert!(
        serde_json::to_value(crate::status(&journal, &id).unwrap()).unwrap()["cancellation"]
            .is_object()
    );
    let failure = crate::apply(&journal, &id, "unused", Path::new("must-not-run"))
        .await
        .unwrap_err();
    assert!(failure.to_string().contains("cancelled"));
    let failure = crate::reconcile(&journal, &id, "unused", Path::new("must-not-run"))
        .await
        .unwrap_err();
    assert!(failure.to_string().contains("cancelled"));
    let (replacement, _) = create(&dir, &selected).unwrap();
    assert_ne!(id, replacement);
    assert_eq!(create(&dir, &selected).unwrap().0, replacement);
    let inventory = crate::fleet::inventory(&journal, false, crate::now().unwrap()).unwrap();
    assert!(inventory.issues.is_empty());
    assert_eq!(inventory.records.len(), 1);
    assert_eq!(inventory.records[0].0.operation, replacement);
    // A forged revocation cannot hide an effect attempt from inventory or replanning.
    std::fs::create_dir(path.join("root/create")).unwrap();
    assert!(crate::status(&journal, &id).is_err());
    assert!(create(&dir, &selected).is_err());
}

#[test]
fn two_child_approval_retains_slot_mapping_and_cancels_only_before_preparation() {
    let (dir, mut selected) = fixture();
    let mut sibling = selected.config.canisters["app"].clone();
    sibling.wasm = Some("app.wasm".into());
    selected.config.canisters.insert("worker".into(), sibling);
    let (id, fleet) = create(&dir, &selected).unwrap();
    assert_eq!(fleet.version, 1);
    assert_eq!(fleet.children[0].deployment.canister, "app");
    assert_eq!(fleet.children[1].deployment.canister, "worker");
    assert_eq!(create(&dir, &selected).unwrap().0, id);
    let root = Receipt {
        operation: fleet.root.digest().unwrap(),
        canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        module_hash: fleet.root.artifact.sha256.clone(),
        controller: fleet.root.signer.clone(),
    };
    let first = fleet
        .child_plan(&root, &store_output(&fleet, &root), ChildId::FIRST, None)
        .unwrap();
    let second = fleet
        .child_plan(&root, &store_output(&fleet, &root), ChildId::SECOND, None)
        .unwrap();
    assert_eq!(
        first.management().unwrap().slot,
        canic_management_protocol::children::ChildId::FIRST
    );
    assert_eq!(
        second.management().unwrap().slot,
        canic_management_protocol::children::ChildId::SECOND
    );
    assert_ne!(first.digest().unwrap(), second.digest().unwrap());
    let mut renamed = selected.clone();
    let definition = renamed.config.canisters.remove("worker").unwrap();
    renamed.config.canisters.insert("aaa".into(), definition);
    assert!(matches!(create(&dir, &renamed), Err(Error::Blocked(_))));
    let journal = dir.join("journal");
    let prepared = journal.join(&id).join("child-2/stage");
    std::fs::create_dir(&prepared).unwrap();
    assert!(matches!(
        cancel_fleet_plan(&journal, &id),
        Err(Error::Blocked(_))
    ));
    std::fs::remove_dir(prepared).unwrap();
    cancel_fleet_plan(&journal, &id).unwrap();
    assert!(cancelled(&journal.join(&id), &id).unwrap());
}

#[test]
fn two_child_approval_rejects_slot_reassignment() {
    let (dir, mut selected) = fixture();
    let sibling = selected.config.canisters["app"].clone();
    selected.config.canisters.insert("worker".into(), sibling);
    let (_, fleet) = create(&dir, &selected).unwrap();
    let encoded = serde_json::to_vec(&fleet).unwrap();
    assert_eq!(
        serde_json::from_slice::<FleetPlan>(&encoded).unwrap(),
        fleet
    );
    let mut changed = fleet.clone();
    changed.children.swap(0, 1);
    assert!(changed.digest().is_err());
    let mut changed = fleet.clone();
    changed.children[1].slot = ChildId::FIRST;
    assert!(changed.digest().is_err());
    let mut changed = fleet.clone();
    changed.children[1].deployment = changed.children[0].deployment.clone();
    assert!(changed.digest().is_err());
    let mut changed = fleet;
    changed.children.clear();
    assert!(changed.digest().is_err());
}

#[test]
fn whole_fleet_keeps_nine_service_approvals_and_journal_paths() {
    let (dir, mut selected) = fixture();
    let service = selected.config.canisters.remove("app").unwrap();
    for name in [
        "user_hub",
        "project_registry",
        "discovery_hub",
        "a",
        "b",
        "c",
        "d",
        "e",
        "f",
    ] {
        selected
            .config
            .canisters
            .insert(name.into(), service.clone());
    }
    let journal = dir.join("journal");
    let plan = || {
        plan_fleet(
            &journal,
            &dir.join("canic.toml"),
            &selected,
            &input().signer,
            None,
            None,
        )
        .unwrap()
    };
    let FleetPlanning::Create {
        operation,
        fleet_plan,
    } = plan()
    else {
        panic!("fresh fleet")
    };
    let retained = journal.join(&operation);
    assert_eq!(load(&retained, &operation).unwrap(), *fleet_plan);
    assert_eq!(fleet_plan.children.len(), 9);
    let mut record = serde_json::to_value(&fleet_plan).unwrap();
    assert!(record.get("child").is_none());
    assert!(record.get("sibling").is_none());
    assert!(record.get("additional").is_none());
    assert_eq!(
        record["children"][2]["slot"],
        serde_json::json!(ChildId::service(2).unwrap())
    );
    record["children"][2]["slot"] = serde_json::json!(ChildId::FIRST);
    assert!(serde_json::from_value::<FleetPlan>(record).is_err());
    for (index, child) in fleet_plan.children.iter().enumerate() {
        assert_eq!(child.slot, ChildId::service(index).unwrap());
        assert!(
            retained
                .join(record::child_leaf(child.slot))
                .join("module.wasm")
                .is_file()
        );
    }
    assert!(matches!(plan(), FleetPlanning::Create { operation: id, .. } if id == operation));
    // Evidence anywhere in the operation blocks cancellation, even when
    // this reader does not recognize the service directory.
    std::fs::create_dir_all(retained.join("child-9/stage")).unwrap();
    assert!(matches!(
        cancel_fleet_plan(&journal, &operation),
        Err(Error::Blocked(_))
    ));
}

#[test]
fn borrowed_fleet_record_preserves_owned_json_wire_and_digest() {
    let (dir, selected) = fixture();
    let (id, fleet) = create(&dir, &selected).unwrap();
    #[derive(serde::Serialize)]
    struct Owned {
        contract: String,
        version: u32,
        root: Plan,
        children: Vec<FleetChild>,
        store: FleetStore,
    }
    let valid = serde_json::to_value(&fleet).unwrap();
    let mut missing = valid.clone();
    missing.as_object_mut().unwrap().remove("contract");
    let mut version = valid.clone();
    version["version"] = u32::MAX.into();
    let mut foreign = valid.clone();
    foreign["contract"] = "foreign.approval.v1".into();
    let mut unknown = valid;
    unknown["children"][0]["unexpected"] = true.into();
    for invalid in [missing, version, foreign, unknown] {
        assert!(serde_json::from_value::<FleetPlan>(invalid).is_err());
    }
    let original = Owned {
        contract: CONTRACT.into(),
        version: fleet.version,
        root: fleet.root.clone(),
        children: fleet.children.clone(),
        store: fleet.store.clone(),
    };
    assert_eq!(
        serde_json::to_vec(&fleet).unwrap(),
        serde_json::to_vec(&original).unwrap()
    );
    let limits = ic_wire::Limits {
        bytes: 65_536,
        allocation: 1_048_576,
        nodes: 65_536,
        depth: 16,
    };
    let wire =
        ic_wire::evolution::encode_closed_core(&original, ic_wire::Encoding::Payload, limits)
            .unwrap();
    assert_eq!(
        wire,
        ic_wire::evolution::encode_closed_core(&fleet, ic_wire::Encoding::Payload, limits).unwrap()
    );
    let mut bytes = CONTRACT.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend(wire);
    assert_eq!(id, artifact::digest(&bytes));
}

#[test]
fn local_receiver_plan_binds_policy_and_arguments_to_the_original_root() {
    let (dir, mut fleet) = fixture();
    fleet.config.canisters.get_mut("app").unwrap().canister_type = Some("app".into());
    let issuer = "ryjl3-tyaaa-aaaaa-aaaba-cai";
    fleet.config.policy.receiver_policy = Some(crate::ReceiverPolicy {
        root: "root".into(),
        canister_types: vec!["app".into()],
        issuer: crate::IssuerSelection::Principal(issuer.into()),
        role: "user".into(),
        network_id: "11".repeat(32),
        audience_id: "22".repeat(32),
        limits: canic::auth::install::LimitsPolicy {
            max_sessions: None,
            max_admitted_logins: None,
            default_session_secs: 1,
            max_session_secs: 60,
            max_proof_ttl_ns: 10,
        },
    });
    fleet
        .config
        .policy
        .service_install_args
        .insert("app".into(), "app.args".into());
    std::fs::write(dir.join("app.args"), b"original").unwrap();
    let plan = || {
        plan_bootstrap(
            &dir.join("journal"),
            &dir.join("canic.toml"),
            &fleet,
            &input().signer,
        )
    };
    let FleetPlanning::Create {
        fleet_plan,
        operation,
    } = plan().unwrap()
    else {
        panic!("expected initial installation")
    };
    let mut record = serde_json::to_value(&fleet_plan).unwrap();
    let policy = &record["children"][0]["receiver"]["policy"];
    assert_eq!(policy["types"], serde_json::json!(["app"]));
    assert_eq!(policy["role"], "user");
    let retained: FleetPlan = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(serde_json::to_value(&retained).unwrap(), record);
    assert_eq!(retained.digest().unwrap(), operation);
    let policy = record["children"][0]["receiver"]["policy"]
        .as_object_mut()
        .unwrap();
    let types = policy.remove("types").unwrap();
    policy.insert("roles".into(), types);
    assert!(serde_json::from_value::<FleetPlan>(record).is_err());
    let root = Receipt {
        operation: fleet_plan.root.digest().unwrap(),
        canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        module_hash: fleet_plan.root.artifact.sha256.clone(),
        controller: fleet_plan.root.signer.clone(),
    };
    std::fs::write(dir.join("app.args"), b"changed").unwrap();
    assert!(matches!(plan(), Err(Error::Blocked(_))));
    let child = fleet_plan
        .child_plan(
            &root,
            &store_output(&fleet_plan, &root),
            ChildId::FIRST,
            Some(&dir.join("journal").join(operation)),
        )
        .unwrap();
    let args =
        canic::auth::install::Install::decode(&child.management().unwrap().arguments).unwrap();
    assert_eq!(args.issuer.to_text(), issuer);
    assert_eq!(args.root.to_text(), root.canister);
    assert_eq!(args.application, b"original");
}

#[test]
fn service_install_uses_only_the_original_approved_bytes() {
    let (dir, mut selected) = fixture();
    selected
        .config
        .policy
        .service_install_args
        .insert("app".into(), "app.args".into());
    std::fs::write(dir.join("app.args"), b"original").unwrap();
    let (operation, fleet) = create(&dir, &selected).unwrap();
    let mut record = serde_json::to_value(&fleet).unwrap();
    record["contract"] = CONTRACT.into();
    assert!(serde_json::from_value::<FleetPlan>(record).is_err());
    std::fs::write(dir.join("app.args"), b"replacement").unwrap();
    assert!(matches!(create(&dir, &selected), Err(Error::Blocked(_))));
    let root = Receipt {
        operation: fleet.root.digest().unwrap(),
        canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        module_hash: fleet.root.artifact.sha256.clone(),
        controller: fleet.root.signer.clone(),
    };
    let plan = fleet
        .child_plan(
            &root,
            &store_output(&fleet, &root),
            ChildId::FIRST,
            Some(&dir.join("journal").join(operation)),
        )
        .unwrap();
    assert_eq!(plan.management().unwrap().arguments.as_slice(), b"original");
}

#[test]
fn mainnet_placement_installs_services_before_previewing_bound_pools() {
    let (dir, mut fleet) = fixture();
    for (component, parent) in [
        ("registry", "root"),
        ("project", "registry"),
        ("ledger", "project"),
        ("shard", "app"),
    ] {
        fleet.config.canisters.insert(
            component.into(),
            CanisterConfig {
                parent: Some(parent.into()),
                canister_type: Some(component.into()),
                wasm: Some("app.wasm".into()),
                ..Default::default()
            },
        );
    }
    fleet.config.policy = toml::from_str(
        r#"
subnet_child_limit = 11
[registry]
component = "project"
root = "root"
store = "store"
release = { name = "project", version = "1" }
max_instances = 2
creation_budget = 2000000000000
expires_at_ns = 9000000000000000000
[registry.singleton]
component = "ledger"
release = { name = "ledger", version = "1" }
maximum = 2
creation_budget = 2000000000000
[[shard_pools]]
component = "shard"
root = "root"
store = "store"
release = { name = "shard", version = "1" }
keys_per_shard = 10000
max_shards = 2
creation_budget = 2000000000000
expires_at_ns = 9000000000000000000
"#,
    )
    .unwrap();
    let plan = |f: &SelectedFleet| {
        crate::deployment::bootstrap(
            &dir.join("journal"),
            &dir.join("canic.toml"),
            f,
            &input().signer,
        )
    };
    let mut invalid = fleet.clone();
    invalid.config.policy.shard_pools.clear();
    assert!(
        plan(&invalid)
            .unwrap_err()
            .to_string()
            .contains("nested component with a declared allocation policy")
    );
    let mut expired = fleet.clone();
    expired.config.policy.shard_pools[0].expires_at_ns = Some(1);
    assert!(
        plan(&expired)
            .unwrap_err()
            .to_string()
            .contains("shard_pool.expires_at_ns = 1 has expired")
    );
    let crate::deployment::BootstrapReview::Create {
        operation,
        fleet_plan,
    } = plan(&fleet).unwrap()
    else {
        panic!("permanent installation")
    };
    assert_eq!(
        fleet_plan
            .children
            .iter()
            .map(|c| c.deployment.canister.as_str())
            .collect::<Vec<_>>(),
        ["app", "registry"]
    );
    assert!(
        matches!(plan(&fleet).unwrap(), crate::deployment::BootstrapReview::Create { operation: replay, .. } if replay == operation)
    );
    for (slot, id) in [
        ("root", "rrkah-fqaaa-aaaaa-aaaaq-cai"),
        ("store", "ryjl3-tyaaa-aaaaa-aaaba-cai"),
        ("app", "r7inp-6aaaa-aaaaa-aaabq-cai"),
        ("registry", "rkp4c-7iaaa-aaaaa-aaaca-cai"),
    ] {
        fleet.config.canisters.get_mut(slot).unwrap().id = Some(id.into());
    }
    let (
        crate::PlacementPlan {
            capacity: Some(capacity),
            shards,
            instances: Some(project),
            singleton: Some(ledger),
            ..
        },
        _,
    ) = crate::PlacementPlan::from_bindings(
        &dir.join("canic.toml"),
        &fleet,
        &input().signer,
        None,
        crate::now().unwrap(),
        |_, _| {},
    )
    .unwrap()
    else {
        panic!("bound placement approvals")
    };
    assert_eq!(capacity.approval.max_children, 11);
    assert_eq!(project.approval.expires_at_ns, 9_000_000_000_000_000_000);
    assert_eq!(shards[0].approval.creation_budget, 2_000_000_000_000);
    assert_eq!(ledger.approval.registry, project.approval.hub);
}
