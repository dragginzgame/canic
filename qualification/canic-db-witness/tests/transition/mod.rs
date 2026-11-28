//! Exercise a governed two-allocation cut through installed lifecycle entrypoints.
use super::*;

#[tokio::test]
async fn schema_copy_resumes_and_only_the_validated_target_reopens() {
    let module = wasm("CANIC_DB_TRANSITION_WASM");
    let mut server = Server::start(
        PreparedServer::check(&canic_qualification::server_directory()).unwrap(),
        Limits {
            startup: Duration::from_secs(30),
            lifetime: Duration::from_secs(180),
            stdout_bytes: 1 << 20,
            stderr_bytes: 1 << 20,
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
    let operator = Principal::self_authenticating(b"schema operator");
    let id = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    pic.install_canister(id, module.clone(), vec![], Some(operator))
        .await;
    let rpc = Client {
        pic,
        canister: id,
        owner: operator,
    };
    let update = async |name: &str, bytes| pic.update_call(id, operator, name, bytes).await;
    let args = |name: &str| frame(ic_wire::method_id(name), &(), ic_wire::Direction::Request);
    let reopen = async |mode| {
        canic_qualification::upgrade_stopped(pic, id, module.clone(), vec![mode], Some(operator))
            .await
    };
    update("seed", args("seed")).await.unwrap();
    assert!(reopen(3).await.is_err());
    reopen(1).await.unwrap();
    assert!(update("seed", args("seed")).await.is_err());
    let name = ic_wire::method_id("advance");
    let step = frame(name, &1u32, ic_wire::Direction::Request);
    assert!(
        pic.update_call(id, Principal::anonymous(), "advance", step.clone())
            .await
            .is_err()
    );
    assert!(
        update("advance", frame(name, &2u32, ic_wire::Direction::Request))
            .await
            .is_err()
    );
    assert!(!rpc.update::<_, bool>("advance", name, &1u32).await);
    assert!(update("publish", args("publish")).await.is_err());
    assert!(reopen(0).await.is_err());
    assert!(reopen(3).await.is_err());
    reopen(2).await.unwrap();
    let mut ready = false;
    for _ in 0..32 {
        ready = rpc.update("advance", name, &1u32).await;
        if ready {
            break;
        }
    }
    assert!(ready);
    update("publish", args("publish")).await.unwrap();
    assert!(reopen(0).await.is_err());
    for _ in 0..2 {
        reopen(3).await.unwrap();
        for (score, expected) in [(10_u64, Some(1)), (20, Some(2)), (30, Some(3)), (40, None)] {
            assert_eq!(
                rpc.query::<_, Option<u64>>(
                    "id_by_score",
                    ic_wire::method_id("id_by_score"),
                    &score
                )
                .await,
                expected
            );
        }
    }
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
