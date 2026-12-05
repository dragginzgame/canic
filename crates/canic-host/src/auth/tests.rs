use super::*;
use crate::{CanisterConfig, FleetConfig, Network, tests::directory};
use std::collections::BTreeMap;

fn root_module(methods: &[&str]) -> Vec<u8> {
    // Each supplied update exports the same empty Wasm function.
    let mut wasm = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x02\x01\0".to_vec();
    let mut exports = vec![u8::try_from(methods.len()).unwrap()];
    for method in methods {
        let name = format!("canister_update {method}");
        exports.push(u8::try_from(name.len()).unwrap());
        exports.extend(name.bytes());
        exports.extend([0, 0]);
    }
    wasm.extend([7, u8::try_from(exports.len()).unwrap()]);
    wasm.extend(exports);
    wasm.extend([10, 4, 1, 2, 0, 11]);
    wasm
}

fn fixture() -> (crate::tests::TestDirectory, SelectedFleet) {
    let dir = directory();
    std::fs::write(dir.join("root.wasm"), root_module(&["change_auth_access"])).unwrap();
    let now = crate::now().unwrap();
    let mut selected = crate::tests::selected_fleet(
        "demo",
        "local",
        Network::Local {
            url: "http://localhost:8000/".into(),
            root_key: "00".repeat(133),
            root_subnet: None,
            routing_canister: "aaaaa-aa".into(),
        },
        BTreeMap::from([
            (
                "root".into(),
                CanisterConfig {
                    id: Some("rrkah-fqaaa-aaaaa-aaaaq-cai".into()),
                    wasm: Some("root.wasm".into()),
                    ..Default::default()
                },
            ),
            (
                "receiver".into(),
                CanisterConfig {
                    id: Some("ryjl3-tyaaa-aaaaa-aaaba-cai".into()),
                    wasm: Some("root.wasm".into()),
                    ..Default::default()
                },
            ),
        ]),
    );
    selected.config.auth = vec![AuthConfig {
        root_wasm: None,
        receiver_controller: ReceiverController::Root,
        root: "root".into(),
        receiver: "receiver".into(),
        issuer: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        key: "11".repeat(32),
        network_id: "22".repeat(32),
        audience_id: "33".repeat(32),
        role: "user".into(),
        scopes: vec!["read".into()],
        not_before_ns: now - 1,
        expires_at_ns: now + 600_000_000_000,
    }];
    (dir, selected)
}

#[test]
fn fleet_admits_many_distinct_receiver_grants_and_refuses_duplicates() {
    let (_, mut fleet) = fixture();
    let receiver = fleet.config.canisters["receiver"].clone();
    let grant = fleet.config.auth[0].clone();
    for i in 1_u8..=64 {
        let name = format!("receiver_{i}");
        let mut slot = receiver.clone();
        slot.id = Some(ic_platform_types::Principal::from_slice(&[i, 1]).to_text());
        fleet.config.canisters.insert(name.clone(), slot);
        fleet.config.auth.push(AuthConfig {
            receiver: name,
            ..grant.clone()
        });
    }
    fleet.validate().unwrap();
    fleet.config.auth.push(grant);
    assert!(
        fleet
            .validate()
            .unwrap_err()
            .to_string()
            .contains("duplicate Auth receiver")
    );
}

#[test]
fn fleet_toml_requires_an_array_of_receiver_grants() {
    let (_, fleet) = fixture();
    let mut value = toml::Value::try_from(&fleet.config).unwrap();
    let decoded: FleetConfig = value.clone().try_into().unwrap();
    assert_eq!(decoded.auth, fleet.config.auth);
    value["auth"] = value["auth"].as_array().unwrap()[0].clone();
    assert!(value.try_into::<FleetConfig>().is_err());
}

