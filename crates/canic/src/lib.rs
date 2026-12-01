//! Small contracts and explicitly selected actor adapters.
//! No host dependencies or management surface enters a Wasm consumer.

// Endpoint attributes use the same absolute crate path in Canic and in applications.
extern crate self as canic;

#[cfg(feature = "endpoints")]
#[doc(hidden)]
pub mod __private {
    pub use ic_platform_runtime as runtime;
}

/// Optional caller-bound Auth endpoints; lifecycle remains explicit.
#[cfg(feature = "auth")]
pub mod auth;

#[cfg(feature = "endpoints")]
mod frame;

/// Optional Blob endpoint composition; no implicit lifecycle or service activation.
#[cfg(feature = "blob")]
pub mod blob;

/// Passive database inspection and optional actor mounts.
pub mod db;

/// Fresh platform requests and an optional supplier with shared diagnostics.
#[cfg(feature = "raw-rand")]
pub mod entropy;

pub mod guard;

/// Opt-in Jobs runtime. The application owns job binding and timer initialization.
#[cfg(feature = "jobs")]
pub use ic_jobs as jobs;

/// Explicit lifecycle hooks independent of storage and Auth.
#[cfg(feature = "endpoints")]
pub mod lifecycle;

/// Bounded operational diagnostics owned by the hosting canister.
#[cfg(feature = "endpoints")]
pub mod logging;

pub mod method;

#[cfg(feature = "endpoints")]
pub mod funding;

/// Passive operational reports. Canic actors export one guarded reader.
pub mod metrics;

/// Application-owned readiness with an explicit replicated endpoint mount.
pub mod readiness;

pub mod recovery;

mod wire;

/// Actor composition for Auth-enrolled stateful hubs and shards.
#[cfg(feature = "receiver-role")]
pub mod role;

#[cfg(feature = "storage")]
pub mod storage;

/// Optional runtime shard assignment and lookup for application hubs.
#[cfg(feature = "sharding")]
pub mod sharding;

/// Fleet-approved shard installation context.
#[cfg(feature = "endpoints")]
pub mod topology;

#[cfg(feature = "endpoints")]
#[doc(hidden)]
pub use canic_macros::{__canic_query, __canic_update};
#[cfg(feature = "endpoints")]
pub use canic_macros::{attested_method, method_descriptor, query, update};
#[cfg(feature = "endpoints")]
pub use canic_macros::{shard_pool, worker_pool};

/// Emit a local build-report marker without adding an IC export.
#[doc(hidden)]
#[macro_export]
macro_rules! __canic_report_mount {
    ($section:expr) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            #[used]
            #[allow(unsafe_code, reason = "Wasm custom section for local build reporting")]
            #[unsafe(link_section = $section)]
            static MODULE: u8 = 1;
        };
    };
}

/// Opt-in host inventory. Normal canister builds omit the collectors.
#[cfg(all(feature = "inspection", not(target_arch = "wasm32")))]
pub mod inspection;

