//! The hub is an independent installed application. Only Root controls the shards.
use super::*;
use canic::sharding::standby::StandbyPoolError;
use canic::sharding::{self, Placement};
use canic_profile_protocol::ProfileError;

type Registration = Result<Placement, ProfileError>;

fn decode_placement(bytes: &[u8]) -> Placement {
    ic_wire::evolution::decode_projected(
        bytes,
        ic_wire::Encoding::Payload,
        sharding::LIMITS,
        |record, context| {
            record
                .extensions
                .visit(context, |_, _| Err(ic_wire::Error::Trailing))?;
            Ok(record.core)
        },
    )
    .unwrap()
}

async fn user(pic: &PocketIc, hub: CanisterId, caller: CanisterId, method: &str) -> Placement {
    let reply = pic.update_call(hub, caller, method, vec![]).await.unwrap();
    decode_placement(&reply)
}

async fn project(
    pic: &PocketIc,
    hub: CanisterId,
    caller: CanisterId,
    method: &str,
    key: u8,
) -> Placement {
    let reply = pic
        .update_call(hub, caller, method, vec![key; 32])
        .await
        .unwrap();
    decode_placement(&reply)
}

#[tokio::test(flavor = "current_thread")]
async fn large_subnet_requires_exact_controller_opt_in() {
    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, _) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let grant = |max_children, allow_large_subnet| stored::SubnetCapacity {
        root: root.id.to_text(),
        max_children,
        allow_large_subnet,
    };
    let large = grant(40_001, true);
    let request = canic::method::encode_frame(
        &large,
        canic::method::Frame {
            method: stored::CONFIGURE_SUBNET_CAPACITY,
            direction: ic_wire::Direction::Request,
        },
        stored::LIMITS,
    )
    .unwrap();
    assert!(
        pic.update_call(
            root.id,
            pic.create_canister().await,
            "configure_subnet_capacity",
            request
        )
        .await
        .is_err()
    );
    for (approval, expected) in [
        (grant(40_000, false), Ok(())),
        (grant(40_001, false), Err(management::Refusal::Binding)),
        (large.clone(), Ok(())),
        (large, Ok(())),
        (grant(40_000, false), Err(management::Refusal::Occupied)),
    ] {
        assert_eq!(
            root.update::<_, Result<(), management::Refusal>>(
                "configure_subnet_capacity",
                stored::CONFIGURE_SUBNET_CAPACITY,
                &approval,
                stored::LIMITS
            )
            .await,
            expected
        );
    }
    check_occupied_placement_endpoints(&root).await;
    pic.upgrade_canister(root.id, wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    assert_eq!(
        root.update::<_, Result<(), management::Refusal>>(
            "configure_subnet_capacity",
            stored::CONFIGURE_SUBNET_CAPACITY,
            &grant(40_000, false),
            stored::LIMITS,
        )
        .await,
        Err(management::Refusal::Occupied)
    );
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

async fn check_occupied_placement_endpoints(root: &Client<'_>) {
    fn frame<T: serde::Serialize>(method: u64, value: &T) -> Vec<u8> {
        canic::method::encode_frame(
            value,
            canic::method::Frame {
                method,
                direction: ic_wire::Direction::Request,
            },
            management::LIMITS,
        )
        .unwrap()
    }
    let pic = root.pic;
    // Malformed input distinguishes admission from decoding without issuing effects.
    for (method, fenced) in [
        ("observe_root_custody", true),
        ("change_store_admission", true),
        ("remove_store_artifact", true),
        ("maintain_store", true),
        ("recover_store_maintenance", true),
        ("observe_child_status", false),
        ("observe_store_maintenance", false),
        ("observe_store", false),
        ("observe_child_deployments", false),
        ("publish_store_artifact", false),
        ("stage_child_creation", false),
        ("reconcile_child_creation", false),
        ("stage_child_upgrade", false),
        ("reconcile_child_upgrade", false),
    ] {
        let reject = pic
            .update_call(root.id, root.operator, method, vec![])
            .await
            .unwrap_err();
        assert!(
            reject.reject_message.contains("management endpoint"),
            "{method}: {reject:?}"
        );
        assert_eq!(
            reject
                .reject_message
                .contains("shard pool custody required"),
            fenced,
            "{method}: {reject:?}"
        );
    }
    let read = management::publication::ObservationRequest::Admission(
        management::publication::InfoRequest {
            store: root.id.to_text(),
            expires_at_ns: 0,
        },
    );
    let denied = pic
        .update_call(
            root.id,
            root.operator,
            "observe_store",
            frame(management::publication::OBSERVATION, &read),
        )
        .await
        .unwrap_err();
    assert!(
        denied
            .reject_message
            .contains("shard pool custody required"),
        "{denied:?}"
    );
    for (name, args) in [
        (
            "child_status",
            frame(
                children::READ_STATUS,
                &children::StatusRequest::Creation(ChildId::FIRST),
            ),
        ),
        (
            "child_status",
            frame(
                children::READ_STATUS,
                &children::StatusRequest::Upgrade(children::Request {
                    slot: ChildId::FIRST,
                    value: None,
                }),
            ),
        ),
        (
            "store_maintenance_status",
            frame(store_maintenance::STATUS, &()),
        ),
    ] {
        pic.query_call(root.id, CanisterId::anonymous(), name, args)
            .await
            .unwrap();
    }
    let status = frame(
        children::READ_STATUS,
        &children::StatusRequest::Creation(ChildId::FIRST),
    );
    let outsider = CanisterId::anonymous();
    let public = pic
        .query_call(root.id, outsider, "child_status", status.clone())
        .await
        .unwrap();
    let replicated = root.observe_creation(ChildId::FIRST).await;
    let children::ObservedStatus::Creation(public) = canic::method::decode_frame(
        &public,
        canic::method::Frame {
            method: children::READ_STATUS,
            direction: ic_wire::Direction::Response,
        },
        management::LIMITS,
    )
    .unwrap() else {
        panic!("expected creation status")
    };
    assert_eq!(public, replicated);
    let status = frame(
        children::OBSERVE_STATUS,
        &children::ObserveStatus::Creation(ChildId::FIRST),
    );
    let denied = pic
        .update_call(root.id, outsider, "observe_child_status", status)
        .await
        .unwrap_err();
    assert!(
        denied.reject_message.contains("controller required"),
        "{denied:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn signup_retains_the_first_shard_across_reply_loss_growth_and_hub_upgrade() {
    exercise_pool(None, None).await;
    if let Some(old) = std::env::var_os("CANIC_PREDECESSOR_SHARD_ROOT_WASM") {
        exercise_pool(None, Some(PathBuf::from(old))).await;
    }
    if let Some(wasm) = std::env::var_os("TOKO_USER_SHARD_WASM") {
        exercise_pool(Some(PathBuf::from(wasm)), None).await;
    }
}

async fn exercise_pool(toko_wasm: Option<PathBuf>, inline: Option<PathBuf>) {
    let (_, binary) = support::inputs();
    let (mut server, mut owner) = support::instance_with(
        &binary,
        ic_testkit::pocket_ic::PocketIcBuilder::new()
            .with_nns_subnet()
            .with_application_subnet(),
    )
    .await;
    let gateway = owner.client_mut().make_live(None).await;
    // Advance replica time explicitly once the fleet has its gateway address.
    owner.client_mut().stop_live().await;
    let pic = owner.client();
    let root_wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let initial = inline
        .as_ref()
        .map_or_else(|| root_wasm.clone(), |old| std::fs::read(old).unwrap());
    let (root, supplier) = readiness_tests::fixture_with_root(pic, initial).await;
    let hub = pic
        .create_canister_with_settings(Some(root.operator), None)
        .await;
    let hub_wasm = std::fs::read(artifacts().join("hub.wasm")).unwrap();
    pic.install_canister(
        hub,
        hub_wasm.clone(),
        crate::store_root_tests::hub_args(&root),
        Some(root.operator),
    )
    .await;
    let shard = std::fs::read(
        toko_wasm
            .clone()
            .unwrap_or_else(|| artifacts().join("pool-db.wasm")),
    )
    .unwrap();
    let manifest = supplier
        .publish_named("user_shard", "shard-v1", &shard)
        .await;
    let project_wasm = std::fs::read(artifacts().join("pool-db.wasm")).unwrap();
    let project_release = supplier
        .publish_named("project", "project-v1", &project_wasm)
        .await;
    pic.set_controllers(supplier.id, Some(root.operator), vec![root.id])
        .await
        .unwrap();
    let fixture = if toko_wasm.is_some() { "toko" } else { "db" };
    let demo = artifacts().join(format!(
        "local-{fixture}-fleet-{}-{}",
        std::process::id(),
        pic.get_time().await.as_nanos_since_unix_epoch()
    ));
    std::fs::create_dir(&demo).unwrap();
    let config = demo.join("canic.toml");
    std::fs::write(demo.join("project.wasm"), project_wasm).unwrap();
    let mut init = Vec::new();
    if toko_wasm.is_some() {
        // Toko's fresh installation nonce precedes the captured hub principal.
        init.extend_from_slice(&[7; 16]);
    }
    init.extend_from_slice(hub.as_slice());
    std::fs::write(demo.join("shard-init.bin"), &init).unwrap();
    std::fs::write(demo.join("user_shard.wasm"), &shard).unwrap();
    std::fs::write(
        &config,
        format!(
            r#"
[apps.toko.canisters.user_hub]
[apps.toko.canisters.user_shard]
parent="user_hub"
wasm="user_shard.wasm"
[apps.toko.fleets.demo]
network={{kind="Local",url="{gateway}",root_key="{}",root_subnet="{}",routing_canister="{}"}}
[apps.toko.fleets.demo.canisters]
root={{id="{}"}}
wasm_store={{id="{}"}}
user_hub={{id="{}"}}
[[apps.toko.fleets.demo.shard_pools]]
component="user_shard"
release={{name="user_shard",version="shard-v1"}}
install_args="shard-init.bin"
root="root"
creation_budget={}
expires_at_ns={}
"#,
            pic.root_key()
                .await
                .unwrap()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            pic.topology().await.get_nns().unwrap(),
            root.id,
            root.id,
            supplier.id,
            hub,
            6 * management::CREATION_CYCLES,
            pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000
        ),
    )
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let grants = || {
        let fleet = canic_host::load_declarations(&config)
            .unwrap()
            .select(None, None)
            .unwrap();
        let (plan, _) = canic_host::PlacementPlan::from_bindings(
            &config,
            &fleet,
            &root.operator.to_text(),
            None,
            now,
            |_, _| {},
        )
        .unwrap();
        serde_json::to_value(plan).unwrap()
    };
    let result = grants();
    let bytes: Vec<u8> = serde_json::from_value(result["shards"][0]["request"].clone()).unwrap();
    let frame = |direction| canic::method::Frame {
        method: stored::APPROVE_CHILD_CREATION,
        direction,
    };
    let stored::ChildCreationGrant::Shared(approval) =
        canic::method::decode_frame(&bytes, frame(ic_wire::Direction::Request), stored::LIMITS)
            .unwrap()
    else {
        panic!("expected shared creation grant")
    };
    assert_eq!(
        result["shards"][0]["approval"],
        serde_json::to_value(&approval).unwrap()
    );
    assert_eq!(approval.reference.manifest, manifest);
    assert_eq!(approval.arguments.as_slice(), &init);
    // The predecessor approved a count as part of the paid creation grant.
    // Keep the original field order and Wire domain for this cutover witness.
    #[derive(serde::Serialize)]
    enum CappedGrant<'a> {
        Shared(
            (
                &'a management::application::Arguments,
                &'a str,
                &'a str,
                &'a str,
                u8,
                u64,
                u64,
                &'a stored::Reference,
            ),
        ),
    }
    let predecessor_domain = ic_wire::method_id("canic.root.approve_child_creation_lifecycle.v1");
    let capped = CappedGrant::Shared((
        &approval.arguments,
        &approval.root,
        &approval.pool,
        &approval.hub,
        2,
        approval.creation_budget,
        approval.expires_at_ns,
        &approval.reference,
    ));
    let old_request = canic::method::encode_frame(
        &capped,
        canic::method::Frame {
            method: predecessor_domain,
            direction: ic_wire::Direction::Request,
        },
        stored::LIMITS,
    )
    .unwrap();
    let old_call = async || {
        pic.update_call(
            root.id,
            root.operator,
            "approve_child_creation",
            old_request.clone(),
        )
        .await
    };
    if inline.is_some() {
        let reply = old_call().await.unwrap();
        let old_result = canic::method::decode_frame::<Result<(), management::Refusal>>(
            &reply,
            canic::method::Frame {
                method: predecessor_domain,
                direction: ic_wire::Direction::Response,
            },
            stored::LIMITS,
        )
        .unwrap();
        old_result.unwrap();
        let retained = pic.get_stable_memory(root.id).await;
        let refusal = canic_qualification::upgrade_stopped(
            pic,
            root.id,
            root_wasm,
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap_err();
        assert!(refusal.reject_message.contains("trapped"), "{refusal:?}");
        assert!(pic.get_stable_memory(root.id).await == retained);
        // The failed upgrade left the predecessor and its retained grant intact.
        assert_eq!(old_call().await.unwrap(), reply);
        assert_eq!(
            owner.close(Duration::from_secs(10)).await,
            ic_testkit::server::Deletion::Attempted
        );
        assert!(server.stop().unwrap().process.cleanup.is_empty());
        return;
    }
    assert!(old_call().await.is_err());
    let reply = pic
        .update_call(root.id, root.operator, "approve_child_creation", bytes)
        .await
        .unwrap();
    let configured: Result<(), management::Refusal> =
        canic::method::decode_frame(&reply, frame(ic_wire::Direction::Response), stored::LIMITS)
            .unwrap();
    configured.unwrap();
    super::open_pool(&root, hub, "user_shard").await.unwrap();
    let mut changed = approval.clone();
    changed.arguments =
        management::application::Arguments::new(root.operator.as_slice().to_vec()).unwrap();
    assert_eq!(
        configure(&root, &changed).await,
        Err(management::Refusal::Occupied)
    );
    let alice = CanisterId::self_authenticating(b"alice");
    let bob = CanisterId::self_authenticating(b"bob");
    let eve = CanisterId::self_authenticating(b"eve");
    assert_eq!(user(pic, hub, alice, "lookup").await, Placement::Unknown);
    let first = pic.submit_call(hub, alice, "signup", vec![]).await.unwrap();
    let second = pic.submit_call(hub, alice, "signup", vec![]).await.unwrap();
    let reply = pic.await_call(second).await.unwrap();
    let duplicate: Placement = decode_placement(&reply);
    let allocation = match duplicate {
        Placement::Pending(a) | Placement::Assigned(a, _) => a,
        other => panic!("{other:?}"),
    };
    // Lose the first reply at the caller. The original request is never reissued to management.
    let _lost = first;
    settle(pic).await;
    let original = user(pic, hub, alice, "signup").await;
    let Placement::Assigned(a, first_pid) = &original else {
        panic!("{original:?}")
    };
    assert_eq!(*a, allocation);
    // The same hub code, Root address, operator and account key confer no pool authority.
    let unrelated = pic
        .create_canister_with_settings(Some(root.operator), None)
        .await;
    pic.install_canister(
        unrelated,
        hub_wasm.clone(),
        crate::store_root_tests::hub_args(&root),
        Some(root.operator),
    )
    .await;
    super::open_pool(&root, unrelated, "user_shard")
        .await
        .unwrap();
    let retained = pic.get_stable_memory(root.id).await;
    assert_eq!(
        user(pic, unrelated, alice, "lookup").await,
        Placement::Unknown
    );
    {
        let method = "signup";
        let refusal = pic
            .update_call(unrelated, alice, method, vec![])
            .await
            .unwrap_err();
        assert!(
            refusal
                .reject_message
                .contains("shard capacity reply unavailable"),
            "{refusal:?}"
        );
    }
    assert!(pic.get_stable_memory(root.id).await == retained);
    assert_eq!(user(pic, hub, alice, "lookup").await, original);
    let slot = ChildId::placement(a.slot as usize).unwrap();
    let journal: management::Status = root.observe_creation(slot).await;
    let exact = management::application::Stage {
        source: stored::Stage {
            approval: journal.approval.clone().unwrap(),
            reference: approval.reference.clone(),
        },
        arguments: approval.arguments.clone(),
    };
    assert_eq!(
        a.generation,
        exact.pin(management::application::STAGE, slot).operation
    );
    let recovered: management::Status = root
        .update(
            "reconcile_child_creation",
            canic_management_protocol::application::RECONCILE_CHILD_CREATION,
            &children::AllocationRequest {
                slot,
                value: canic_management_protocol::application::Deployment::<(), _>::Application(
                    exact,
                ),
            },
            stored::LIMITS,
        )
        .await;
    assert_eq!(recovered, journal);
    super::close_shard(&root, hub, first_pid.parse().unwrap()).await;
    super::raise_limit(
        &root,
        hub,
        "user_shard",
        canic::sharding::PoolLimit::Shards(2),
    )
    .await
    .unwrap();
    let _discarded = pic.submit_call(hub, alice, "signup", vec![]).await.unwrap();
    assert!(matches!(
        user(pic, hub, bob, "signup").await,
        Placement::Pending(_)
    ));
    settle(pic).await;
    let Placement::Assigned(b, second_pid) = user(pic, hub, bob, "signup").await else {
        panic!("second shard")
    };
    assert_ne!(b.slot, a.slot);
    assert_ne!(b.generation, a.generation);
    assert_ne!(first_pid, &second_pid);
    super::close_shard(&root, hub, second_pid.parse().unwrap()).await;
    for pid in [first_pid, &second_pid] {
        let id = CanisterId::from_text(pid).unwrap();
        if toko_wasm.is_some() {
            let refusal = pic
                .update_call(id, root.operator, "provision_user", vec![])
                .await
                .unwrap_err();
            assert!(
                refusal.reject_message.contains("unauthorized hub"),
                "{refusal:?}"
            );
        } else {
            check_db_owner(pic, id, hub, root.operator).await;
        }
        assert_eq!(
            pic.canister_status(CanisterId::from_text(pid).unwrap(), Some(root.id))
                .await
                .unwrap()
                .settings
                .controllers,
            [root.id]
        );
    }
    assert_eq!(user(pic, hub, eve, "signup").await, Placement::Full);
    assert_eq!(user(pic, hub, eve, "lookup").await, Placement::Unknown);
    for (id, wasm) in [(hub, hub_wasm.clone()), (root.id, root_wasm.clone())] {
        canic_qualification::upgrade_stopped(pic, id, wasm, vec![], Some(root.operator))
            .await
            .unwrap();
    }
    assert_eq!(user(pic, hub, alice, "signup").await, original);
    assert_eq!(user(pic, hub, alice, "lookup").await, original);
    assert_eq!(user(pic, hub, eve, "signup").await, Placement::Full);
    let projects = instance_grant(
        root.id,
        unrelated,
        stored::Reference {
            upgrade_hooks: false,
            store: supplier.id.to_text(),
            manifest: project_release,
        },
        approval.expires_at_ns,
    );
    std::fs::write(demo.join("project-init.bin"), [8; 16]).unwrap();
    let original_config = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            r#"{original_config}
[apps.toko.canisters.project_hub]
[apps.toko.canisters.project]
type = "project"
parent = "project_hub"
wasm = "project.wasm"
[apps.toko.fleets.demo.canisters.project_hub]
id = "{unrelated}"
[apps.toko.fleets.demo.registry]
component = "project"
root = "root"
release = {{ name = "project", version = "project-v1" }}
install_args = "project-init.bin"
max_instances = 2
creation_budget = {}
expires_at_ns = {}
"#,
            projects.creation_budget, projects.expires_at_ns
        ),
    )
    .unwrap();
    let both = grants();
    assert_eq!(both["shards"], result["shards"]);
    assert_eq!(both["routes"], result["routes"]);
    assert_eq!(
        both["instances"]["approval"],
        serde_json::to_value(&projects).unwrap()
    );
    let combined_config = std::fs::read_to_string(&config).unwrap();
    let mut instance_only: toml::Table = toml::from_str(&combined_config).unwrap();
    instance_only["apps"]["toko"]["fleets"]["demo"]
        .as_table_mut()
        .unwrap()
        .remove("shard_pools")
        .unwrap();
    std::fs::write(&config, toml::to_string(&instance_only).unwrap()).unwrap();
    let single: serde_json::Value = grants();
    assert_eq!(single["instances"], both["instances"]);
    assert!(single.get("shards").is_none());
    std::fs::write(&config, combined_config).unwrap();
    let source: Vec<u8> = serde_json::from_value(both["instances"]["request"].clone()).unwrap();
    assert!(
        pic.update_call(root.id, alice, "approve_child_creation", source.clone())
            .await
            .is_err()
    );
    assert_eq!(
        configure_project(
            &root,
            &stored::InstancePool {
                hub: approval.hub.clone(),
                ..projects.clone()
            }
        )
        .await,
        Err(management::Refusal::Binding)
    );
    assert_eq!(
        configure_project(
            &root,
            &stored::InstancePool {
                arguments: management::application::Arguments::new(vec![]).unwrap(),
                ..projects.clone()
            }
        )
        .await,
        Err(management::Refusal::Binding)
    );
    assert_eq!(
        configure_project(
            &root,
            &stored::InstancePool {
                creation_budget: management::MAX_CREATION_BUDGET + 1,
                ..projects.clone()
            }
        )
        .await,
        Err(management::Refusal::Binding)
    );
    let configured = pic
        .update_call(root.id, root.operator, "approve_child_creation", source)
        .await
        .unwrap();
    canic::method::decode_frame::<Result<(), management::Refusal>>(
        &configured,
        canic::method::Frame {
            method: stored::APPROVE_CHILD_CREATION,
            direction: ic_wire::Direction::Response,
        },
        stored::LIMITS,
    )
    .unwrap()
    .unwrap();
    for method in ["project", "lookup_project"] {
        let refusal = pic
            .update_call(hub, alice, method, vec![1; 32])
            .await
            .unwrap_err();
        assert!(
            refusal.reject_message.contains(if method == "project" {
                "hub: Refused(Unauthorized)"
            } else {
                "hub: Call(Rejected("
            }),
            "{method}: {refusal:?}"
        );
    }
    assert_eq!(
        project(pic, unrelated, alice, "lookup_project", 1).await,
        Placement::Unknown
    );
    let lost = pic
        .submit_call(unrelated, alice, "project", vec![1; 32])
        .await
        .unwrap();
    let duplicate = project(pic, unrelated, alice, "project", 1).await;
    let (Placement::Pending(allocation) | Placement::Assigned(allocation, _)) = duplicate else {
        panic!("{duplicate:?}")
    };
    let _lost = lost;
    let second = project(pic, unrelated, alice, "project", 2).await;
    assert!(matches!(
        second,
        Placement::Pending(_) | Placement::Assigned(..)
    ));
    settle(pic).await;
    let project_a = project(pic, unrelated, alice, "lookup_project", 1).await;
    let project_b = project(pic, unrelated, alice, "lookup_project", 2).await;
    // Completed projects must stay resolvable on a reopened registry with its creator offline.
    pic.stop_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    canic_qualification::upgrade_stopped(
        pic,
        unrelated,
        hub_wasm.clone(),
        vec![],
        Some(root.operator),
    )
    .await
    .unwrap();
    assert_eq!(
        project(pic, unrelated, alice, "lookup_project", 1).await,
        project_a
    );
    assert_eq!(
        project(pic, unrelated, alice, "project", 2).await,
        project_b
    );
    pic.start_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    let Placement::Assigned(a, pid_a) = &project_a else {
        panic!("{project_a:?}")
    };
    let Placement::Assigned(b, pid_b) = &project_b else {
        panic!("{project_b:?}")
    };
    assert_eq!(a, &allocation);
    assert_ne!(a, b);
    assert_ne!(pid_a, pid_b);
    for id in [pid_a, pid_b] {
        check_db_owner(pic, id.parse().unwrap(), unrelated, root.operator).await;
    }
    assert_eq!(
        project(pic, unrelated, alice, "project", 3).await,
        Placement::Full
    );
    canic_qualification::upgrade_stopped(
        pic,
        root.id,
        root_wasm.clone(),
        vec![],
        Some(root.operator),
    )
    .await
    .unwrap();
    configure_project(&root, &projects).await.unwrap();
    assert_eq!(
        project(pic, unrelated, alice, "project", 1).await,
        project_a
    );
    assert_eq!(
        project(pic, unrelated, alice, "lookup_project", 2).await,
        project_b
    );
    assert_eq!(
        configure_project(
            &root,
            &stored::InstancePool {
                creation_budget: 0,
                ..projects.clone()
            }
        )
        .await,
        Err(management::Refusal::Occupied)
    );
    configure(&root, &approval).await.unwrap();
    assert_eq!(user(pic, hub, alice, "lookup").await, original);
    assert!(
        pic.update_call(unrelated, alice, "signup", vec![])
            .await
            .is_err()
    );
    // The two old grants have spare funding but cannot grow until the controller approves a count change.
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace(
            "[apps.toko.fleets.demo]",
            "[apps.toko.fleets.demo]\nsubnet_child_limit = 9",
        )
        .replace("max_instances = 2", "max_instances = 6\nincrease_from=2");
    std::fs::write(&config, text).unwrap();
    let expanded: serde_json::Value = grants();
    let cap: stored::SubnetCapacity =
        serde_json::from_value(expanded["capacity"]["approval"].clone()).unwrap();
    assert_eq!(cap.max_children, 9);
    let changes = expanded["increases"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    super::raise_limit(
        &root,
        hub,
        "user_shard",
        canic::sharding::PoolLimit::Shards(6),
    )
    .await
    .unwrap();
    let old_request = |name| canic::method::Frame {
        method: ic_wire::method_id(name),
        direction: ic_wire::Direction::Request,
    };
    for (endpoint, bytes) in [
        (
            "configure_subnet_capacity",
            canic::method::encode_frame(
                &cap,
                old_request("canic.placement.configure_capacity.v1"),
                stored::LIMITS,
            )
            .unwrap(),
        ),
        (
            "increase_pool_limit",
            canic::method::encode_frame(
                &stored::IncreasePoolLimit::Instances(projects.clone(), 6),
                old_request("canic.placement.increase_pool.v1"),
                stored::LIMITS,
            )
            .unwrap(),
        ),
    ] {
        assert!(
            pic.update_call(root.id, root.operator, endpoint, bytes)
                .await
                .is_err()
        );
    }
    for (item, endpoint, method) in std::iter::once((
        &expanded["capacity"],
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
    ))
    .chain(
        changes
            .iter()
            .map(|item| (item, "increase_pool_limit", stored::INCREASE_POOL_LIMIT)),
    ) {
        let req: Vec<u8> = serde_json::from_value(item["request"].clone()).unwrap();
        assert!(
            pic.update_call(root.id, alice, endpoint, req.clone())
                .await
                .is_err()
        );
        for _ in 0..2 {
            let bytes = pic
                .update_call(root.id, root.operator, endpoint, req.clone())
                .await
                .unwrap();
            canic::method::decode_frame::<Result<(), management::Refusal>>(
                &bytes,
                canic::method::Frame {
                    method,
                    direction: ic_wire::Direction::Response,
                },
                stored::LIMITS,
            )
            .unwrap()
            .unwrap();
        }
    }
    for forged in [
        stored::InstancePool {
            creation_budget: projects.creation_budget + 1,
            ..projects.clone()
        },
        stored::InstancePool {
            expires_at_ns: projects.expires_at_ns + 1,
            ..projects.clone()
        },
    ] {
        let result: Result<(), management::Refusal> = root
            .update(
                "increase_pool_limit",
                stored::INCREASE_POOL_LIMIT,
                &stored::IncreasePoolLimit::Instances(forged, 6),
                stored::LIMITS,
            )
            .await;
        assert_eq!(result, Err(management::Refusal::Binding));
    }
    let stale: Result<(), management::Refusal> = root
        .update(
            "increase_pool_limit",
            stored::INCREASE_POOL_LIMIT,
            &stored::IncreasePoolLimit::Instances(projects.clone(), 7),
            stored::LIMITS,
        )
        .await;
    assert_eq!(stale, Err(management::Refusal::Occupied));
    for change in [stored::IncreasePoolLimit::Instances(
        projects.clone(),
        stored::MAX_INSTANCES + 1,
    )] {
        let result: Result<(), management::Refusal> = root
            .update(
                "increase_pool_limit",
                stored::INCREASE_POOL_LIMIT,
                &change,
                stored::LIMITS,
            )
            .await;
        assert_eq!(result, Err(management::Refusal::Binding));
    }
    pic.add_cycles(root.id, 12_000_000_000_000).await;
    assert!(matches!(
        user(pic, hub, eve, "signup").await,
        Placement::Pending(_)
    ));
    assert!(matches!(
        project(pic, unrelated, alice, "project", 3).await,
        Placement::Pending(_)
    ));
    settle(pic).await;
    let third_shard = user(pic, hub, eve, "signup").await;
    let third_project = project(pic, unrelated, alice, "lookup_project", 3).await;
    assert!(matches!(third_shard, Placement::Assigned(..)));
    assert!(matches!(third_project, Placement::Assigned(..)));
    assert!(matches!(
        project(pic, unrelated, alice, "project", 4).await,
        Placement::Pending(_)
    ));
    settle(pic).await;

    assert!(matches!(
        project(pic, unrelated, alice, "project", 5).await,
        Placement::Pending(_)
    ));
    settle(pic).await;
    // Two hubs contend for the ninth slot. Drop both responses and resolve by their original keys.
    super::close_shard(
        &root,
        hub,
        third_shard.assigned_target().unwrap().unwrap().1,
    )
    .await;
    let fourth_user = CanisterId::self_authenticating(b"fourth");
    let _shard_call = pic
        .submit_call(hub, fourth_user, "signup", vec![])
        .await
        .unwrap();
    let _project_call = pic
        .submit_call(unrelated, alice, "project", vec![6; 32])
        .await
        .unwrap();
    settle(pic).await;
    canic_qualification::upgrade_stopped(pic, root.id, root_wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    let shard = user(pic, hub, fourth_user, "signup").await;
    let project_retry = project(pic, unrelated, alice, "project", 6).await;
    assert!(
        matches!(
            (&shard, &project_retry),
            (Placement::Assigned(..), Placement::Full)
                | (Placement::GrowthRefused, Placement::Assigned(..))
        ),
        "{shard:?} / {project_retry:?}"
    );
    assert_eq!(user(pic, hub, eve, "lookup").await, third_shard);
    assert_eq!(
        project(pic, unrelated, alice, "lookup_project", 3).await,
        third_project
    );
    assert_eq!(user(pic, hub, alice, "lookup").await, original);
    assert_eq!(
        project(pic, unrelated, alice, "lookup_project", 1).await,
        project_a
    );
    configure(&root, &approval).await.unwrap();
    configure_project(&root, &projects).await.unwrap();
    if let Some(path) = std::env::var_os("CANIC_PREDECESSOR_SHARD_ROOT_WASM") {
        pic.advance_time(Duration::from_secs(600)).await;
        pic.tick().await;
        let refusal = canic_qualification::upgrade_stopped(
            pic,
            root.id,
            std::fs::read(path).unwrap(),
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap_err();
        assert!(refusal.reject_message.contains("trapped"), "{refusal:?}");
        configure_project(&root, &projects).await.unwrap();
    }

    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

async fn check_db_owner(pic: &PocketIc, id: CanisterId, hub: CanisterId, operator: CanisterId) {
    // The installed DB witness only exposes its admission for the owner passed at init.
    use canic::db::inspection;
    let frame = |direction| canic::method::Frame {
        method: inspection::INSPECT,
        direction,
    };
    let request =
        canic::method::encode_frame(&(), frame(ic_wire::Direction::Request), inspection::LIMITS)
            .unwrap();
    let bytes = pic
        .query_call(id, hub, "canic_db_inspect", request.clone())
        .await
        .unwrap();
    let reply: inspection::Response = canic::method::decode_frame(
        &bytes,
        frame(ic_wire::Direction::Response),
        inspection::LIMITS,
    )
    .unwrap();
    assert!(matches!(
        reply.admission,
        inspection::Admission::Readable { .. }
    ));
    assert!(
        pic.query_call(id, operator, "canic_db_inspect", request)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn exhausted_creation_authority_never_claims_a_key_or_creates_a_shard() {
    use canic::method::Contract;
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (root, store) = readiness_tests::fixture_with_root(
        pic,
        std::fs::read(artifacts().join("root.wasm")).unwrap(),
    )
    .await;
    let hub = pic.create_canister().await;
    pic.install_canister(
        hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        crate::store_root_tests::hub_args(&root),
        None,
    )
    .await;
    super::open_pool(&root, hub, "user_shard").await.unwrap();
    let manifest = store.publish_bytes("one", b"\0asm\x01\0\0\0").await;
    let approval = stored::ShardPool {
        arguments: management::application::Arguments::new(vec![]).unwrap(),
        root: root.id.to_text(),
        hub: hub.to_text(),
        pool: "user_shard".into(),

        creation_budget: 0,
        expires_at_ns: pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000,
        reference: stored::Reference {
            upgrade_hooks: false,
            store: store.id.to_text(),
            manifest,
        },
    };
    let caller = CanisterId::self_authenticating(b"user");
    let encoded = canic::method::encode_frame(
        &stored::ChildCreationGrant::Shared(approval.clone()),
        canic::method::Frame {
            method: stored::APPROVE_CHILD_CREATION,
            direction: ic_wire::Direction::Request,
        },
        stored::LIMITS,
    )
    .unwrap();
    assert!(
        pic.update_call(root.id, caller, "approve_child_creation", encoded)
            .await
            .is_err()
    );
    let project_hub = pic.create_canister().await;
    pic.install_canister(
        project_hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        crate::store_root_tests::hub_args(&root),
        None,
    )
    .await;
    let mut projects = instance_grant(
        root.id,
        project_hub,
        approval.reference.clone(),
        approval.expires_at_ns,
    );
    projects.creation_budget = 0;
    configure_project(&root, &projects).await.unwrap();
    assert_eq!(
        project(pic, project_hub, caller, "project", 1).await,
        Placement::GrowthRefused
    );
    assert_eq!(
        project(pic, project_hub, caller, "lookup_project", 1).await,
        Placement::Unknown
    );
    assert_eq!(
        configure(
            &root,
            &stored::ShardPool {
                hub: project_hub.to_text(),
                ..approval.clone()
            }
        )
        .await,
        Err(management::Refusal::Binding)
    );
    assert_eq!(
        super::raise_limit(
            &root,
            hub,
            "user_shard",
            canic::sharding::PoolLimit::Shards(stored::MAX_SHARDS + 1)
        )
        .await,
        Err(canic::sharding::ShardError::InvalidPolicy)
    );
    configure(&root, &approval).await.unwrap();
    // A large backstop alone cannot authorize spending on either pool.
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            allow_large_subnet: false,
            root: root.id.to_text(),
            max_children: 20_010,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    assert_eq!(
        user(pic, hub, caller, "signup").await,
        Placement::GrowthRefused
    );
    assert_eq!(user(pic, hub, caller, "lookup").await, Placement::Unknown);
    let spare = root
        .update::<_, Result<canic::sharding::standby::Asset, StandbyPoolError>>(
            canic::sharding::standby::RefillStandby::NAME,
            canic::sharding::standby::RefillStandby::ID,
            &canic::sharding::standby::Refill {
                root: root.id.as_slice().try_into().unwrap(),
                sequence: 0,
                cycles: management::CREATION_CYCLES,
                expires_at_ns: approval.expires_at_ns,
            },
            canic::sharding::standby::RefillStandby::REPLY,
        )
        .await
        .unwrap();
    assert!(matches!(spare, canic::sharding::standby::Asset::Empty(_)));
    assert_eq!(
        user(pic, hub, caller, "signup").await,
        Placement::GrowthRefused
    );
    assert_eq!(user(pic, hub, caller, "lookup").await, Placement::Unknown);

    assert_eq!(
        configure(
            &root,
            &stored::ShardPool {
                creation_budget: 2 * management::CREATION_CYCLES,
                ..approval
            }
        )
        .await,
        Err(management::Refusal::Occupied)
    );
    for slot in [ChildId::FIRST, ChildId::SECOND] {
        let journal: management::Status = root.observe_creation(slot).await;
        assert_eq!(journal.phase, management::Phase::Empty);
        assert_eq!(journal.attempts, [0; 3]);
    }
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

async fn configure(root: &Client<'_>, a: &stored::ShardPool) -> Result<(), management::Refusal> {
    root.update(
        "approve_child_creation",
        stored::APPROVE_CHILD_CREATION,
        &stored::ChildCreationGrant::Shared(a.clone()),
        stored::LIMITS,
    )
    .await
}

fn instance_grant(
    root: CanisterId,
    hub: CanisterId,
    reference: stored::Reference,
    expires_at_ns: u64,
) -> stored::InstancePool {
    stored::InstancePool {
        root: root.to_text(),
        hub: hub.to_text(),
        component: "project".into(),
        reference,
        arguments: management::application::Arguments::new(
            canic::topology::Install {
                canister_type: "project".into(),
                root: root.to_text().parse().unwrap(),
                parent: hub.to_text().parse().unwrap(),
                application: vec![8; 16],
            }
            .encode()
            .unwrap(),
        )
        .unwrap(),
        max_instances: 2,
        creation_budget: 6 * management::CREATION_CYCLES,
        expires_at_ns,
    }
}

async fn configure_project(
    root: &Client<'_>,
    grant: &stored::InstancePool,
) -> Result<(), management::Refusal> {
    root.update(
        "approve_child_creation",
        stored::APPROVE_CHILD_CREATION,
        &stored::ChildCreationGrant::Dedicated(grant.clone()),
        stored::LIMITS,
    )
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn lost_create_result_keeps_the_original_claim_and_blocks_another_creation() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root-faults.wasm")).unwrap();
    let (root, supplier) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let hub = pic.create_canister().await;
    pic.install_canister(
        hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        crate::store_root_tests::hub_args(&root),
        None,
    )
    .await;
    super::open_pool(&root, hub, "user_shard").await.unwrap();
    let manifest = supplier
        .publish_bytes(
            "shards",
            &std::fs::read(artifacts().join("app.wasm")).unwrap(),
        )
        .await;
    pic.set_controllers(supplier.id, Some(root.operator), vec![root.id])
        .await
        .unwrap();
    for slot in ChildId::SHARDS {
        root.update::<_, ()>(
            "inject_child_fault",
            children::INJECT,
            &children::AllocationRequest { slot, value: 2_u8 },
            management::LIMITS,
        )
        .await;
    }
    let ceiling = stored::SubnetCapacity {
        allow_large_subnet: false,
        root: root.id.to_text(),
        max_children: 2,
    };
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &ceiling,
        stored::LIMITS,
    )
    .await
    .unwrap();
    let grant = stored::ShardPool {
        arguments: management::application::Arguments::new(vec![]).unwrap(),
        root: root.id.to_text(),
        hub: hub.to_text(),
        pool: "user_shard".into(),

        creation_budget: 2 * management::CREATION_CYCLES,
        expires_at_ns: pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000,
        reference: stored::Reference {
            upgrade_hooks: false,
            store: supplier.id.to_text(),
            manifest,
        },
    };
    configure(&root, &grant).await.unwrap();
    let alice = CanisterId::self_authenticating(b"alice");
    let bob = CanisterId::self_authenticating(b"bob");
    let Placement::Pending(original) = user(pic, hub, alice, "signup").await else {
        panic!("expected reservation")
    };
    settle(pic).await;
    canic_qualification::upgrade_stopped(pic, root.id, wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    assert_eq!(
        user(pic, hub, alice, "signup").await,
        Placement::Pending(original.clone())
    );
    assert_eq!(
        user(pic, hub, bob, "signup").await,
        Placement::Pending(original.clone())
    );
    {
        let slot = ChildId::placement(original.slot as usize).unwrap();
        let journal: management::Status = root.observe_creation(slot).await;

        assert_eq!(journal.phase, management::Phase::CreateIssued);
        assert_eq!(journal.attempts, [1, 0, 0]);
        assert!(journal.worker.is_none());
        let input = stored::Stage {
            approval: journal.approval.clone().unwrap(),
            reference: grant.reference.clone(),
        };
        let observed: management::Status = root
            .update(
                "reconcile_child_creation",
                canic_management_protocol::application::RECONCILE_CHILD_CREATION,
                &children::AllocationRequest {
                    slot,
                    value: canic_management_protocol::application::Deployment::<_, ()>::Stored(
                        input,
                    ),
                },
                stored::LIMITS,
            )
            .await;
        assert_eq!(observed, journal);
    }
    assert_eq!(user(pic, hub, bob, "lookup").await, Placement::Unknown);
    // The unknown shard creation still consumes one of this subnet's two slots.
    let peer = pic.create_canister().await;
    pic.install_canister(
        peer,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        crate::store_root_tests::hub_args(&root),
        None,
    )
    .await;
    configure_project(
        &root,
        &instance_grant(root.id, peer, grant.reference.clone(), grant.expires_at_ns),
    )
    .await
    .unwrap();
    assert!(matches!(
        project(pic, peer, bob, "project", 1).await,
        Placement::Pending(_)
    ));
    assert_eq!(project(pic, peer, bob, "project", 2).await, Placement::Full);
    assert_eq!(
        project(pic, peer, bob, "lookup_project", 2).await,
        Placement::Unknown
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn full_fleet_upgrades_a_store_backed_service_with_child_only_evidence() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (root, supplier, mut input, second) = fixture_with_module(pic, "root.wasm").await;
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            allow_large_subnet: false,
            root: root.id.to_text(),
            max_children: 1,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    input.approval.execute_at_ns = now;
    stage(&root, &input).await.unwrap();
    settle(pic).await;
    let evidence = async || {
        root.update::<_, management::application::Custody>(
            "observe_child_deployments",
            management::application::CHILD_EVIDENCE,
            &None::<canic_management_protocol::application::DeploymentSelector>,
            management::application::LIMITS,
        )
        .await
    };
    let prior = super::project(evidence().await).current.stored;
    let creation = &prior.children[0].creation;
    assert_eq!(creation.phase, management::Phase::Ready);
    let child = creation.worker.clone().unwrap();
    let change = stored::Stage {
        approval: upgrade::Approval {
            manager: root.id.to_text(),
            child: child.clone(),
            previous_module: input.approval.module_hash,
            module_hash: second.hash,
            execute_at_ns: pic.get_time().await.as_nanos_since_unix_epoch(),
            expires_at_ns: input.approval.expires_at_ns,
        },
        reference: stored::Reference {
            upgrade_hooks: false,
            store: supplier.id.to_text(),
            manifest: second,
        },
    };
    let req = Request {
        slot: ChildId::FIRST,
        value: &change,
    };
    root.update::<_, Result<upgrade::Status, management::Refusal>>(
        "stage_child_upgrade",
        canic_management_protocol::application::STAGE_CHILD_UPGRADE,
        &canic_management_protocol::children::Request {
            slot: req.slot,
            value: canic_management_protocol::application::Deployment::<_, ()>::Stored(&req.value),
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    settle(pic).await;
    let after = super::project(evidence().await).current.stored;
    let status = root
        .update::<_, upgrade::Status>(
            "reconcile_child_upgrade",
            canic_management_protocol::application::RECONCILE_CHILD_UPGRADE,
            &canic_management_protocol::children::Request {
                slot: req.slot,
                value: canic_management_protocol::application::Deployment::<_, ()>::Stored(
                    &req.value,
                ),
            },
            stored::LIMITS,
        )
        .await;
    assert_eq!(status.phase, upgrade::Phase::Ready);
    assert_eq!(after.children[0].creation, *creation);
    assert_eq!(after.children[0].upgrades, [status]);
    let delivery = &after.sources[0].as_ref().unwrap().upgrades[0];
    assert_eq!(delivery.reference, change.reference);
    assert_eq!(delivery.state, stored::PinState::Retained);
    assert_eq!(
        pic.canister_status(CanisterId::from_text(child).unwrap(), Some(root.id))
            .await
            .unwrap()
            .module_hash,
        Some(change.approval.module_hash.to_vec())
    );
    let frame = canic::method::encode_frame(
        &None::<canic_management_protocol::application::DeploymentSelector>,
        canic::method::Frame {
            method: management::application::CUSTODY,
            direction: ic_wire::Direction::Request,
        },
        stored::LIMITS,
    )
    .unwrap();
    let refused = pic
        .update_call(root.id, root.operator, "observe_root_custody", frame)
        .await
        .unwrap_err();
    assert!(
        refused
            .reject_message
            .contains("shard pool custody required")
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

async fn fresh_user_shard_grant(
    root: &Client<'_>,
    store: &Client<'_>,
) -> (CanisterId, stored::ShardPool) {
    grant_with_child(root, store, "pool-db.wasm").await
}

async fn grant_with_child(
    root: &Client<'_>,
    store: &Client<'_>,
    child_wasm: &str,
) -> (CanisterId, stored::ShardPool) {
    let pic = root.pic;
    let hub = pic.create_canister().await;
    pic.add_cycles(hub, 50_000_000_000_000).await;
    pic.add_cycles(root.id, 50_000_000_000_000).await;
    pic.install_canister(
        hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        crate::store_root_tests::hub_args(root),
        None,
    )
    .await;
    let child = std::fs::read(artifacts().join(child_wasm)).unwrap();
    let manifest = store.publish_named("user_shard", "capacity", &child).await;
    pic.set_controllers(store.id, Some(root.operator), vec![root.id])
        .await
        .unwrap();
    let approval = stored::ShardPool {
        arguments: management::application::Arguments::new(hub.as_slice().to_vec()).unwrap(),
        root: root.id.to_text(),
        hub: hub.to_text(),
        pool: "user_shard".into(),

        creation_budget: 2 * management::CREATION_CYCLES,
        expires_at_ns: pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000,
        reference: stored::Reference {
            upgrade_hooks: false,
            store: store.id.to_text(),
            manifest,
        },
    };
    (hub, approval)
}

#[tokio::test(flavor = "current_thread")]
async fn ten_shared_shards_keep_their_routes_across_root_reopen() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, store) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let (hub, mut grant) = fresh_user_shard_grant(&root, &store).await;

    grant.creation_budget = 10 * management::CREATION_CYCLES;
    super::open_pool(&root, hub, "user_shard").await.unwrap();
    configure(&root, &grant).await.unwrap();
    let mut routes = Vec::new();
    let mut principals = std::collections::BTreeSet::new();
    super::raise_limit(
        &root,
        hub,
        "user_shard",
        canic::sharding::PoolLimit::Shards(10),
    )
    .await
    .unwrap();
    for n in 0..10u8 {
        let account = CanisterId::self_authenticating([n]);
        assert!(matches!(
            user(pic, hub, account, "signup").await,
            Placement::Pending(_)
        ));
        settle(pic).await;
        let route = user(pic, hub, account, "signup").await;
        let Placement::Assigned(_, principal) = &route else {
            panic!("shard {n}: {route:?}")
        };
        super::close_shard(&root, hub, principal.parse().unwrap()).await;
        assert!(principals.insert(principal.clone()));
        routes.push((account, route));
    }
    canic_qualification::upgrade_stopped(pic, root.id, wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    for (account, route) in routes {
        assert_eq!(user(pic, hub, account, "signup").await, route);
    }
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

// Call Root directly as the approved hub, before any application provisioning.
#[tokio::test(flavor = "current_thread")]
async fn approved_hub_recovers_its_first_growth_ordinal() {
    use canic::method::Contract;

    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, store) = readiness_tests::fixture_with_root(pic, wasm).await;
    let (hub, grant) = fresh_user_shard_grant(&root, &store).await;

    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            allow_large_subnet: false,
            root: root.id.to_text(),
            max_children: 1,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    configure(&root, &grant).await.unwrap();

    // Occupied pools admit both read-only Store variants, but only for the controller.
    use management::publication::{self, Observation, ObservationRequest};
    for request in [
        ObservationRequest::Info(publication::InfoRequest {
            store: store.id.to_text(),
            expires_at_ns: grant.expires_at_ns - 400_000_000_000,
        }),
        ObservationRequest::Custody(publication::CustodyRequest {
            store: store.id.to_text(),
            expires_at_ns: grant.expires_at_ns - 400_000_000_000,
            release: grant.reference.manifest.release.clone(),
        }),
    ] {
        let args = canic::method::encode_frame(
            &request,
            canic::method::Frame {
                method: publication::OBSERVATION,
                direction: ic_wire::Direction::Request,
            },
            management::LIMITS,
        )
        .unwrap();
        assert!(
            pic.update_call(root.id, hub, "observe_store", args)
                .await
                .is_err()
        );
        let evidence = root
            .update::<_, publication::ObservationReply>(
                "observe_store",
                publication::OBSERVATION,
                &request,
                publication::RESPONSE_LIMITS,
            )
            .await
            .unwrap();
        match (request, evidence) {
            (ObservationRequest::Info(_), Observation::Info(info)) => assert_eq!(info.releases, 1),
            (ObservationRequest::Custody(_), Observation::Custody(custody)) => {
                assert_eq!(custody.status.manifest, grant.reference.manifest)
            }
            _ => panic!("unexpected Store evidence"),
        }
    }

    let request = crate::store_root_tests::placement_request(
        canic::sharding::payment::Demand::ShardCapacity("user_shard".into(), 0),
    );
    let assign = async || {
        acquire_fixture(
            &root,
            hub,
            canic::sharding::payment::Demand::ShardCapacity("user_shard".into(), 0),
        )
        .await
    };
    let unpaid = pic
        .update_call(
            root.id,
            hub,
            canic::sharding::payment::AcquirePlacement::NAME,
            request,
        )
        .await
        .unwrap();
    assert!(matches!(
        canic::sharding::payment::AcquirePlacement::decode_reply(&unpaid)
            .unwrap()
            .map(|r| r.value),
        Ok(canic::sharding::payment::Payment::Quoted(_))
    ));
    let Placement::Pending(original) = assign().await else {
        panic!("first key must reserve a shard")
    };
    settle(pic).await;
    let assigned = assign().await;
    let (allocation, _) = assigned.assigned_target().unwrap().expect("ready shard");
    assert_eq!(allocation, &original);
    // Publication through Root must still work when the only allocation slot is occupied.
    let custody = pic.get_stable_memory(root.id).await;
    publication_tests::publish_shard_successor(&root, &store).await;
    assert_eq!(pic.get_stable_memory(root.id).await, custody);
    assert_eq!(assign().await, assigned);
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn ten_thousand_keys_per_shard_survive_rollover_and_hub_reopen() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance_with_lifetime(
        &binary,
        ic_testkit::pocket_ic::PocketIcBuilder::new().with_application_subnet(),
        Duration::from_secs(900),
    )
    .await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, store) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let (hub, approval) = fresh_user_shard_grant(&root, &store).await;

    super::open_pool(&root, hub, "user_shard").await.unwrap();
    assert_eq!(
        super::raise_limit(
            &root,
            hub,
            "user_shard",
            canic::sharding::PoolLimit::Seats(200_001)
        )
        .await,
        Err(canic::sharding::ShardError::InvalidPolicy)
    );
    super::raise_limit(
        &root,
        hub,
        "user_shard",
        canic::sharding::PoolLimit::Seats(10_000),
    )
    .await
    .unwrap();
    configure(&root, &approval).await.unwrap();
    super::raise_limit(
        &root,
        hub,
        "user_shard",
        canic::sharding::PoolLimit::Shards(2),
    )
    .await
    .unwrap();
    let account = |n: u32| CanisterId::self_authenticating(n.to_le_bytes());
    let mut assignments = Vec::new();
    for first in [1, 10_001] {
        assert!(matches!(
            user(pic, hub, account(first), "signup").await,
            Placement::Pending(_)
        ));
        settle(pic).await;
        let assigned = user(pic, hub, account(first), "signup").await;
        assert!(matches!(assigned, Placement::Assigned(..)));
        pic.stop_canister(root.id, Some(root.operator))
            .await
            .unwrap();
        for start in (first + 1..first + 10_000).step_by(100) {
            let mut requests = Vec::new();
            for key in start..(start + 100).min(first + 10_000) {
                requests.push(
                    pic.submit_call(hub, account(key), "signup", vec![])
                        .await
                        .unwrap(),
                );
            }
            for request in requests {
                let bytes = pic.await_call(request).await.unwrap();
                let result: Placement = decode_placement(&bytes);
                assert_eq!(result, assigned);
            }
        }
        pic.start_canister(root.id, Some(root.operator))
            .await
            .unwrap();
        assignments.push(assigned);
    }
    assert_ne!(assignments[0], assignments[1]);
    assert_eq!(
        user(pic, hub, account(20_001), "signup").await,
        Placement::Full
    );
    canic_qualification::upgrade_stopped(pic, root.id, wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    canic_qualification::upgrade_stopped(
        pic,
        hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        vec![],
        None,
    )
    .await
    .unwrap();
    for (key, expected) in [(1, 0), (10_000, 0), (10_001, 1), (20_000, 1)] {
        for method in ["lookup", "signup"] {
            assert_eq!(
                user(pic, hub, account(key), method).await,
                assignments[expected]
            );
        }
    }
    assert_eq!(
        user(pic, hub, account(20_001), "signup").await,
        Placement::Full
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn registry_reimburses_root_once_on_a_reserve_hit_and_a_miss() {
    use canic::{
        method::Contract,
        sharding::{
            payment::{Demand, Payment},
            standby::{Asset, Refill, RefillStandby},
        },
    };
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, store) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let (hub, shared) = fresh_user_shard_grant(&root, &store).await;
    let mut grant = instance_grant(root.id, hub, shared.reference, shared.expires_at_ns);
    grant.max_instances = 3;
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            allow_large_subnet: false,
            root: root.id.to_text(),
            max_children: 3,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    configure_project(&root, &grant).await.unwrap();
    let maximum = 2 * u128::from(management::CREATION_CYCLES);
    let method = ic_wire::method_id("pay");
    let frame = |direction| canic::method::Frame { method, direction };
    // Match the installed registry's application key for this identified user.
    use sha2::{Digest, Sha256};
    let user = root.operator;
    let demand = |id: u8| {
        let application_key = Sha256::new()
            .chain_update(Sha256::digest(user.as_slice()))
            .chain_update([id; 32])
            .finalize()
            .into();
        Demand::Instance(canic::sharding::payment::registry_request_key(
            &application_key,
        ))
    };
    let request = |id: u8, limit: u128, attached: u128| {
        canic::method::encode_frame(
            &(demand(id), limit, attached),
            frame(ic_wire::Direction::Request),
            canic::sharding::LIMITS,
        )
        .unwrap()
    };
    let pay = async |id: u8, attached: u128| {
        let reply = pic
            .update_call(
                hub,
                CanisterId::anonymous(),
                "pay",
                request(id, maximum, attached),
            )
            .await
            .unwrap();
        canic::method::decode_frame::<Result<Payment, canic::sharding::payment::Refusal>>(
            &reply,
            frame(ic_wire::Direction::Response),
            canic::sharding::LIMITS,
        )
        .unwrap()
    };
    let denied = root
        .update::<_, Result<Payment, canic::sharding::payment::Refusal>>(
            canic::sharding::payment::AcquirePlacement::NAME,
            canic::sharding::payment::AcquirePlacement::ID,
            &(Demand::Instance([1; 32]), maximum),
            canic::sharding::LIMITS,
        )
        .await;
    assert_eq!(
        denied.unwrap_err(),
        canic::sharding::payment::Refusal::Unauthorized
    );
    let mut replies = Vec::new();
    for id in [1, 2] {
        let spare = if id == 1 {
            let asset = root
                .update::<_, Result<Asset, StandbyPoolError>>(
                    RefillStandby::NAME,
                    RefillStandby::ID,
                    &Refill {
                        root: root.id.to_text().parse().unwrap(),
                        sequence: 0,
                        cycles: management::CREATION_CYCLES,
                        expires_at_ns: grant.expires_at_ns,
                    },
                    RefillStandby::REPLY,
                )
                .await
                .unwrap();
            let Asset::Empty(spare) = asset else {
                panic!("ready spare")
            };
            Some(spare)
        } else {
            None
        };
        let Payment::Quoted(quote) = pay(id, 0).await.unwrap() else {
            panic!("quote required")
        };
        if id == 1 {
            // The held spare and its exact balance quote survive an ordinary Root upgrade.
            canic_qualification::upgrade_stopped(
                pic,
                root.id,
                wasm.clone(),
                vec![],
                Some(root.operator),
            )
            .await
            .unwrap();
            assert_eq!(pay(id, 0).await.unwrap(), Payment::Quoted(quote.clone()));
            assert_eq!(
                pay(2, 0).await,
                Err(canic::sharding::payment::Refusal::QuoteConflict)
            );
        }
        assert_eq!(quote.spare, spare);
        let charge = quote.creation_fee + quote.working_cycles;
        assert!(quote.creation_fee > 0 && quote.working_cycles > 0 && charge <= maximum);
        assert_eq!(
            pay(id, charge - 1).await,
            Err(canic::sharding::payment::Refusal::InsufficientPayment)
        );
        let before = pic.cycle_balance(hub).await;
        // Discard the first settlement reply. Recover using only the original demand.
        let _discarded = pic
            .submit_call(
                hub,
                CanisterId::anonymous(),
                "pay",
                request(id, maximum, maximum),
            )
            .await
            .unwrap();
        settle(pic).await;
        let Payment::Placed(Placement::Assigned(original, original_target), Some(receipt)) =
            pay(id, 0).await.unwrap()
        else {
            panic!("recover paid admission after lost reply")
        };
        assert_eq!(quote, receipt);
        let child_balance = pic.cycle_balance(original_target.parse().unwrap()).await;
        assert!(child_balance > charge.saturating_sub(quote.creation_fee) / 2);
        assert!(before - pic.cycle_balance(hub).await >= charge);
        settle(pic).await;
        canic_qualification::upgrade_stopped(
            pic,
            root.id,
            wasm.clone(),
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap();
        let before = pic.cycle_balance(hub).await;
        let Payment::Placed(Placement::Assigned(recovered, target), Some(replayed)) =
            pay(id, maximum).await.unwrap()
        else {
            panic!("recover original paid child")
        };
        assert_eq!(original, recovered);
        assert_eq!(original_target, target);
        assert_eq!(quote, replayed);
        use canic::sharding::{Lookup, LookupPlacement, payment::AcquirePlacement};
        let Demand::Instance(key) = demand(id) else {
            unreachable!()
        };
        let lookup = pic
            .update_call(
                root.id,
                hub,
                LookupPlacement::NAME,
                LookupPlacement::encode_request(&Lookup::Instance(key)).unwrap(),
            )
            .await
            .unwrap();
        let retained = LookupPlacement::decode_reply(&lookup)
            .unwrap()
            .verify_lookup(hub.to_text().parse().unwrap(), &Lookup::Instance(key))
            .unwrap();
        assert_eq!(
            retained,
            Placement::Assigned(original.clone(), original_target.clone())
        );
        let bytes = pic
            .update_call(
                root.id,
                hub,
                AcquirePlacement::NAME,
                AcquirePlacement::encode_request(&(demand(id), maximum)).unwrap(),
            )
            .await
            .unwrap();
        let raw = AcquirePlacement::decode_reply(&bytes).unwrap().unwrap();
        assert_eq!(
            raw.verify_payment(hub.to_text().parse().unwrap(), &demand(id))
                .unwrap(),
            Payment::Placed(retained.clone(), Some(receipt))
        );
        replies.push((bytes, lookup, retained));
        if let Some(spare) = spare {
            assert_eq!(target, spare.to_text());
        }
        assert!(before - pic.cycle_balance(hub).await < charge / 100);
    }
    // Replay the other real claim through both registry entry points before either
    // application key is cached. The original Root can then recover the genuine child.
    {
        use canic::sharding::{LookupPlacement, payment::AcquirePlacement};
        use ic_testkit::held::{Catalog, Fixture, Limits, Reply};
        assert_ne!(replies[0].2, replies[1].2);
        let catalog = Catalog::new(
            &[
                Reply {
                    method: AcquirePlacement::NAME,
                    bytes: &replies[1].0,
                },
                Reply {
                    method: LookupPlacement::NAME,
                    bytes: &replies[1].1,
                },
            ],
            Limits {
                slots: 2,
                name_bytes: 64,
                reply_bytes: 1024,
            },
        )
        .unwrap();
        let mut held = Fixture::new(
            pic,
            root.id.to_text().parse().unwrap(),
            &catalog,
            100_000_000_000,
            8192,
        )
        .await
        .unwrap();
        canic_qualification::upgrade_stopped(
            pic,
            root.id,
            held.wasm().to_vec(),
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap();
        for method in ["project", "lookup_project"] {
            let attempt = pic
                .submit_call(hub, user, method, vec![1; 32])
                .await
                .unwrap();
            let mut pending = vec![];
            for _ in 0..40 {
                pic.tick().await;
                pending = held.pending(pic).await.unwrap();
                if !pending.is_empty() {
                    break;
                }
            }
            held.release(
                pic,
                &pending
                    .pop()
                    .expect("registry must contact Root for unresolved key"),
            )
            .await
            .unwrap();
            let err = pic.await_call(attempt).await.unwrap_err();
            assert!(format!("{err:?}").contains("InstanceMismatch"), "{err:?}");
        }
        canic_qualification::upgrade_stopped(
            pic,
            root.id,
            wasm.clone(),
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap();
        assert_eq!(
            project(pic, hub, user, "lookup_project", 1).await,
            replies[0].2
        );
        assert_eq!(project(pic, hub, user, "project", 1).await, replies[0].2);
    }
    // An unpaid reservation excludes other claims only until its original deadline.
    root.update::<_, Result<(), StandbyPoolError>>(
        "configure_standby",
        stored::CONFIGURE_STANDBY,
        &stored::StandbyPolicy {
            root: root.id.to_text(),
            minimum_available: 0,
            maximum_creations: 0,
            expires_at_ns: grant.expires_at_ns,
            minimum_import_cycles: 1_u64.try_into().unwrap(),
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    let counts = async || {
        let reply = pic
            .query_call(
                root.id,
                root.operator,
                stored::ReadStandbyStatus::NAME,
                stored::ReadStandbyStatus::encode_request(&()).unwrap(),
            )
            .await
            .unwrap();
        stored::ReadStandbyStatus::decode_reply(&reply)
            .unwrap()
            .unwrap()
            .ready
    };
    root.update::<_, Result<Asset, StandbyPoolError>>(
        RefillStandby::NAME,
        RefillStandby::ID,
        &Refill {
            root: grant.root.parse().unwrap(),
            sequence: 1,
            cycles: management::CREATION_CYCLES,
            expires_at_ns: grant.expires_at_ns,
        },
        RefillStandby::REPLY,
    )
    .await
    .unwrap();
    assert_eq!(counts().await, 1);
    let low = pic
        .update_call(hub, CanisterId::anonymous(), "pay", request(3, 1, 0))
        .await
        .unwrap();
    assert!(
        canic::method::decode_frame::<Result<Payment, canic::sharding::payment::Refusal>>(
            &low,
            frame(ic_wire::Direction::Response),
            canic::sharding::LIMITS
        )
        .unwrap()
        .is_err()
    );
    assert_eq!(counts().await, 1);
    assert!(matches!(pay(3, 0).await.unwrap(), Payment::Quoted(_)));
    assert_eq!(counts().await, 0);
    pic.advance_time(Duration::from_secs(601)).await;
    pic.tick().await;
    assert_eq!(counts().await, 1);
    assert!(pay(3, maximum).await.is_err());
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn hub_commits_routes_locally_and_requests_capacity_once_per_ordinal() {
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let (root, store) = readiness_tests::fixture_with_root(pic, wasm.clone()).await;
    let (hub, grant) = grant_with_child(&root, &store, "hub.wasm").await;
    use canic::{
        method::Contract,
        sharding::standby::{Asset, Refill, RefillStandby},
    };
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            allow_large_subnet: false,
            root: root.id.to_text(),
            max_children: 2,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    let Asset::Empty(spare) = root
        .update::<_, Result<Asset, StandbyPoolError>>(
            RefillStandby::NAME,
            RefillStandby::ID,
            &Refill {
                root: root.id.to_text().parse().unwrap(),
                sequence: 0,
                cycles: management::CREATION_CYCLES,
                expires_at_ns: grant.expires_at_ns,
            },
            RefillStandby::REPLY,
        )
        .await
        .unwrap()
    else {
        panic!("expected available spare")
    };
    super::open_pool(&root, hub, "user_shard").await.unwrap();
    let policy = async || {
        super::hub_method::<sharding::ObserveShardPool>(&root, hub, &"user_shard".into())
            .await
            .unwrap()
    };
    assert_eq!(
        policy().await,
        sharding::PoolStatus {
            max_shards: 1,
            seats_per_shard: 100,
            allocated: 0
        }
    );
    // Setup approvals from the predecessor cannot be submitted as a live change.
    let obsolete = canic::method::encode_frame(
        &("user_shard", 150_u32),
        canic::method::Frame {
            method: ic_wire::method_id("canic.hub.configure_shard_routes.v1"),
            direction: ic_wire::Direction::Request,
        },
        sharding::LIMITS,
    )
    .unwrap();
    assert!(
        pic.update_call(
            hub,
            root.operator,
            sharding::RaiseShardPoolLimit::NAME,
            obsolete
        )
        .await
        .is_err()
    );
    configure(&root, &grant).await.unwrap();
    let grow = async |caller, ordinal| {
        pic.update_call(
            root.id,
            caller,
            canic::sharding::payment::AcquirePlacement::NAME,
            crate::store_root_tests::placement_request(
                canic::sharding::payment::Demand::ShardCapacity("user_shard".into(), ordinal),
            ),
        )
        .await
    };
    crate::store_root_tests::assert_unauthorized(&grow(root.operator, 0).await.unwrap());
    let skipped = grow(hub, 1).await.unwrap();
    assert_eq!(
        crate::store_root_tests::placed(&skipped),
        Placement::GrowthRefused
    );
    let request = |name: &str| {
        canic::method::encode_frame(
            &(),
            canic::method::Frame {
                method: ic_wire::method_id(name),
                direction: ic_wire::Direction::Request,
            },
            sharding::LIMITS,
        )
        .unwrap()
    };
    let response = |name: &str| canic::method::Frame {
        method: ic_wire::method_id(name),
        direction: ic_wire::Direction::Response,
    };
    let register = async |caller| {
        for _ in 0..5 {
            let raw = pic
                .update_call(hub, caller, "register_local", request("register_local"))
                .await
                .unwrap();
            let result: Placement = canic::method::decode_frame::<Registration>(
                &raw,
                response("register_local"),
                sharding::LIMITS,
            )
            .unwrap()
            .unwrap();
            if !matches!(result, Placement::Pending(_) | Placement::Busy) {
                return result;
            }
            settle(pic).await;
        }
        panic!("growth remained pending");
    };
    let alice = CanisterId::self_authenticating(b"alice");
    let bob = CanisterId::self_authenticating(b"bob");
    let carol = CanisterId::self_authenticating(b"carol");
    // Obtain Root's actual first allocation, then control when its successful reply arrives.
    assert!(matches!(
        acquire_fixture(
            &root,
            hub,
            sharding::payment::Demand::ShardCapacity("user_shard".into(), 0)
        )
        .await,
        Placement::Pending(_)
    ));
    settle(pic).await;
    let ready = grow(hub, 0).await.unwrap();
    let original = crate::store_root_tests::placed(&ready);
    assert_eq!(original.assigned_target().unwrap().unwrap().1, spare);
    revoked_growth(&root, hub, alice, &ready, &wasm, &request("register_local")).await;
    let _lost = pic
        .submit_call(hub, alice, "register_local", request("register_local"))
        .await
        .unwrap();
    let first = register(alice).await;
    assert_eq!(first, original);
    let first_id = first.assigned_target().unwrap().unwrap().1;
    assert_eq!(first_id, spare);
    pic.stop_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    assert_eq!(register(bob).await, first);
    // Fill the remaining 98 seats locally, then admit a second allocation.
    for n in 0..98u8 {
        assert_eq!(
            user(pic, hub, CanisterId::self_authenticating([n]), "signup").await,
            first
        );
    }
    assert_eq!(register(carol).await, Placement::Full);
    super::raise_limit(
        &root,
        hub,
        "user_shard",
        canic::sharding::PoolLimit::Shards(2),
    )
    .await
    .unwrap();
    super::raise_limit(&root, hub, "user_shard", sharding::PoolLimit::Seats(150))
        .await
        .unwrap();
    assert_eq!(
        user(
            pic,
            hub,
            CanisterId::self_authenticating(b"extra seat"),
            "signup"
        )
        .await,
        first
    );
    super::close_shard(&root, hub, first_id).await;
    let closed = super::hub_method::<sharding::ObserveShard>(&root, hub, &first_id)
        .await
        .unwrap();
    assert!(!closed.accepting && !closed.draining);
    assert_eq!(closed.live_placements, 101);
    pic.start_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    let pending = pic
        .update_call(hub, carol, "register_local", request("register_local"))
        .await
        .unwrap();
    assert!(matches!(
        canic::method::decode_frame::<Registration>(
            &pending,
            response("register_local"),
            sharding::LIMITS
        )
        .unwrap()
        .unwrap(),
        Placement::Pending(_)
    ));
    settle(pic).await;
    // Both requests may deliver to the installed shard. Lose one reply after delivery.
    let _lost_write = pic
        .submit_call(hub, carol, "register_local", request("register_local"))
        .await
        .unwrap();
    let second = register(carol).await;
    let second_id = second.assigned_target().unwrap().unwrap().1;
    assert_eq!(register(carol).await, second);
    assert!(
        pic.update_call(
            hub,
            CanisterId::anonymous(),
            "register_local",
            request("register_local")
        )
        .await
        .is_err()
    );
    assert_ne!(first_id, second_id);
    assert_eq!(
        register(CanisterId::self_authenticating(b"dave")).await,
        second
    );
    super::close_shard(&root, hub, second_id).await;
    assert_eq!(
        register(CanisterId::self_authenticating(b"eve")).await,
        Placement::Full
    );
    for shard in [first_id, second_id] {
        let raw = pic
            .query_call(
                CanisterId::from_slice(shard.as_slice()),
                alice,
                "record_count",
                request("record_count"),
            )
            .await
            .unwrap();
        assert_eq!(
            canic::method::decode_frame::<u32>(&raw, response("record_count"), sharding::LIMITS)
                .unwrap(),
            2
        );
    }
    canic_qualification::upgrade_stopped(pic, root.id, wasm, vec![], Some(root.operator))
        .await
        .unwrap();
    assert_eq!(register(carol).await, second);
    pic.stop_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    canic_qualification::upgrade_stopped(
        pic,
        hub,
        std::fs::read(artifacts().join("hub.wasm")).unwrap(),
        vec![],
        None,
    )
    .await
    .unwrap();
    super::open_pool(&root, hub, "user_shard").await.unwrap();
    assert_eq!(
        policy().await,
        sharding::PoolStatus {
            max_shards: 2,
            seats_per_shard: 150,
            allocated: 2
        }
    );
    assert_eq!(register(alice).await, first);
    let raw = pic
        .query_call(hub, alice, "local_route", request("local_route"))
        .await
        .unwrap();
    assert_eq!(
        canic::method::decode_frame::<Option<_>>(&raw, response("local_route"), sharding::LIMITS)
            .unwrap(),
        Some(first_id)
    );
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

// Deliver the captured successful Root reply only after this subject's permission is revoked.
async fn hold_growth_reply(root: &Client<'_>, ready: &[u8]) -> ic_testkit::held::Fixture {
    use canic::method::Contract;
    use ic_testkit::held::{Catalog, Fixture, Limits, Reply};
    let pic = root.pic;
    let catalog = Catalog::new(
        &[Reply {
            method: canic::sharding::payment::AcquirePlacement::NAME,
            bytes: ready,
        }],
        Limits {
            slots: 1,
            name_bytes: 32,
            reply_bytes: 1024,
        },
    )
    .unwrap();
    let held = Fixture::new(
        pic,
        root.id.to_text().parse().unwrap(),
        &catalog,
        100_000_000_000,
        8192,
    )
    .await
    .unwrap();
    canic_qualification::upgrade_stopped(
        pic,
        root.id,
        held.wasm().to_vec(),
        vec![],
        Some(root.operator),
    )
    .await
    .unwrap();
    held
}

async fn pending_growth_reply(
    pic: &PocketIc,
    held: &ic_testkit::held::Fixture,
) -> ic_testkit::held::Request {
    for _ in 0..40 {
        pic.tick().await;
        if let Some(token) = held.pending(pic).await.unwrap().pop() {
            return token;
        }
    }
    panic!("Hub did not request the held allocation");
}

async fn revoked_growth(
    root: &Client<'_>,
    hub: CanisterId,
    subject: CanisterId,
    ready: &[u8],
    root_wasm: &[u8],
    register: &[u8],
) {
    let pic = root.pic;
    let assigned = crate::store_root_tests::placed(ready);
    let shard = CanisterId::from_slice(assigned.assigned_target().unwrap().unwrap().1.as_slice());
    let hub_memory = pic.get_stable_memory(hub).await;
    let shard_memory = pic.get_stable_memory(shard).await;
    let mut held = hold_growth_reply(root, ready).await;
    let disable = async |value: Option<CanisterId>| {
        Client {
            pic,
            id: hub,
            operator: CanisterId::anonymous(),
        }
        .update::<_, ()>(
            "disable_registration",
            ic_wire::method_id("disable_registration"),
            &value,
            canic::method::LIMITS,
        )
        .await;
    };
    let refused = |raw: &[u8]| {
        let frame = canic::method::Frame {
            method: ic_wire::method_id("register_local"),
            direction: ic_wire::Direction::Response,
        };
        assert_eq!(
            canic::method::decode_frame::<Registration>(raw, frame, sharding::LIMITS).unwrap(),
            Err(ProfileError::Forbidden)
        );
    };
    disable(Some(subject)).await;
    refused(
        &pic.update_call(hub, subject, "register_local", register.to_vec())
            .await
            .unwrap(),
    );
    assert!(held.pending(pic).await.unwrap().is_empty());
    disable(None).await;
    let attempt = pic
        .submit_call(hub, subject, "register_local", register.to_vec())
        .await
        .unwrap();
    let token = pending_growth_reply(pic, &held).await;
    disable(Some(subject)).await;
    held.release(pic, &token).await.unwrap();
    refused(&pic.await_call(attempt).await.unwrap());
    assert!(
        pic.get_stable_memory(hub).await == hub_memory,
        "capacity or route changed"
    );
    assert!(
        pic.get_stable_memory(shard).await == shard_memory,
        "provisioning continued"
    );
    canic_qualification::upgrade_stopped(
        pic,
        root.id,
        root_wasm.to_vec(),
        vec![],
        Some(root.operator),
    )
    .await
    .unwrap();
    disable(None).await;
}

#[tokio::test(flavor = "current_thread")]
async fn reserved_children_keep_immutable_peer_principals_across_partial_install() {
    use canic::{
        method::Contract,
        sharding::standby::{Asset, Refill, RefillStandby},
    };
    use management::application::{self, ReserveChild};
    let (_, binary) = support::inputs();
    let (mut server, owner) = support::instance(&binary).await;
    let pic = owner.client();
    let (root, store) = readiness_tests::fixture(pic).await;
    let manifest = store
        .publish_bytes(
            "fixed",
            &std::fs::read(artifacts().join("fixed-peer.wasm")).unwrap(),
        )
        .await;
    pic.update_canister_settings(
        store.id,
        Some(root.operator),
        CanisterSettings {
            controllers: Some(vec![root.id]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            root: root.id.to_text(),
            max_children: 2,
            allow_large_subnet: false,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let reserve = async |ordinal: usize, id: ic_auth_protocol_types::Principal| {
        root.update::<_, Result<(), management::Refusal>>(
            ReserveChild::NAME,
            ReserveChild::ID,
            &Request {
                slot: ChildId::service(ordinal).unwrap(),
                value: id.to_text(),
            },
            ReserveChild::REPLY,
        )
        .await
    };
    let mut ids = Vec::new();
    for sequence in 0..2 {
        let Asset::Empty(id) = root
            .update::<_, Result<Asset, StandbyPoolError>>(
                RefillStandby::NAME,
                RefillStandby::ID,
                &Refill {
                    root: root.id.to_text().parse().unwrap(),
                    sequence,
                    cycles: management::CREATION_CYCLES,
                    expires_at_ns: now + 100_000_000_000,
                },
                RefillStandby::REPLY,
            )
            .await
            .unwrap()
        else {
            panic!("expected fresh principal")
        };
        reserve(usize::from(sequence), id).await.unwrap();
        ids.push(id);
    }
    let install = async |ordinal: usize,
                         target: ic_auth_protocol_types::Principal,
                         execute_at_ns: u64| {
        let value = application::Stage {
            source: stored::Stage {
                approval: management::Approval {
                    manager: root.id.to_text(),
                    module_hash: manifest.hash,
                    creation_cycles: management::CREATION_CYCLES,
                    execute_at_ns,
                    expires_at_ns: execute_at_ns + 120_000_000_000,
                },
                reference: stored::Reference {
                    upgrade_hooks: false,
                    store: store.id.to_text(),
                    manifest: manifest.clone(),
                },
            },
            arguments: application::Arguments::new(ids[1 - ordinal].as_slice().to_vec()).unwrap(),
        };
        root.update::<_, Result<management::Status, management::Refusal>>(
            "stage_reserved_child",
            application::STAGE_RESERVED,
            &Request {
                slot: ChildId::service(ordinal).unwrap(),
                value: (target.to_text(), value),
            },
            stored::LIMITS,
        )
        .await
    };
    assert_eq!(
        install(0, ids[1], now).await,
        Err(management::Refusal::Binding)
    );
    install(0, ids[0], now).await.unwrap();
    settle(pic).await;
    let first = install(0, ids[0], now).await.unwrap();
    assert_eq!(first.phase, management::Phase::Ready);
    assert_eq!(first.attempts, [0, 1, 1]);
    maintain(&root).await;
    pic.advance_time(Duration::from_secs(180)).await;
    for (index, id) in ids.iter().copied().enumerate() {
        reserve(index, id).await.unwrap();
    }
    assert_eq!(
        install(0, ids[0], now).await.unwrap().worker,
        Some(ids[0].to_text())
    );
    let later = pic.get_time().await.as_nanos_since_unix_epoch();
    install(1, ids[1], later).await.unwrap();
    settle(pic).await;
    assert_eq!(
        install(1, ids[1], later).await.unwrap().phase,
        management::Phase::Ready
    );
    for (i, id) in ids.iter().enumerate() {
        let child = CanisterId::from_slice(id.as_slice());
        let frame = |direction| canic::method::Frame {
            method: ic_wire::method_id("peer"),
            direction,
        };
        let reply = pic
            .query_call(
                child,
                root.operator,
                "peer",
                canic::method::encode_frame(
                    &(),
                    frame(ic_wire::Direction::Request),
                    canic::method::LIMITS,
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            canic::method::decode_frame::<ic_auth_protocol_types::Principal>(
                &reply,
                frame(ic_wire::Direction::Response),
                canic::method::LIMITS
            )
            .unwrap(),
            ids[1 - i]
        );
        assert_eq!(pic.get_controllers(child).await, [root.id]);
    }
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn named_service_reservations_survive_lost_replies_and_reopen() {
    use canic::{
        method::Contract,
        sharding::standby::{Asset, Refill, RefillStandby},
    };
    use management::application::{ReserveFundedService, ReserveService, ServiceReservation};

    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let operator = CanisterId::self_authenticating(b"service reservation operator");
    let id = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    let root = Client { pic, id, operator };
    let wasm = std::fs::read(artifacts().join("root.wasm")).unwrap();
    let bootstrap = stored::RootBootstrap {
        services: 2,
        max_children: 2,
        allow_large_subnet: false,
    };
    pic.install_canister(
        id,
        wasm.clone(),
        ic_wire::evolution::encode_closed_core(
            &bootstrap,
            ic_wire::Encoding::Payload,
            management::LIMITS,
        )
        .unwrap(),
        Some(operator),
    )
    .await;
    pic.add_cycles(id, 10_000_000_000_000).await;
    root.update::<_, Result<(), management::Refusal>>(
        "configure_subnet_capacity",
        stored::CONFIGURE_SUBNET_CAPACITY,
        &stored::SubnetCapacity {
            root: id.to_text(),
            max_children: 2,
            allow_large_subnet: false,
        },
        stored::LIMITS,
    )
    .await
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let terms = ServiceReservation {
        fleet: [2; 32],
        creation: management::Approval {
            manager: id.to_text(),
            creation_cycles: 4 * management::CREATION_CYCLES,
            execute_at_ns: now,
            expires_at_ns: now + 120_000_000_000,
            module_hash: [3; 32],
        },
    };
    let asset = root
        .update::<_, Result<Asset, StandbyPoolError>>(
            RefillStandby::NAME,
            RefillStandby::ID,
            &Refill {
                root: id.to_text().parse().unwrap(),
                sequence: 0,
                cycles: management::CREATION_CYCLES,
                expires_at_ns: terms.creation.expires_at_ns,
            },
            RefillStandby::REPLY,
        )
        .await
        .unwrap();
    let Asset::Empty(spare) = asset else {
        panic!("expected ready spare")
    };
    let subnet = pic.get_subnet(id).await.unwrap();
    let count = async || pic.get_subnet_metrics(subnet).await.unwrap().num_canisters;
    let before = count().await;
    assert_eq!(
        root.update::<_, Result<Option<String>, management::Refusal>>(
            ReserveService::NAME,
            ReserveService::ID,
            &Request {
                slot: ChildId::SECOND,
                value: terms.clone()
            },
            ReserveService::REPLY
        )
        .await,
        Err(management::Refusal::Binding)
    );
    let bind = async |slot, value| {
        root.update::<_, Result<Option<String>, management::Refusal>>(
            ReserveFundedService::NAME,
            ReserveFundedService::ID,
            &Request { slot, value },
            ReserveFundedService::REPLY,
        )
        .await
    };
    assert_eq!(
        bind(ChildId::SECOND, terms.clone()).await,
        Ok(Some(spare.to_text()))
    );
    assert_eq!(count().await, before);
    let request = ReserveFundedService::encode_request(&Request {
        slot: ChildId::FIRST,
        value: terms.clone(),
    })
    .unwrap();
    // Drop the first ingress handle. A competing controller call sees the
    // original pending operation or the original principal.
    let _lost = pic
        .submit_call(id, operator, ReserveFundedService::NAME, request)
        .await
        .unwrap();
    let concurrent = bind(ChildId::FIRST, terms.clone()).await.unwrap();
    for _ in 0..6 {
        pic.tick().await;
    }
    let created = bind(ChildId::FIRST, terms.clone()).await.unwrap().unwrap();
    assert!(concurrent.is_none_or(|p| p == created));
    assert_ne!(created, spare.to_text());
    let balance = pic.cycle_balance(created.parse().unwrap()).await;
    let total = u128::from(terms.creation.creation_cycles);
    // The fixture charges a creation fee. Distinguish the custom allocation
    // from the standard 1T creation without pinning the live balance.
    assert!(
        balance > total - u128::from(management::CREATION_CYCLES) && balance <= total,
        "{balance}"
    );
    assert_eq!(count().await, before + 1);
    canic_qualification::upgrade_stopped(pic, id, wasm, vec![], Some(operator))
        .await
        .unwrap();
    pic.advance_time(Duration::from_secs(180)).await;
    assert_eq!(bind(ChildId::FIRST, terms.clone()).await, Ok(Some(created)));
    assert_eq!(
        bind(ChildId::SECOND, terms.clone()).await,
        Ok(Some(spare.to_text()))
    );
    let mut other = terms;
    other.fleet[0] ^= 1;
    assert_eq!(
        bind(ChildId::FIRST, other).await,
        Err(management::Refusal::Binding)
    );
    assert_eq!(count().await, before + 1);
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

mod live_limits;
