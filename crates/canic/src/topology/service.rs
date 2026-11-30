//! Resolve outbound methods through the actor's trusted Root and local directory.
use crate::topology::{
    attestation::{RoleCallError, RoleCalls, RoleMethod},
    directory::retained::DIRECTORY,
};
use ic_platform_types::Principal;
use std::{cell::OnceCell, rc::Rc};

thread_local! {
    static CALLS: OnceCell<Rc<RoleCalls>> = const { OnceCell::new() };
}

/// Attach outbound canister type calls during install or reopen using the actor’s trusted routing Root.
/// Keep the returned handle when explicit cached calls need the same proof cache.
///
/// # Panics
/// Traps on a duplicate attachment or an invalid routing Root.
#[allow(
    clippy::must_use_candidate,
    reason = "Lifecycle callers can use the attached service client without retaining another handle"
)]
pub fn attach_role_calls(root: Principal) -> Rc<RoleCalls> {
    assert_eq!(root.as_slice().last(), Some(&1), "invalid routing Root");
    let client = Rc::new(RoleCalls::new(root));
    CALLS.with(|calls| assert!(calls.set(Rc::clone(&client)).is_ok(), "already attached"));
    client
}

/// Submit one canister type-bound request to a named service in the published directory.
/// The application rechecks its user's permission after any proof renewal.
/// # Errors
/// Refuses missing topology, failed authorization, invalid proof or a failed application call.
pub async fn call_service<M: RoleMethod>(
    name: &'static str,
    seconds: u32,
    request: M::Input,
    authorize: impl Fn() -> Result<(), String>,
) -> Result<M::Output, RoleCallError> {
    let target = DIRECTORY
        .with_borrow(|index| index.as_ref()?.current()?.by_name(name))
        .ok_or_else(|| RoleCallError::Proof("service unpublished".into()))?;
    dispatch::<M>(target, seconds, request, authorize).await
}

/// Submit a canister type-bound request to the unique published service with this canister type.
/// # Errors
/// Refuses an absent or ambiguous canister type before renewal or application dispatch.
/// Returns the same authorization, proof and delivery errors as [`call_service`].
pub async fn call_service_by_type<M: RoleMethod>(
    canister_type: &str,
    seconds: u32,
    request: M::Input,
    authorize: impl Fn() -> Result<(), String>,
) -> Result<M::Output, RoleCallError> {
    let target = DIRECTORY
        .with_borrow(|index| {
            index
                .as_ref()
                .and_then(|index| index.current())
                .ok_or("service directory unpublished")?
                .unique_by_type(canister_type)
        })
        .map_err(|error| RoleCallError::Proof(error.into()))?;
    dispatch::<M>(target, seconds, request, authorize).await
}

async fn dispatch<M: RoleMethod>(
    target: Principal,
    seconds: u32,
    request: M::Input,
    authorize: impl Fn() -> Result<(), String>,
) -> Result<M::Output, RoleCallError> {
    let calls = CALLS
        .with(|slot| slot.get().cloned())
        .ok_or_else(|| RoleCallError::Proof("missing installing Root".into()))?;
    calls.call::<M>(target, seconds, request, authorize).await
}
