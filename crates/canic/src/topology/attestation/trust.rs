//! Directional cross-subnet role grants and their receiver-bound observations.
use super::{Contract, Principal, wire};
use serde::{Deserialize, Serialize};

/// Maximum age of a cross-Root trust observation, measured from refresh start.
pub const TRUST_LIFETIME_NS: u64 = 300_000_000_000;

/// One destination-approved relationship between installed types.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct RoleGrant {
    /// Fleet operator's source subnet group.
    pub group: String,
    /// Role that the source may attest.
    pub caller_type: String,
    /// Installed type allowed to receive this proof.
    pub receiver_type: String,
}

/// Complete operator-approved policy for one destination Root.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct RoleTrustPolicy {
    /// Consecutive revision. Zero denotes the original empty state.
    pub revision: u64,
    /// Unique grants in ascending group, caller and receiver order.
    pub grants: Vec<RoleGrant>,
}

impl RoleTrustPolicy {
    /// Check the bounded canonical form before approval or reopen.
    #[must_use]
    pub fn valid(&self) -> bool {
        (self.revision != 0 || self.grants.is_empty())
            && self.grants.len() <= 32
            && self.grants.windows(2).all(|w| w[0] < w[1])
            && self.grants.iter().all(|g| {
                [&g.group, &g.caller_type, &g.receiver_type]
                    .into_iter()
                    .all(|name| crate::topology::directory::check_name(name).is_ok())
            })
    }
}

/// Trust for one issuer and the receiver making the request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct RoleTrust {
    /// Exact approved Ed25519 verifying key.
    pub key: [u8; 32],
    /// Source roles permitted at this receiver.
    pub caller_types: Vec<String>,
    /// Exclusive expiry in IC nanoseconds, fixed before membership lookup.
    pub expires_at_ns: u64,
    /// Destination policy revision used by this observation.
    pub policy_revision: u64,
    /// Source membership revision used by this observation.
    pub membership_revision: u64,
}

/// Refusal during grant administration or receiver refresh.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum TrustError {
    /// Invalid or noncanonical policy.
    Invalid,
    /// Another policy revision already won.
    Conflict,
    /// The configured authorities did not grant this relationship.
    Denied,
    /// The Coordinator could not supply a current observation.
    Unavailable,
}

/// Replace the whole destination policy under explicit controller approval.
pub struct SetRoleTrust;
impl Contract for SetRoleTrust {
    const NAME: &'static str = "set_role_trust";
    const ID: u64 = wire::method_id("canic.root.set_role_trust.v1");
    type Input = RoleTrustPolicy;
    type Output = Result<(), TrustError>;
}

/// Inspect a destination's retained policy.
pub struct ReadRoleTrust;
impl Contract for ReadRoleTrust {
    const NAME: &'static str = "read_role_trust";
    const ID: u64 = wire::method_id("canic.root.read_role_trust.v1");
    type Input = ();
    type Output = RoleTrustPolicy;
}

/// Obtain a time-bounded issuer observation from the receiver's installing Root.
pub struct ResolveRoleTrust;
impl Contract for ResolveRoleTrust {
    const NAME: &'static str = "resolve_role_trust";
    const ID: u64 = wire::method_id("canic.root.resolve_role_trust.v1");
    type Input = Principal;
    type Output = Result<RoleTrust, TrustError>;
}

#[cfg(feature = "role-verification")]
mod receiver {
    use super::{ResolveRoleTrust, RoleTrust, TRUST_LIFETIME_NS, TrustError};
    use crate::topology::attestation::TRUST;
    use ic_platform_runtime::system;
    use ic_platform_types::Principal;
    use std::{cell::RefCell, collections::BTreeMap};

    // Pending refreshes and cached issuers share the same bound. An abandoned
    // refresh can occupy a slot only until its original deadline.
    #[derive(Default)]
    struct Cache {
        sequence: u64,
        entries: BTreeMap<Principal, Entry>,
    }
    struct Entry {
        pending: Option<u64>,
        deadline: u64,
        trust: Option<RoleTrust>,
    }
    thread_local! { static CACHE: RefCell<Cache> = RefCell::default(); }

    pub(in crate::topology::attestation) fn cached<T>(
        root: Principal,
        f: impl FnOnce(&RoleTrust) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        CACHE.with_borrow(|c| {
            let trust = c
                .entries
                .get(&root)
                // Fence the old grant before the refresh await. Even if the
                // application later traps, an observed withdrawal cannot reopen it.
                .filter(|e| e.pending.is_none())
                .and_then(|e| e.trust.as_ref())
                .filter(|t| system::time() < t.expires_at_ns)
                .ok_or("role trust unavailable")?;
            f(trust)
        })
    }

    /// Refresh from the receiver's own installing Root. A definite refusal clears
    /// the cached grant. A delayed older reply cannot restore it.
    /// # Errors
    /// Refuses an unavailable installer, an unapproved source or a stale reply.
    pub async fn refresh_role_trust(source: Principal) -> Result<u64, TrustError> {
        let local = TRUST
            .with(|slot| slot.get().map(|v| v.root))
            .ok_or(TrustError::Denied)?;
        if source == local || source.as_slice().last() != Some(&1) {
            return Err(TrustError::Invalid);
        }
        let now = system::time();
        let deadline = now
            .checked_add(TRUST_LIFETIME_NS)
            .ok_or(TrustError::Unavailable)?;
        let sequence = CACHE.with_borrow_mut(|c| {
            c.entries.retain(|_, entry| entry.deadline > now);
            if c.entries.len() >= 128 && !c.entries.contains_key(&source) {
                return Err(TrustError::Unavailable);
            }
            c.sequence = c.sequence.checked_add(1).ok_or(TrustError::Unavailable)?;
            let sequence = c.sequence;
            let entry = c.entries.entry(source).or_insert(Entry {
                pending: None,
                deadline,
                trust: None,
            });
            if entry.pending.is_some() {
                return Err(TrustError::Conflict);
            }
            entry.pending = Some(sequence);
            entry.deadline = deadline;
            Ok(sequence)
        })?;
        let reply = crate::method::call::<ResolveRoleTrust>(local, 10, &source).await;
        CACHE.with_borrow_mut(|c| {
            let entry = c
                .entries
                .get_mut(&source)
                .filter(|e| e.pending == Some(sequence))
                .ok_or(TrustError::Conflict)?;
            entry.pending = None;
            let result = reply.map_err(|_| TrustError::Unavailable).and_then(|r| r);
            match result {
                Ok(mut trust) => {
                    trust.expires_at_ns = trust.expires_at_ns.min(deadline);
                    if trust.expires_at_ns <= system::time() {
                        c.entries.remove(&source);
                        return Err(TrustError::Unavailable);
                    }
                    entry.deadline = trust.expires_at_ns;
                    entry.trust = Some(trust);
                    Ok(entry.deadline)
                }
                Err(error) => {
                    if let Some(trust) = &entry.trust
                        && error == TrustError::Unavailable
                        && trust.expires_at_ns > system::time()
                    {
                        entry.deadline = trust.expires_at_ns;
                    } else {
                        c.entries.remove(&source);
                    }
                    Err(error)
                }
            }
        })
    }
}
#[cfg(feature = "role-verification")]
pub(super) use receiver::cached;
#[cfg(feature = "role-verification")]
pub use receiver::refresh_role_trust;
