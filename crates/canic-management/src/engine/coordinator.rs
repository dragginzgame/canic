//! Root's immutable fleet membership approval.
use super::STATE;
use canic_management_protocol::coordinator::{CoordinatorBinding, RootEnrollmentError};
use ic_platform_runtime::system;

/// Read the local approval, including an acknowledgement with an unknown outcome.
/// # Panics
/// Requires an open management runtime.
#[must_use]
pub fn binding() -> Option<CoordinatorBinding> {
    STATE.with_borrow(|state| state.as_ref().expect("open engine").metadata.coordinator)
}

/// Commit the exact pair before an outgoing acknowledgement can escape.
/// # Errors
/// Refuses invalid identities or a conflicting retained approval.
/// # Panics
/// Requires an open management runtime and a writable journal.
pub fn bind(pair: CoordinatorBinding) -> Result<(), RootEnrollmentError> {
    let root = system::canister_self();
    if !pair.valid() || pair.coordinator == root || pair.subnet == root {
        return Err(RootEnrollmentError::InvalidIdentity);
    }
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("open engine");
        match state.metadata.coordinator {
            Some(existing) if existing != pair => Err(RootEnrollmentError::AlreadyBound),
            Some(_) => Ok(()),
            None => {
                state.metadata.coordinator = Some(pair);
                state.save_metadata();
                Ok(())
            }
        }
    })
}

use canic::topology::routing::{ReadRoutingGroups, Roster, RoutingError};

pub(super) fn routing() -> Option<Roster> {
    STATE.with_borrow(|s| s.as_ref().expect("open Root").metadata.routing.clone())
}

/// Resolve a direct ready service from this Root's retained installation evidence.
#[must_use]
pub fn service(name: &str) -> Option<ic_platform_types::Principal> {
    super::directory::service_directory().ok()?.by_name(name)
}

/// Refresh from the immutable Coordinator and redeliver through the directory cascade.
/// # Errors
/// Refuses an unbound fleet, an invalid response or an older generation.
/// # Panics
/// Requires the installed management engine.
pub async fn refresh() -> Result<u64, RoutingError> {
    let coordinator = binding().ok_or(RoutingError::Unverified)?.coordinator;
    let known = routing().map(|r| r.generation);
    let reply = canic::method::call::<ReadRoutingGroups>(coordinator, 10, &known)
        .await
        .map_err(|_| RoutingError::Unverified)?;
    if let Some(new) = reply {
        new.validate().map_err(|_| RoutingError::Invalid)?;
        STATE.with_borrow_mut(|s| {
            let state = s.as_mut().expect("open Root");
            if let Some(old) = &state.metadata.routing {
                if old == &new {
                    return Ok(());
                }
                if new.generation <= old.generation {
                    return Err(RoutingError::Conflict);
                }
            }
            state.metadata.routing = Some(new);
            state.save_metadata();
            Ok(())
        })?;
    }
    super::directory::schedule(None);
    Ok(routing().map_or(0, |r| r.generation))
}

use canic::topology::attestation::trust::{RoleTrustPolicy, TrustError};

/// Read the retained destination policy.
/// # Panics
/// Requires an open Root.
#[must_use]
pub fn role_trust() -> RoleTrustPolicy {
    STATE.with_borrow(|s| s.as_ref().expect("open Root").metadata.trust.clone())
}

/// Commit an exact successor or accept its replay.
/// # Errors
/// Refuses unbound Roots, malformed policies and conflicting revisions.
/// # Panics
/// Requires the installed management engine.
pub fn set_role_trust(next: RoleTrustPolicy) -> Result<(), TrustError> {
    if !next.valid() || next.revision == 0 {
        return Err(TrustError::Invalid);
    }
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().expect("open Root");
        state.metadata.coordinator.ok_or(TrustError::Denied)?;
        let current = &state.metadata.trust;
        if current == &next {
            return Ok(());
        }
        if current.revision.checked_add(1) != Some(next.revision) || current.grants == next.grants {
            return Err(TrustError::Conflict);
        }
        state.metadata.trust = next;
        state.save_metadata();
        Ok(())
    })
}

/// Resolve one receiver's allowed caller types using its retained installation.
/// # Errors
/// Refuses unknown receivers, missing grants and unavailable or expired observations.
#[cfg(feature = "role-issuer")]
pub async fn resolve_role_trust(
    source: ic_platform_types::Principal,
) -> Result<canic::topology::attestation::trust::RoleTrust, TrustError> {
    use canic::topology::attestation::trust::{RoleTrust, TRUST_LIFETIME_NS};
    use canic_management_protocol::coordinator::ResolveRoleMembership;
    let receiver = system::caller();
    let assignment = super::sharding::assigned_role(receiver).map_err(|_| TrustError::Denied)?;
    let policy = role_trust();
    if !policy
        .grants
        .iter()
        .any(|g| g.receiver_type == assignment.canister_type)
    {
        return Err(TrustError::Denied);
    }
    let pair = binding().ok_or(TrustError::Denied)?;
    let expires_at_ns = system::time()
        .checked_add(TRUST_LIFETIME_NS)
        .ok_or(TrustError::Unavailable)?;
    let membership =
        canic::method::call::<ResolveRoleMembership>(pair.coordinator, 10, &(pair.subnet, source))
            .await
            .map_err(|_| TrustError::Unavailable)?
            .ok_or(TrustError::Denied)?;
    let pin = membership.pin.ok_or(TrustError::Denied)?;
    let current = super::sharding::assigned_role(receiver).map_err(|_| TrustError::Denied)?;
    if current.generation != assignment.generation
        || current.canister_type != assignment.canister_type
        || role_trust().revision != policy.revision
        || system::time() >= expires_at_ns
    {
        return Err(TrustError::Denied);
    }
    let caller_types: Vec<_> = policy
        .grants
        .into_iter()
        .filter(|g| g.group == pin.group && g.receiver_type == assignment.canister_type)
        .map(|g| g.caller_type)
        .collect();
    if caller_types.is_empty() {
        return Err(TrustError::Denied);
    }
    Ok(RoleTrust {
        key: pin.key,
        caller_types,
        expires_at_ns,
        policy_revision: policy.revision,
        membership_revision: membership.revision,
    })
}
