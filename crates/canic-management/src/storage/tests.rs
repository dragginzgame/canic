//! Fresh row layout, retained record validation and exact child custody.
use super::*;

#[test]
fn row_update_reopens_under_its_original_key() {
    check_journal_rows(257);
}

#[test]
#[ignore = "fleet-scale storage qualification"]
fn eighty_thousand_child_journals_reopen() {
    check_journal_rows(80_001);
}

fn check_journal_rows(count: usize) {
    let memory = ic_storage::DefaultMemoryImpl::default();
    let open = |fresh| canic::storage::bootstrap(memory.clone(), fresh, "manager", KEYS, 4096);
    let runtime = open(true);
    let mut journals = ChildRows::<Journal>::open(&runtime, JOURNAL_KEY, true);
    for ordinal in 0..count {
        let slot = ChildId::service(ordinal).unwrap();
        let mut journal = Journal::default();
        journal.0.worker = Some(format!("child-{ordinal}"));
        journals.set(slot, journal).unwrap();
    }
    let original = journals
        .stable
        .get(&(ChildId::FIRST.index() as u32, 0))
        .unwrap();
    let mut replacement = Journal::default();
    replacement.0.worker = Some("changed".into());
    journals.set(ChildId::SECOND, replacement).unwrap();
    assert_eq!(
        journals
            .stable
            .get(&(ChildId::FIRST.index() as u32, 0))
            .unwrap(),
        original
    );
    drop(journals);
    drop(runtime);
    let reopened = ChildRows::<Journal>::open(&open(false), JOURNAL_KEY, false);
    assert_eq!(reopened.rows.len(), count);
    assert_eq!(
        reopened.rows[&ChildId::SECOND].0.worker.as_deref(),
        Some("changed")
    );
    let last = ChildId::service(count - 1).unwrap();
    assert_eq!(
        reopened.rows[&last].0.worker.as_deref(),
        Some(format!("child-{}", count - 1).as_str())
    );
}

#[test]
fn rows_reject_old_tags_and_truncation() {
    let mut bytes = Metadata::default().encode().unwrap();
    bytes[..4].copy_from_slice(b"CUJG");
    assert_eq!(
        Metadata::decode(&bytes).err(),
        Some("unsupported management record format")
    );
    let mut bytes = Journal::default().encode().unwrap();
    for end in 0..bytes.len() {
        assert!(Journal::decode(&bytes[..end]).is_err());
    }
    bytes[..4].copy_from_slice(b"CJID");
    assert!(Journal::decode(&bytes).is_err());
    let mut bytes = Artifact::Empty.encode().unwrap();
    bytes[..4].copy_from_slice(b"CAID");
    assert!(Artifact::decode(&bytes).is_err());
}

#[test]
fn application_custody_reopens_with_its_exact_arguments() {
    use canic_management_protocol::stored;
    let sources = stored::Sources {
        creation: stored::Delivery {
            reference: stored::Reference {
                upgrade_hooks: true,
                store: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
                manifest: ic_wasm_store_protocol::Manifest {
                    release: ic_wasm_store_protocol::Release {
                        name: "worker".into(),
                        version: "1".into(),
                    },
                    hash: [7; 32],
                    bytes: 1,
                    chunks: vec![[7; 32]],
                },
            },
            operation: [9; 32],
            state: stored::PinState::Retained,
            cache_deadline: Some(123),
        },
        upgrades: vec![],
    };
    assert_application_artifact_codec(&sources);
}

fn assert_application_artifact_codec(sources: &canic_management_protocol::stored::Sources) {
    use canic_management_protocol::application;
    let mut artifact = Artifact::Application(
        sources.clone(),
        application::Lifecycle {
            upgrade_hooks: true,
            creation: application::Arguments::new(vec![255; application::MAX_ARGUMENT_BYTES])
                .unwrap(),
            upgrades: vec![],
        },
    );
    let bytes = artifact.encode().unwrap();
    assert!(bytes.starts_with(Artifact::TAG));
    assert_eq!(Artifact::decode(&bytes).unwrap().encode().unwrap(), bytes);
    let mut old_tag = bytes;
    old_tag[..4].copy_from_slice(b"CUA4");
    assert!(Artifact::decode(&old_tag).is_err());
    let Artifact::Application(_, lifecycle) = &mut artifact else {
        unreachable!()
    };
    lifecycle.upgrades.push(application::Maintenance {
        operator: "2vxsx-fae".into(),
        arguments: application::Arguments::new(vec![1]).unwrap(),
        attempt: 1,
        phase: application::MaintenancePhase::Scheduled,
        requests: [None; 4],
        before: None,
        after: None,
    });
    assert!(
        artifact.encode().is_err(),
        "arguments cannot outlive their effect/source history"
    );
}

