//! Attach a schema owner's complete store roster to an admitted Storage directory.

use ic_platform_types::Principal;
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, RuntimeMemory, StableKey};
use sha2::{Digest, Sha256};

fn incarnation(key: &str, nonce: [u8; 16], owner: Principal) -> [u8; 16] {
    let digest = Sha256::new()
        .chain_update(key)
        .chain_update(nonce)
        .chain_update(owner.as_slice())
        .finalize();
    let mut id = [0; 16];
    id.copy_from_slice(&digest[..16]);
    id
}

/// Open the already admitted lease and derive its fresh-install incarnation.
/// # Panics
/// Traps when the declared key has no admitted lease.
#[must_use]
pub fn allocation(
    host: &MemoryRuntime<DefaultMemoryImpl>,
    key: &str,
    install: Option<([u8; 16], Principal)>,
) -> (RuntimeMemory<DefaultMemoryImpl>, Option<[u8; 16]>) {
    let operation = if install.is_some() {
        "create"
    } else {
        "reopen"
    };
    let memory = host
        .open_memory(&StableKey::parse(key).unwrap_or_else(|e| {
            ic_platform_runtime::system::trap(&format!(
                "{operation} database {key}: invalid key: {e:?}"
            ))
        }))
        .unwrap_or_else(|e| {
            ic_platform_runtime::system::trap(&format!(
                "{operation} database {key}: open allocation: {e:?}"
            ))
        });
    (
        memory,
        install.map(|(nonce, owner)| incarnation(key, nonce, owner)),
    )
}

/// Select all databases owned by an IC DB canister. The application's lifecycle
/// supplies the admitted directory and install identity to `database::attach`.
#[macro_export]
macro_rules! mount_db {
    (schema = $schema:path $(,)?) => {
        type __CanicDatabaseOwner = $schema;
        /// Databases declared by this canister schema.
        pub mod database {
            use super::__CanicDatabaseOwner as Owner;
            use ::ic_db::{CanisterSession, CompiledCanister, Principal};
            use $crate::db::store::{DefaultMemoryImpl, MemoryRuntime};
            $crate::__canic_report_mount!("canic:module:db");

            /// Stable keys to include in the application's Storage bootstrap.
            pub fn keys() -> Vec<&'static str> {
                Owner::STORES.iter().map(|store| store.key).collect()
            }

            /// Create on install or strictly reopen every store on upgrade.
            pub fn attach(host: &MemoryRuntime<DefaultMemoryImpl>, install: Option<([u8; 16], Principal)>) {
                $crate::attach_db_diagnostics!();
                let session = CanisterSession::<Owner>::try_attach(|store| {
                    let (memory, incarnation) = $crate::db::store::allocation(host, store.key, install);
                    let schema = (store.schema)();
                    match incarnation {
                        Some(id) => ::ic_db::Database::create(memory, schema, id),
                        None => ::ic_db::Database::open(memory, schema),
                    }.map(::ic_db::DatabaseSession::new).map_err(|cause| {
                        let operation = if install.is_some() { "create" } else { "reopen" };
                        format!("{operation} database {}: {cause:?}", store.key)
                    })
                }).unwrap_or_else(|cause| $crate::__private::runtime::system::trap(&cause));
                store::SESSION.with(|slot| assert!(slot.set(session).is_ok(), "duplicate database attachment"));
            }

            pub(crate) mod store {
                use super::{CanisterSession, Owner};
                std::thread_local! {
                    pub(super) static SESSION: std::cell::OnceCell<CanisterSession<Owner>> = const { std::cell::OnceCell::new() };
                }
                pub(crate) fn session() -> CanisterSession<Owner> {
                    SESSION.with(|slot| slot.get().expect("database lifecycle has not run").clone())
                }
            }
        }
    };
}
