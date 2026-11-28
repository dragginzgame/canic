//! Bounded serial child upgrades, independent of the original creation approval.

#[cfg(test)]
mod tests;

use crate::{Failure, Refusal};
use serde::{Deserialize, Serialize};

/// Read committed upgrade evidence.
pub const STATUS: u64 = 25;
/// Observe the exact approval, including completed historical work.
pub const OBSERVE: u64 = 29;

/// Exact child, code transition and finite dispatch interval.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Approval {
    /// Enduring management owner.
    pub manager: String,
    /// Existing child; never a newly allocated output.
    pub child: String,
    /// Required installed module before upgrade.
    pub previous_module: [u8; 32],
    /// Approved replacement module.
    pub module_hash: [u8; 32],
    /// Earliest dispatch time in Unix nanoseconds; may already have passed at admission.
    pub execute_at_ns: u64,
    /// Last time a new effect can be issued.
    pub expires_at_ns: u64,
}

/// Committed progress; issued effects are never issued again.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Phase {
    /// No upgrade admitted.
    #[default]
    Empty,
    /// Bytes and authority retained, waiting for dispatch.
    Scheduled,
    /// Old module, sole controller and child version retained.
    Checked,
    /// Upload intent committed with outgoing call.
    UploadIssued,
    /// Approved chunk retained in the management chunk store.
    Uploaded,
    /// Upgrade intent committed with outgoing call.
    InstallIssued,
    /// Successful upgrade reply retained.
    Installed,
    /// Replacement module, controller and exact version increment observed.
    Verified,
    /// Application readiness observed after verification.
    Ready,
    /// Deadline prevented another effect; authority remains consumed.
    Expired,
    /// Reserve prevented another effect; authority remains consumed.
    ReserveBlocked,
    /// The exact child's stop was issued; reconcile observes and never reissues it.
    StopIssued,
    /// IC observed the child stopped, with callbacks drained before installation.
    Stopped,
    /// The verified replacement's start was issued; reconcile never reissues it.
    StartIssued,
    /// IC observed the verified replacement running; readiness remains to be checked.
    Started,
    /// The management canister definitively rejected the original install call.
    InstallRejected,
    /// Deadline reached after stop but before the install call.
    ExpiredStopped,
    /// Start was dispatched under this exact restart approval.
    RestartIssued([u8; 32]),
    /// Root observed the previous module running after the approved restart.
    Restarted([u8; 32]),
    /// The recovery finish hook was issued for the retained restart and reopening approvals.
    ReopenIssued([u8; 32], [u8; 32]),
    /// Root observed active admission with the original prepared evidence.
    Reopened([u8; 32], [u8; 32]),
}

/// Retained upgrade evidence, separate from creation evidence.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Status {
    /// Original immutable approval.
    pub approval: Option<Approval>,
    /// Committed phase.
    pub phase: Phase,
    /// Upload and upgrade dispatch counts, each at most one.
    pub attempts: [u8; 2],
    /// Hashes of exact encoded effect arguments.
    pub requests: [Option<[u8; 32]>; 2],
    /// Child version observed before dispatch; completion requires exactly one increment.
    pub previous_version: Option<u64>,
    /// Replacement version established by management observation.
    pub observed_version: Option<u64>,
    /// Failure does not grant retry authority.
    pub failure: Option<Failure>,
}

impl Approval {
    /// Validate target, code transition and finite dispatch interval.
    /// # Errors
    /// Returns a binding or time refusal.
    pub fn validate(
        &self,
        manager: &str,
        child: &str,
        previous: &[u8; 32],
        now: u64,
    ) -> Result<(), Refusal> {
        let a = self;
        if a.manager != manager
            || a.child != child
            || a.previous_module != *previous
            || a.module_hash == a.previous_module
        {
            return Err(Refusal::Binding);
        }
        if a.expires_at_ns <= now
            || a.execute_at_ns.saturating_sub(now) > 3_600_000_000_000
            || a.expires_at_ns <= a.execute_at_ns
            || a.expires_at_ns - a.execute_at_ns > 3_600_000_000_000
            || a.expires_at_ns.saturating_sub(now) > 3_600_000_000_000
        {
            return Err(Refusal::Time);
        }
        Ok(())
    }
}

