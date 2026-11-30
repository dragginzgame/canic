//! Install or reopen one typed database after the actor admits its complete Storage directory.

mod schema;
pub use schema::allocation;

#[cfg(test)]
mod tests;

#[doc(hidden)]
pub use ic_storage::{DefaultMemoryImpl, MemoryRuntime, StableKey};

#[doc(hidden)]
#[macro_export]
macro_rules! __canic_db_store_type {
    () => {
        use ::ic_db::{Database, DatabaseSession, Schema};
        use std::cell::OnceCell;
        use $crate::db::store::StableKey;

        use $crate::db::store::{DefaultMemoryImpl, MemoryRuntime};

        /// Declare in actor-local state. The key and schema must match the retained database.
        struct Store {
            key: &'static str,
            schema: fn() -> Schema,
            database: OnceCell<DatabaseSession>,
        }

        impl Store {
            /// Declare the store without allocating memory, opening a database or exporting methods.
            pub const fn new(key: &'static str, schema: fn() -> Schema) -> Self {
                Self {
                    key,
                    schema,
                    database: OnceCell::new(),
                }
            }

            /// Attach the database to this heap. Fresh installation supplies its incarnation.
            /// Upgrade passes `None` and strictly opens the existing bytes.
            ///
            /// # Panics
            /// Traps on duplicate initialization, missing allocation, or any schema or DB refusal.
            /// Call from the lifecycle message so its failure rolls back adjacent state changes.
            pub fn attach(
                &self,
                host: &MemoryRuntime<DefaultMemoryImpl>,
                incarnation: Option<[u8; 16]>,
            ) {
                assert!(
                    self.database.get().is_none(),
                    "database already attached: {}",
                    self.key
                );
                let key = StableKey::parse(self.key).expect("database allocation key");
                let memory = host.open_memory(&key).expect("database allocation");
                let schema = (self.schema)();
                let db = match incarnation {
                    Some(id) => {
                        Database::create(memory, schema, id).expect("create declared database")
                    }
                    None => Database::open(memory, schema).expect("reopen declared database"),
                };
                assert!(
                    self.database.set(DatabaseSession::new(db)).is_ok(),
                    "database already attached: {}",
                    self.key
                );
            }

            /// Obtain a handle without borrowing database contents.
            /// # Panics
            /// Traps before lifecycle attachment.
            #[must_use]
            pub fn session(&self) -> DatabaseSession {
                self.database
                    .get()
                    .unwrap_or_else(|| panic!("database lifecycle has not run: {}", self.key))
                    .clone()
            }
        }
    };
}

/// Declare an actor-local database module with `attach` and `session`.
/// Supply the stable key and schema function owned by the custom lifecycle.
/// Use `mount_db!` for a compiled canister schema.
#[macro_export]
macro_rules! declare_db_store {
    ($vis:vis mod $name:ident, key = $key:expr, schema = $schema:path $(,)?) => {
        $vis mod $name {
            $crate::__canic_db_store_type!();

            $crate::__canic_report_mount!("canic:module:db");

            std::thread_local! { static STORE: Store = const { Store::new($key, $schema) }; }

            /// Attach using the actor's existing directory and install-only incarnation.
            pub fn attach(host: &MemoryRuntime<DefaultMemoryImpl>, incarnation: Option<[u8; 16]>) {
                $crate::attach_db_diagnostics!();
                STORE.with(|s| s.attach(host, incarnation));
            }

            /// Obtain a session for this attached database.
            /// # Panics
            /// Traps before attachment.
            #[must_use]
            pub fn session() -> DatabaseSession {
                STORE.with(Store::session)
            }


        }
    };
}

/// Obtain the attached session. In a schema-mounted role, IC DB selects the
/// store by entity type. Import the mounted `database` module beside this macro.
#[macro_export]
macro_rules! db {
    () => {
        database::store::session()
    };
}

/// Connect the application's IC DB log sink and metrics projection on install or reopen.
/// Schema and single-store mounts call this automatically. Native callers use IC DB’s standalone logger.
#[macro_export]
macro_rules! attach_db_diagnostics {
    () => {{
        $crate::metrics::register_db_report::<::ic_db::metrics::MetricsStorage>(
            || {
                // Canic’s log sink reads the IC clock and canister version.
                #[cfg(target_arch = "wasm32")]
                ::ic_db::logging::initialize_with_logger($crate::logging::record)
                    .expect("attach DB log sink");
            },
            || {
                let m = ::ic_db::metrics::snapshot();
                $crate::metrics::Report::Db {
                    queries: m.queries.into(),
                    query_failures: m.query_failures.into(),
                    examined: m.examined.into(),
                    fetched: m.fetched.into(),
                    returned: m.returned.into(),
                    output_bytes: m.output_bytes.into(),
                    commits: m.commits.into(),
                    commit_failures: m.commit_failures.into(),
                    job_starts: m.job_starts.into(),
                    job_resumes: m.job_resumes.into(),
                    job_failures: m.job_failures.into(),
                }
            },
        );
    }};
}
