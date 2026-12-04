//! Stage reviews stay offline and placement resumes from exact original receipts.
use super::*;
mod role_trust;

#[tokio::test(flavor = "current_thread")]
async fn bootstrap_then_publish_and_apply_placement() {
    let assets = PathBuf::from(std::env::var_os("CANIC_PUBLICATION_ARTIFACTS").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let signer = assets.ancestors().nth(2).unwrap().join(".tools/ic/bin/icp");
    let home = path.join("icp");
    let new = Command::new(&signer)
        .env("ICP_HOME", &home)
        .args([
            "identity",
            "new",
            "operator",
            "--storage",
            "plaintext",
            "--output-seed",
        ])
        .arg(path.join("seed"))
        .output()
        .unwrap();
    assert!(
        new.status.success(),
        "{}",
        String::from_utf8_lossy(&new.stderr)
    );
    let (mut server, mut owner) = server_with_app_subnets(2).await;
    let routing = owner.client().create_canister().await;
    let url = owner.client_mut().make_live(None).await.to_string();
    let pic = owner.client();
    std::fs::create_dir(path.join("artifacts")).unwrap();
    std::fs::copy(
        assets.join("coordinator.wasm"),
        path.join("artifacts/coordinator.wasm"),
    )
    .unwrap();
    let subnet = pic.get_subnet(routing).await.unwrap().to_text();
    let mut config = json!({"apps":{"test":{"canisters":{
        "root":{"type":"root","wasm":assets.join("root.wasm")},
        "store":{"type":"wasm-store","parent":"root","wasm":assets.join("store.wasm")},
        "registry":{"type":"registry","parent":"root","wasm":assets.join("app.wasm")},
        "project":{"type":"project","parent":"registry","wasm":assets.join("app.wasm")}
    },"fleets":{"test":{"network":{"kind":"Local","url":url,"root_key":hex(&pic.root_key().await.unwrap()),"root_subnet":pic.topology().await.get_nns().unwrap().to_text(),"routing_canister":routing.to_text()},"coordinator":{},"canisters":{"root":{"subnet":subnet}},"journal":"journal","subnet_child_limit":5,"registry":{"root":"root","store":"store","component":"project","release":{"name":"project","version":"1"},"max_instances":2,"creation_budget":2_000_000_000_000u64,"expires_at_ns":9_000_000_000_000_000_000u64}}}}}});
    let fleet = &mut config["apps"]["test"]["fleets"]["test"];
    fleet["receiver_policy"] = json!({
        "root":"root", "types":["project"], "issuer":routing.to_text(), "role":"user",
        "network_id":"11".repeat(32), "audience_id":"22".repeat(32),
        "limits":{"default_session_secs":60,"max_session_secs":1800,"max_proof_ttl_ns":60_000_000_000u64}
    });
    fleet["pool_auth"] = json!({"project":{
        "key":hex(&canic_auth_witness::KEY), "scopes":["read"],
        "not_before_ns":1, "expires_at_ns":9_000_000_000_000_000_000u64
    }});
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    let run = |args: &[&str]| {
        Command::new(std::env::var_os("CANIC_CLI").unwrap())
            .env("ICP_HOME", &home)
            .current_dir(path)
            .arg("fleet")
            .args(args)
            .args(["--identity", "operator", "--json", "--icp-bin"])
            .arg(&signer)
            .args(["--config", "canic.toml", "--fleet", "test"])
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    // Exercise the same interactive terminal and default-no prompt as a developer.
    let guided = |answers: &[u8]| {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = Command::new("script")
            .args(["-qefc", r#""$CANIC_CLI" fleet deploy --identity operator --icp-bin "$TEST_SIGNER" --config canic.toml --fleet test"#, "/dev/null"])
            .env("TEST_SIGNER", &signer)
            .env("ICP_HOME", &home)
            .current_dir(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn().unwrap();
        child.stdin.take().unwrap().write_all(answers).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "{text}");
        text
    };
    assert!(guided(b"no\n").contains("Bootstrap awaiting approval"));
    assert!(!run(&["placement", "review"]).status.success());
    let bootstrap = ok(&["bootstrap", "review"]);
    let id = bootstrap["operation"].as_str().unwrap();
    let original_config = config.clone();
    config["apps"]["test"]["fleets"]["broken"] = json!({"subnet_child_limit":"typo"});
    for name in ["root", "store", "registry"] {
        config["apps"]["test"]["canisters"][name]["wasm"] = json!("missing-after-review.wasm");
    }
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    assert_eq!(ok(&["bootstrap", "review"])["operation"], id);
    assert!(!run(&["placement", "apply", id]).status.success());
    assert!(!run(&["placement", "review"]).status.success());
    assert!(guided(b"yes\nno\n").contains("Placement awaiting approval"));
    let applied = ok(&["bootstrap", "apply", id]);
    assert_eq!(ok(&["bootstrap", "review"])["action"], "unchanged");
    let review = ok(&["placement", "review"]);
    let discarded = review["operation"].as_str().unwrap();
    ok(&["placement", "discard", discarded]);
    ok(&["placement", "discard", discarded]);
    let review = ok(&["placement", "review"]);
    let placement = review["operation"].as_str().unwrap();
    assert_ne!(placement, discarded);
    assert!(!run(&["placement", "apply", discarded]).status.success());
    assert_eq!(review["started"], false);
    assert_eq!(review["steps"].as_array().unwrap().len(), 6);
    assert!(review["terms"]["pool_auth"]["project"].is_object());
    assert!(!run(&["bootstrap", "apply", placement]).status.success());
    assert_eq!(ok(&["placement", "review"])["operation"], placement);
    assert!(guided(b"yes\n").contains("Placement complete"));
    ok(&["placement", "apply", placement]);
    assert_eq!(ok(&["placement", "review"])["complete"], true);
    assert!(!run(&["placement", "discard", placement]).status.success());
    let enrollment = &review["terms"]["enrollment"];
    assert_eq!(enrollment["subnet"], subnet);
    assert_eq!(
        applied["coordinator"]["canister"],
        enrollment["coordinator"]
    );
    use canic::method::Contract;
    use canic_management_protocol::coordinator::ReadActiveRoot;
    let coordinator = CanisterId::from_text(enrollment["coordinator"].as_str().unwrap()).unwrap();
    let root = enrollment["root"].as_str().unwrap();
    let subnet_id = subnet.parse().unwrap();
    let bytes = pic
        .query_call(
            coordinator,
            CanisterId::anonymous(),
            ReadActiveRoot::NAME,
            ReadActiveRoot::encode_request(&subnet_id).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        ReadActiveRoot::decode_reply(&bytes)
            .unwrap()
            .unwrap()
            .to_text(),
        root
    );
    config = original_config;
    config["apps"]["test"]["fleets"]["test"]["coordinator"]["cycles"] = json!("3T");
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    let other = pic
        .topology()
        .await
        .get_app_subnets()
        .into_iter()
        .find(|s| s.to_text() != subnet)
        .unwrap();
    let route = pic
        .create_canister_on_subnet(None, None, other)
        .await
        .to_text();
    let other_subnet = other.to_text();
    let scoped = |args: &[&str]| {
        let mut args = args.to_vec();
        args.extend([
            "--subnet",
            &other_subnet,
            "--local-routing-canister",
            &route,
        ]);
        ok(&args)
    };
    for args in [
        vec![
            "bootstrap",
            "review",
            "--subnet",
            &subnet,
            "--local-routing-canister",
            &route,
        ],
        vec![
            "bootstrap",
            "review",
            "--subnet",
            &other_subnet,
            "--local-routing-canister",
            &route,
            "--state-dir",
            "unrelated-journal",
        ],
        vec![
            "bootstrap",
            "apply",
            id,
            "--subnet",
            &other_subnet,
            "--local-routing-canister",
            &route,
        ],
    ] {
        assert!(!run(&args).status.success(), "{args:?}");
    }
    let extra = scoped(&["bootstrap", "review"]);
    let extra_id = extra["operation"].as_str().unwrap();
    assert_eq!(extra["fleet_plan"]["fleet_origin"], id);
    assert_eq!(scoped(&["bootstrap", "review"])["operation"], extra_id);
    let wrong_route = run(&[
        "bootstrap",
        "review",
        "--subnet",
        &other_subnet,
        "--local-routing-canister",
        &routing.to_text(),
    ]);
    assert!(!wrong_route.status.success());
    assert!(
        String::from_utf8_lossy(&wrong_route.stderr)
            .contains("subnet reservation differs from its original approval")
    );
    let extra = scoped(&["bootstrap", "apply", extra_id]);
    assert_eq!(extra["children"], json!([]));
    let new_root = extra["root"]["canister"].as_str().unwrap();
    let new_store = CanisterId::from_text(extra["store"]["canister"].as_str().unwrap()).unwrap();
    let new_root_id = CanisterId::from_text(new_root).unwrap();
    assert_eq!(pic.get_subnet(new_store).await, Some(other));
    assert_eq!(pic.get_subnet(new_root_id).await, Some(other));
    assert_eq!(scoped(&["bootstrap", "review"])["action"], "unchanged");
    let member = scoped(&["placement", "review"]);
    assert_eq!(
        member["terms"]["enrollment"]["coordinator"],
        coordinator.to_text()
    );
    assert_eq!(member["terms"]["enrollment"]["root"], new_root);
    assert_eq!(member["steps"].as_array().unwrap().len(), 2);
    let digest = member["operation"].as_str().unwrap();
    scoped(&["placement", "apply", digest]);
    assert_eq!(scoped(&["placement", "review"])["complete"], true);
    let lookup = pic
        .query_call(
            coordinator,
            CanisterId::anonymous(),
            ReadActiveRoot::NAME,
            ReadActiveRoot::encode_request(&other_subnet.parse().unwrap()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        ReadActiveRoot::decode_reply(&lookup)
            .unwrap()
            .unwrap()
            .to_text(),
        new_root
    );
    assert_eq!(ok(&["bootstrap", "review"])["operation"], id);
    let status = || {
        let output = Command::new(std::env::var_os("CANIC_CLI").unwrap())
            .current_dir(path)
            .args(["fleet", "status", "--config", "canic.toml", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(
        status()["stages"]["subnets"][0],
        json!({"subnet": other_subnet, "root": new_root, "store":new_store.to_text(), "enrolled":true})
    );
    let extra_dir = path
        .join("journal")
        .join(id)
        .join(format!("subnet-{other_subnet}"))
        .join(extra_id);
    let original = path.join("journal").join(id);
    for base in [&original, &extra_dir] {
        let approval = base.join("placement-approved");
        let saved = std::fs::read(&approval).unwrap();
        // Historical completed reviews can reopen without this outer marker.
        std::fs::remove_file(&approval).unwrap();
        assert_eq!(status()["stages"]["subnets"][0]["enrolled"], true);

        std::fs::write(&approval, "0".repeat(64)).unwrap();
        let inconsistent = status();
        assert!(inconsistent["stages"].is_null());
        assert!(
            inconsistent["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| {
                    issue
                        .as_str()
                        .unwrap()
                        .contains("deployment marker differs from its approval")
                })
        );
        std::fs::write(&approval, saved).unwrap();

        let review = base.join("placement");
        let saved_review = base.join("saved-review");
        std::fs::rename(&review, &saved_review).unwrap();
        let missing = status();
        assert!(missing["stages"].is_null());
        assert!(missing["issues"].as_array().unwrap().iter().any(|issue| {
            issue
                .as_str()
                .unwrap()
                .contains("restore its original journal")
        }));
        let lost = if base == &original {
            run(&["placement", "review"])
        } else {
            run(&[
                "placement",
                "review",
                "--subnet",
                &other_subnet,
                "--local-routing-canister",
                &route,
            ])
        };
        assert!(!lost.status.success());
        assert!(String::from_utf8_lossy(&lost.stderr).contains("restore its original journal"));
        assert!(!review.exists());
        std::fs::rename(saved_review, &review).unwrap();
    }
    std::fs::rename(&extra_dir, extra_dir.with_file_name("saved-install")).unwrap();
    assert!(
        !run(&[
            "bootstrap",
            "review",
            "--subnet",
            &other_subnet,
            "--local-routing-canister",
            &route
        ])
        .status
        .success()
    );
    assert!(!extra_dir.exists());
    // A fresh operator journal deploys and replays a named registry instance on each subnet.
    let mut registry = config["apps"]["test"]["fleets"]["test"]["registry"].clone();
    registry["singleton"] = json!({"component":"project_ledger","release":{"name":"project_ledger","version":"1"},"maximum":2,"creation_budget":"2T"});
    let network = config["apps"]["test"]["fleets"]["test"]["network"].clone();
    let mut policy = config["apps"]["test"]["fleets"]["test"]["receiver_policy"].clone();
    policy["types"] = json!(["issuer", "project_ledger"]);
    policy["issuer"] = json!({"service":"issuer"});
    let app = &mut config["apps"]["test"];
    for name in ["registry", "project"] {
        app["canisters"][name]["wasm"] = json!(assets.join("registry.wasm"));
    }
    app["canisters"]["issuer"] =
        json!({"parent":"root","type":"issuer","wasm":assets.join("receiver.wasm")});
    app["canisters"]["project_ledger"] =
        json!({"parent":"project","type":"project_ledger","wasm":assets.join("receiver.wasm")});
    for name in ["discovery_hub", "discovery_shard"] {
        app["canisters"][name] =
            json!({"parent":"root","type":name,"wasm":assets.join("registry.wasm")});
    }
    app["subnet_templates"] = json!({"home":{"services":["registry","issuer"]},"projects":{"services":["registry","discovery_hub","discovery_shard"]}});
    app["fleets"]["test"] = json!({
        "network":network,"coordinator":{},"journal":"template-journal","initial_subnet":"west","routing_groups":{"home_services":{"template":"home","service":"registry"}},
        "subnets":{"west":{"template":"home","subnet":subnet,"attestation_receivers":["registry"],"registry":registry,"subnet_child_limit":8,"receiver_policy":policy}}
    });
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    guided(b"yes\nyes\nno\n");
    let initial = ok(&["bootstrap", "review"]);
    let installed = ok(&["bootstrap", "apply", initial["operation"].as_str().unwrap()]);
    let child = |receipts: &Value, name: &str| {
        CanisterId::from_text(
            receipts["children"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name)
                .unwrap()["outcome"]["canister"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    let issuer = child(&installed, "issuer");
    let (west_project, west_ledger) = exercise_project(
        pic,
        child(&installed, "registry"),
        CanisterId::from_text(installed["root"]["canister"].as_str().unwrap()).unwrap(),
        issuer,
        &subnet,
    )
    .await;
    policy["issuer"] = json!(issuer.to_text());
    policy["types"] = json!(["project_ledger"]);
    config["apps"]["test"]["fleets"]["test"]["routing_groups"]["projects"] =
        json!({"template":"projects","service":"registry"});
    config["apps"]["test"]["fleets"]["test"]["subnets"]["east"] = json!({"template":"projects","subnet":other_subnet,"local_routing_canister":route.to_uppercase(),"attestation_receivers":["discovery_hub","discovery_shard","registry"],"registry":registry,"subnet_child_limit":8,"receiver_policy":policy});
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    let east = ok(&["bootstrap", "review", "--subnet", "east"]);
    let east_id = east["operation"].as_str().unwrap();
    let east_dir = path
        .join("template-journal")
        .join(initial["operation"].as_str().unwrap())
        .join(format!("subnet-{other_subnet}"))
        .join(east_id);
    let root_receipt = east_dir.join("root/receipt.json");
    // Interrupt signing of the next effect after the paid Root is installed.
    use std::os::unix::fs::PermissionsExt;
    let gate = path.join("interrupt-signer");
    std::fs::write(
        &gate,
        "#!/bin/sh\nif test -f \"$ROOT_RECEIPT\"; then exit 71; fi\nexec \"$REAL_SIGNER\" \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o700)).unwrap();
    let interrupted = Command::new(std::env::var_os("CANIC_CLI").unwrap())
        .current_dir(path)
        .env("ICP_HOME", &home)
        .env("ROOT_RECEIPT", &root_receipt)
        .env("REAL_SIGNER", &signer)
        .args([
            "fleet",
            "bootstrap",
            "apply",
            east_id,
            "--subnet",
            "east",
            "--identity",
            "operator",
            "--icp-bin",
        ])
        .arg(gate)
        .output()
        .unwrap();
    assert!(!interrupted.status.success());
    let paid: Value = serde_json::from_slice(&std::fs::read(&root_receipt).unwrap()).unwrap();
    assert!(!east_dir.join("store/receipt.json").exists());
    write_project(pic, west_project, 43).await;
    assert_eq!(
        ok(&["bootstrap", "review", "--subnet", "east"])["operation"],
        east_id
    );
    let output = guided(b"yes\nyes\nyes\n");
    assert!(output.contains("Routing generation 1 active"), "{output}");
    assert!(output.contains("east: Placement complete"), "{output}");
    let replay = guided(b"");
    assert!(replay.contains("east: Placement complete"), "{replay}");
    let completed = ok(&["bootstrap", "apply", east_id, "--subnet", "east"]);
    assert_eq!(completed["root"]["canister"], paid["canister"]);
    assert_eq!(
        completed["store"]["canister"],
        ok(&["bootstrap", "apply", east_id, "--subnet", "east"])["store"]["canister"]
    );
    use canic::topology::routing::ReadCachedRoutingGroups;
    let expected_hub = child(&completed, "registry");
    for receiver in [child(&installed, "registry"), expected_hub, west_project] {
        let mut snapshot = None;
        for _ in 0..50 {
            pic.tick().await;
            let bytes = pic
                .query_call(
                    receiver,
                    CanisterId::anonymous(),
                    ReadCachedRoutingGroups::NAME,
                    ReadCachedRoutingGroups::encode_request(&None).unwrap(),
                )
                .await
                .unwrap();
            snapshot = ReadCachedRoutingGroups::decode_reply(&bytes).unwrap();
            if snapshot.is_some() {
                break;
            }
        }
        let roster = snapshot.expect("routing generation cascaded to both Roots' recipients");
        assert_eq!(roster.generation, 1);
        assert_eq!(
            roster.route("projects", b"wallet").unwrap().to_text(),
            expected_hub.to_text()
        );
    }
    write_project(pic, west_project, 44).await;
    let summary = status();
    let rows = summary["subnets"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, name, services) in [(&rows[0], "east", 3), (&rows[1], "west", 2)] {
        assert_eq!(row["instance"], name);
        assert_eq!(row["installed_services"], services);
        assert_eq!(row["counts"]["ready"], 0);
        assert_eq!(row["counts"]["retiring"], 0);
    }
    let inspect = |args: &[&str]| {
        Command::new(std::env::var_os("CANIC_CLI").unwrap())
            .current_dir(path)
            .arg("fleet")
            .args(args)
            .args(["--json", "--fleet", "test"])
            .output()
            .unwrap()
    };
    let readers = |args: &[&str]| {
        let result = inspect(args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    assert_eq!(
        readers(&[
            "canister",
            "plan-snapshot-readers",
            "registry",
            "--subnet",
            "east"
        ])["root"],
        paid["canister"]
    );
    assert_eq!(
        readers(&["canister", "plan-snapshot-readers", "issuer"])["root"],
        installed["root"]["canister"]
    );
    let ambiguous = inspect(&["canister", "plan-snapshot-readers", "registry"]);
    assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("east, west"));
    let export = Command::new(&signer)
        .current_dir(path)
        .env("ICP_HOME", &home)
        .args(["identity", "export", "operator"])
        .output()
        .unwrap();
    assert!(export.status.success());
    std::fs::write(path.join("controller.pem"), export.stdout).unwrap();
    for command in ["retiring", "standby-pool"] {
        let ambiguous = inspect(&[command, "--identity", "controller.pem"]);
        assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("east, west"));
        let scoped = inspect(&[command, "--identity", "controller.pem", "--subnet", "east"]);
        assert!(
            scoped.status.success(),
            "{}",
            String::from_utf8_lossy(&scoped.stderr)
        );
    }
    let detail = inspect(&["status", "--subnet", "east"]);
    assert!(
        detail.status.success(),
        "{}",
        String::from_utf8_lossy(&detail.stderr)
    );
    let detail: Value = serde_json::from_slice(&detail.stdout).unwrap();
    assert!(
        detail["canisters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["canister"] == completed["root"]["canister"])
    );
    assert!(
        detail["canisters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["canister"] != installed["root"]["canister"])
    );
    let east_root = CanisterId::from_text(paid["canister"].as_str().unwrap()).unwrap();
    let controller = pic.get_controllers(east_root).await[0];
    pic.stop_canister(east_root, Some(controller))
        .await
        .unwrap();
    let degraded = status();
    assert_eq!(degraded["subnets"][0]["root"], paid["canister"]);
    assert!(degraded["subnets"][0]["counts"].is_null());
    assert!(degraded["subnets"][0]["error"].is_string());
    assert_eq!(degraded["subnets"][1]["counts"]["ready"], 0);
    pic.start_canister(east_root, Some(controller))
        .await
        .unwrap();
    let show = Command::new(std::env::var_os("CANIC_CLI").unwrap())
        .current_dir(path)
        .args(["fleet", "show", "--fleet", "test"])
        .output()
        .unwrap();
    assert!(show.status.success());
    let text = String::from_utf8(show.stdout).unwrap();
    assert_eq!(text.matches("[COORDINATOR]").count(), 1);
    assert_eq!(text.matches("[ROOT]").count(), 2);
    assert!(text.contains("Declared subnet east") && text.contains("Declared subnet west"));
    let coordinator =
        CanisterId::from_text(installed["coordinator"]["canister"].as_str().unwrap()).unwrap();
    let controller = pic.get_controllers(coordinator).await[0];
    use canic::topology::routing::{
        ActivateRoutingGroups, Destination, Group, RefreshRoutingGroups, Roster, RoutingError,
    };
    // Both Roots retain this same installed service slot. Verify its two real endpoints
    // before testing reads with the Coordinator stopped.
    let mut members = vec![
        Destination {
            subnet: subnet.parse().unwrap(),
            hub: child(&installed, "registry").to_text().parse().unwrap(),
        },
        Destination {
            subnet: other_subnet.parse().unwrap(),
            hub: expected_hub.to_text().parse().unwrap(),
        },
    ];
    members.sort_by(|a, b| a.subnet.as_slice().cmp(b.subnet.as_slice()));
    let expanded = Roster {
        generation: 2,
        groups: vec![Group {
            name: "projects".into(),
            service: "registry".into(),
            members,
        }],
    };
    let activate = async |next: &Roster| {
        let bytes = pic
            .update_call(
                coordinator,
                controller,
                ActivateRoutingGroups::NAME,
                ActivateRoutingGroups::encode_request(next).unwrap(),
            )
            .await
            .unwrap();
        ActivateRoutingGroups::decode_reply(&bytes).unwrap()
    };
    let mut wrong = expanded.clone();
    wrong.groups[0].members[0].hub = issuer.to_text().parse().unwrap();
    assert_eq!(activate(&wrong).await, Err(RoutingError::Unverified));
    assert_eq!(activate(&expanded).await, Ok(()));
    assert_eq!(activate(&expanded).await, Ok(()));
    assert_eq!(activate(&wrong).await, Err(RoutingError::Conflict));
    let bytes = pic
        .update_call(
            east_root,
            controller,
            RefreshRoutingGroups::NAME,
            RefreshRoutingGroups::encode_request(&()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(RefreshRoutingGroups::decode_reply(&bytes).unwrap(), Ok(2));
    pic.stop_canister(coordinator, Some(controller))
        .await
        .unwrap();
    let mut cached = None;
    for _ in 0..50 {
        pic.tick().await;
        let bytes = pic
            .query_call(
                expected_hub,
                CanisterId::anonymous(),
                ReadCachedRoutingGroups::NAME,
                ReadCachedRoutingGroups::encode_request(&Some(1)).unwrap(),
            )
            .await
            .unwrap();
        cached = ReadCachedRoutingGroups::decode_reply(&bytes).unwrap();
        if cached.is_some() {
            break;
        }
    }
    assert_eq!(cached.as_ref(), Some(&expanded));
    let cached = cached.unwrap();
    let homes: std::collections::BTreeSet<_> = (0..100u32)
        .map(|k| cached.route("projects", &k.to_be_bytes()).unwrap())
        .collect();
    assert_eq!(homes.len(), 2);
    let mut registries = std::collections::BTreeSet::new();
    for (instance, target) in [("west", &subnet), ("east", &other_subnet)] {
        let bootstrap = ok(&["bootstrap", "review", "--subnet", instance]);
        assert_eq!(bootstrap["action"], "unchanged");
        let receipts = ok(&[
            "bootstrap",
            "apply",
            bootstrap["operation"].as_str().unwrap(),
            "--subnet",
            instance,
        ]);
        let registry = child(&receipts, "registry");
        let local_root =
            CanisterId::from_text(receipts["root"]["canister"].as_str().unwrap()).unwrap();
        if instance == "east" {
            exercise_project(pic, registry, local_root, issuer, target).await;
        } else {
            write_project(pic, west_project, 45).await;
        }
        assert!(registries.insert(registry));
        assert_eq!(pic.get_subnet(registry).await.unwrap().to_text(), *target);
        assert_eq!(
            ok(&["placement", "review", "--subnet", instance])["complete"],
            true
        );
    }
    pic.start_canister(coordinator, Some(controller))
        .await
        .unwrap();
    config["apps"]["test"]["canisters"]["root"]["build"] =
        json!({"manifest":"Cargo.toml","package":"canic-root","client":"canic-root-client"});
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    let approve_source = |instance: &str, root: &Value| {
        let key = ok(&[
            "call",
            "--subnet",
            instance,
            "--canister",
            "root",
            "prepare-role-key",
        ])["result"]["issuer_key"]
            .clone();
        let membership = || {
            let shown = Command::new(std::env::var_os("CANIC_CLI").unwrap())
                .current_dir(path)
                .args([
                    "fleet",
                    "role-membership",
                    "show",
                    "--subnet",
                    instance,
                    "--json",
                ])
                .output()
                .unwrap();
            assert!(
                shown.status.success(),
                "{}",
                String::from_utf8_lossy(&shown.stderr)
            );
            serde_json::from_slice::<Value>(&shown.stdout).unwrap()
        };
        let mut approval = membership();
        assert_eq!(approval["membership"], json!({"revision":0,"pin":null}));
        assert_eq!(&approval["member"]["root"], root);
        approval["membership"] = json!({"revision":1,"pin":{"group":"users","key":key}});
        assert_eq!(
            ok(&[
                "role-membership",
                "set",
                "--subnet",
                instance,
                &approval.to_string()
            ]),
            approval
        );
        assert_eq!(membership(), approval);
        key
    };
    let original = approve_source("west", &installed["root"]["canister"]);
    let replacement = approve_source("east", &completed["root"]["canister"]);
    assert_ne!(original, replacement);
    let grant_access = || {
        let retained = ok(&[
            "call",
            "--subnet",
            "east",
            "--canister",
            "root",
            "read-role-trust",
        ]);
        assert_eq!(retained["result"], json!({"revision":0,"grants":[]}));
        let grant = r#"{"revision":1,"grants":[{"group":"users","caller_type":"project_ledger","receiver_type":"discovery_hub"},{"group":"users","caller_type":"project_ledger","receiver_type":"discovery_shard"},{"group":"users","caller_type":"registry","receiver_type":"registry"}]}"#;
        assert_eq!(
            ok(&[
                "call",
                "--subnet",
                "east",
                "--canister",
                "root",
                "set-role-trust",
                grant
            ])["result"]["accepted"],
            true
        );
    };
    role_trust::exercise(
        pic,
        coordinator,
        controller,
        (
            CanisterId::from_text(installed["root"]["canister"].as_str().unwrap()).unwrap(),
            child(&installed, "registry"),
        ),
        (east_root, expected_hub),
        (
            west_ledger,
            child(&completed, "discovery_hub"),
            child(&completed, "discovery_shard"),
        ),
        grant_access,
    )
    .await;
    let instance = &mut config["apps"]["test"]["fleets"]["test"]["subnets"]["east"];
    instance["subnet"] = json!("rrkah-fqaaa-aaaaa-aaaaq-cai");
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    let moved = run(&["bootstrap", "review", "--subnet", "east"]);
    assert!(!moved.status.success());
    assert!(
        String::from_utf8_lossy(&moved.stderr)
            .contains("already has a reservation on another subnet")
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

// Exercise local creation, a project write and the ledger receiver guard.
async fn exercise_project(
    pic: &ic_testkit::pocket_ic::nonblocking::PocketIc,
    registry: CanisterId,
    root: CanisterId,
    issuer: CanisterId,
    subnet: &str,
) -> (CanisterId, CanisterId) {
    use canic::sharding::{
        Placement,
        payment::{Payment, Refusal},
    };
    let frame = |name: &str, direction| canic::method::Frame {
        method: ic_wire::method_id(name),
        direction,
    };
    let request = |name| frame(name, ic_wire::Direction::Request);
    let response = |name| frame(name, ic_wire::Direction::Response);
    let limits = canic::sharding::LIMITS;
    let anonymous = CanisterId::anonymous();
    pic.add_cycles(registry, 5_000_000_000_000).await;
    let until = Instant::now() + Duration::from_secs(90);
    let project = loop {
        let bytes = canic::method::encode_frame(
            &(None::<String>, 1_u8),
            request("place"),
            canic::method::LIMITS,
        )
        .unwrap();
        let reply = pic
            .update_call(registry, anonymous, "place", bytes)
            .await
            .unwrap();
        let placed: Result<Placement, String> =
            canic::method::decode_frame(&reply, response("place"), limits).unwrap();
        if let Placement::Assigned(_, id) = placed.unwrap() {
            break CanisterId::from_text(id).unwrap();
        }
        assert!(Instant::now() < until, "project placement timed out");
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    pic.add_cycles(project, 5_000_000_000_000).await;
    let fund = async |amount: u128| {
        let bytes = canic::method::encode_frame(
            &(2_000_000_000_000_u128, amount),
            request("fund_ledger"),
            limits,
        )
        .unwrap();
        let reply = pic
            .update_call(project, root, "fund_ledger", bytes)
            .await
            .unwrap();
        canic::method::decode_frame::<Result<Payment, Refusal>>(
            &reply,
            response("fund_ledger"),
            limits,
        )
        .unwrap()
        .unwrap()
    };
    let Payment::Quoted(quote) = fund(0).await else {
        panic!("expected ledger quote")
    };
    let mut paid = fund(quote.creation_fee + quote.working_cycles).await;
    let ledger = loop {
        if let Payment::Placed(Placement::Assigned(_, id), _) = paid {
            break CanisterId::from_text(id).unwrap();
        }
        assert!(
            Instant::now() < until,
            "ledger placement timed out: {paid:?}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
        paid = fund(0).await;
    };
    for child in [project, ledger] {
        assert_eq!(pic.get_subnet(child).await.unwrap().to_text(), subnet);
        assert_eq!(pic.get_controllers(child).await, [root]);
    }
    write_project(pic, project, 42).await;
    let args =
        canic::method::encode_frame(&(), request("restored"), canic::method::LIMITS).unwrap();
    let reply = pic
        .query_call(ledger, issuer, "restored", args.clone())
        .await
        .unwrap();
    assert_eq!(
        canic::method::decode_frame::<Option<bool>>(
            &reply,
            response("restored"),
            canic::method::LIMITS
        )
        .unwrap(),
        Some(false)
    );
    assert!(
        pic.query_call(ledger, registry, "restored", args)
            .await
            .is_err()
    );
    (project, ledger)
}

async fn write_project(
    pic: &ic_testkit::pocket_ic::nonblocking::PocketIc,
    project: CanisterId,
    value: u64,
) {
    let frame = |direction| canic::method::Frame {
        method: ic_wire::method_id("write_value"),
        direction,
    };
    let args = canic::method::encode_frame(
        &value,
        frame(ic_wire::Direction::Request),
        canic::method::LIMITS,
    )
    .unwrap();
    let reply = pic
        .update_call(project, CanisterId::anonymous(), "write_value", args)
        .await
        .unwrap();
    canic::method::decode_frame::<Result<(), String>>(
        &reply,
        frame(ic_wire::Direction::Response),
        canic::method::LIMITS,
    )
    .unwrap()
    .unwrap();
}
