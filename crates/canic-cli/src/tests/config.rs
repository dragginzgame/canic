use super::*;
use clap::Parser as _;

fn checkout_fixture(parent: &std::path::Path, prefix: &str) -> PathBuf {
    let root = crate::tests::directory(parent, prefix).unwrap();
    std::fs::write(root.join(".git"), "gitdir: /test-worktree").unwrap();
    root
}

#[test]
fn application_commands_require_identity_and_reject_journal_only_mode() {
    let args = [
        "canic",
        "fleet",
        "call",
        "--canister",
        "app",
        "--identity",
        "visitor",
        "increment",
    ];
    assert!(Cli::try_parse_from(args).is_ok());
    assert!(
        Cli::try_parse_from(["canic", "fleet", "call", "--canister", "app", "increment"]).is_err()
    );
}

#[test]
fn local_initialization_requires_explicit_root_subnet() {
    let root_key = "00".repeat(133);
    let args = [
        "canic",
        "fleet",
        "init",
        "local",
        "--app",
        "local-test",
        "--network",
        "local",
        "--url",
        "http://127.0.0.1:4943/",
        "--root-key",
        &root_key,
        "--routing-canister",
        "rrkah-fqaaa-aaaaa-aaaaq-cai",
    ];
    assert!(
        Cli::try_parse_from(args)
            .err()
            .expect("missing root subnet")
            .to_string()
            .contains("--root-subnet")
    );
    assert!(
        Cli::try_parse_from(args.into_iter().chain([
            "--root-subnet",
            "tdb26-jop6k-aogll-7ltgs-eruif-6kk7m-qpktf-gdiqx-mxtrf-vb5e6-eqe",
        ]))
        .is_ok()
    );
}

async fn json(args: &[&str]) -> serde_json::Value {
    let cli =
        Cli::try_parse_from(["canic", "--json"].into_iter().chain(args.iter().copied())).unwrap();
    // Keep the large command-dispatch future off the stack of multi-step journeys.
    let Output::Json(value) = Box::pin(run(&cli)).await.unwrap() else {
        panic!("expected JSON");
    };
    value
}