#[test]
#[ignore = "native upgrade history cost measurement"]
fn measure_upgrade_phase_write() {
    let slot = ChildId::FIRST;
    for count in [1, 100, 1000] {
        let memory = ic_storage::DefaultMemoryImpl::default();
        let runtime = canic::storage::bootstrap(memory, true, "manager", KEYS, 4096);
        let mut rows = ChildRows::<Journal>::open(&runtime, JOURNAL_KEY, true);
        let history = (0..count)
            .map(|version| upgrade::Status {
                approval: Some(upgrade::Approval {
                    manager: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
                    child: "ryjl3-tyaaa-aaaaa-aaaba-cai".into(),
                    previous_module: [1; 32],
                    module_hash: [2; 32],
                    execute_at_ns: version,
                    expires_at_ns: version + 1000,
                }),
                phase: upgrade::Phase::Ready,
                attempts: [1; 2],
                requests: [Some([3; 32]); 2],
                previous_version: Some(version),
                observed_version: Some(version + 1),
                failure: None,
            })
            .collect();
        let expected: Vec<_> = history;
        rows.set(
            slot,
            Journal(Default::default(), Default::default(), expected.clone()),
        )
        .unwrap();
        let start = std::time::Instant::now();
        for i in 0..200 {
            let mut value = rows.rows()[&slot].clone();
            value.1.attempts[0] = u8::from(i % 2 != 0);
            rows.set(slot, value).unwrap();
        }
        let full_row = start.elapsed() / 200;
        let start = std::time::Instant::now();
        for i in 0..200 {
            rows.update_upgrade(slot, |active| active.attempts[0] = u8::from(i % 2 != 0));
        }
        println!(
            "{count} completed upgrades: {full_row:?} full row, {:?} active head",
            start.elapsed() / 200
        );
        drop(rows);
        let reopened = ChildRows::<Journal>::open(&runtime, JOURNAL_KEY, false);
        assert_eq!(reopened.rows()[&slot].2, expected);
        assert_eq!(reopened.rows()[&slot].1.attempts[0], 1);
    }
}

#[test]
fn only_bound_metadata_requires_the_coordinator_aware_reader() {
    // The preceding executable retained exactly these three fields behind CMET.
    #[derive(serde::Serialize)]
    struct PreviousHead {
        maintenance: Option<store_maintenance::Status>,
        history: Vec<store_maintenance::Status>,
        bootstrap: Option<canic_management_protocol::stored::RootBootstrap>,
    }
    let previous = encode_record(
        b"CMET",
        &PreviousHead {
            maintenance: None,
            history: vec![],
            bootstrap: None,
        },
        Metadata::LIMITS,
    )
    .unwrap();
    let mut current = Metadata::decode(&previous).unwrap();
    assert_eq!(current.encode().unwrap(), previous);
    let binding = canic_management_protocol::coordinator::CoordinatorBinding {
        coordinator: "rrkah-fqaaa-aaaaa-aaaaq-cai".parse().unwrap(),
        subnet: "r7inp-6aaaa-aaaaa-aaabq-cai".parse().unwrap(),
    };
    current.coordinator = Some(binding);
    let bound = current.encode().unwrap();
    assert!(!bound.starts_with(b"CMET"));
    assert_eq!(Metadata::decode(&bound).unwrap().coordinator, Some(binding));
    assert!(Metadata::decode(&bound[..bound.len() - 1]).is_err());
}

#[test]
fn destination_grant_and_withdrawal_reopen_alongside_the_routing_roster() {
    use canic::topology::{
        attestation::trust::{RoleGrant, RoleTrustPolicy},
        routing::Roster,
    };
    use canic_management_protocol::coordinator::CoordinatorBinding;
    let memory = ic_storage::DefaultMemoryImpl::default();
    let open = |fresh| canic::storage::bootstrap(memory.clone(), fresh, "manager", KEYS, 4096);
    let binding = CoordinatorBinding {
        coordinator: "rrkah-fqaaa-aaaaa-aaaaq-cai".parse().unwrap(),
        subnet: "ryjl3-tyaaa-aaaaa-aaaba-cai".parse().unwrap(),
    };
    let mut rows = ChildRows::<Metadata>::open(&open(true), META_KEY, true);
    let mut head = Metadata {
        coordinator: Some(binding),
        routing: Some(Roster::default()),
        ..Default::default()
    };
    let predecessor = head.encode().unwrap();
    assert_eq!(
        Metadata::decode(&predecessor).unwrap().trust,
        RoleTrustPolicy::default()
    );
    let grant = RoleGrant {
        group: "users".into(),
        caller_type: "user_shard".into(),
        receiver_type: "discovery_hub".into(),
    };
    for (revision, grants) in [(1, vec![grant]), (2, vec![])] {
        head.trust = RoleTrustPolicy { revision, grants };
        rows.set(ChildId::FIRST, head.clone()).unwrap();
        drop(rows);
        rows = ChildRows::<Metadata>::open(&open(false), META_KEY, false);
        let reopened = &rows.rows()[&ChildId::FIRST];
        assert_eq!(reopened.trust, head.trust);
        assert_eq!(reopened.routing, head.routing);
        assert_eq!(reopened.coordinator, Some(binding));
    }
}
