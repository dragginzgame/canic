//! Run the generated browse client through a signed, verified PocketIC query.
use super::*;
use canic::{db::browse::Browse, method::Contract};
use ic_platform_crypto::{
    certificate::{PreparedRootKey, TimePolicy, TimeWindow, VerificationLimits},
    native::{Ed25519Identity, ReadClient, ReadConfig},
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[tokio::test]
async fn signed_browse_resumes_after_upgrade() {
    use ic_testkit::pocket_ic::PocketIcBuilder;
    let wasm = std::fs::read(artifacts().join("db-role-schema.wasm")).unwrap();
    let (mut server, mut instance) = support::instance_with(
        &canic_qualification::server_directory(),
        PocketIcBuilder::new()
            .with_nns_subnet()
            .with_application_subnet(),
    )
    .await;
    let pic = instance.client_mut();
    let id = pic.create_canister().await;
    pic.add_cycles(id, 3_000_000_000_000).await;
    pic.install_canister(id, wasm.clone(), vec![], None).await;
    Client {
        pic,
        id,
        operator: CanisterId::anonymous(),
    }
    .update::<_, ()>(
        "seed",
        ic_wire::method_id("seed"),
        &(),
        canic::method::LIMITS,
    )
    .await;
    let refusal = pic
        .query_call(id, CanisterId::anonymous(), Browse::NAME, vec![0])
        .await
        .unwrap_err();
    assert!(
        refusal
            .reject_message
            .contains("browse permission required"),
        "{refusal:?}"
    );

    let identity = Ed25519Identity::from_pem(FIXTURE_QUERY_PEM, 1024).unwrap();
    let root = PreparedRootKey::from_der(&pic.root_key().await.unwrap()).unwrap();
    let root_subnet = pic.topology().await.get_nns().unwrap();
    let url = pic.make_live(None).await;
    let reader = ReadClient::new(ReadConfig {
        endpoint: url.to_string(),
        root,
        root_subnet: root_subnet.to_text().parse().unwrap(),
        message_bytes: 2 * 1024 * 1024,
        request_timeout: Duration::from_secs(10),
        verification: VerificationLimits {
            tree_nodes: 16384,
            tree_depth: 64,
            delegation_bytes: 131072,
            canister_ranges: 4096,
        },
    })
    .unwrap();
    let query = |bytes: Vec<u8>| {
        let reader = &reader;
        let identity = &identity;
        async move {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos() as u64;
            let window = TimeWindow {
                reference_ns: now,
                max_age_ns: 300_000_000_000,
                max_future_skew_ns: 300_000_000_000,
            };
            reader
                .signed_query(
                    identity,
                    id.to_text().parse().unwrap(),
                    Browse::NAME,
                    &bytes,
                    now + 300_000_000_000,
                    TimePolicy {
                        certificate: window,
                        delegation: window,
                    },
                )
                .await
        }
    };
    let oversized = query(vec![0; Browse::REQUEST.bytes + 1]).await.unwrap_err();
    assert!(
        matches!(
            oversized,
            ic_platform_crypto::native::ReadError::Rejected { .. }
        ),
        "{oversized:?}"
    );
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../canic-schema-role/client-test.mjs");
    let mut client = Command::new("node")
        .arg("--experimental-transform-types")
        .arg(script)
        .arg("browse")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut replies = client.stdin.take().unwrap();
    let mut upgraded = false;
    for line in BufReader::new(client.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if line == "upgrade" {
            assert!(!upgraded);
            pic.stop_live().await;
            canic_qualification::upgrade_stopped(pic, id, wasm.clone(), vec![], None)
                .await
                .unwrap();
            pic.make_live(Some(url.port().unwrap())).await;
            upgraded = true;
            writeln!(replies, "true").unwrap();
        } else {
            let (method, bytes): (String, Vec<u8>) = serde_json::from_str(&line).unwrap();
            assert_eq!(method, Browse::NAME);
            let reply = query(bytes).await.unwrap();
            writeln!(replies, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        }
    }
    assert!(client.wait().unwrap().success());
    assert!(upgraded);
    pic.stop_live().await;
    assert_eq!(
        instance.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
