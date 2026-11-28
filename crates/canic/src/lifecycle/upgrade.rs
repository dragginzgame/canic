//! Controller-driven upgrade coordination outside the IC install transaction.
use serde::{Deserialize, Serialize};

/// Prepare the running predecessor.
pub const PREPARE: u64 = ic_wire::method_id("canic.child.prepare_upgrade.v1");
/// Finish the running successor.
pub const FINISH: u64 = ic_wire::method_id("canic.child.finish_upgrade.v1");
/// Bounded request and reply frames for the two hooks.
pub const LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 8192,
    allocation: 65536,
    nodes: 8192,
    depth: 16,
};

/// Observe without changing admission, or apply the approved attempt.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum Request {
    /// Return current durable progress without dispatching an effect.
    Observe,
    /// Fence ordinary work for this exact attempt.
    Prepare(u64),
    /// Reopen only if the child still holds the exact prepared custody.
    Finish {
        /// Previously prepared attempt.
        attempt: u64,
        /// Evidence retained by Root before stopping the child.
        evidence: ic_wire::Bytes<4096>,
    },
}

/// Current admission under the attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum Admission {
    /// Ordinary work is admitted.
    Active,
    /// Preparation began but outstanding work is still draining.
    Pending,
    /// Preparation is complete and ordinary work is fenced.
    Prepared,
}

/// Evidence remains identical across stop, upgrade, start and finish for an attempt.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Progress {
    /// Child's retained attempt.
    pub attempt: u64,
    /// Child-owned admission state.
    pub admission: Admission,
    /// Application-defined custody bytes, independent of the admission flag.
    pub evidence: ic_wire::Bytes<4096>,
}

#[doc(hidden)]
pub mod endpoint {
    use super::{LIMITS, Progress, Request};
    pub use crate::frame::fail;
    pub fn admit<const ID: u64>() -> Result<(), String> {
        crate::guard::require_controller().map_err(str::to_owned)?;
        crate::frame::admit(ID, LIMITS, "upgrade hook request size")
    }
    pub fn decode<const ID: u64>(bytes: &[u8]) -> Result<Request, ic_wire::Error> {
        crate::frame::decode(bytes, ID, LIMITS)
    }
    #[allow(clippy::needless_pass_by_value)]
    pub fn encode<const ID: u64>(value: Option<Progress>) -> Result<Vec<u8>, ic_wire::Error> {
        crate::frame::encode(&value, ID, LIMITS)
    }
}

/// Mount both controller-only upgrade hooks. Handlers receive a request and
/// return current progress, or None when the attempt or caller is refused.
#[macro_export]
macro_rules! mount_upgrade_hooks {
    (prepare = $prepare:path, finish = $finish:path $(,)?) => {
        $crate::mount_upgrade_hooks!(@one PREPARE, "canic_prepare_upgrade", $prepare);
        $crate::mount_upgrade_hooks!(@one FINISH, "canic_finish_upgrade", $finish);
    };
    (@one $id:ident, $name:literal, $handle:path) => {
        const _: () = {
            use $crate::__private::runtime;
            use $crate::lifecycle::upgrade::{endpoint, Progress, Request, LIMITS, $id};
            $crate::__canic_builtin! {
                wire, $id, (LIMITS, LIMITS), runtime::update, $name, (
                    runtime = runtime,
                    guard = endpoint::admit::<$id>,
                    decode = endpoint::decode::<$id>,
                    max_bytes = 8192,
                    on_error = endpoint::fail,
                    encode = endpoint::encode::<$id>,
                ),
                [] fn hook(input: Request) -> Option<Progress> {
                    match (&input, $id) {
                        (Request::Prepare(_), $crate::lifecycle::upgrade::FINISH)
                        | (Request::Finish { .. }, $crate::lifecycle::upgrade::PREPARE) => None,
                        _ => $handle(input),
                    }
                }
            }
        };
    };
}
