//! Optional typed database mounts. The application owns its protocol, permissions,
//! schema, query construction and explicit storage/lifecycle hooks.
//! No database executor, registry or durable transport representation lives here.

#[cfg(all(test, any(feature = "db-store", feature = "provisioning")))]
pub(crate) mod test_store {
    use ic_db::design::prelude::*;

    #[canister]
    pub(crate) struct Owner {}

    #[store(canister = Owner, key = "test.rows")]
    pub(crate) struct Rows {}
}

/// Bounded read-only contract for an Explorer host.
pub mod browse;

/// A retained database in one application-owned named allocation.
#[cfg(feature = "db-store")]
pub mod store;

#[cfg(feature = "endpoints")]
#[doc(hidden)]
pub mod endpoint;
/// Passive bounded inspection contract, usable independently of the database engine.
pub mod inspection;

/// Mount the authorized status query for the store designated by the application.
/// The guard runs before request decoding. The handler returns the store's status.
#[cfg(feature = "endpoints")]
#[rustfmt::skip]
#[macro_export]
macro_rules! mount_db_inspection {
    (authorize = $authorize:path, inspect = $inspect:path $(,)?) => {
        const _: () = {
            use $crate::__private::runtime;
            use $crate::db::{inspection, endpoint};

            fn admit() -> Result<(), String> {
                $authorize(runtime::system::caller())?;
                endpoint::admit()
            }

            $crate::__canic_builtin! {
                wire, inspection::INSPECT, (inspection::LIMITS, inspection::LIMITS), runtime::query, "canic_db_inspect", (
                    runtime = runtime, guard = admit, decode = endpoint::decode,
                    max_bytes = 256, on_error = endpoint::fail, encode = endpoint::encode,
                ),
                [] fn __canic_inspect((): ()) -> inspection::Response {
                    $inspect()
                }
            }
        };
    };
}

/// The endpoint contract admits up to 546 bytes for a DB continuation.
/// Passive clients can use it without linking the database engine.
pub type CursorBytes = ic_wire::Bytes<MAX_CURSOR_BYTES>;

/// Maximum byte length of the cursor in the Canic DB endpoint contract.
pub const MAX_CURSOR_BYTES: usize = 546;
