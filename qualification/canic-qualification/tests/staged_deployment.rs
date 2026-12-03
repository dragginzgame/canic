//! Stage reviews stay offline and placement resumes from exact original receipts.
use super::*;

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
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
