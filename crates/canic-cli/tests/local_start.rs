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
    fs::write(&signer, "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'icp 1.7.0';;\n  'identity default') echo anonymous;;\n  'identity principal --identity anonymous') echo 2vxsx-fae;;\n  *) exit 1;;\nesac\n").unwrap();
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
