use super::*;
use ic_storage::VectorMemory;
use std::panic::{AssertUnwindSafe, catch_unwind};

const KEY: &str = "example.worker.record.v1";
const KEYS: &[&str] = &[KEY, "example.worker.index.v1"];

#[test]
fn lower_level_directory_reopens_with_its_original_ids_and_cells() {
    let backing = VectorMemory::default();
    let config = StorageConfig::default();
    let mut old = MemoryRuntime::new(backing.clone()).unwrap();
    old.bootstrap(
        &SealedDeclarationSnapshot::new(
            KEYS.iter()
                .map(|key| MemoryRequest::new("worker", key).unwrap())
                .collect(),
        )
        .unwrap(),
        &AllocationGrants::new(vec![
            MemoryAuthority::new("worker", "example.worker.").unwrap(),
        ])
        .unwrap(),
        &GenericAllocationPolicy,
    )
    .unwrap();
    let keys = KEYS
        .iter()
        .map(|key| StableKey::parse(key).unwrap())
        .collect::<Vec<_>>();
    let ids = keys
        .iter()
        .map(|key| old.allocation_id(key).unwrap())
        .collect::<Vec<_>>();
    drop(cell(&old, KEY, 32, Some(vec![7, 9])));
    drop(old);
    let open = |keys: &[&str], config| {
        bootstrap_with_prefix(
            backing.clone(),
            false,
            "worker",
            "example.worker.",
            keys,
            config,
        )
    };
    for (names, config) in [
        (&[KEY][..], config),
        (&[KEY, "example.worker.missing.v1"][..], config),
        (
            KEYS,
            StorageConfig {
                allocations: 1,
                ..config
            },
        ),
    ] {
        assert!(catch_unwind(AssertUnwindSafe(|| open(names, config))).is_err());
    }
    let retained = open(KEYS, config);
    for (key, id) in keys.iter().zip(ids) {
        assert_eq!(retained.allocation_id(key), Some(id));
    }
    assert!(catch_unwind(AssertUnwindSafe(|| cell(&retained, KEY, 1, None))).is_err());
    assert_eq!(cell(&retained, KEY, 32, None).get(), &[7, 9]);
}

#[test]
fn fresh_explicit_grant_admits_only_its_prefix() {
    let fresh = |keys: &[&str]| {
        bootstrap_with_prefix(
            VectorMemory::default(),
            true,
            "worker",
            "example.worker.",
            keys,
            StorageConfig::default(),
        )
    };
    assert!(catch_unwind(|| fresh(&["worker.record.v1"])).is_err());
    assert!(
        fresh(KEYS)
            .allocation_id(&StableKey::parse(KEY).unwrap())
            .is_some()
    );
}

#[test]
fn composed_bootstrap_reopens_both_owners_and_refuses_changed_membership_and_grants() {
    let memory = VectorMemory::default();
    let app = StorageGroup {
        authority: "directory",
        prefix: "directory.",
        keys: &["directory.rows.v1"],
    };
    let auth = StorageGroup {
        authority: "auth",
        prefix: "auth.receiver.",
        keys: &["auth.receiver.engine.v1", "auth.receiver.host.v1"],
    };
    let open = |fresh, groups: &[StorageGroup<'_>]| {
        bootstrap_groups(memory.clone(), fresh, groups, StorageConfig::default())
    };
    drop(open(true, &[app, auth]));
    assert!(catch_unwind(AssertUnwindSafe(|| open(false, &[app]))).is_err());
    let swapped = StorageGroup {
        keys: auth.keys,
        ..app
    };
    assert!(catch_unwind(AssertUnwindSafe(|| open(false, &[app, swapped]))).is_err());
    drop(open(false, &[app, auth]));
}

#[test]
fn a_copy_target_extends_only_the_exact_predecessor_directory() {
    let memory = VectorMemory::default();
    let app = StorageGroup {
        authority: "worker",
        prefix: "example.worker.",
        keys: &[KEY],
    };
    let supplier = StorageGroup {
        authority: "supplier",
        prefix: "other.",
        keys: &["other.data.v1"],
    };
    let groups = [app, supplier];
    let config = StorageConfig::default();
    let old = bootstrap_groups(memory.clone(), true, &groups, config);
    let prior_ids = |runtime: &MemoryRuntime<VectorMemory>| {
        [KEY, "other.data.v1"].map(|name| {
            runtime
                .allocation_id(&StableKey::parse(name).unwrap())
                .unwrap()
        })
    };
    let ids = prior_ids(&old);
    drop(cell(&old, KEY, 16, Some(vec![1, 2])));
    drop(cell(&old, "other.data.v1", 16, Some(vec![3, 4])));
    drop(old);

    let target = "example.worker.indexed.v1";
    let admit = |expected: &[StorageGroup<'_>], name: &str, config| {
        bootstrap_directory(memory.clone(), false, expected, config, Some((&app, name)))
    };
    for (expected, name, budget) in [
        (groups, "other.new.v1", config),
        (groups, KEY, config),
        (
            [
                app,
                StorageGroup {
                    keys: &["other.unknown.v1"],
                    ..supplier
                },
            ],
            target,
            config,
        ),
        (
            groups,
            target,
            StorageConfig {
                allocations: 2,
                ..config
            },
        ),
    ] {
        assert!(catch_unwind(AssertUnwindSafe(|| admit(&expected, name, budget))).is_err());
        let old = bootstrap_groups(memory.clone(), false, &groups, config);
        assert_eq!(prior_ids(&old), ids);
        assert_eq!(cell(&old, KEY, 16, None).get(), &[1, 2]);
        assert_eq!(cell(&old, "other.data.v1", 16, None).get(), &[3, 4]);
    }
    let extended = admit(&groups, target, config);
    assert_eq!(prior_ids(&extended), ids);
    assert_eq!(
        extended
            .open_memory(&StableKey::parse(target).unwrap())
            .unwrap()
            .size(),
        0
    );
    drop(extended);
    let extended = bootstrap_groups(
        memory,
        false,
        &[
            StorageGroup {
                keys: &[KEY, target],
                ..app
            },
            supplier,
        ],
        config,
    );
    assert_eq!(prior_ids(&extended), ids);
    assert_eq!(cell(&extended, "other.data.v1", 16, None).get(), &[3, 4]);
}
