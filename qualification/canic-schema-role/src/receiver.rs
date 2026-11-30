//! Paired receivers differ only in their selected Blob participant.
use crate::database;

#[cfg(all(feature = "funding-project", not(feature = "blob-receiver")))]
canic::mount_receiver_lifecycle! {
    parent_storage_key = "witness.parent.v1", authority = "witness",
    suppliers = crate::receiver::payer::GROUPS => crate::receiver::payer::attach,
    auth_read = "read",
}

#[cfg(all(feature = "funding-project", not(feature = "blob-receiver")))]
mod payer {
    use canic::{auth::install::Install, role::RoleStorage, storage::StorageGroup, topology};
    pub(super) const GROUPS: &[StorageGroup<'static>] = &[StorageGroup {
        authority: "hub",
        prefix: "hub.",
        keys: &[crate::funding::KEY],
    }];

    pub(super) fn attach(storage: &RoleStorage, install: Option<&Install>) {
        let operator = install.map(|install| {
            let child = topology::Install::decode(&install.application).unwrap();
            topology::directory::ServiceInstall::decode(&child.application)
                .unwrap()
                .funding_operator
        });
        ic_timers::initialize().unwrap();
        canic_management::funding::open(storage, crate::funding::KEY, operator);
    }
}

#[cfg(not(any(feature = "blob-receiver", feature = "funding-project")))]
canic::mount_receiver_lifecycle! {
    parent_storage_key = "witness.parent.v1", authority = "witness",
    auth_read = "read",
}

#[cfg(all(feature = "blob-receiver", not(feature = "copy-target")))]
canic::mount_receiver_lifecycle! {
    parent_storage_key = "witness.parent.v1", authority = "witness",
    suppliers = crate::receiver::blob::GROUPS => crate::receiver::blob::attach,
    auth_read = "read",
}

#[cfg(feature = "copy-target")]
mod target {
    use super::{blob, database};
    use canic::{auth::install::Install, role, storage::StorageGroup};

    const KEY: &str = "witness.indexed.v1";
    const PARENT: &str = "witness.parent.v1";

    canic::mount_auth_lifecycle!(storage = open);
    canic::mount_auth_session!(read = "read");
    canic::mount_readiness_endpoint!(role::shard_readiness);
    role::mount_directory!();

    fn open(install: Option<&Install>) -> role::RoleStorage {
        assert!(
            install.is_none(),
            "fixture requires an installed predecessor"
        );
        let mut keys = database::keys();
        if !cfg!(feature = "admit-copy-target") {
            keys.push(KEY);
        }
        let application = StorageGroup {
            authority: "witness",
            prefix: "witness.",
            keys: &keys,
        };
        let host = if cfg!(feature = "admit-copy-target") {
            role::admit_child_db_target(application, blob::GROUPS, PARENT, None, KEY)
        } else {
            role::open_child(None, application, blob::GROUPS, PARENT, None).0
        };
        let target = host
            .open_memory(&ic_storage::StableKey::parse(KEY).unwrap())
            .unwrap();
        assert_eq!(
            target.size(),
            0,
            "allocation admission must leave copying to the operator"
        );
        database::attach(&host, None);
        blob::attach(&host, None);
        host
    }
}

#[canic::query]
fn receiver_binding() -> (Option<ic_db::Principal>, Option<String>) {
    (canic::topology::parent(), canic::topology::canister_type())
}

#[cfg(feature = "blob-receiver")]
mod blob {
    use canic::{
        auth::install::Install,
        blob::supplier::{
            caffeine::ManifestLimits,
            local::{
                Limits,
                persistence::{STORAGE_AUTHORITY, STORAGE_KEY},
            },
            protocol::{Command, Installation},
        },
        role::RoleStorage,
        storage::StorageGroup,
    };

    pub(super) const GROUPS: &[StorageGroup<'static>] = &[StorageGroup {
        authority: STORAGE_AUTHORITY,
        prefix: "blob.",
        keys: &[STORAGE_KEY],
    }];

    pub(super) fn attach(storage: &RoleStorage, install: Option<&Install>) {
        let id = ic_platform_runtime::system::canister_self();
        let memory = storage
            .open_memory(&ic_storage::StableKey::parse(STORAGE_KEY).unwrap())
            .unwrap();
        let fresh = install.map(|input| Installation {
            application: id,
            manager: input.root,
            limits: Limits {
                manifest: ManifestLimits {
                    max_content_bytes: 100.try_into().unwrap(),
                    max_chunks: 1.try_into().unwrap(),
                    max_headers: 1.try_into().unwrap(),
                    max_header_bytes: 100.try_into().unwrap(),
                },
                uploads: 1.try_into().unwrap(),
                references: 1.try_into().unwrap(),
                logical_bytes: 100.try_into().unwrap(),
                exposure_bytes: 100.try_into().unwrap(),
            },
        });
        let mut service =
            canic::blob::open_service(memory, id, fresh).expect("open Blob in its granted lease");
        if install.is_some() {
            service
                .execute(ic_platform_runtime::system::caller(), Command::Drain(1), 0)
                .unwrap();
        }
        assert!(service.is_drained(), "retained Blob maintenance state");
    }
}
