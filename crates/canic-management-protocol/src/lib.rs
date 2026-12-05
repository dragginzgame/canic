//! Single-use child creation authority and retained evidence; no application data or runtime.

#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

pub mod application;
pub mod backup;
pub mod children;
pub mod coordinator;
pub mod custody;
pub mod publication;
pub mod store_maintenance;
pub mod stored;
pub mod upgrade;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One bounded publication envelope, including a transient Store chunk.
pub const PUBLICATION_LIMITS: ic_wire::Limits = publication::REQUEST_LIMITS;
/// Bounded Store executable replacement.
pub const STORE_INSTALL_LIMITS: ic_wire::Limits = store_maintenance::INSTALL_LIMITS;
/// Store metadata request budget.
pub const STORED_LIMITS: ic_wire::Limits = stored::LIMITS;

/// Read a small evidence projection without artifact bytes.
pub const STATUS: u64 = 21;
/// Test-build-only fault endpoint; production managers do not export it.
pub const INJECT: u64 = 23;
/// Fixed one-worker attachment ceiling.
pub const CREATION_CYCLES: u64 = 1_000_000_000_000;
/// Maximum approved creation debit or lifetime placement budget (100 trillion cycles).
pub const MAX_CREATION_BUDGET: u64 = 100_000_000_000_000;
/// Minimum liquid reserve retained alongside the worker attachment.
pub const RESERVE_CYCLES: u64 = 500_000_000_000;
/// Bounded operation evidence includes five hashes and two principal strings.
pub const LIMITS: ic_wire::Limits = ic_wire::Limits {
    allocation: 131_072,
    nodes: 2048,
    depth: 12,
    bytes: 4096,
};

/// Exact immutable controller-approved work. A slot cannot be reset or reused.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Approval {
    /// Exact manager principal on the caller-selected network.
    pub manager: String,
    /// SHA-256 of the retained raw Wasm.
    pub module_hash: [u8; 32],
    /// Total approved attachment. Dynamic workers use the fixed creation allowance.
    pub creation_cycles: u64,
    /// Earliest dispatch; may already have passed at admission. Future dispatch is within one hour.
    pub execute_at_ns: u64,
    /// Last time a new effect may be issued, at most ten minutes after dispatch.
    pub expires_at_ns: u64,
}

/// Committed phase. Issued states never dispatch the same effect again.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Phase {
    /// No authority admitted.
    #[default]
    Empty,
    /// One admitted creation waiting for its dispatch time.
    Scheduled,
    /// Creation issued; its irreplaceable principal has not committed.
    CreateIssued,
    /// Principal retained in a completed callback message.
    Created,
    /// Upload issued; chunk evidence has not committed.
    UploadIssued,
    /// Approved chunk observed or its reply retained.
    Uploaded,
    /// Installation issued; outcome has not committed.
    InstallIssued,
    /// Install reply committed; module/controller observation remains.
    Installed,
    /// Module and sole manager controller observed; readiness remains.
    Verified,
    /// Matching binding and worker-reported readiness observed.
    Ready,
    /// Deadline passed before the next effect; no renewal is admitted.
    Expired,
    /// A local reserve check prevented dispatch. The slot stays consumed.
    ReserveBlocked,
}

/// Bounded failure evidence, not permission to repeat a management effect.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Failure {
    /// Provider rejection with its original numeric code.
    Rejected(u32),
    /// Runtime failure with outcome not qualified as absent.
    Uncertain,
    /// Returned bytes could not be admitted.
    InvalidReply,
    /// Observation disagrees with the approved hash/controller or readiness.
    Mismatch,
    /// The runtime refused submission before queuing the call.
    NotSubmitted,
    /// The Store returned a definite refusal to prepare the pinned cache.
    CacheRefused(ic_wasm_store_protocol::CacheError),
}

/// Public operation evidence; never exports artifact bytes or private profiles.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Status {
    /// Original authority retained after every outcome.
    pub approval: Option<Approval>,
    /// Current committed phase.
    pub phase: Phase,
    /// Returned worker principal, only after retained creation evidence.
    pub worker: Option<String>,
    /// Creation, upload and install dispatch counts; each is at most one.
    pub attempts: [u8; 3],
    /// SHA-256 commitments to exact encoded management arguments in the same order.
    pub requests: [Option<[u8; 32]>; 3],
    /// Refund observed in the creation callback; absence preserves full uncertainty.
    pub creation_refund: Option<u128>,
    /// Most recent failure; a later observation can reconstruct evidence.
    pub failure: Option<Failure>,
    /// Management-observed module, distinct from the approval.
    pub observed_module: Option<Vec<u8>>,
    /// Current physical stable page use.
    pub stable_pages: u64,
}

/// Staging refusal; the unchanged original slot remains authoritative.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Refusal {
    /// Different work already owns the selected slot.
    Occupied,
    /// Artifact is oversized, exceeds its child record budget, is not raw Wasm, or has the wrong digest.
    Artifact,
    /// Wrong manager or cycle ceiling.
    Binding,
    /// Invalid dispatch/deadline interval.
    Time,
    /// Insufficient liquid cycles for attachment plus reserve.
    Reserve,
    /// Management definitively rejected the reserved service creation.
    CreationRejected(u32),
    /// The runtime refused creation before it was submitted.
    CreationNotSubmitted,
}

/// Hash exact artifact or management argument bytes.
#[must_use]
pub fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl Approval {
    /// Validate the owner, cycle ceiling and finite admission interval.
    /// # Errors
    /// Returns a binding or time refusal.
    pub fn validate(&self, manager: &str, now: u64) -> Result<(), Refusal> {
        if self.creation_cycles != CREATION_CYCLES {
            return Err(Refusal::Binding);
        }
        self.validate_service(manager, now)
    }

    /// Validate an explicit permanent service creation debit against the fleet ceiling.
    /// # Errors
    /// Refuses an invalid manager, amount or dispatch window.
    pub fn validate_service(&self, manager: &str, now: u64) -> Result<(), Refusal> {
        let a = self;
        if a.manager != manager
            || !(CREATION_CYCLES..=MAX_CREATION_BUDGET).contains(&a.creation_cycles)
        {
            return Err(Refusal::Binding);
        }
        if a.expires_at_ns <= now
            || a.execute_at_ns.saturating_sub(now) > 3_600_000_000_000
            || a.expires_at_ns <= a.execute_at_ns
            || a.expires_at_ns - a.execute_at_ns > 600_000_000_000
        {
            return Err(Refusal::Time);
        }
        Ok(())
    }
}
