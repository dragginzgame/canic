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
    let (mut server, mut owner) = fleet_server().await;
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
    let config = json!({"apps":{"test":{"canisters":{
        "root":{"type":"root","wasm":assets.join("root.wasm")},
        "store":{"type":"wasm-store","parent":"root","wasm":assets.join("store.wasm")},
        "registry":{"type":"registry","parent":"root","wasm":assets.join("app.wasm")},
        "project":{"type":"project","parent":"registry","wasm":assets.join("app.wasm")}
    },"fleets":{"test":{"network":{"kind":"Local","url":url,"root_key":hex(&pic.root_key().await.unwrap()),"root_subnet":pic.topology().await.get_nns().unwrap().to_text(),"routing_canister":routing.to_text()},"coordinator":{},"canisters":{"root":{"subnet":subnet}},"journal":"journal","subnet_child_limit":5,"registry":{"root":"root","store":"store","component":"project","release":{"name":"project","version":"1"},"max_instances":2,"creation_budget":2_000_000_000_000u64,"expires_at_ns":9_000_000_000_000_000_000u64}}}}}});
    std::fs::write(path.join("canic.toml"), toml::to_string(&config).unwrap()).unwrap();
    let run = |args: &[&str]| {
        Command::new(std::env::var_os("CANIC_CLI").unwrap())
            .env("ICP_HOME", &home)
            .current_dir(path)
            .arg("fleet")
            .args(args)
            .args(["--identity", "operator", "--json", "--icp-bin"])
            .arg(&signer)
            .args(["--config", "canic.toml"])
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
            .args(["-qefc", r#""$CANIC_CLI" fleet deploy --identity operator --icp-bin "$TEST_SIGNER" --config canic.toml"#, "/dev/null"])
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
    assert_eq!(ok(&["bootstrap", "review"])["operation"], id);
    assert!(!run(&["placement", "apply", id]).status.success());
    assert!(!run(&["placement", "review"]).status.success());
    assert!(guided(b"yes\nno\n").contains("Placement awaiting approval"));
    let applied = ok(&["bootstrap", "apply", id]);
    assert_eq!(ok(&["bootstrap", "review"])["action"], "unchanged");
    let review = ok(&["placement", "review"]);
    let placement = review["operation"].as_str().unwrap();
    assert_eq!(review["started"], false);
    assert_eq!(review["steps"].as_array().unwrap().len(), 5);
    assert!(!run(&["bootstrap", "apply", placement]).status.success());
    assert_eq!(ok(&["placement", "review"])["operation"], placement);
    assert!(guided(b"yes\n").contains("Placement complete"));
    ok(&["placement", "apply", placement]);
    assert_eq!(ok(&["placement", "review"])["complete"], true);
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
    let original = path.join("journal").join(id).join("placement");
    std::fs::rename(&original, original.with_file_name("saved-review")).unwrap();
    let lost = run(&["placement", "review"]);
    assert!(!lost.status.success());
    assert!(String::from_utf8_lossy(&lost.stderr).contains("restore its original journal"));
    assert!(!original.exists());
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
