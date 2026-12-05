//! Local startup refuses an anonymous operator before starting the simulator.
use std::{fs, os::unix::fs::PermissionsExt as _, process::Command};

#[test]
fn anonymous_operator_reports_failed_stage_and_log() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("canic.toml");
    fs::write(
        &config,
        "[apps.demo.fleets.local]\nnetwork = { kind = 'Local' }\n",
    )
    .unwrap();
    let signer = dir.path().join("icp");
    fs::write(&signer, "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'icp 1.9.0';;\n  'identity default') echo anonymous;;\n  'identity principal --identity anonymous') echo 2vxsx-fae;;\n  *) exit 1;;\nesac\n").unwrap();
    fs::set_permissions(&signer, fs::Permissions::from_mode(0o700)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_canic"))
        .current_dir(dir.path())
        .args([
            "--json",
            "fleet",
            "start",
            "--config",
            "canic.toml",
            "--icp-bin",
        ])
        .arg(&signer)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"], "invalid");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("Local fleet startup failed during Check local ICP identity"),
        "{message}"
    );
    let (_, log) = message.split_once("\nLog: ").unwrap();
    assert!(
        fs::read_to_string(dir.path().join(log))
            .unwrap()
            .contains("icp identity default NAME")
    );
    assert!(!dir.path().join(".canic/local/demo/local").exists());
}

#[test]
fn occupied_frontend_port_precedes_fleet_work_only_when_opening() {
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    fs::write(dir.path().join("server"), "").unwrap();
    fs::write(dir.path().join("canic.toml"), format!(
        "[apps.demo.fleets.local]\nnetwork = {{ kind = 'Local' }}\n[apps.demo.fleets.local.local_frontend]\nprogram = 'server'\nport = {port}\n"
    )).unwrap();
    let signer = dir.path().join("icp");
    fs::write(&signer, "#!/bin/sh\ntouch signer-invoked\nexit 42\n").unwrap();
    fs::set_permissions(&signer, fs::Permissions::from_mode(0o700)).unwrap();
    let start = |open: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_canic"));
        command
            .current_dir(dir.path())
            .args(["fleet", "start", "--config", "canic.toml", "--icp-bin"])
            .arg(&signer);
        if open {
            command.arg("--open");
        }
        command.output().unwrap()
    };
    let state = dir.path().join(".canic/local/demo/local");
    for retained in [false, true] {
        if retained {
            fs::create_dir_all(&state).unwrap();
            fs::write(state.join("connection.json"), "original").unwrap();
        }
        let out = start(true);
        assert!(!out.status.success());
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(
            text.contains(&format!("http://localhost:{port}/")),
            "{text}"
        );
        assert!(text.contains("already in use"), "{text}");
        assert!(!dir.path().join("signer-invoked").exists());
        assert_eq!(state.exists(), retained);
    }
    let refused = start(false);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("restore the installation journal"));
    assert!(!dir.path().join("signer-invoked").exists());
    assert_eq!(
        fs::read_to_string(state.join("connection.json")).unwrap(),
        "original"
    );
}

#[test]
fn preparation_runs_only_on_start_after_port_admission_and_reuses_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let fleet = format!(
        "[apps.demo.fleets.local]\nnetwork = {{kind='Local'}}\n[apps.demo.fleets.local.local_frontend]\nport={port}\nprogram='generated-frontend'\n"
    );
    fs::write(
        root.join("canic.toml"),
        format!("[[apps.demo.local_prepare.artifacts]]\noutputs=['frontend.js']\ncommand=['./prepare']\n{fleet}"),
    )
    .unwrap();
    fs::write(
        root.join("prepare"),
        "#!/bin/sh\nset -eu\nprintf x >> runs\nprintf ready > frontend.js\n",
    )
    .unwrap();
    fs::set_permissions(root.join("prepare"), fs::Permissions::from_mode(0o755)).unwrap();
    let call = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_canic"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(call(&["app", "list"]).status.success());
    assert!(call(&["fleet", "list"]).status.success());
    let conflict = call(&["fleet", "start", "--open"]);
    assert!(
        String::from_utf8(conflict.stderr)
            .unwrap()
            .contains("already in use")
    );
    assert!(!root.join("runs").exists());
    for _ in 0..2 {
        let refused = call(&["fleet", "start", "--icp-bin", "./absent-signer"]);
        assert!(
            String::from_utf8(refused.stderr)
                .unwrap()
                .contains("Check local ICP identity")
        );
    }
    assert_eq!(fs::read(root.join("runs")).unwrap(), b"x");
    assert_eq!(fs::read(root.join("frontend.js")).unwrap(), b"ready");
}

