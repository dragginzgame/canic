//! Route generated service calls to the installed actor without re-encoding them.
use super::*;
use std::{
    io::{BufRead, BufReader, Write as _},
    process::{Command, Stdio},
};

pub(super) async fn round_trip(pic: &PocketIc, id: CanisterId) {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../canic-schema-role/client-test.mjs");
    let mut client = Command::new("node")
        .arg("--experimental-transform-types")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run db-roles with Node.js 24");
    let mut responses = client.stdin.take().unwrap();
    let mut calls = 0;
    for line in BufReader::new(client.stdout.take().unwrap()).lines() {
        let (method, bytes): (String, Vec<u8>) = serde_json::from_str(&line.unwrap()).unwrap();
        calls += 1;
        assert!(calls <= 5);
        let reply = pic
            .query_call(id, CanisterId::anonymous(), &method, bytes)
            .await
            .unwrap();
        writeln!(responses, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
    }
    assert!(client.wait().unwrap().success());
    assert!((4..=5).contains(&calls));
}