#[cfg(all(feature = "inspection", not(target_arch = "wasm32")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __canic_inspect {
    (@root wire, $side:ident, $ty:ty) => {
        |schemas| {
            use $crate::inspection::Describe as _;
            (&&$crate::inspection::Type::<$ty>(::core::marker::PhantomData)).describe(schemas)
        }
    };
    (@root blob, $side:ident, $ty:ty) => {
        $crate::inspection::transport_root::<
            $ty,
            $crate::inspection::Message<$crate::blob::transport::inspection::Schema<$ty>>,
        >
    };
    (@root issuer, $side:ident, $ty:ty) => {
        $crate::inspection::issuer_root::<$ty>
    };
    (@root auth, request, $ty:ty) => {
        $crate::inspection::transport_root::<$ty, $ty>
    };
    (@root auth, reply, $ty:ty) => {
        $crate::inspection::transport_root::<$ty, $crate::inspection::Message<$ty>>
    };
    (@root auth_unit, $side:ident, $ty:ty) => {
        $crate::inspection::transport_root::<$ty, $crate::inspection::Message<$ty>>
    };
    (@limits $value:expr) => {{
        let limits = $value;
        $crate::inspection::FrameLimits {
            bytes: limits.bytes,
            allocation: limits.allocation,
            nodes: limits.nodes,
            depth: limits.depth,
        }
    }};
    ($source:ident, $name:expr, $mode:ident, $id:expr, $input:ty, $output:ty, $request:expr, $reply:expr $(, $mounted:expr)?) => {
        $crate::inspection::inventory::submit! {
            $crate::inspection::Declaration {
                module: module_path!(), name: $name, mode: stringify!($mode), id: $id,
                request_limits: $crate::__canic_inspect!(@limits $request),
                reply_limits: $crate::__canic_inspect!(@limits $reply),
                request: $crate::__canic_inspect!(@root $source, request, $input),
                reply: $crate::__canic_inspect!(@root $source, reply, $output),
            }
        }
    };
}

// Keep display signatures with the exact Wasm exports, including stripped builds.
#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
#[macro_export]
macro_rules! __canic_inspect {
    ($source:ident, $name:expr, $mode:ident, $id:expr, $input:ty, $output:ty, $request:expr, $reply:expr) => {
        $crate::__canic_inspect!(
            $source, $name, $mode, $id, $input, $output, $request, $reply, false
        );
    };
    ($source:ident, $name:expr, $mode:ident, $id:expr, $input:ty, $output:ty, $request:expr, $reply:expr, $mounted:expr) => {
        const _: () = {
            const TYPES: &str = concat!(stringify!($input), "\0", stringify!($output));
            const DISTINCT_REPLY: bool = ($request).bytes != ($reply).bytes
                || ($request).allocation != ($reply).allocation
                || ($request).nodes != ($reply).nodes
                || ($request).depth != ($reply).depth;
            // All fields have byte alignment, including the little-endian limit words.
            #[repr(C)]
            struct Record {
                flags: u8,
                request: [[u8; 4]; 4],
                reply: [[[u8; 4]; 4]; DISTINCT_REPLY as usize],
                types: [u8; TYPES.len()],
            }
            const fn words(limits: $crate::method::Limits) -> [[u8; 4]; 4] {
                [
                    (limits.bytes as u32).to_le_bytes(),
                    (limits.allocation as u32).to_le_bytes(),
                    (limits.nodes as u32).to_le_bytes(),
                    (limits.depth as u32).to_le_bytes(),
                ]
            }
            #[used]
            #[allow(
                unsafe_code,
                reason = "Wasm custom section for local endpoint inspection"
            )]
            #[unsafe(link_section = concat!("canic:endpoint:v1:", stringify!($mode), ":", $name))]
            static ENDPOINT: Record = Record {
                flags: ($mounted as u8) | ((DISTINCT_REPLY as u8) << 1),
                request: words($request),
                reply: [words($reply); DISTINCT_REPLY as usize],
                types: *TYPES.as_bytes().first_chunk().unwrap(),
            };
        };
    };
}

#[cfg(all(not(feature = "inspection"), not(target_arch = "wasm32")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __canic_inspect {
    ($($tokens:tt)*) => {};
}

/// Mount a built-in framed endpoint and describe the same signature to an opted-in host.
#[doc(hidden)]
#[macro_export]
macro_rules! __canic_builtin {
    ($source:ident, $id:expr, ($request:expr, $reply:expr), $platform:ident :: $mode:ident, $name:literal, ($($options:tt)*),
     [$($async:ident)?] fn $handler:ident($arg:tt : $input:ty $(,)?) -> $output:ty $body:block) => {
        $crate::__canic_inspect!($source, $name, $mode, $id, $input, $output, $request, $reply, true);
        #[$platform::$mode(name = $name, $($options)*)]
        $($async)? fn $handler($arg: $input) -> $output $body
    };
}
