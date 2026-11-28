//! Optional typed database mounts. The application owns its protocol, permissions,
//! schema, query construction and explicit storage/lifecycle hooks.
//! No database executor, registry or durable transport representation lives here.

#[cfg(all(test, feature = "db-store"))]
pub(crate) mod test_store {
    use ic_db::design::prelude::*;

    #[canister]
    pub(crate) struct Owner {}

    #[store(canister = Owner, key = "test.rows")]
    pub(crate) struct Rows {}
}

/// A retained database in one application-owned named allocation.
#[cfg(feature = "db-store")]
pub mod store;

#[doc(hidden)]
pub mod endpoint;
/// Passive bounded inspection contract, usable independently of the database engine.
pub mod inspection;

/// Fixed transport envelope, independent of the application's narrower work bounds.
pub const RPC_LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 65_536,
    allocation: 8 * 1024 * 1024,
    nodes: 65_536,
    depth: 32,
};
/// Surface presented to the application's synchronous pre-decode authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Read the executable schema fingerprint and ordinary database admission.
    Inspect,
    /// Application-defined bounded reads.
    Query,
    /// Application-defined atomic writes.
    Write,
}

/// Mount typed `canic_db_inspect`, `canic_db_query` and `canic_db_write` methods.
///
/// Inspection uses Canic’s fixed unit request and [inspection::Response].
/// `protocol` supplies the `QUERY` and `WRITE` IDs and their `QueryRequest/Reply` and `WriteRequest/Reply` types. Those
/// contracts belong to the application; no arbitrary database query is exposed.
/// `authorize(caller, Operation)` returns `Result<(), String>` before payload copy.
/// Inspect/query handlers receive `(caller, request)`; write receives
/// `(caller, request, time)`. All handlers are synchronous; reply failure traps.
/// An allowed operation may still need row/tenant checks inside its typed handler.
/// Mounting performs no initialization, grants no authority and exports no lifecycle.
// Rustfmt 1.100 repeatedly reindents multiline attributes in this macro body.
#[rustfmt::skip]
#[macro_export]
macro_rules! mount_db_endpoints {
    (protocol = $protocol:path, authorize = $authorize:path,
     inspect = $inspect:path, query = $query:path, write = $write:path $(,)?) => {
        $crate::mount_db_endpoints!(@method $crate::db::inspection, $authorize, $inspect, Inspect,
            query, "canic_db_inspect", INSPECT, Request, Response);
        $crate::mount_db_endpoints!(@method $protocol, $authorize, $query, Query,
            query, "canic_db_query", QUERY, QueryRequest, QueryReply);
        $crate::mount_db_endpoints!(@method $protocol, $authorize, $write, Write,
            update, "canic_db_write", WRITE, WriteRequest, WriteReply, time);
    };
    (@method $protocol:path, $authorize:path, $handle:path, $operation:ident,
     $mode:ident, $name:literal, $id:ident, $request:ident, $reply:ident $(, $time:ident)?) => {
        const _: () = {
            use $protocol as __canic_protocol;
            use __canic_protocol::{$id, $request, $reply};
            use $crate::db::{Operation, endpoint};
            use endpoint::api;
            use $crate::__private::runtime;

            fn __canic_admit() -> Result<(), String> {
                $authorize(api::caller(), Operation::$operation)?;
                endpoint::admit::<$id>()
            }

            $crate::__canic_builtin! {
                wire, $id, ($crate::db::RPC_LIMITS, $crate::db::RPC_LIMITS), runtime::$mode, $name, (
                    runtime = runtime,
                    guard = __canic_admit,
                    decode = endpoint::decode::<$request, $id>,
                    max_bytes = 65536,
                    on_error = endpoint::fail,
                    encode = endpoint::encode::<$reply, $id>,
                ),
                [] fn __canic_handle(request: $request) -> $reply {
                    $handle(api::caller(), request $(, api::$time())?)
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

#[cfg(feature = "db-store")]
const _: () = assert!(ic_db::QueryCursor::MAX_ENCODED_BYTES == MAX_CURSOR_BYTES);

/// Validate the DB frame before passing a continuation into a query.
/// # Errors
/// Returns the supplier's cursor refusal for an invalid frame.
#[cfg(feature = "db-store")]
pub fn decode_cursor(bytes: &CursorBytes) -> Result<ic_db::QueryCursor, ic_db::Error> {
    ic_db::QueryCursor::from_bytes(bytes.as_slice())
}

/// Project a DB continuation into its bounded transport representation.
/// # Panics
/// If the supplier produces a cursor exceeding its declared maximum.
#[cfg(feature = "db-store")]
#[must_use]
pub fn encode_cursor(cursor: &ic_db::QueryCursor) -> CursorBytes {
    CursorBytes::new(cursor.to_bytes()).expect("IC DB cursor exceeds its declared maximum")
}
