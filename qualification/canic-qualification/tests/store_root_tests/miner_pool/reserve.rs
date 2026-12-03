//! One Root fills, replenishes, and admits a pre-existing surplus principal.
use super::*;
use canic::sharding::standby::StandbyPoolError;
use canic::sharding::{
    Placement,
    standby::{Asset, ImportStandby, ObserveStandby, Source},
};

#[tokio::test(flavor = "current_thread")]
async fn fleet_reserve_fills_replenishes_and_imports_once() {
    let base =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/examples/miner-pool/artifacts");
    let (mut server, mut owner) = support::instance_with_lifetime(
        &canic_qualification::server_directory(),
        ic_testkit::pocket_ic::PocketIcBuilder::new()
            .with_nns_subnet()
            .with_application_subnet(),
        Duration::from_secs(180),
    )
    .await;
    let pic = owner.client();
    let spare = pic
        .create_canister_with_params(
            None,
            ic_testkit::pocket_ic::CreateCanisterParams {
                cycles: Some(10_000_000_000_000),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let registry = CanisterId::from_text("rwlgt-iiaaa-aaaaa-aaaaa-cai").unwrap();
    pic.create_canister_with_id(None, None, registry)
        .await
        .unwrap();
    pic.add_cycles(registry, 1_000_000_000_000).await;
    let foreign = pic
        .create_canister_on_subnet(None, None, pic.topology().await.get_nns().unwrap())
        .await;
    let foreign_id = foreign.to_text().parse().unwrap();
    let foreign_lookup =
        ic_platform_protocol::placement::encode_get_subnet_for_canister_args(foreign_id, 256)
            .unwrap();
    pic.install_canister(
        registry,
        wat::parse_str(include_str!("registry.wat")).unwrap(),
        foreign_lookup,
        None,
    )
    .await;
    let fleet = crate::miner_pool_fixture::install(&mut owner, &base, |fleet| {
        fleet.policy.subnet_child_limit = Some(7);
        let w = fleet.policy.worker_pools.first_mut().unwrap();
        w.creation_budget = 15 * management::CREATION_CYCLES;
        let spending_deadline = w.expires_at_ns.unwrap();
        w.expires_at_ns = Some(spending_deadline + 7_200_000_000_000);
        fleet.standby_pool = Some(canic_host::StandbyPoolConfig {
            root: "root".into(),
            min_available_spares: 2,
            maximum_creations: 3,
            expires_at_ns: spending_deadline,
            minimum_import_cycles: 1_000_000u64.try_into().unwrap(),
        });
    })
    .await;
    let root = &fleet.root;
    let pic = root.pic;
    configure(root, &fleet.capacity, &fleet.workers).await;
    let grant = fleet.standby.unwrap();
    let adopt = async |principal: CanisterId, previous_root: Option<CanisterId>| {
        root.update::<_, Result<Asset, StandbyPoolError>>(
            stored::AdoptStandby::NAME,
            stored::AdoptStandby::ID,
            &stored::StandbyImport {
                already_held: false,
                max_children: stored::DEFAULT_SUBNET_CHILD_LIMIT,
                minimum_cycles: 1_000_000_u64.try_into().unwrap(),
                principal: principal.to_text(),
                previous_root: previous_root.map(|p| p.to_text()),
            },
            stored::AdoptStandby::REPLY,
        )
        .await
    };
    adopt(spare, Some(registry)).await.unwrap();
    let approve = async |p: &stored::StandbyPolicy| {
        root.update::<_, Result<(), StandbyPoolError>>(
            "configure_standby",
            stored::CONFIGURE_STANDBY,
            p,
            stored::LIMITS,
        )
        .await
    };
    let inspect = async || {
        root.update::<_, <ObserveStandby as Contract>::Output>(
            ObserveStandby::NAME,
            ObserveStandby::ID,
            &(),
            ObserveStandby::REPLY,
        )
        .await
    };
    let imported: <ImportStandby as Contract>::Input = spare.to_text().parse().unwrap();
    let import = async || {
        root.update::<_, Result<Asset, StandbyPoolError>>(
            ImportStandby::NAME,
            ImportStandby::ID,
            &imported,
            ImportStandby::REPLY,
        )
        .await
    };
    assert!(
        pic.update_call(root.id, spare, "configure_standby", grant.request.clone())
            .await
            .is_err()
    );
    let client = base.join("root.client");
    let request = codec::encode(
        &client,
        &[
            "configure-standby".into(),
            serde_json::to_string(&grant.approval).unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(request.arguments, grant.request);
    let reply = pic
        .update_call(root.id, root.operator, &request.method, request.arguments)
        .await
        .unwrap();
    assert_eq!(codec::decode(&client, &reply).unwrap()["approved"], true);
    settle(pic).await;
    assert!(matches!(
        inspect().await.as_slice(),
        [
            (Source::Imported(..), Asset::AwaitingRelease(_)),
            (Source::Automatic(_), Asset::Empty(_)),
            (Source::Automatic(_), Asset::Empty(_))
        ]
    ));
    assert_eq!(import().await.unwrap(), Asset::AwaitingRelease(imported));
    assert!(
        pic.update_call(
            root.id,
            spare,
            ImportStandby::NAME,
            ImportStandby::encode_request(&imported).unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(import().await.unwrap(), Asset::AwaitingRelease(imported));
    let former_release = async |candidate| {
        let reply = pic
            .update_call(
                root.id,
                registry,
                ImportStandby::NAME,
                ImportStandby::encode_request(&candidate).unwrap(),
            )
            .await
            .unwrap();
        ImportStandby::decode_reply(&reply).unwrap()
    };
    for _ in 0..2 {
        assert_eq!(
            former_release(imported).await.unwrap(),
            Asset::AwaitingHandoff(imported)
        );
    }
    assert!(import().await.is_err());
    pic.set_controllers(spare, None, vec![root.id])
        .await
        .unwrap();
    let first = import().await.unwrap();
    assert!(matches!(first,Asset::Quarantined(id,_) if id==imported));
    assert_eq!(import().await.unwrap(), first);
    let mut changed = grant.approval.clone();
    changed.maximum_creations = 4;
    assert!(approve(&changed).await.is_err());
    super::install_miner_driver(root, fleet.pool).await;
    let payer = Client {
        pic,
        id: fleet.pool,
        operator: root.id,
    };
    let claim = async |ordinal| {
        payer
            .update::<_, Placement>(
                "acquire_fixture",
                ic_wire::method_id("acquire_fixture"),
                &(
                    root.id,
                    canic::sharding::payment::Demand::Worker("miner".into(), ordinal),
                    12_000_000_000_000_u128,
                ),
                canic::sharding::LIMITS,
            )
            .await
    };
    // Both requests use the same ordinal. Treat the first response as lost to the caller.
    let (first_reply, retry) = tokio::join!(claim(0), claim(0));
    let allocation = match first_reply {
        Placement::Pending(a) | Placement::Assigned(a, _) => a,
        other => panic!("expected admitted first worker: {other:?}"),
    };
    assert!(matches!(retry, Placement::Pending(a) | Placement::Assigned(a, _) if a == allocation));
    settle(pic).await;
    let rows = inspect().await;
    let mut claims = rows.iter().filter_map(|(_, asset)| match asset {
        Asset::Claimed(id, a) if *a == allocation => Some(id.to_text()),
        _ => None,
    });
    let principal = claims
        .next()
        .expect("one spare retained for the allocation");
    assert_eq!(claims.next(), None);
    assert_eq!(
        rows.iter()
            .filter(|(_, a)| matches!(a, Asset::Empty(_)))
            .count(),
        2
    );
    assert!(matches!(rows.last(),Some((Source::Automatic(a),Asset::Empty(_))) if a.sequence==2));
    assert!(matches!(claim(1).await, Placement::Pending(_)));
    settle(pic).await;
    approve(&grant.approval).await.unwrap();
    assert_eq!(inspect().await.len(), 4);
    let reopen = async || {
        canic_qualification::upgrade_stopped(
            pic,
            root.id,
            std::fs::read(base.join("root.wasm")).unwrap(),
            vec![],
            Some(root.operator),
        )
        .await
        .unwrap()
    };
    reopen().await;
    assert_eq!(claim(0).await, Placement::Assigned(allocation, principal));
    assert_eq!(import().await.unwrap(), first);
    pic.advance_time(Duration::from_secs(7200)).await;
    assert!(matches!(import().await.unwrap(),Asset::Available(id,_) if id==imported));
    reopen().await;
    approve(&grant.approval).await.unwrap();
    assert!(
        matches!(inspect().await.first(),Some((Source::Imported(id, ..),Asset::Available(asset,_))) if *id==imported && id==asset)
    );
    assert!(matches!(claim(2).await, Placement::Pending(_)));
    settle(pic).await;
    let result = claim(2).await;
    assert!(
        matches!(&result,Placement::Assigned(_,id) if *id==spare.to_text()),
        "expected imported {spare}, observed {result:?}"
    );
    // Additional unassigned surplus can arrive after the spending deadline.
    let extra = pic.create_canister_with_settings(Some(root.id), None).await;
    pic.add_cycles(extra, 1_000_000_000_000).await;
    assert_ne!(
        pic.get_subnet(root.id).await.unwrap(),
        pic.get_subnet(foreign).await.unwrap()
    );
    pic.set_controllers(foreign, None, vec![root.id])
        .await
        .unwrap();
    pic.add_cycles(foreign, 1_000_000_000_000).await;
    adopt(extra, None).await.unwrap();
    adopt(foreign, None).await.unwrap();
    approve(&grant.approval).await.unwrap();
    let extra_id: <ImportStandby as Contract>::Input = extra.to_text().parse().unwrap();
    let before_release = inspect().await;
    assert!(matches!(
        former_release(extra_id).await.unwrap_err(),
        StandbyPoolError::Unauthorized(_)
    ));
    assert_eq!(inspect().await, before_release);
    let observe_extra = async || {
        root.update::<_, Result<Asset, StandbyPoolError>>(
            ImportStandby::NAME,
            ImportStandby::ID,
            &extra_id,
            ImportStandby::REPLY,
        )
        .await
    };
    let quarantined = observe_extra().await.unwrap();
    assert!(matches!(quarantined,Asset::Quarantined(id,_) if id==extra_id));
    pic.stop_canister(extra, Some(root.id)).await.unwrap();
    pic.advance_time(Duration::from_secs(7200)).await;
    let before_admission = inspect().await;
    assert!(matches!(
        observe_extra().await,
        Err(StandbyPoolError::WrongAsset(_))
    ));
    assert_eq!(inspect().await, before_admission);
    pic.start_canister(extra, Some(root.id)).await.unwrap();
    let admitted = observe_extra().await.unwrap();
    assert!(matches!(admitted,Asset::Available(id,_) if id==extra_id));
    assert_eq!(observe_extra().await.unwrap(), admitted);
    reopen().await;
    let before = inspect().await;
    assert!(
        before
            .iter()
            .any(|(_, asset)| *asset == Asset::AwaitingHandoff(foreign_id))
    );
    for _ in 0..2 {
        let error = root
            .update::<_, Result<Asset, StandbyPoolError>>(
                ImportStandby::NAME,
                ImportStandby::ID,
                &foreign_id,
                ImportStandby::REPLY,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&error, StandbyPoolError::WrongSubnet(detail) if detail.contains(&foreign.to_text())),
            "{error}"
        );
        assert_eq!(inspect().await, before);
    }
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert_eq!(server.stop().unwrap().abandoned, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn two_roots_hold_spare_until_destination_confirms_custody() {
    use canic::sharding::standby::{ExportStandby, Refill, RefillStandby, TransferPhase};
    let base =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/examples/miner-pool/artifacts");
    let wasm = std::fs::read(base.join("root.wasm")).unwrap();
    let (mut server, mut owner) = support::instance_with_lifetime(
        &canic_qualification::server_directory(),
        ic_testkit::pocket_ic::PocketIcBuilder::new()
            .with_nns_subnet()
            .with_application_subnet(),
        Duration::from_secs(180),
    )
    .await;
    let pic = owner.client();
    pic.set_time((std::time::SystemTime::now() - Duration::from_secs(7260)).into())
        .await;
    let registry = CanisterId::from_text("rwlgt-iiaaa-aaaaa-aaaaa-cai").unwrap();
    pic.create_canister_with_id(None, None, registry)
        .await
        .unwrap();
    pic.add_cycles(registry, 1_000_000_000_000).await;
    pic.install_canister(
        registry,
        wat::parse_str(include_str!("registry.wat")).unwrap(),
        vec![0],
        None,
    )
    .await;
    let root = async |label: &[u8]| {
        let operator = CanisterId::self_authenticating(label);
        let id = pic
            .create_canister_with_settings(Some(operator), None)
            .await;
        pic.add_cycles(id, 10_000_000_000_000).await;
        pic.install_canister(id, wasm.clone(), vec![], Some(operator))
            .await;
        let client = Client { pic, id, operator };
        client
            .update::<_, Result<(), management::Refusal>>(
                "configure_subnet_capacity",
                stored::CONFIGURE_SUBNET_CAPACITY,
                &stored::SubnetCapacity {
                    allow_large_subnet: false,
                    root: id.to_text(),
                    max_children: 1,
                },
                stored::LIMITS,
            )
            .await
            .unwrap();
        client
    };
    let source = root(b"source").await;
    let destination = root(b"destination").await;
    let deadline = pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000;
    let refill = async |sequence| {
        source
            .update::<_, Result<Asset, StandbyPoolError>>(
                RefillStandby::NAME,
                RefillStandby::ID,
                &Refill {
                    root: source.id.to_text().parse().unwrap(),
                    sequence,
                    cycles: management::CREATION_CYCLES,
                    expires_at_ns: deadline,
                },
                RefillStandby::REPLY,
            )
            .await
    };
    let Asset::Empty(spare) = refill(0).await.unwrap() else {
        panic!("empty source spare")
    };
    let approval: <ExportStandby as Contract>::Input =
        (spare, destination.id.to_text().parse().unwrap(), deadline);
    let export = async |input| {
        source
            .update::<_, Result<TransferPhase, StandbyPoolError>>(
                ExportStandby::NAME,
                ExportStandby::ID,
                &input,
                ExportStandby::REPLY,
            )
            .await
    };
    assert!(export(approval).await.is_err());
    let candidate = stored::StandbyImport {
        already_held: false,
        max_children: stored::DEFAULT_SUBNET_CHILD_LIMIT,
        minimum_cycles: 1_000_000_u64.try_into().unwrap(),
        principal: spare.to_text(),
        previous_root: Some(source.id.to_text()),
    };
    let reserve = async || {
        destination
            .update::<_, Result<Asset, StandbyPoolError>>(
                stored::AdoptStandby::NAME,
                stored::AdoptStandby::ID,
                &candidate,
                stored::AdoptStandby::REPLY,
            )
            .await
    };
    assert_eq!(reserve().await.unwrap(), Asset::AwaitingRelease(spare));
    assert_eq!(reserve().await.unwrap(), Asset::AwaitingRelease(spare));
    assert!(
        pic.update_call(
            source.id,
            destination.operator,
            ExportStandby::NAME,
            ExportStandby::encode_request(&approval).unwrap()
        )
        .await
        .is_err()
    );
    // Discard the original operator reply and recover through the same approval.
    let _lost_reply = pic
        .submit_call(
            source.id,
            source.operator,
            ExportStandby::NAME,
            ExportStandby::encode_request(&approval).unwrap(),
        )
        .await
        .unwrap();
    settle(pic).await;
    let upgrade = async |r: &Client<'_>| {
        canic_qualification::upgrade_stopped(pic, r.id, wasm.clone(), vec![], Some(r.operator))
            .await
            .unwrap()
    };
    upgrade(&source).await;
    assert_eq!(
        export(approval).await.unwrap(),
        TransferPhase::ControllersIssued
    );
    assert!(refill(1).await.is_err());
    assert!(export((spare, approval.1, deadline - 1)).await.is_err());
    let target = CanisterId::from_text(spare.to_text()).unwrap();
    assert_eq!(
        pic.canister_status(target, Some(destination.id))
            .await
            .unwrap()
            .settings
            .controllers,
        vec![destination.id]
    );
    let import = async || {
        destination
            .update::<_, Result<Asset, StandbyPoolError>>(
                ImportStandby::NAME,
                ImportStandby::ID,
                &spare,
                ImportStandby::REPLY,
            )
            .await
            .unwrap()
    };
    assert!(matches!(import().await,Asset::Quarantined(p,_) if p==spare));
    upgrade(&destination).await;
    assert_eq!(export(approval).await.unwrap(), TransferPhase::Confirmed);
    let Asset::Empty(source_spare) = refill(1).await.unwrap() else {
        panic!("source refill")
    };
    assert_ne!(spare, source_spare);
    upgrade(&source).await;
    assert_eq!(export(approval).await.unwrap(), TransferPhase::Confirmed);
    pic.advance_time(Duration::from_secs(7200)).await;
    assert!(matches!(import().await,Asset::Available(p,_) if p==spare));
    let destination_id = destination.id.to_text();
    let root_key = pic
        .root_key()
        .await
        .unwrap()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let root_subnet = pic.topology().await.get_nns().unwrap();
    let directory = artifacts().join(format!("spare-report-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let (signer, account) = canic_qualification::isolated_signer(&directory, "adopter");
    let operator = CanisterId::from_text(account).unwrap();
    let cli_root = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    pic.add_cycles(cli_root, 10_000_000_000_000).await;
    pic.install_canister(cli_root, wasm.clone(), vec![], Some(operator))
        .await;
    let manual = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    pic.add_cycles(manual, 1_000_000_000_000).await;
    let extra_manual = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    pic.add_cycles(extra_manual, 1_000_000_000_000).await;
    let source_root = source.id;
    pic.set_controllers(source_root, Some(source.operator), vec![operator])
        .await
        .unwrap();
    let occupied = pic
        .create_canister_with_settings(Some(cli_root), None)
        .await;
    pic.add_cycles(occupied, 1_000_000_000_000).await;
    pic.install_canister(
        occupied,
        wat::parse_str("(module)").unwrap(),
        vec![],
        Some(cli_root),
    )
    .await;
    let gateway = owner.client_mut().make_live(None).await;
    let config = directory.join("canic.toml");
    std::fs::write(&config,format!(r#"
[apps.demo.canisters.app]
[apps.demo.fleets.local]
network = {{ kind="Local", url="{gateway}", root_key="{root_key}", root_subnet="{root_subnet}", routing_canister="{destination_id}" }}
subnet_child_limit = 1
[apps.demo.fleets.local.canisters.root]
id = "{destination_id}"
[apps.demo.fleets.local.standby_pool]
root = "root"
min_available_spares = 0
maximum_creations = 0
expires_at_ns = {deadline}
minimum_import_cycles = 1000000
"#)).unwrap();
    let cli = std::env::var_os("CANIC_CLI").expect("make miner-test supplies the built CLI");
    let result = std::process::Command::new(&cli)
        .args(["fleet", "status", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = String::from_utf8(result.stdout).unwrap();
    assert!(
        output.contains("Standby pool: 1 ready · 0 retiring · automatic refill not configured"),
        "{output}"
    );
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace(&destination_id, &cli_root.to_text());
    std::fs::write(
        &config,
        text.split("[apps.demo.fleets.local.standby_pool]")
            .next()
            .unwrap(),
    )
    .unwrap();
    let list = directory.join("candidates.txt");
    std::fs::write(&list, format!("{occupied}\n{manual}\n{manual}\n")).unwrap();
    let adopt = || {
        std::process::Command::new(&cli)
            .args(["--json", "fleet", "adopt", "--config"])
            .arg(&config)
            .arg("--file")
            .arg(&list)
            .args(["--identity", "adopter", "--icp-bin"])
            .arg(&signer)
            .output()
            .unwrap()
    };
    let first = adopt();
    assert!(!first.status.success());
    let rows: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2, "{rows}");
    assert!(
        rows[0]["error"]
            .as_str()
            .unwrap()
            .contains("installed code"),
        "{rows}"
    );
    assert!(rows[1]["state"]["Quarantined"].is_array(), "{rows}");
    let again: serde_json::Value = serde_json::from_slice(&adopt().stdout).unwrap();
    assert_eq!(rows, again);
    std::fs::write(&list, extra_manual.to_text()).unwrap();
    let refused: serde_json::Value = serde_json::from_slice(&adopt().stdout).unwrap();
    assert!(
        refused[0]["error"].as_str().unwrap().contains("capacity"),
        "{refused}"
    );
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace("subnet_child_limit = 1", "subnet_child_limit = 2");
    std::fs::write(&config, text).unwrap();
    let transfer = || {
        std::process::Command::new(&cli)
            .args(["--json", "fleet", "adopt", "--config"])
            .arg(&config)
            .args([
                "--previous-root",
                &source_root.to_text(),
                "--identity",
                "adopter",
                "--source-identity",
                "adopter",
                "--icp-bin",
            ])
            .arg(&signer)
            .arg(source_spare.to_text())
            .output()
            .unwrap()
    };
    let first = transfer();
    assert!(
        first.status.success(),
        "{} {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let confirmed: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert!(
        confirmed[0]["state"]["Quarantined"].is_array(),
        "{confirmed}"
    );
    let second = transfer();
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    owner.client_mut().stop_live().await;
    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert_eq!(server.stop().unwrap().abandoned, 0);
}

// Hold the hub's actual release receipt while Root changes controllers.
pub(super) async fn check_controller_handoff(
    root: &Client<'_>,
    hub: CanisterId,
    target: &canic::sharding::ShardTarget,
    hub_wasm: &[u8],
) {
    use canic::sharding::standby::{ConfirmRelease, WorkerReleased};
    use ic_testkit::held::{Catalog, Fixture, Limits, Reply};
    let pic = root.pic;
    let receipt = pic
        .query_call(
            hub,
            root.id,
            WorkerReleased::NAME,
            WorkerReleased::encode_request(target).unwrap(),
        )
        .await
        .unwrap();
    assert!(WorkerReleased::decode_reply(&receipt).unwrap());
    let catalog = Catalog::new(
        &[Reply {
            method: WorkerReleased::NAME,
            bytes: &receipt,
        }],
        Limits {
            slots: 1,
            name_bytes: 32,
            reply_bytes: 512,
        },
    )
    .unwrap();
    let mut held = Fixture::new(
        pic,
        hub.to_text().parse().unwrap(),
        &catalog,
        100_000_000_000,
        8192,
    )
    .await
    .unwrap();
    canic_qualification::upgrade_stopped(pic, hub, held.wasm().to_vec(), vec![], Some(root.id))
        .await
        .unwrap();
    let call = pic
        .submit_call(
            root.id,
            root.operator,
            ConfirmRelease::NAME,
            ConfirmRelease::encode_request(target).unwrap(),
        )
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
    let token = pending.pop().expect("release receipt requested");
    let successor = CanisterId::self_authenticating(b"successor");
    pic.set_controllers(root.id, Some(root.operator), vec![successor])
        .await
        .unwrap();
    held.release(pic, &token).await.unwrap();
    let reply = pic.await_call(call).await.unwrap();
    assert!(matches!(
        ConfirmRelease::decode_reply(&reply).unwrap(),
        Err(StandbyPoolError::Unauthorized(_))
    ));
    pic.set_controllers(root.id, Some(successor), vec![root.operator])
        .await
        .unwrap();
    canic_qualification::upgrade_stopped(pic, hub, hub_wasm.to_vec(), vec![], Some(root.id))
        .await
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn pending_worker_growth_delivers_original_job_after_hub_reopen() {
    let base =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/examples/miner-pool/artifacts");
    let (mut server, mut owner) = support::instance_with_lifetime(
        &canic_qualification::server_directory(),
        ic_testkit::pocket_ic::PocketIcBuilder::new()
            .with_nns_subnet()
            .with_application_subnet(),
        Duration::from_secs(180),
    )
    .await;
    let fleet = crate::miner_pool_fixture::install(&mut owner, &base, |_| {}).await;
    let root = &fleet.root;
    let pic = root.pic;
    configure(root, &fleet.capacity, &fleet.workers).await;
    let tick = async |round, goal| {
        let bytes = pic
            .update_call(
                fleet.pool,
                root.operator,
                Tick::NAME,
                Tick::encode_request(&(round, goal)).unwrap(),
            )
            .await
            .unwrap();
        Tick::decode_reply(&bytes).unwrap()
    };
    pic.stop_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    assert_eq!(tick(1, 1).await, "worker 0: Root call rejected");
    pic.start_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    // Discard the ingress result after the original job requests capacity.
    let _lost = pic
        .submit_call(
            fleet.pool,
            root.operator,
            Tick::NAME,
            Tick::encode_request(&(1, 1)).unwrap(),
        )
        .await
        .unwrap();
    settle(pic).await;
    canic_qualification::upgrade_stopped(
        pic,
        fleet.pool,
        std::fs::read(base.join("pool.wasm")).unwrap(),
        vec![],
        Some(root.id),
    )
    .await
    .unwrap();
    // Two continuations request a new, empty round before the original batch is delivered.
    let (_, _) = tokio::join!(tick(2, 0), tick(2, 0));
    for _ in 0..50 {
        if tick(2, 0).await == "settled" {
            break;
        }
        pic.advance_time(Duration::from_secs(1)).await;
        pic.tick().await;
    }
    let report = async || {
        let bytes = pic
            .query_call(
                fleet.pool,
                root.operator,
                PoolReport::NAME,
                PoolReport::encode_request(&()).unwrap(),
            )
            .await
            .unwrap();
        PoolReport::decode_reply(&bytes).unwrap()
    };
    let parked = report().await;
    assert_eq!((parked.round, parked.goal, parked.completed), (2, 0, 0));
    let [worker] = parked.workers.as_slice() else {
        panic!("expected one worker")
    };
    assert_eq!((worker.last_batch, worker.attempts), (Some((1, 1)), 1));
    assert_eq!(worker.status, "parked");

    // Reuse the retained route and dispatch one batch while Root is unavailable.
    pic.stop_canister(root.id, Some(root.operator))
        .await
        .unwrap();
    assert_eq!(tick(3, 1).await, "advanced");
    assert_eq!(tick(3, 1).await, "settled");
    let live = report().await;
    let [same] = live.workers.as_slice() else {
        panic!("expected the original worker")
    };
    assert_eq!(same.principal, worker.principal);
    assert_eq!(same.allocation, worker.allocation);
    assert_eq!(
        (live.completed, same.last_batch, same.attempts),
        (1, Some((3, 1)), 2)
    );

    assert_eq!(
        owner.close(Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert_eq!(server.stop().unwrap().abandoned, 0);
}
