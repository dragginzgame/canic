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