impl Status {
    /// Whether recovery still has evidence of the original terminal install outcome.
    #[must_use]
    pub fn recovery_evidence_valid(&self) -> bool {
        let rejected =
            self.attempts == [1; 2] && matches!(self.failure, Some(crate::Failure::Rejected(_)));
        let never_issued = self.attempts[1] == 0 && self.requests[1].is_none();
        let valid = match self.phase {
            Phase::InstallRejected => rejected,
            Phase::ExpiredStopped => never_issued,
            Phase::RestartIssued(_)
            | Phase::Restarted(_)
            | Phase::ReopenIssued(..)
            | Phase::Reopened(..) => rejected || never_issued,
            _ => return true,
        };
        valid && self.observed_version.is_none()
    }
}
impl Phase {
    /// Approved restart and optional finish commitments reported in this phase.
    #[must_use]
    pub const fn recovery_commitments(self) -> Option<([u8; 32], Option<[u8; 32]>)> {
        match self {
            Self::RestartIssued(r) | Self::Restarted(r) => Some((r, None)),
            Self::ReopenIssued(r, f) | Self::Reopened(r, f) => Some((r, Some(f))),
            _ => None,
        }
    }
}

/// A separate controller decision to start the verified previous module.
/// The original child upgrade is never retried by this operation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Restart {
    /// Exact admitted upgrade, including target and previous module.
    pub upgrade: Approval,
    /// Terminal outcome the controller inspected.
    pub cause: RestartCause,
    /// Exclusive deadline for dispatch of the restart.
    pub expires_at_ns: u64,
}

/// Outcomes proving that the failed upgrade cannot still install its candidate.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RestartCause {
    /// IC rejected the installation with this code.
    Rejected(u32),
    /// Root reached its dispatch deadline after stopping and before installation.
    ExpiredStopped,
}

/// Controller-approved recovery of an unchanged stopped child.
pub const RESTART: u64 = ic_wire::method_id("canic.root.restart_failed_child.v1");

/// Operator codec for restarting the previous module.
#[cfg(feature = "endpoints")]
pub struct RestartFailedChild;
#[cfg(feature = "endpoints")]
impl canic::method::Contract for RestartFailedChild {
    const NAME: &'static str = "restart_failed_child";
    const ID: u64 = RESTART;
    const REQUEST: ic_wire::Limits = crate::LIMITS;
    const REPLY: ic_wire::Limits = crate::LIMITS;
    type Input = crate::children::Request<Restart>;
    type Output = Result<Status, Refusal>;
}

/// Separate controller approval to reopen a restarted module's prepared hook.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Reopen {
    /// Exact restart commitment reported by Root.
    pub restart: [u8; 32],
    /// Attempt previously prepared by this child.
    pub attempt: u64,
    /// Exclusive deadline for dispatching its finish hook.
    pub expires_at_ns: u64,
}
/// Method identity for the recovery finish hook.
pub const REOPEN: u64 = ic_wire::method_id("canic.root.reopen_restarted_child.v1");
/// Native operator contract for explicitly reopening admission after restart.
#[cfg(feature = "endpoints")]
pub struct ReopenRestartedChild;
#[cfg(feature = "endpoints")]
impl canic::method::Contract for ReopenRestartedChild {
    const NAME: &'static str = "reopen_restarted_child";
    const ID: u64 = REOPEN;
    const REQUEST: ic_wire::Limits = crate::LIMITS;
    const REPLY: ic_wire::Limits = crate::LIMITS;
    type Input = crate::children::Request<Reopen>;
    type Output = Result<Status, Refusal>;
}