fn retained_reply(dir: &Path, plan: &Plan, method: &str) -> std::path::PathBuf {
    let approval = plan.auth().unwrap();
    let root = crate::network::principal(&approval.root.canister).unwrap();
    let id = wire::CHANGE_ACCESS;
    let frame = canic::method::Frame {
        method: id,
        direction: ic_wire::Direction::Request,
    };
    let args = canic::method::encode_frame(
        &wire::AccessChange::Grant(approval.grant.clone()),
        frame,
        wire::LIMITS,
    )
    .unwrap();
    let call = crate::signed::Call {
        canister: root,
        effective: root,
        method,
        args,
    };
    let path = dir.join(plan.digest().unwrap()).join("auth");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(
        path.join("signed.json"),
        crate::signed::tests::signed_fixture(plan, &call, plan.expires_at_ns),
    )
    .unwrap();
    std::fs::write(
        path.join("reply.bin"),
        canic::method::encode_frame(
            &Ok::<(), wire::Error>(()),
            canic::method::Frame {
                method: id,
                direction: ic_wire::Direction::Response,
            },
            wire::LIMITS,
        )
        .unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn auth_approval_keeps_original_authority_and_rejects_conflicting_configuration() {
    let (dir, mut selected) = fixture();
    let input = dir.join("canic.toml");
    let (id, plan) = create_auth_plan(&dir, &input, &selected, "2vxsx-fae").unwrap();
    assert_eq!(
        create_auth_plan(&dir, &input, &selected, "2vxsx-fae").unwrap(),
        (id.clone(), plan.clone())
    );
    let before = std::fs::read(dir.join(&id).join("plan.json")).unwrap();
    assert!(create_auth_revocation(&dir, &id, &selected).is_err());
    selected.config.auth.first_mut().unwrap().expires_at_ns += 1;
    assert!(create_auth_plan(&dir, &input, &selected, "2vxsx-fae").is_err());
    selected.config.auth.first_mut().unwrap().expires_at_ns -= 1;
    for field in ["creation_cycles", "target", "version"] {
        let mut value = serde_json::to_value(&plan).unwrap();
        value[field] = serde_json::json!(1);
        let decoded = serde_json::from_value::<Plan>(value);
        assert!(decoded.is_err() || decoded.unwrap().digest().is_err());
    }
    assert_eq!(
        before,
        std::fs::read(dir.join(&id).join("plan.json")).unwrap()
    );
    assert_eq!(plan::load(&dir.join(&id), &id).unwrap().0, plan);
    assert!(
        crate::fleet::inventory(&dir, false, crate::now().unwrap())
            .unwrap()
            .records
            .is_empty()
    );
    selected.check_operation(&dir, &id).unwrap();
    let mut upgrade = plan.clone();
    upgrade.action = crate::maintenance::tests::action();
    if let PlanAction::MaintainRoot { target, .. } = &mut upgrade.action {
        *target = plan.auth().unwrap().receiver.clone();
    }
    permit_upgrade(&dir, &upgrade).unwrap();
    if let PlanAction::MaintainRoot { target, .. } = &mut upgrade.action {
        *target = plan.auth().unwrap().root.clone();
    }
    assert!(permit_upgrade(&dir, &upgrade).is_err());
    assert!(
        crate::create_plan(
            &dir,
            &dir.join("root.wasm"),
            crate::PlanInput {
                network: selected.config.network.clone(),
                signer: "2vxsx-fae".into(),
                target: Some(plan.auth().unwrap().receiver.canister.clone()),
                previous_module: Some(plan.auth().unwrap().receiver.module.clone()),
                creation_cycles: 0,
            }
        )
        .is_err()
    );
}

#[test]
fn a_prior_receiver_upgrade_allows_grant_planning_but_a_root_upgrade_blocks_it() {
    for slot in ["receiver", "root"] {
        let (dir, selected) = fixture();
        let wasm = dir.join("root.wasm");
        let (mut plan, bytes) = plan::prepare(
            &wasm,
            crate::PlanInput {
                network: selected.config.network.clone(),
                ..crate::tests::input()
            },
            Some(crate::DeploymentName {
                app: selected.app.clone(),
                fleet: selected.fleet.clone(),
                canister: slot.into(),
            }),
            None,
            crate::now().unwrap(),
        )
        .unwrap();
        let root = selected.config.canisters["root"].id.clone().unwrap();
        plan.action = if slot == "root" {
            crate::maintenance::tests::action()
        } else {
            PlanAction::UpgradeChild {
                target: crate::UpgradeTarget {
                    canister: selected.config.canisters[slot].id.clone().unwrap(),
                    module: "11".repeat(32),
                },
                owner: crate::ManagedOwner {
                    service_cycles: None,
                    root,
                    root_module: "22".repeat(32),
                    slot: canic_management_protocol::children::ChildId::FIRST,
                    source: crate::tests::stored_source(slot, &bytes),
                    arguments: Vec::new(),
                    upgrade_hooks: false,
                    reserved_child: None,
                    upgrade_attempt: None,
                    child_evidence_only: false,
                    execute_at_ns: plan.expires_at_ns - 600_000_000_000,
                },
            }
        };
        plan::publish_locked(&crate::store::Store::open(&dir).unwrap(), plan, &bytes).unwrap();
        let grant = create_auth_plan(&dir, &dir.join("canic.toml"), &selected, "2vxsx-fae");
        if slot == "receiver" {
            grant.unwrap();
        } else {
            assert!(
                matches!(grant, Err(Error::Blocked(message)) if message.contains("Root already has an admitted upgrade"))
            );
        }
    }
}

#[test]
fn auth_receipts_require_exact_retained_call_and_revocation_does_not_consume_mutable_config() {
    let (dir, mut selected) = fixture();
    let (id, plan) = create_auth_plan(
        &dir,
        &dir.join("canic.toml"),
        &selected,
        &crate::signed::tests::controller(),
    )
    .unwrap();
    assert_eq!(plan.version, crate::plan::APPROVAL_VERSION);
    let mut legacy = plan.clone();
    legacy.version = 5;
    assert!(legacy.digest().is_err());
    assert!(serde_json::from_value::<Plan>(serde_json::to_value(legacy).unwrap()).is_err());
    let mut predecessor = serde_json::to_value(&plan).unwrap();
    predecessor["action"]["contract"] = serde_json::json!("canic:sparse/auth-access.v1");
    assert!(serde_json::from_value::<Plan>(predecessor).is_err());
    retained_reply(&dir, &plan, "grant_auth_access");
    assert!(execution::receipt(&dir.join(&id), &plan).is_err());
    let path = retained_reply(&dir, &plan, "change_auth_access");
    assert!(execution::receipt(&dir.join(&id), &plan).unwrap().is_some());
    let old_reply = canic::method::encode_frame(
        &Ok::<(), wire::Error>(()),
        canic::method::Frame {
            method: 0x4341_5554_4801,
            direction: ic_wire::Direction::Response,
        },
        wire::LIMITS,
    )
    .unwrap();
    std::fs::write(path.join("reply.bin"), old_reply).unwrap();
    assert!(execution::receipt(&dir.join(&id), &plan).is_err());
    retained_reply(&dir, &plan, "change_auth_access");

    let mut upgrade = plan.clone();
    upgrade.action = crate::maintenance::tests::action();
    if let PlanAction::MaintainRoot { target, .. } = &mut upgrade.action {
        *target = plan.auth().unwrap().root.clone();
    }
    permit_upgrade(&dir, &upgrade).unwrap();
    if let PlanAction::MaintainRoot { target, .. } = &mut upgrade.action {
        target.module = "ef".repeat(32);
    }
    assert!(permit_upgrade(&dir, &upgrade).is_err());
    selected.config.auth.first_mut().unwrap().issuer = "ryjl3-tyaaa-aaaaa-aaaba-cai".into();
    let (revoked, revocation) = create_auth_revocation(&dir, &id, &selected).unwrap();
    assert_eq!(revocation.auth().unwrap().grant, plan.auth().unwrap().grant);
    assert!(revocation.auth().unwrap().revoke);
    assert_eq!(
        create_auth_revocation(&dir, &id, &selected).unwrap().0,
        revoked
    );
    let mut forged = plan.clone();
    if let PlanAction::Auth(a) = &mut forged.action {
        a.revoke = true;
    }
    assert!(execution::receipt(&dir.join(&id), &forged).is_err());
    let signed = std::fs::read(path.join("signed.json")).unwrap();
    std::fs::remove_file(path.join("reply.bin")).unwrap();
    assert!(execution::receipt(&dir.join(&id), &plan).unwrap().is_none());
    assert!(create_auth_revocation(&dir, &id, &selected).is_err());
    assert_eq!(std::fs::read(path.join("signed.json")).unwrap(), signed);
}

#[test]
fn predecessor_root_cannot_authorize_an_auth_plan() {
    let (dir, selected) = fixture();
    std::fs::write(
        dir.join("root.wasm"),
        root_module(&["grant_auth_access", "revoke_auth_access"]),
    )
    .unwrap();
    let result = create_auth_plan(
        &dir,
        &dir.join("canic.toml"),
        &selected,
        &crate::signed::tests::controller(),
    );
    assert!(matches!(result, Err(Error::Invalid(reason)) if reason.contains("change_auth_access")));
}

#[test]
fn revocation_binds_the_completed_successor_without_changing_the_original_grant() {
    let (dir, selected) = fixture();
    let (id, grant) = create_auth_plan(
        &dir,
        &dir.join("canic.toml"),
        &selected,
        &crate::signed::tests::controller(),
    )
    .unwrap();
    retained_reply(&dir, &grant, "change_auth_access");
    let bytes = &root_module(&["change_auth_access", "other"])[..];
    let wasm = dir.join("successor.wasm");
    std::fs::write(&wasm, bytes).unwrap();
    let mut upgrade = grant.clone();
    upgrade.artifact = artifact::inspect(&wasm).unwrap();
    upgrade.created_at_ns += 1;
    upgrade.action = crate::maintenance::tests::action();
    if let PlanAction::MaintainRoot { target, .. } = &mut upgrade.action {
        *target = grant.auth().unwrap().root.clone();
    }
    let (uid, upgrade) =
        plan::publish_locked(&store::Store::open(&dir).unwrap(), upgrade, bytes).unwrap();
    assert!(create_auth_revocation(&dir, &id, &selected).is_err());
    for side in ["custody-before", "custody-after"] {
        crate::maintenance::tests::save_grant_pages(&dir.join(&uid), &upgrade, side, Some([9; 32]));
    }
    store::put_json(
        &dir.join(&uid).join("receipt.json"),
        &crate::Receipt {
            operation: uid,
            canister: upgrade.target().unwrap().clone(),
            module_hash: upgrade.artifact.sha256.clone(),
            controller: upgrade.signer.clone(),
        },
    )
    .unwrap();
    let (rid, revoke) = create_auth_revocation(&dir, &id, &selected).unwrap();
    assert_eq!(revoke.auth().unwrap().root.module, upgrade.artifact.sha256);
    assert_eq!(revoke.auth().unwrap().grant, grant.auth().unwrap().grant);
    assert_eq!(plan::load(&dir.join(&id), &id).unwrap().0, grant);
    assert_eq!(plan::load(&dir.join(&rid), &rid).unwrap().1, bytes);
}

#[test]
fn auth_config_requires_bound_distinct_slots_and_canonical_application_grants() {
    let (_, selected) = fixture();
    let config = selected.config.auth.first().unwrap();
    for scopes in [
        vec![],
        vec!["read".into(), "read".into()],
        vec!["write".into(), "read".into()],
    ] {
        let mut bad = config.clone();
        bad.scopes = scopes;
        assert!(bad.grant(&selected.config).is_err());
    }
    let mut bad = config.clone();
    bad.receiver = bad.root.clone();
    assert!(bad.grant(&selected.config).is_err());
    let mut bad = config.clone();
    bad.audience_id = "AA".repeat(32);
    assert!(bad.grant(&selected.config).is_err());
    let mut bad = config.clone();
    bad.issuer = "2vxsx-fae".into();
    assert!(bad.grant(&selected.config).is_err());
    let mut bad = selected.config.clone();
    bad.canisters.get_mut("receiver").unwrap().id = None;
    assert!(config.grant(&bad).is_err());
}

#[test]
fn operator_controller_is_bound_into_the_plan_and_retained_for_revocation() {
    let (dir, mut selected) = fixture();
    let path = dir.join("canic.toml");
    let signer = crate::signed::tests::controller();
    let root_owned = create_auth_plan(&dir.join("root_owned"), &path, &selected, &signer)
        .unwrap()
        .1;
    let root_owned_json = serde_json::to_value(&root_owned).unwrap();
    assert_eq!(
        root_owned_json["action"]["approval"]["receiver_controller"],
        "root"
    );
    let mut missing_controller = root_owned_json;
    missing_controller["action"]["approval"]
        .as_object_mut()
        .unwrap()
        .remove("receiver_controller");
    assert!(serde_json::from_value::<Plan>(missing_controller).is_err());
    assert_eq!(
        serde_json::from_slice::<Plan>(&serde_json::to_vec(&root_owned).unwrap())
            .unwrap()
            .digest()
            .unwrap(),
        root_owned.digest().unwrap()
    );

    let config = selected.config.auth.first_mut().unwrap();
    config.receiver_controller = ReceiverController::Operator;
    config.root_wasm = Some("root.wasm".into());
    assert!(
        create_auth_plan(&dir, &path, &selected, &signer).is_err(),
        "conflicting artifact sources"
    );
    selected.config.canisters.get_mut("root").unwrap().wasm = None;
    let (id, plan) = create_auth_plan(&dir, &path, &selected, &signer).unwrap();
    assert_eq!(
        plan.auth()
            .unwrap()
            .expected_receiver_controller(&plan.signer),
        signer
    );
    let mut same_times = plan.clone();
    same_times.created_at_ns = root_owned.created_at_ns;
    same_times.expires_at_ns = root_owned.expires_at_ns;
    assert_ne!(root_owned.digest().unwrap(), same_times.digest().unwrap());
    retained_reply(&dir, &plan, "change_auth_access");
    selected
        .config
        .auth
        .first_mut()
        .unwrap()
        .receiver_controller = ReceiverController::Root;
    assert!(create_auth_plan(&dir, &path, &selected, &signer).is_err());
    assert_eq!(
        create_auth_revocation(&dir, &id, &selected)
            .unwrap()
            .1
            .auth()
            .unwrap()
            .receiver_controller,
        ReceiverController::Operator
    );
}

#[test]
fn fleet_policy_selects_fresh_install_bytes_without_creating_a_grant() {
    let (_, mut selected) = fixture();
    let config = &mut selected.config;
    config.auth.clear();
    config.canisters.get_mut("root").unwrap().canister_type = Some("root".into());
    config.canisters.get_mut("receiver").unwrap().canister_type = Some("shard".into());
    let policy: ReceiverPolicy = toml::from_str(&format!(r#"
        root = "root"
        types = ["shard"]
        issuer = "rrkah-fqaaa-aaaaa-aaaaq-cai"
        role = "user"
        network_id = "{}"
        audience_id = "{}"
        limits = {{ default_session_secs = 60, max_session_secs = 1800, max_proof_ttl_ns = 60000000000, max_sessions = 7, max_admitted_logins = 10000 }}
    "#, "11".repeat(32), "22".repeat(32))).unwrap();
    config.policy.receiver_policy = Some(policy);
    let root = "rrkah-fqaaa-aaaaa-aaaaq-cai";
    let args = config
        .receiver_install_args("receiver", root, vec![5, 4])
        .unwrap();
    let decoded = canic::auth::install::Install::decode(&args).unwrap();
    for stale in ["stable", "volatile"] {
        let mut value =
            toml::Value::try_from(config.policy.receiver_policy.as_ref().unwrap()).unwrap();
        value
            .as_table_mut()
            .unwrap()
            .insert("storage".into(), stale.into());
        assert!(value.try_into::<ReceiverPolicy>().is_err());
    }
    assert_eq!(decoded.root.to_text(), root);
    assert_eq!(decoded.limits.max_sessions, Some(7));
    assert_eq!(decoded.limits.max_admitted_logins, Some(10_000));
    assert_eq!(decoded.application, [5, 4]);
    assert_eq!(decoded.audience, [0x22; 32]);
    assert_eq!(decoded.encode().unwrap(), args);
    assert!(
        config
            .db_service_install_args("receiver", root, &[5; 16], [7; 32], root)
            .is_err()
    );
    config.policy.attestation_receivers.push("receiver".into());
    for nonce in [&[0; 16][..], &[5; 15][..]] {
        assert!(
            config
                .db_service_install_args("receiver", root, nonce, [7; 32], root)
                .is_err()
        );
    }
    let args = config
        .db_service_install_args("receiver", root, &[5; 16], [7; 32], root)
        .unwrap();
    let service =
        canic::topology::directory::ServiceInstall::approved(&args, decoded.root).unwrap();
    assert_eq!(
        (service.name.as_str(), service.canister_type.as_str()),
        ("receiver", "shard")
    );
    assert_eq!(
        (service.hub_operator, service.funding_operator),
        (None, None)
    );
    assert_eq!(
        config
            .bind_hub_operator("receiver", root, vec![5, 4])
            .unwrap(),
        [5, 4]
    );
    let bindings = canic::topology::directory::DbService::from_receiver(&args, decoded.root)
        .unwrap()
        .unwrap();
    assert_eq!(bindings.nonce, [5; 16]);
    assert_eq!(bindings.issuer_key, [7; 32]);
    assert!(config.auth.is_empty());
    assert!(config.receiver_install_args("root", root, vec![]).is_err());
    assert!(
        config
            .receiver_install_args("receiver", "ryjl3-tyaaa-aaaaa-aaaba-cai", vec![])
            .is_err()
    );
    assert!(
        config
            .receiver_install_args("receiver", root, vec![0; 4096])
            .is_err()
    );
    let limits = &mut config.policy.receiver_policy.as_mut().unwrap().limits;
    limits.max_admitted_logins = Some(0);
    let error = config
        .receiver_install_args("receiver", root, vec![])
        .unwrap_err();
    assert!(error.to_string().contains("max_admitted_logins = 0"));
    config
        .policy
        .receiver_policy
        .as_mut()
        .unwrap()
        .limits
        .max_admitted_logins = None;
    config
        .policy
        .receiver_policy
        .as_mut()
        .unwrap()
        .limits
        .max_session_secs = 1801;
    assert!(
        config
            .receiver_install_args("receiver", root, vec![])
            .is_err()
    );
}

#[test]
fn receiver_grant_inherits_only_install_identity_and_preserves_its_own_authority() {
    let (_, mut selected) = fixture();
    let config = &mut selected.config;
    config.canisters.get_mut("receiver").unwrap().canister_type = Some("hub".into());
    let original = config.auth[0].clone();
    config.policy.receiver_policy = Some(ReceiverPolicy {
        root: original.root.clone(),
        canister_types: vec!["hub".into()],
        issuer: crate::IssuerSelection::Principal(original.issuer.clone()),
        role: original.role.clone(),
        network_id: original.network_id.clone(),
        audience_id: original.audience_id.clone(),
        limits: canic::auth::install::LimitsPolicy {
            default_session_secs: 1,
            max_session_secs: 60,
            max_proof_ttl_ns: 10,
            max_sessions: None,
            max_admitted_logins: None,
        },
    });
    let grant = &mut config.auth[0];
    grant.root.clear();
    grant.issuer.clear();
    grant.role.clear();
    grant.network_id.clear();
    grant.audience_id.clear();
    config.resolve_receiver_grants().unwrap();
    assert_eq!(
        config.auth[0]
            .grant(config)
            .unwrap()
            .audience
            .application_id,
        [0x33; 32]
    );
    assert_eq!(config.auth, [original]);
    config.auth[0].audience_id = "00".repeat(32);
    assert!(config.resolve_receiver_grants().is_err());
}