#[test]
fn local_build_retries_partial_output_and_reuses_success_across_fleets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("canic.toml"), "[[apps.demo.local_prepare.artifacts]]\noutputs=['bundle']\ncommand=['sh','build']\nverify=['test','-s','bundle']\n[apps.demo.fleets.one]\nnetwork={kind='Local'}\n[apps.demo.fleets.two]\nnetwork={kind='Local'}\n").unwrap();
    fs::write(root.join("build"), "printf x >> runs\nprintf incomplete > bundle\ntest -f allow || exit 23\nprintf ready > bundle\n").unwrap();
    let start = |fleet, verbose| {
        Command::new(env!("CARGO_BIN_EXE_canic"))
            .current_dir(root)
            .args([
                "fleet",
                "start",
                "--fleet",
                fleet,
                verbose,
                "--icp-bin",
                "./absent-signer",
            ])
            .output()
            .unwrap()
    };
    let failed = start("one", "-v");
    assert!(String::from_utf8(failed.stderr).unwrap().contains("23"));
    fs::write(root.join("allow"), "").unwrap();
    for fleet in ["one", "two"] {
        let repaired = start(fleet, "--verbose");
        assert!(
            String::from_utf8(repaired.stderr)
                .unwrap()
                .contains("Check local ICP identity")
        );
    }
    assert_eq!(fs::read(root.join("bundle")).unwrap(), b"ready");
    assert_eq!(fs::read(root.join("runs")).unwrap(), b"xx");
}

#[test]
fn startup_checks_for_the_simulator_then_verifies_it_before_launch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("canic.toml"),
        "[apps.demo.canisters.root]\ntype='root'\nwasm='root.wasm'\n[apps.demo.canisters.wasm_store]\ntype='wasm-store'\nparent='root'\nwasm='store.wasm'\n[apps.demo.fleets.local]\nnetwork={kind='Local'}\n",
    )
    .unwrap();
    let signer = root.join("icp");
    fs::write(&signer, "#!/bin/sh\ncase \"$*\" in\n --version) echo 'icp 1.9.0';;\n 'identity default') echo operator;;\n 'identity principal --identity operator') echo rrkah-fqaaa-aaaaa-aaaaq-cai;;\n *) exit 1;; esac\n").unwrap();
    fs::set_permissions(&signer, fs::Permissions::from_mode(0o700)).unwrap();
    let directory = root.join("prepared");
    let start = || {
        let out = Command::new(env!("CARGO_BIN_EXE_canic"))
            .current_dir(root)
            .args(["fleet", "start", "--icp-bin"])
            .arg(&signer)
            .env("IC_TESTKIT_SERVER_DIRECTORY", &directory)
            .output()
            .unwrap();
        assert!(!out.status.success());
        String::from_utf8(out.stderr).unwrap()
    };
    let error = start();
    assert!(
        error.contains("failed during Check local simulator"),
        "{error}"
    );
    assert!(!error.contains("Resolve fleet artifacts"), "{error}");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let binary = directory.join("pocket-ic");
    fs::write(&binary, "#!/bin/sh\ntouch simulator-executed\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let error = start();
    assert!(
        error.contains("failed during Start local simulator"),
        "{error}"
    );
    assert!(error.contains("checksum"), "{error}");
    assert!(!root.join("simulator-executed").exists());
}

#[test]
fn opening_repairs_the_frontend_even_when_the_installation_cannot_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    fs::write(
        root.join("canic.toml"),
        format!(
            r#"[[apps.demo.local_prepare.artifacts]]
command = ["sh", "build"]
outputs = ["app.js"]
frontend = true
[[apps.demo.local_prepare.artifacts]]
command = ["touch", "install-ran"]
outputs = ["nonce"]
[apps.demo.fleets.local]
network = {{kind="Local"}}
[apps.demo.fleets.local.local_frontend]
program = "serve"
port = {port}
"#
        ),
    )
    .unwrap();
    let state = root.join(".canic/local/demo/local");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("connection.json"), "retained").unwrap();
    fs::write(root.join("build"), "echo rebuilt > app.js").unwrap();
    fs::write(root.join("serve"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(root.join("serve"), fs::Permissions::from_mode(0o700)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_canic"))
        .current_dir(root)
        .args(["fleet", "start", "--open"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("restore the installation journal"));
    assert_eq!(fs::read(root.join("app.js")).unwrap(), b"rebuilt\n");
    assert!(!root.join("install-ran").exists());
}
