//! Strict opening refuses old/corrupt images and preserves the installed owner.
use super::*;
use ic_testkit::pocket_ic::{ErrorCode, common::rest::BlobCompression};

#[tokio::test]
async fn old_and_invalid_backings_refuse_without_initialization() {
    let mut server = Server::start(
        PreparedServer::check(&canic_qualification::server_directory()).unwrap(),
        Limits {
            startup: Duration::from_secs(30),
            lifetime: Duration::from_secs(120),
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
    let current = children::artifact("root.wasm");
    // Load populated predecessor layouts into an inert module. Only the candidate
    // executes on upgrade, so a trap must come from reopening these bytes.
    let owner_wasm = b"\0asm\x01\0\0\0";
    for (image, expected) in [
        (
            include_bytes!("../../fixtures/root-one-child-history.stable.gz").as_slice(),
            "b5e61eea4a903532d8c16f048ad8091dd4f8d1a557916dd8ce7e5cbdf5a8c0e8",
        ),
        (
            include_bytes!("../../fixtures/root-greeting-records.stable.gz").as_slice(),
            "3f3bf6a3e6e025698fbe7eb0d9c888d70b35a1b694ed138bcc3eff00e27c322a",
        ),
    ] {
        let root = pic.create_canister().await;
        pic.install_canister(root, owner_wasm.to_vec(), vec![], None)
            .await;
        pic.set_stable_memory(root, image.to_vec(), BlobCompression::Gzip)
            .await;
        let stable = pic.get_stable_memory(root).await;
        let hash: String = digest(&stable).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hash, expected);
        let refusal =
            canic_qualification::upgrade_stopped(pic, root, current.clone(), vec![], None)
                .await
                .expect_err("Root must refuse the populated predecessor layout");
        assert!(
            matches!(
                refusal.error_code,
                ErrorCode::CanisterCalledTrap | ErrorCode::CanisterTrapped
            ),
            "{refusal:?}"
        );
        assert_eq!(pic.get_stable_memory(root).await, stable);
        assert_eq!(
            pic.canister_status(root, None).await.unwrap().module_hash,
            Some(digest(owner_wasm).to_vec())
        );
    }

    let fresh = pic.create_canister().await;
    pic.install_canister(fresh, children::artifact("faults.wasm"), vec![], None)
        .await;
    let stable = pic.get_stable_memory(fresh).await;
    assert!(stable.len() <= 512 * 65_536);
    // The actual endpoint encoder fails after both records and the timer changed.
    pic.update_call(
        fresh,
        CanisterId::anonymous(),
        "inject_child_fault",
        canic::method::encode_frame(
            &canic_management_protocol::children::Request {
                slot: canic_management_protocol::children::ChildId::FIRST,
                value: 9_u8,
            },
            canic::method::Frame {
                method: canic_management_protocol::children::INJECT,
                direction: ic_wire::Direction::Request,
            },
            LIMITS,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let input = children::input(
        fresh,
        children::artifact("app.wasm"),
        pic.get_time().await.as_nanos_since_unix_epoch(),
    );
    let store = ChildStore::install(pic, fresh, children::artifact("store.wasm")).await;
    let failed = pic
        .update_call(
            fresh,
            CanisterId::anonymous(),
            "stage_child_creation",
            store
                .frame(
                    application::STAGE_CHILD_CREATION,
                    canic_management_protocol::children::ChildId::FIRST,
                    &input.approval,
                    &input.wasm,
                )
                .await,
        )
        .await
        .unwrap_err();
    assert!(
        failed
            .reject_message
            .contains("management endpoint: Encode(")
    );
    assert_eq!(pic.get_stable_memory(fresh).await, stable);
    assert_eq!(status(pic, fresh).await.phase, Phase::Empty);
    let subnet = pic.get_subnet(fresh).await.unwrap();
    let count = pic.get_subnet_metrics(subnet).await.unwrap().num_canisters;
    pic.advance_time(Duration::from_secs(11)).await;
    settle(pic).await;
    assert_eq!(
        pic.get_subnet_metrics(subnet).await.unwrap().num_canisters,
        count
    );
    canic_qualification::upgrade_stopped(pic, fresh, current.clone(), vec![], None)
        .await
        .unwrap();
    assert_eq!(pic.get_stable_memory(fresh).await, stable);
    assert_eq!(status(pic, fresh).await.phase, Phase::Empty);
    // Give each damaged image its own installed owner and install-instruction budget.
    let mut old = stable.clone();
    let offset = old.windows(4).position(|tag| tag == b"CMET").unwrap();
    old[offset..offset + 4].copy_from_slice(b"CUJG");
    let mut corrupt = stable;
    corrupt[0] ^= 0xff;
    // The storage adapter may detect a damaged row before Canic decodes its record tag.
    for damaged in [old, corrupt, vec![]] {
        let target = pic.create_canister().await;
        pic.install_canister(target, current.clone(), vec![], None)
            .await;
        let count = pic.get_subnet_metrics(subnet).await.unwrap().num_canisters;
        pic.set_stable_memory(target, damaged.clone(), BlobCompression::NoCompression)
            .await;
        let refusal = canic_qualification::upgrade_stopped(
            pic,
            target,
            children::artifact("maintenance.wasm"),
            vec![],
            None,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                refusal.error_code,
                ErrorCode::CanisterCalledTrap | ErrorCode::CanisterTrapped
            ),
            "{refusal:?}"
        );
        pic.advance_time(Duration::from_secs(11)).await;
        settle(pic).await;
        assert_eq!(
            pic.get_subnet_metrics(subnet).await.unwrap().num_canisters,
            count
        );
        assert_eq!(pic.get_stable_memory(target).await, damaged);
        assert_eq!(
            pic.canister_status(target, None).await.unwrap().module_hash,
            Some(digest(&current).to_vec())
        );
    }
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
