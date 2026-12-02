//! The old allocator Root is preserved when a new records executable refuses its image.
use super::*;

#[tokio::test]
async fn retained_predecessor_maintenance_refuses_old_storage_without_reset() {
    for completed in [false, true] {
        qualify_predecessor(completed).await;
    }
}

async fn qualify_predecessor(completed: bool) {
    let original = std::fs::read(
        repo().join("qualification/canic-qualification/fixtures/root-single-upgrade.wasm"),
    )
    .unwrap();
    let hash: String = digest(&original)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hash,
        "e4a4127abd525f59378503dcdb98fcb13f8eb9895673d4d8a4dea41d85e24296"
    );
    let mut server = Server::start(
        PreparedServer::check(&canic_qualification::server_directory()).unwrap(),
        Limits {
            startup: Duration::from_secs(30),
            lifetime: Duration::from_secs(240),
            stdout_bytes: 1024 * 1024,
            stderr_bytes: 1024 * 1024,
        },
    )
    .unwrap();
    let owner = server
        .instance(
            PocketIcBuilder::new().with_application_subnet(),
            Duration::from_secs(30),
        )
        .await
        .unwrap();
    let pic = owner.client();
    let root = pic.create_canister().await;
    pic.install_canister(root, original.clone(), vec![], None)
        .await;
    let input = children::input(
        root,
        historical_child(),
        pic.get_time().await.as_nanos_since_unix_epoch(),
    );
    historical_stage(pic, root, &input).await.unwrap();
    if completed {
        pic.advance_time(Duration::from_secs(11)).await;
        settle(pic).await;
    }
    let retained = historical_status(pic, root).await;
    assert_eq!(
        retained.phase,
        if completed {
            Phase::Ready
        } else {
            Phase::Scheduled
        }
    );
    let stable = pic.get_stable_memory(root).await;
    canic_qualification::upgrade_stopped(pic, root, children::artifact("root.wasm"), vec![], None)
        .await
        .expect_err("old inline custody must stay with its original Root");
    assert_eq!(pic.get_stable_memory(root).await, stable);
    assert_eq!(historical_status(pic, root).await, retained);
    assert_eq!(
        pic.canister_status(root, None).await.unwrap().module_hash,
        Some(digest(&original).to_vec())
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

// The frozen Root calls probe("Root") and requires a nonempty positional Greeting.
// The current starter speaks the sparse protocol, so use the historical reply here.
fn historical_child() -> Vec<u8> {
    wat::parse_str(
        r#"(module
        (import "ic0" "msg_reply_data_append" (func $append (param i32 i32)))
        (import "ic0" "msg_reply" (func $reply))
        (memory (export "memory") 1)
        (data (i32.const 0) "IW\01\00\00\00\00\00\00\00\01\04Root")
        (func (export "canister_update probe")
            (call $append (i32.const 0) (i32.const 16))
            (call $reply)))"#,
    )
    .unwrap()
}

async fn historical_status(pic: &PocketIc, root: CanisterId) -> Status {
    let reply = pic
        .query_call(
            root,
            CanisterId::anonymous(),
            "status",
            crate::positional::request(&(), STATUS, LIMITS),
        )
        .await
        .unwrap();
    // The pinned executables append the historical maintenance-build flag to Status.
    crate::positional::reply::<(Status, bool)>(reply, STATUS, LIMITS).0
}

async fn historical_stage(
    pic: &PocketIc,
    root: CanisterId,
    input: &Stage,
) -> Result<Status, Refusal> {
    let reply = pic
        .update_call(
            root,
            CanisterId::anonymous(),
            "stage",
            crate::positional::request(
                input,
                20,
                ic_wire::Limits {
                    bytes: 528_384,
                    allocation: 4_788_224,
                    nodes: 1024,
                    depth: 12,
                },
            ),
        )
        .await
        .unwrap();
    crate::positional::reply::<Result<(Status, bool), Refusal>>(reply, 20, LIMITS)
        .map(|(status, _)| status)
}
