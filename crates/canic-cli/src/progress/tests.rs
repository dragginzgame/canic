use super::*;
use clap::Parser as _;

#[test]
fn upgrade_follow_up_preserves_authority_and_selects_recovery_from_retained_evidence() {
    use canic_management_protocol::{
        Failure,
        upgrade::{Phase, Status},
    };
    let parsed = crate::args::Cli::try_parse_from([
        "canic",
        "fleet",
        "apply",
        "original",
        "--config",
        "project's app/canic.toml",
        "--app",
        "profiles",
        "--fleet",
        "local",
        "--state-dir",
        "journal path",
        "--identity",
        "profile operator",
        "--icp-bin",
        "signer path",
    ])
    .unwrap();
    let crate::args::Commands::Fleet(command) = parsed.command else {
        panic!("fleet")
    };
    for (phase, failure, action) in [
        (Phase::Scheduled, None, "apply"),
        (Phase::Checked, None, "apply"),
        (Phase::Uploaded, None, "apply"),
        (Phase::Installed, None, "apply"),
        (Phase::Verified, None, "apply"),
        (Phase::Ready, None, "apply"),
        (Phase::UploadIssued, None, "reconcile"),
        (Phase::InstallIssued, None, "reconcile"),
        (
            Phase::InstallIssued,
            Some(Failure::Rejected(5)),
            "reconcile",
        ),
        (Phase::Verified, Some(Failure::Mismatch), "reconcile"),
        (Phase::Expired, Some(Failure::Uncertain), "status"),
        (Phase::ReserveBlocked, None, "status"),
        (Phase::Empty, None, "status"),
    ] {
        let outcome = ApplyOutcome::UpgradePending {
            maintenance: None,
            operation: "original".into(),
            root: "root".into(),
            upgrade: Box::new(Status {
                phase,
                failure,
                ..Default::default()
            }),
        };
        let before = serde_json::to_value(&outcome).unwrap();
        let output = applied(&outcome, &command);
        let next = output.split("\nNext:\n").nth(1).unwrap();
        assert!(
            next.starts_with(&format!("canic fleet {action} original ")),
            "{output}"
        );
        assert!(next.contains("--config 'project'\"'\"'s app/canic.toml'"));
        assert!(next.contains("--state-dir 'journal path' --app profiles --fleet local"));
        assert_eq!(
            next.contains("--identity 'profile operator' --icp-bin 'signer path'"),
            action != "status"
        );
        assert_eq!(serde_json::to_value(&outcome).unwrap(), before);
        assert!(output.contains("completion not yet retained"));
        if matches!(phase, Phase::UploadIssued | Phase::InstallIssued) {
            assert!(output.contains("does not authorize another installation"));
        }
    }
}

#[test]
fn follow_up_retains_scope_and_quotes_shell_input() {
    let cli = crate::args::Cli::try_parse_from([
        "canic",
        "fleet",
        "plan",
        "--config",
        "project's app/canic.toml",
        "--app",
        "demo",
        "--fleet",
        "mainnet",
        "--state-dir",
        "journal path",
        "--identity",
        "operator",
        "--icp-bin",
        "signer path",
    ])
    .unwrap();
    let crate::args::Commands::Fleet(command) = cli.command else {
        panic!("fleet")
    };
    let output = next(&command, "digest", "apply", Some("operator"), None);
    assert!(output.contains("--config 'project'\"'\"'s app/canic.toml'"));
    assert!(output.contains("--state-dir 'journal path' --app demo --fleet mainnet"));
    assert!(output.contains("--identity operator --icp-bin 'signer path'"));
    assert_eq!(quote("$(touch nope)"), "'$(touch nope)'");
}

#[test]
fn planning_requires_exactly_one_controller_source() {
    let base = ["canic", "fleet", "plan"];
    for args in [
        vec![],
        vec!["--identity", "one", "--controller", "2vxsx-fae"],
        vec!["--controller", "2vxsx-fae", "--icp-bin", "unused"],
    ] {
        assert!(crate::args::Cli::try_parse_from(base.into_iter().chain(args)).is_err());
    }
    for args in [vec!["--identity", "one"], vec!["--controller", "2vxsx-fae"]] {
        assert!(crate::args::Cli::try_parse_from(base.into_iter().chain(args)).is_ok());
    }
}