#[tokio::test(flavor = "current_thread")]
async fn selectors_infer_only_unique_apps_and_fleets() {
    async fn refuses(path: &std::path::Path, args: &[&str], message: &str) {
        let before = std::fs::read(path).unwrap();
        let parent = path.parent().unwrap();
        let entries = || {
            std::fs::read_dir(parent)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>()
        };
        let files = entries();
        let cli = Cli::try_parse_from(
            ["canic"]
                .into_iter()
                .chain(args.iter().copied())
                .chain(["--config", path.to_str().unwrap()]),
        )
        .unwrap();
        let Err(error) = Box::pin(run(&cli)).await else {
            panic!("expected selection refusal");
        };
        assert!(error.to_string().contains(message), "{error}");
        assert_eq!(std::fs::read(path).unwrap(), before);
        assert_eq!(entries(), files);
    }

    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "selectors");
    let path = root.join("canic.toml");
    let config = path.to_str().unwrap();
    let report = root.join("report.html");
    let journal = root.join("journal");
    let deployment_commands: [&[&str]; 6] = [
        &["fleet", "status", "--html", report.to_str().unwrap()],
        &[
            "fleet",
            "plan",
            "--canister",
            "backend",
            "--controller",
            "aaaaa-aa",
        ],
        &["fleet", "apply", "operation", "--identity", "unused"],
        &["fleet", "reconcile", "operation", "--identity", "unused"],
        &["fleet", "status", "operation"],
        &[
            "fleet",
            "call",
            "--canister",
            "app",
            "--identity",
            "anonymous",
            "increment",
        ],
    ];
    json(&["app", "init", "hello", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "mainnet",
        "--app",
        "hello",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    json(&["app", "canister", "add", "backend", "--config", config]).await;
    let app = json(&["app", "canister", "list", "--config", config]).await;
    assert_eq!(app["app"], "hello");
    assert_eq!(
        app,
        json(&[
            "app", "canister", "list", "--app", "hello", "--config", config
        ])
        .await
    );
    let bound = json(&[
        "fleet", "canister", "bind", "backend", "--id", "aaaaa-aa", "--config", config,
    ])
    .await;
    assert_eq!(bound["configuration"]["app"], "hello");
    assert_eq!(bound["configuration"]["fleet"], "mainnet");
    assert_eq!(
        json(&["fleet", "canister", "list", "--config", config]).await,
        json(&[
            "fleet", "canister", "list", "--app", "hello", "--fleet", "mainnet", "--config",
            config,
        ])
        .await
    );
    for args in [
        vec!["app", "canister", "add", "extra", "--app", "typo"],
        vec!["fleet", "init", "extra", "--network", "ic", "--app", "typo"],
        vec!["fleet", "canister", "list", "--app", "typo"],
        vec!["fleet", "list", "--app", "typo"],
    ] {
        refuses(&path, &args, "select --app from: hello").await;
    }
    refuses(
        &path,
        &[
            "fleet", "canister", "bind", "backend", "--id", "aaaaa-aa", "--fleet", "typo",
        ],
        "select --fleet from: mainnet",
    )
    .await;
    // Scope refusal precedes plan/evidence access, signing and report output.
    for command in deployment_commands {
        for (selector, message) in [
            ("--app", "select --app from: hello"),
            ("--fleet", "select --fleet from: mainnet"),
        ] {
            let mut args = command.to_vec();
            args.extend(["--state-dir", journal.to_str().unwrap(), selector, "typo"]);
            refuses(&path, &args, message).await;
        }
    }

    let staging = json(&[
        "fleet",
        "init",
        "staging",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    assert_eq!(staging["configuration"]["app"], "hello");
    assert_eq!(staging["configuration"]["fleet"], "staging");
    json(&["app", "canister", "add", "worker", "--config", config]).await;
    let app = json(&["app", "canister", "list", "--config", config]).await;
    assert!(app["canisters"].get("worker").is_some());
    for args in [
        vec!["fleet", "canister", "list"],
        vec!["fleet", "canister", "bind", "worker", "--id", "aaaaa-aa"],
    ] {
        refuses(&path, &args, "select --fleet from: mainnet, staging").await;
    }
    for command in deployment_commands {
        let mut args = command.to_vec();
        args.extend(["--state-dir", journal.to_str().unwrap()]);
        refuses(&path, &args, "select --fleet from: mainnet, staging").await;
    }
    let staging = json(&[
        "fleet", "canister", "list", "--fleet", "staging", "--config", config,
    ])
    .await;
    assert_eq!(staging["configuration"]["fleet"], "staging");

    json(&["app", "init", "other", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "othernet",
        "--app",
        "other",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    for args in [
        vec!["app", "canister", "list"],
        vec!["app", "canister", "add", "extra"],
        vec!["fleet", "init", "extra", "--network", "ic"],
        vec!["fleet", "canister", "list", "--fleet", "staging"],
        vec![
            "fleet", "canister", "bind", "worker", "--id", "aaaaa-aa", "--fleet", "staging",
        ],
    ] {
        refuses(&path, &args, "select --app from: hello, other").await;
    }
    for command in deployment_commands {
        let mut args = command.to_vec();
        args.extend([
            "--state-dir",
            journal.to_str().unwrap(),
            "--fleet",
            "staging",
        ]);
        refuses(&path, &args, "select --app from: hello, other").await;
    }
    let listed = json(&[
        "fleet", "canister", "list", "--app", "other", "--config", config,
    ])
    .await;
    assert_eq!(listed["configuration"]["fleet"], "othernet");
    assert_eq!(
        json(&["app", "list", "--config", config]).await["apps"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        json(&["fleet", "list", "--config", config]).await["fleets"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(!root.join(".canic").exists());
    assert!(!journal.exists());
    assert!(!report.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn app_artifact_and_topology_are_shared_but_fleet_plans_remain_independent() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "shared-app");
    let path = root.join("canic.toml");
    let config = path.to_str().unwrap();
    std::fs::write(root.join("app.wasm"), b"\0asm\x01\0\0\0").unwrap();
    json(&["app", "init", "hello", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "first",
        "--app",
        "hello",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    json(&[
        "app",
        "canister",
        "add",
        "backend",
        "--app",
        "hello",
        "--type",
        "worker",
        "--wasm",
        "app.wasm",
        "--manifest",
        "Cargo.toml",
        "--package",
        "hello-app",
        "--config",
        config,
    ])
    .await;
    json(&[
        "fleet",
        "init",
        "second",
        "--app",
        "hello",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    let listed = json(&[
        "app", "canister", "list", "--app", "hello", "--config", config,
    ])
    .await;
    assert_eq!(listed["canisters"]["backend"]["wasm"], "app.wasm");
    assert_eq!(
        listed["canisters"]["backend"]["build"]["manifest"],
        "Cargo.toml"
    );
    assert_eq!(
        listed["canisters"]["backend"]["build"]["package"],
        "hello-app"
    );
    let cli = Cli::try_parse_from(["canic", "app", "list", "--config", config]).unwrap();
    let Output::Text(table) = Box::pin(run(&cli)).await.unwrap() else {
        panic!("expected app list table");
    };
    let lines: Vec<_> = table.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[0].split_whitespace().collect::<Vec<_>>(),
        ["APP", "FLEETS", "SLOTS", "CONFIG"]
    );
    assert_eq!(
        lines[2].split_whitespace().take(3).collect::<Vec<_>>(),
        ["hello", "2", "3"]
    );
    let fleets = json(&["fleet", "list", "--app", "hello", "--config", config]).await;
    assert!(
        fleets["fleets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|fleet| fleet["declared_canisters"] == 3)
    );
    let owner = "o5trf-oqyg7-cawjp-xs4pw-aomb3-iwki5-hyezf-qahfz-j3ffd-jh4fc-oqe";
    std::fs::create_dir(root.join("artifacts")).unwrap();
    std::fs::copy(root.join("app.wasm"), root.join("artifacts/root.wasm")).unwrap();
    let mut operations = Vec::new();
    for fleet in ["first", "second"] {
        let args = [
            "fleet",
            "plan",
            "--app",
            "hello",
            "--fleet",
            fleet,
            "--canister",
            "root",
            "--controller",
            owner,
            "--config",
            config,
        ];
        let plan = json(&args).await;
        assert_eq!(json(&args).await, plan);
        let id = plan["operation"].as_str().unwrap();
        assert_eq!(
            std::fs::read(root.join(format!(".canic/apps/hello/fleets/{fleet}/{id}/module.wasm")))
                .unwrap(),
            b"\0asm\x01\0\0\0"
        );
        let journal = root.join(".canic/apps/hello/fleets").join(fleet);
        let configured = json(&["fleet", "status", id, "--config", config, "--fleet", fleet]).await;
        assert_eq!(configured["operation"], id);
        assert_eq!(
            json(&[
                "fleet",
                "status",
                id,
                "--state-dir",
                journal.to_str().unwrap()
            ])
            .await,
            configured
        );
        operations.push(id.to_string());
        let conflicting = Cli::try_parse_from(
            ["canic"]
                .into_iter()
                .chain(args)
                .chain(["--wasm", "override.wasm"]),
        )
        .unwrap();
        assert!(run(&conflicting).await.is_err());
    }
    assert_ne!(operations[0], operations[1]);
    std::fs::write(root.join("artifacts/root.wasm"), b"\0asm\x01\0\0\0\0\x01\0").unwrap();
    let changed = Cli::try_parse_from([
        "canic",
        "fleet",
        "plan",
        "--app",
        "hello",
        "--fleet",
        "first",
        "--canister",
        "root",
        "--controller",
        owner,
        "--config",
        config,
    ])
    .unwrap();
    assert!(matches!(run(&changed).await, Err(Error::Blocked(_))));
    let status = json(&[
        "fleet",
        "status",
        &operations[0],
        "--app",
        "hello",
        "--fleet",
        "first",
        "--config",
        config,
    ])
    .await;
    assert_eq!(status["effects"]["install"], "not_submitted");
}

#[tokio::test(flavor = "current_thread")]
async fn canister_declarations_retain_roles_and_parents_without_effect_authority() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "topology");
    let path = root.join("canic.toml");
    let config = path.to_str().unwrap();
    json(&["app", "init", "profiles", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "demo",
        "--app",
        "profiles",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    json(&[
        "app", "canister", "add", "owner", "--type", "manager", "--app", "profiles", "--config",
        config,
    ])
    .await;
    let args = [
        "app", "canister", "add", "child", "--type", "worker", "--parent", "owner", "--app",
        "profiles", "--config", config,
    ];
    let added = json(&args).await;
    assert_eq!(
        added["configuration"]["apps"]["profiles"]["canisters"]["child"],
        serde_json::json!({"type":"worker", "parent":"owner"})
    );
    assert_eq!(added["deployed"], false);
    assert!(!root.join(".canic").exists());
    let args = [
        "fleet", "canister", "list", "--app", "profiles", "--fleet", "demo", "--config", config,
    ];
    let cli = Cli::try_parse_from(std::iter::once("canic").chain(args)).unwrap();
    let Output::Text(text) = Box::pin(run(&cli)).await.unwrap() else {
        panic!("expected declaration tree");
    };
    assert!(text.contains("└─ child"));
    assert!(text.contains("manager"));
    let listed = json(&args).await;
    assert_eq!(
        listed["configuration"]["config"]["canisters"]["child"],
        added["configuration"]["apps"]["profiles"]["canisters"]["child"]
    );
    let app_list = Cli::try_parse_from([
        "canic", "app", "canister", "list", "--app", "profiles", "--config", config,
    ])
    .unwrap();
    let Output::Text(before) = run(&app_list).await.unwrap() else {
        panic!("expected app tree");
    };
    assert!(before.contains("└─ child"));
    json(&[
        "fleet",
        "init",
        "another",
        "--app",
        "profiles",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    let Output::Text(after) = run(&app_list).await.unwrap() else {
        panic!("expected app tree with multiple fleets");
    };
    assert_eq!(after, before);
    let bytes = std::fs::read(&path).unwrap();
    let cli = Cli::try_parse_from([
        "canic", "app", "canister", "add", "other", "--parent", "missing", "--app", "profiles",
        "--config", config,
    ])
    .unwrap();
    assert!(Box::pin(run(&cli)).await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[tokio::test(flavor = "current_thread")]
async fn app_init_adds_a_second_app_and_requires_explicit_selection() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "second-app");
    let path = root.join("canic.toml");
    let config = path.to_str().unwrap();
    json(&["app", "init", "first", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "mainnet",
        "--app",
        "first",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    let first = canic_host::load_config(&path).unwrap().apps["first"].clone();
    let args = ["app", "init", "second", "--config", config];
    let added = json(&args).await;
    assert_eq!(added["deployed"], false);
    assert_eq!(
        added["configuration"]["apps"]["first"],
        serde_json::to_value(first).unwrap()
    );
    json(&[
        "fleet",
        "init",
        "mainnet",
        "--app",
        "second",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    let listed = json(&["app", "list", "--config", config]).await;
    assert_eq!(
        listed["apps"],
        serde_json::json!([{"app":"first", "fleets":1,"config_path":config}, {"app":"second", "fleets":1,"config_path":config}])
    );
    let ambiguous = Cli::try_parse_from([
        "canic", "fleet", "status", "--fleet", "mainnet", "--config", config,
    ])
    .unwrap();
    assert!(matches!(run(&ambiguous).await, Err(Error::Invalid(_))));
    let selected = json(&[
        "fleet", "status", "--app", "second", "--fleet", "mainnet", "--config", config,
    ])
    .await;
    assert_eq!(selected["configuration"]["app"], "second");
    assert_eq!(selected["canisters"], serde_json::json!([]));
    let before = std::fs::read(&path).unwrap();
    let repeated = Cli::try_parse_from(["canic"].into_iter().chain(args)).unwrap();
    assert!(matches!(run(&repeated).await, Err(Error::Invalid(_))));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!root.join(".canic").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn existing_canister_declaration_lists_exact_id_without_deployment_authority() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "existing-id");
    let path = root.join("canic.toml");
    let config = path.to_str().unwrap();
    json(&["app", "init", "hello", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "demo",
        "--app",
        "hello",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    for slot in ["existing", "another"] {
        json(&[
            "app", "canister", "add", slot, "--app", "hello", "--config", config,
        ])
        .await;
    }
    let id = "rrkah-fqaaa-aaaaa-aaaaq-cai";
    let args = [
        "fleet", "canister", "bind", "existing", "--id", id, "--app", "hello", "--fleet", "demo",
        "--config", config,
    ];
    for forbidden in ["--identity", "--network", "--state-dir", "--apply"] {
        assert!(
            Cli::try_parse_from(
                ["canic"]
                    .into_iter()
                    .chain(args)
                    .chain([forbidden, "unused"])
            )
            .is_err()
        );
    }
    let cli = Cli::try_parse_from(["canic"].into_iter().chain(args)).unwrap();
    let Output::Text(output) = Box::pin(run(&cli)).await.unwrap() else {
        panic!("expected text")
    };
    assert!(output.contains(&format!("Configured ID: {id}")));
    assert!(output.contains("Existence and control are not verified"));
    let listed = json(&[
        "fleet", "canister", "list", "--app", "hello", "--fleet", "demo", "--config", config,
    ])
    .await;
    assert_eq!(
        listed["configuration"]["config"]["canisters"]["existing"]["id"],
        id
    );
    assert_eq!(listed["scope"], "local configuration only");
    let before = std::fs::read(&path).unwrap();
    assert!(Box::pin(run(&cli)).await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let added = json(&[
        "fleet",
        "canister",
        "bind",
        "another",
        "--id",
        "ryjl3-tyaaa-aaaaa-aaaba-cai",
        "--app",
        "hello",
        "--fleet",
        "demo",
        "--config",
        config,
    ])
    .await;
    assert_eq!(added["deployed"], false);
    assert_eq!(
        added["configuration"]["config"]["canisters"]["another"]["id"],
        "ryjl3-tyaaa-aaaaa-aaaba-cai"
    );
    assert!(!root.join(".canic").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn declaration_messages_escape_paths_while_json_retains_original_paths() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "escaped-path");
    for structured in [false, true] {
        let app_dir = root.join(format!("config-{structured}-café\n\u{1b}[2J\u{202e}"));
        std::fs::create_dir(&app_dir).unwrap();
        let path = app_dir.join("canic.toml");
        let config = path.to_str().unwrap();
        for args in [
            vec!["app", "init", "hello"],
            vec![
                "fleet",
                "init",
                "staging",
                "--app",
                "hello",
                "--network",
                "ic",
            ],
            vec!["app", "canister", "add", "worker", "--app", "hello"],
        ] {
            let mut cli = Cli::try_parse_from(
                ["canic"]
                    .into_iter()
                    .chain(args)
                    .chain(["--config", config]),
            )
            .unwrap();
            cli.json = structured;
            match Box::pin(run(&cli)).await.unwrap() {
                Output::Partial(_) => panic!("local declaration command cannot be partial"),
                Output::Json(value) => {
                    assert!(structured);
                    assert_eq!(value["config_path"], config);
                    assert_eq!(value["deployed"], false);
                }
                Output::Text(value) => {
                    assert!(!structured);
                    assert!(value.contains(&format!(
                        "config-{structured}-café\\n\\u{{1b}}[2J\\u{{202e}}/canic.toml"
                    )));
                    assert!(!value.contains('\u{1b}'));
                    assert!(!value.contains('\u{202e}'));
                }
            }
        }
        let selected = canic_host::load_config(&path)
            .unwrap()
            .select(Some("hello"), Some("staging"))
            .unwrap();
        assert!(selected.config.canisters.contains_key("worker"));
    }
    assert!(!root.join(".canic").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_init_adds_a_second_fleet_without_journals_or_network_calls() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "second-fleet");
    let path = root.join("canic.toml");
    let config = path.to_str().unwrap();
    json(&["app", "init", "hello", "--config", config]).await;
    json(&[
        "fleet",
        "init",
        "mainnet",
        "--app",
        "hello",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    let args = [
        "fleet",
        "init",
        "staging",
        "--app",
        "hello",
        "--network",
        "ic",
        "--config",
        config,
    ];
    let result = json(&args).await;
    assert_eq!(result["deployed"], false);
    assert_eq!(result["configuration"]["app"], "hello");
    assert_eq!(result["configuration"]["fleet"], "staging");
    assert!(!root.join(".canic").exists());
    let listed = json(&["fleet", "list", "--config", config, "--app", "hello"]).await;
    assert_eq!(listed["fleets"].as_array().unwrap().len(), 2);
    let local = json(&[
        "fleet",
        "init",
        "local",
        "--app",
        "hello",
        "--network",
        "local",
        "--config",
        config,
    ])
    .await;
    assert_eq!(local["deployed"], false);
    assert_eq!(
        json(&[
            "fleet", "stop", "--app", "hello", "--fleet", "local", "--config", config
        ])
        .await["state"],
        "stopped"
    );
    assert!(!root.join(".canic").exists());
    let before = std::fs::read(&path).unwrap();
    let repeat = Cli::try_parse_from(std::iter::once("canic").chain(args)).unwrap();
    assert!(run(&repeat).await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for invalid in [
        vec!["fleet", "init", "--network", "ic"],
        vec!["fleet", "init", "missing-network", "--app", "hello"],
        vec![
            "fleet",
            "init",
            "extra",
            "--app",
            "hello",
            "--network",
            "ic",
            "--state-dir",
            "journal",
        ],
    ] {
        assert!(Cli::try_parse_from(std::iter::once("canic").chain(invalid)).is_err());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn init_named_plan_and_inspection_share_config_without_network_effects() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/init-cli-tests");
    std::fs::create_dir_all(&parent).unwrap();
    let root = checkout_fixture(&parent, "fleet");
    let config = root.join("canic.toml");
    let config = config.to_str().unwrap();
    let init = ["app", "init", "--config", config, "hello"];
    let result = json(&init).await;
    assert_eq!(result["deployed"], false);
    assert_eq!(
        result["configuration"]["apps"]["hello"]["fleets"],
        serde_json::json!({})
    );
    let apps = json(&["app", "list", "--config", config]).await;
    assert_eq!(
        apps["apps"],
        serde_json::json!([{"app":"hello", "fleets":0,"config_path":config}])
    );
    assert!(!root.join(".canic").exists());
    let without_network = Cli::try_parse_from([
        "canic", "app", "init", "--config", config, "hello", "--fleet", "demo",
    ])
    .err()
    .unwrap();
    assert!(without_network.to_string().contains("--fleet"));
    assert!(
        Cli::try_parse_from(
            ["canic"]
                .into_iter()
                .chain(init)
                .chain(["--canister", "backend"])
        )
        .is_err()
    );
    let again = Cli::try_parse_from(["canic"].into_iter().chain(init)).unwrap();
    assert!(run(&again).await.is_err());
    let no_fleet = Cli::try_parse_from(["canic", "fleet", "status", "--config", config]).unwrap();
    assert!(
        run(&no_fleet)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("no fleets configured")
    );
    assert!(!root.join(".canic").exists());
    json(&[
        "fleet",
        "init",
        "demo",
        "--network",
        "ic",
        "--config",
        config,
    ])
    .await;
    let empty = json(&["fleet", "status", "--config", config]).await;
    assert_eq!(empty["configuration"]["fleet"], "demo");
    assert_eq!(empty["canisters"], serde_json::json!([]));
    assert!(!root.join(".canic").exists());
    std::fs::create_dir(root.join("artifacts")).unwrap();
    let wasm = root.join("artifacts/root.wasm");
    std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
    let args = [
        "fleet",
        "plan",
        "--config",
        config,
        "--app",
        "hello",
        "--canister",
        "backend",
        "--wasm",
        wasm.to_str().unwrap(),
        "--controller",
        "o5trf-oqyg7-cawjp-xs4pw-aomb3-iwki5-hyezf-qahfz-j3ffd-jh4fc-oqe",
    ];
    let unconfigured = Cli::try_parse_from(["canic"].into_iter().chain(args)).unwrap();
    assert!(run(&unconfigured).await.is_err());
    assert!(!root.join(".canic").exists());
    let view = Cli::try_parse_from([
        "canic", "fleet", "status", "--config", config, "--color", "never",
    ])
    .unwrap();
    let Output::Text(text) = run(&view).await.unwrap() else {
        panic!("expected text");
    };
    assert!(text.contains("root"));
    assert!(text.contains("store"));
    let slot_args = [
        "app", "canister", "add", "backend", "--app", "hello", "--config", config,
    ];
    let added = json(&slot_args).await;
    assert_eq!(added["deployed"], false);
    assert!(!root.join(".canic").exists());
    let before = std::fs::read(config).unwrap();
    let duplicate = Cli::try_parse_from(std::iter::once("canic").chain(slot_args)).unwrap();
    assert!(run(&duplicate).await.is_err());
    assert_eq!(std::fs::read(config).unwrap(), before);
    let list_args = [
        "fleet", "canister", "list", "--app", "hello", "--fleet", "demo", "--config", config,
    ];
    let listed = json(&list_args).await;
    assert_eq!(
        listed["configuration"]["config"]["canisters"]["backend"],
        serde_json::json!({})
    );
    let list = Cli::try_parse_from(std::iter::once("canic").chain(list_args)).unwrap();
    let Output::Text(text) = run(&list).await.unwrap() else {
        panic!("expected text")
    };
    assert!(text.contains("backend"));
    assert!(text.starts_with("App: hello · Fleet: demo\n\nCANISTER"));
    let mut declared = canic_host::load_config(std::path::Path::new(config)).unwrap();
    let args = [
        "fleet",
        "plan",
        "--config",
        config,
        "--canister",
        "root",
        "--controller",
        "o5trf-oqyg7-cawjp-xs4pw-aomb3-iwki5-hyezf-qahfz-j3ffd-jh4fc-oqe",
    ];
    let first = json(&args).await;
    let repeated = json(&args).await;
    assert_eq!(first, repeated);
    let id = first["operation"].as_str().unwrap();
    assert!(
        root.join(".canic/apps/hello/fleets/demo")
            .join(id)
            .join("plan.json")
            .exists()
    );
    let status = json(&["fleet", "status", "--config", config, id]).await;
    assert_eq!(status["plan"]["deployment"]["app"], "hello");
    assert_eq!(status["effects"]["create"], "not_submitted");
    let status_cli =
        Cli::try_parse_from(["canic", "fleet", "status", "--config", config, id]).unwrap();
    let Output::Text(text) = run(&status_cli).await.unwrap() else {
        panic!("expected readable operation status");
    };
    assert!(text.contains(id));
    assert!(text.contains("App: hello\nFleet: demo\nCanister slot: root"));
    assert!(text.contains("Not submitted"));
    assert!(text.contains("Receipt: none retained"));
    assert_eq!(
        json(&["fleet", "status", "--config", config, id]).await,
        status
    );
    let cli = Cli::try_parse_from([
        "canic", "fleet", "status", "--config", config, "--color", "never",
    ])
    .unwrap();
    let Output::Text(text) = Box::pin(run(&cli)).await.unwrap() else {
        panic!("expected text");
    };
    assert!(text.contains("hello / demo · IC mainnet"));
    assert!(text.contains("root: Awaiting deployment"));
    assert!(!text.contains("canic fleet status"));
    assert!(text.contains("IC mainnet"));
    let report = root.join("fleet.html");
    json(&[
        "fleet",
        "status",
        "--config",
        config,
        "--html",
        report.to_str().unwrap(),
    ])
    .await;
    let html = std::fs::read_to_string(report).unwrap();
    assert!(html.contains("Fleet: demo"));
    assert!(html.contains("App: hello"));
    assert!(html.find("App: hello").unwrap() < html.find("Fleet: demo").unwrap());
    assert!(html.contains("Awaiting deployment"));
    // An adopted journal may live outside the new-fleet default. Status must use
    // that original directory, without copying or changing its approved plan.
    std::fs::rename(
        root.join(".canic/apps/hello/fleets/demo"),
        root.join("original-journal"),
    )
    .unwrap();
    declared
        .apps
        .get_mut("hello")
        .unwrap()
        .fleets
        .get_mut("demo")
        .unwrap()
        .journal = Some("original-journal".into());
    std::fs::write(config, toml::to_string_pretty(&declared).unwrap()).unwrap();
    let adopted_status = json(&["fleet", "status", "--config", config, id]).await;
    assert_eq!(adopted_status, status);
    assert!(!root.join(".canic/apps/hello/fleets/demo").exists());
    let fleets = &mut declared.apps.get_mut("hello").unwrap().fleets;
    fleets.insert("staging".into(), fleets["demo"].clone());
    std::fs::write(config, toml::to_string_pretty(&declared).unwrap()).unwrap();
    let ambiguous = Cli::try_parse_from(["canic", "fleet", "status", "--config", config]).unwrap();
    let listed = json(&["fleet", "list", "--config", config]).await;
    assert_eq!(listed["fleets"].as_array().unwrap().len(), 2);
    let filtered = json(&["fleet", "list", "--config", config, "--app", "hello"]).await;
    assert_eq!(filtered, listed);
    assert!(
        run(&ambiguous)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("select --fleet")
    );
    let other = json(&[
        "fleet", "status", "--config", config, "--app", "hello", "--fleet", "staging",
    ])
    .await;
    assert_eq!(other["configuration"]["app"], "hello");
    assert_eq!(other["configuration"]["fleet"], "staging");
    assert_eq!(other["operations"], serde_json::json!([]));
    let wrong = Cli::try_parse_from([
        "canic", "fleet", "status", "--config", config, "--fleet", "staging", id,
    ])
    .unwrap();
    assert!(
        run(&wrong)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("does not belong")
    );
    let before = std::fs::read_dir(root.join("original-journal"))
        .unwrap()
        .count();
    let previous = "00".repeat(32);
    let outside = Cli::try_parse_from([
        "canic",
        "fleet",
        "plan",
        "--config",
        config,
        "--app",
        "hello",
        "--fleet",
        "demo",
        "--wasm",
        wasm.to_str().unwrap(),
        "--controller",
        "o5trf-oqyg7-cawjp-xs4pw-aomb3-iwki5-hyezf-qahfz-j3ffd-jh4fc-oqe",
        "--target",
        "aaaaa-aa",
        "--previous-module",
        &previous,
    ])
    .unwrap();
    assert!(
        run(&outside)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("deployment requires a Canic fleet")
    );
    assert_eq!(
        std::fs::read_dir(root.join("original-journal"))
            .unwrap()
            .count(),
        before
    );
}

#[test]
fn help_sorts_commands_and_options_at_every_level() {
    fn check(command: &clap::Command, path: &[String]) {
        for flag in ["--help", "-h"] {
            let mut args = path.to_vec();
            args.push(flag.into());
            let help = help_command().try_get_matches_from(args).unwrap_err();
            assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
            let text = help.to_string();
            assert_eq!(
                text.lines().next().unwrap(),
                format!(
                    "Canic {} : {}",
                    env!("CARGO_PKG_VERSION"),
                    command.get_about().unwrap()
                )
            );
            for index in 1..path.len() {
                let mut topic: Vec<std::ffi::OsString> = path.iter().map(Into::into).collect();
                topic.insert(index, flag.into());
                let help = args::parse_cli(topic).err().expect("expected help");
                assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
                assert_eq!(help.to_string(), text);
            }
            if let Some(commands) = text.split("Commands:\n").nth(1) {
                let names: Vec<_> = commands
                    .split("\n\n")
                    .next()
                    .unwrap()
                    .lines()
                    .map(|line| line.split_whitespace().next().unwrap())
                    .collect();
                assert!(names.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
            }
            if let Some(options) = text.split("Options:\n").nth(1) {
                let names: Vec<_> = options
                    .lines()
                    .filter_map(|line| {
                        let line = line.trim_start();
                        line.starts_with('-').then(|| {
                            line.split_whitespace()
                                .find(|word| word.starts_with("--"))
                                .unwrap()
                        })
                    })
                    .collect();
                assert!(names.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
            }
        }
        for child in command.get_subcommands() {
            let mut next = path.to_vec();
            next.push(child.get_name().into());
            check(child, &next);
        }
    }
    check(&help_command(), &["canic".into()]);
    for path in [
        vec!["canic", "--help", "missing"],
        vec!["canic", "app", "--help", "init", "missing"],
    ] {
        let error = args::parse_cli(path.into_iter().map(Into::into).collect())
            .err()
            .unwrap();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }
    for args in [vec!["canic", "help"], vec!["canic", "app", "help"]] {
        assert_eq!(
            help_command()
                .try_get_matches_from(args)
                .unwrap_err()
                .kind(),
            clap::error::ErrorKind::InvalidSubcommand
        );
    }
}

#[test]
fn source_generation_defaults_its_checkout_and_owns_its_new_config() {
    let base = ["canic", "app", "init", "hello"];
    assert!(
        Cli::try_parse_from(
            base.into_iter()
                .chain(["--source", "new", "--canic-source", "."])
        )
        .is_ok()
    );
    assert!(Cli::try_parse_from(base.into_iter().chain(["--source", "new"])).is_ok());
    for extra in [
        vec!["--canic-source", "."],
        vec![
            "--source",
            "new",
            "--canic-source",
            ".",
            "--config",
            "existing.toml",
        ],
        vec![
            "--source",
            "new",
            "--canic-source",
            ".",
            "--app",
            "existing",
        ],
    ] {
        assert!(Cli::try_parse_from(base.into_iter().chain(extra)).is_err());
    }
}

#[test]
fn commands_reject_context_they_do_not_use() {
    for args in [
        vec!["app", "build", "--canister", "app", "--fleet", "mainnet"],
        vec![
            "app", "canister", "add", "backend", "--app", "hello", "--fleet", "mainnet",
        ],
        vec![
            "app", "canister", "add", "backend", "--app", "hello", "--id", "aaaaa-aa",
        ],
        vec![
            "fleet", "canister", "bind", "backend", "--app", "hello", "--fleet", "mainnet", "--id",
            "aaaaa-aa", "--type", "worker",
        ],
        vec!["fleet", "canister", "add", "backend", "--app", "hello"],
        vec!["fleet", "canister", "list", "--network", "ic"],
        vec![
            "fleet",
            "canister",
            "list",
            "--app",
            "hello",
            "--fleet",
            "mainnet",
            "--state-dir",
            "journal",
        ],
        vec![
            "fleet",
            "canister",
            "add",
            "backend",
            "--app",
            "hello",
            "--fleet",
            "mainnet",
            "--network",
            "ic",
        ],
        vec!["app", "list", "--fleet", "mainnet"],
        vec![
            "app",
            "init",
            "demo",
            "--fleet",
            "mainnet",
            "--network",
            "ic",
            "--state-dir",
            "journal",
        ],
        vec!["artifact", "inspect", "app.wasm", "--app", "demo"],
        vec!["artifact", "build"],
        vec![
            "artifact",
            "build",
            "--package",
            "demo",
            "--fleet",
            "mainnet",
        ],
        vec!["fleet", "view", "report.html", "--app", "demo"],
        vec!["fleet", "view", "report.html", "--config", "canic.toml"],
        vec!["fleet", "list", "--fleet", "mainnet"],
        vec!["fleet", "list", "--state-dir", "journal"],
        vec!["fleet", "list", "--watch"],
        vec!["fleet", "list", "--open"],
        vec!["fleet", "status", "--port", "8788"],
        vec!["wallet", "2vxsx-fae", "--fleet", "mainnet"],
        vec![
            "fleet",
            "plan",
            "--wasm",
            "app.wasm",
            "--controller",
            "2vxsx-fae",
            "--target",
            "aaaaa-aa",
        ],
    ] {
        assert!(
            help_command()
                .try_get_matches_from(std::iter::once("canic").chain(args.iter().copied()))
                .is_err(),
            "{args:?}"
        );
    }
}

#[test]
fn managed_planning_arguments_require_the_named_child_context() {
    let base = ["canic", "fleet", "plan", "--controller", "2vxsx-fae"];
    assert!(Cli::try_parse_from(base.into_iter().chain(["--root-module", "00"])).is_err());
    // Dispatch also belongs to a whole-fleet plan; config-dependent admission is in Host.
    assert!(Cli::try_parse_from(base.into_iter().chain(["--execute-at", "123"])).is_ok());
    assert!(
        Cli::try_parse_from(base.into_iter().chain([
            "--canister",
            "app",
            "--root-module",
            "00",
            "--execute-at",
            "123"
        ]))
        .is_ok()
    );
    assert!(
        Cli::try_parse_from(base.into_iter().chain([
            "--canister",
            "app",
            "--root-module",
            "00",
            "--target",
            "rrkah-fqaaa-aaaaa-aaaaq-cai",
            "--previous-module",
            "01"
        ]))
        .is_ok()
    );
}

#[test]
fn build_recipe_requires_manifest_package_and_wasm() {
    let base = ["canic", "app", "canister", "add", "worker"];
    for incomplete in [
        vec!["--manifest", "Cargo.toml"],
        vec!["--package", "demo-worker"],
        vec!["--manifest", "Cargo.toml", "--package", "demo-worker"],
        vec!["--manifest", "Cargo.toml", "--wasm", "worker.wasm"],
    ] {
        assert!(Cli::try_parse_from(base.into_iter().chain(incomplete)).is_err());
    }
    assert!(
        Cli::try_parse_from(base.into_iter().chain([
            "--manifest",
            "Cargo.toml",
            "--package",
            "demo-worker",
            "--wasm",
            "worker.wasm",
        ]))
        .is_ok()
    );
}

#[test]
fn publication_requires_exact_store_authority_and_refuses_deployment_options() {
    let base = [
        "canic",
        "fleet",
        "plan",
        "--canister",
        "app",
        "--controller",
        "2vxsx-fae",
    ];
    let authority = [
        "--publish-version",
        "v1",
        "--store",
        "store",
        "--root-module",
        "hash",
        "--store-module",
        "hash",
    ];
    assert!(Cli::try_parse_from(base.into_iter().chain(authority)).is_ok());
    for extra in [
        vec!["--cycles", "0"],
        vec!["--target", "id", "--previous-module", "hash"],
        vec!["--execute-at", "1"],
    ] {
        assert!(Cli::try_parse_from(base.into_iter().chain(authority).chain(extra)).is_err());
    }
    for pair in 0..4 {
        let incomplete = authority
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != pair)
            .flat_map(|(_, args)| args.iter().copied());
        assert!(Cli::try_parse_from(base.into_iter().chain(incomplete)).is_err());
    }
}

#[test]
fn release_selection_requires_child_authority_and_conflicts_with_publication() {
    let base = ["canic", "fleet", "plan", "--controller", "2vxsx-fae"];
    for tail in [
        vec!["--release", "published"],
        vec!["--release", "published", "--canister", "app"],
        vec![
            "--release",
            "published",
            "--canister",
            "app",
            "--root-module",
            "hash",
            "--publish-version",
            "v1",
            "--store",
            "store",
            "--store-module",
            "hash",
        ],
    ] {
        assert!(Cli::try_parse_from(base.into_iter().chain(tail)).is_err());
    }
    assert!(
        Cli::try_parse_from(base.into_iter().chain([
            "--release",
            "published",
            "--canister",
            "app",
            "--root-module",
            "hash"
        ]))
        .is_ok()
    );
}

#[test]
fn unbound_fleet_lists_only_declared_top_up_edges() {
    let dir = std::env::temp_dir();
    let dir = crate::tests::directory(&dir, "unbound-top-ups").unwrap();
    let path = dir.join("canic.toml");
    std::fs::write(
        &path,
        r#"
[apps.toko.canisters.root]
type = "root"
[apps.toko.canisters.project_registry]
parent = "root"
[apps.toko.canisters.project]
parent = "project_registry"
[apps.toko.fleets.local]
network = { kind = "Local" }
lifetime = "ephemeral"
top_up_children = [{ child = "project_registry", below_cycles = 100, amount_cycles = 200 }]
"#,
    )
    .unwrap();
    let Output::Text(text) = crate::catalog::canisters(&path, None, None, false).unwrap() else {
        panic!("expected fleet table");
    };
    assert!(text.contains(
        "Eligible for parent top-ups: root → project_registry (below 100 cycles, add 200)\n"
    ));
    let Output::Json(json) = crate::catalog::canisters(&path, None, None, true).unwrap() else {
        panic!("expected declared configuration");
    };
    assert_eq!(
        json["configuration"]["config"]["top_up_children"],
        serde_json::json!([{ "child": "project_registry", "below_cycles": 100, "amount_cycles": 200 }])
    );
    assert_eq!(
        json["configuration"]["config"]["canisters"]["project"]["parent"],
        "project_registry"
    );
    assert!(!dir.join(".canic").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_show_reads_frontend_and_pool_before_first_start() {
    let dir = directory(&std::env::temp_dir(), "canic-fleet-show").unwrap();
    let path = dir.join("canic.toml");
    std::fs::write(
        &path,
        r#"
[apps.demo.canisters.worker]
parent = "root"
[apps.demo.fleets.local]
network = { kind = "Local" }
[apps.demo.fleets.local.local_frontend]
program = "serve"
port = 5173
[apps.demo.fleets.local.standby_pool]
root = "root"
min_available_spares = 2
maximum_creations = 4
expires_at_ns = 1800000000000000000
minimum_import_cycles = 1
"#,
    )
    .unwrap();
    let args = ["fleet", "show", "--config", path.to_str().unwrap()];
    let config = json(&args).await;
    assert_eq!(config["config"]["local_frontend"]["port"], 5173);
    assert_eq!(config["config"]["standby_pool"]["maximum_creations"], 4);
    assert_eq!(config["config"]["canisters"]["worker"]["parent"], "root");
    let cli = Cli::try_parse_from(["canic"].into_iter().chain(args)).unwrap();
    let Output::Text(text) = run(&cli).await.unwrap() else {
        panic!("expected configured fleet")
    };
    assert!(text.contains("http://localhost:5173/") && text.contains("minimum 2 spares"));
    assert!(!dir.join(".canic").exists());
    std::fs::remove_dir_all(dir).unwrap();
}
