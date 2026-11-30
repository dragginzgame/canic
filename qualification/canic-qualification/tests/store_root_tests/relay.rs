//! Store-backed upgrades of two directory-discovered supplier counter services.
use super::*;
use canic::topology::directory::ServiceInstall;

#[tokio::test]
#[ignore = "requires the pinned Relay counter fixture"]
async fn pending_delivery_survives_managed_upgrades() {
    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let dir = artifacts();
    let read = |name: &str| std::fs::read(dir.join("relay").join(name)).unwrap();
    let (root, supplier) =
        readiness_tests::fixture_with_root(pic, std::fs::read(dir.join("root.wasm")).unwrap())
            .await;
    let module = read("relay-counter.wasm");
    let manifest = supplier.publish_named("counter", "1", &module).await;
    let mut successor = module;
    // An empty custom section changes the module hash while keeping the Relay code identical.
    successor.extend_from_slice(b"\0\x07\x06relay2");
    let second = supplier.publish_named("counter", "2", &successor).await;
    pic.set_controllers(supplier.id, Some(root.operator), vec![root.id])
        .await
        .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let source = stored::Stage {
        approval: management::Approval {
            manager: root.id.to_text(),
            module_hash: manifest.hash,
            creation_cycles: management::CREATION_CYCLES,
            execute_at_ns: now + 10_000_000_000,
            expires_at_ns: now + 240_000_000_000,
        },
        reference: stored::Reference {
            upgrade_hooks: false,
            store: supplier.id.to_text(),
            manifest,
        },
    };
    let stage = async |slot, args: Vec<u8>| -> Result<management::Status, management::Refusal> {
        root.update(
            "stage_child_creation",
            canic_management_protocol::application::STAGE_CHILD_CREATION,
            &Request {
                slot,
                value: canic_management_protocol::application::Deployment::<(), _>::Application(
                    management::application::Stage {
                        source: source.clone(),
                        arguments: management::application::Arguments::new(args).unwrap(),
                    },
                ),
            },
            stored::LIMITS,
        )
        .await
    };

    let driver = CanisterId::self_authenticating(b"demo driver");
    let install = async |slot, name: &str| {
        let args = ServiceInstall {
            name: name.into(),
            canister_type: name.into(),
            application: driver.as_slice().to_vec(),
            funding_operator: None,
            hub_operator: None,
        }
        .encode()
        .unwrap();
        stage(slot, args.clone()).await.unwrap();
        pic.advance_time(Duration::from_secs(11)).await;
        settle(pic).await;
        let status = root.observe_creation(slot).await;
        assert_eq!(status.phase, management::Phase::Ready, "{status:?}");
        let id = CanisterId::from_text(status.worker.unwrap()).unwrap();
        assert_eq!(stage(slot, args).await.unwrap().worker, Some(id.to_text()));
        assert_eq!(
            pic.canister_status(id, Some(root.id))
                .await
                .unwrap()
                .settings
                .controllers,
            vec![root.id]
        );
        id
    };
    let method = String::from_utf8(read("method")).unwrap();
    let drive = async |id, request: &str, expected: &str| {
        let reply = pic
            .update_call(id, driver, &method, read(request))
            .await
            .unwrap();
        assert_eq!(reply, read(expected), "{request} on {id}");
    };
    let a = install(ChildId::FIRST, "counter_a").await;
    drive(a, "queue", "unpublished").await;
    let b = install(ChildId::SECOND, "counter_b").await;
    drive(a, "queue", "one").await;
    drive(a, "discard", "one").await;
    drive(b, "consume", "one").await;
    for (slot, child) in [(ChildId::FIRST, a), (ChildId::SECOND, b)] {
        let now = pic.get_time().await.as_nanos_since_unix_epoch();
        let change = stored::Stage {
            approval: upgrade::Approval {
                manager: root.id.to_text(),
                child: child.to_text(),
                previous_module: source.approval.module_hash,
                module_hash: second.hash,
                execute_at_ns: now,
                expires_at_ns: now + 240_000_000_000,
            },
            reference: stored::Reference {
                upgrade_hooks: false,
                store: supplier.id.to_text(),
                manifest: second.clone(),
            },
        };
        root.update::<_, Result<upgrade::Status, management::Refusal>>(
            "stage_child_upgrade",
            management::application::STAGE_CHILD_UPGRADE,
            &Request {
                slot,
                value: management::application::Deployment::<_, ()>::Stored(&change),
            },
            stored::LIMITS,
        )
        .await
        .unwrap();
        settle(pic).await;
        let status = pic.canister_status(child, Some(root.id)).await.unwrap();
        assert_eq!(status.module_hash, Some(second.hash.to_vec()));
        assert_eq!(status.settings.controllers, vec![root.id]);
    }
    drive(a, "retry", "one").await;
    drive(b, "consume", "one").await;
    drive(a, "queue", "two").await;
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