#[test]
fn app_build_summary_marks_infrastructure_in_canister_column_and_keeps_codec_path_in_json() {
    let table_for = |items: &[BuiltCanister]| {
        let crate::Output::Text(table) = built(items, false) else {
            panic!("expected build table")
        };
        table
    };
    let mut build = BuiltCanister {
        version: "0.7.1".into(),
        canister: "user_shard".into(),
        canister_type: None,
        wasm: "artifacts/user_shard.wasm".into(),
        artifact: canic_host::Artifact {
            bytes: 956_693,
            sha256: "fixture digest".into(),
        },
        parent: Some("user_hub".into()),
        endpoint_count: 7,
        canic_endpoint_count: 3,
        modules: vec!["auth", "db"],
        build_ms: 2_340,
        client: None,
    };
    let table = table_for(std::slice::from_ref(&build));
    assert!(!table.contains("PARENT"));
    assert!(
        table
            .lines()
            .any(|row| row.split_whitespace().take(2).eq(["user_shard", "0.7.1"]))
    );
    assert!(table.contains("EPS  MODS"));
    assert!(table.contains("7 (3)  auth,db"));
    assert_eq!(build_row(String::new(), &build, 2)[4], "7 ( 3)");
    assert!(table.contains("VERSION"));
    assert!(table.contains("user_shard.wasm"));
    assert!(!table.contains("artifacts/"));
    assert!(table.contains("934.27 KiB"));
    assert!(table.contains("auth,db"));
    assert!(table.contains("2.34 s"));
    assert!(!table.contains("COMMAND CODEC"));

    let json = serde_json::to_value(&build).unwrap();
    assert_eq!(json["endpoint_count"], 7);
    assert_eq!(json["canic_endpoint_count"], 3);
    assert_eq!(json["wasm"], "artifacts/user_shard.wasm");
    assert_eq!(json["version"], "0.7.1");
    assert_eq!(json["artifact"]["bytes"], 956_693);
    assert_eq!(json["artifact"]["sha256"], "fixture digest");

    build.client = Some("artifacts/user_shard.codec".into());
    let mut hub = build;
    hub.canister = "user_hub".into();
    hub.parent = None;
    let shard = BuiltCanister {
        version: "0.7.1".into(),
        canister: "user_shard".into(),
        canister_type: None,
        parent: Some("user_hub".into()),
        wasm: "shard.wasm".into(),
        artifact: hub.artifact.clone(),
        endpoint_count: 7,
        canic_endpoint_count: 3,
        modules: vec![],
        build_ms: 0,
        client: None,
    };
    let mut store = BuiltCanister {
        version: "0.8.0".into(),
        canister: "store".into(),
        canister_type: None,
        parent: Some("user_hub".into()),
        wasm: "artifacts/wasm_store.wasm".into(),
        artifact: hub.artifact.clone(),
        endpoint_count: 7,
        canic_endpoint_count: 3,
        modules: vec![],
        build_ms: 0,
        client: None,
    };
    assert!(!table_for(std::slice::from_ref(&store)).contains("[WASM_STORE]"));
    for (canister_type, badge) in [("root", "[ROOT]"), ("coordinator", "[COORDINATOR]")] {
        store.canister_type = Some(canister_type.into());
        assert_eq!(build_row(String::new(), &store, 2)[5], "n/a");
        store.endpoint_count = if canister_type == "root" { 52 } else { 6 };
        let expected = if canister_type == "root" {
            "52 (52)"
        } else {
            "6 ( 6)"
        };
        assert_eq!(build_row(String::new(), &store, 2)[4], expected);
        assert!(
            table_for(std::slice::from_ref(&store))
                .lines()
                .any(|row| row.split_whitespace().next() == Some(badge))
        );
    }
    store.canister = "zzz_infrastructure".into();
    store.canister_type = Some("wasm-store".into());
    store.endpoint_count = 14;
    assert_eq!(
        serde_json::to_value(&hub).unwrap()["client"],
        "artifacts/user_shard.codec"
    );
    let items = [shard, hub, store];
    let crate::Output::Json(json) = built(&items, true) else {
        panic!("expected build JSON")
    };
    let names: Vec<_> = json["canisters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["canister"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["zzz_infrastructure", "user_hub", "user_shard"]);
    let table = table_for(&items);
    assert!(table.find("[WASM_STORE]").unwrap() < table.find("user_hub").unwrap());
    assert_eq!(table.matches("n/a").count(), 1);
    assert!(
        table
            .lines()
            .any(|row| row.contains("user_shard")
                && row.split_whitespace().rev().nth(2) == Some("-"))
    );
    let row = table
        .lines()
        .find(|row| row.starts_with("[WASM_STORE]"))
        .unwrap();
    assert!(row.contains("14 (14)  n/a"));
    assert!(row.contains("14 (14)"));
    assert!(row.contains("0.8.0"));
    assert!(row.contains("wasm_store.wasm"));
    assert_eq!(row.matches("[WASM_STORE]").count(), 1);
    assert!(
        table
            .lines()
            .position(|r| r.starts_with("user_hub "))
            .unwrap()
            < table
                .lines()
                .position(|r| r.starts_with("user_shard "))
                .unwrap()
    );
    assert!(!table.contains("COMMAND CODEC"));
    assert!(!table.contains("artifacts/user_shard.codec"));
}
