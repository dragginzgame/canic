//! Root controllers approve per-receiver grants. Root retains each grant on its management backing.
use canic::auth::enrollment::{self as enrollment, Error, Grant, Request, Snapshot, transport};
use canic_management::auth_grants;
use enrollment::types::Principal;
use ic_platform_runtime::{self as runtime, system as api};

/// Require a current controller of this Root.
fn controller<const ID: u64>() -> Result<(), String> {
    canic::guard::require_controller()?;
    transport::admit::<ID>()
}

// grant_auth_access
// Approve one receiver grant or confirm an exact retry.
// guard  : Root controller
// limits : enrollment::LIMITS (8,192 bytes each way)
canic::__canic_inspect!(wire, "grant_auth_access", update, enrollment::CONFIGURE, Grant, Result<(), Error>, enrollment::LIMITS, enrollment::LIMITS);
#[runtime::update(
    runtime = runtime,
    guard = controller::<{enrollment::CONFIGURE}>,
    decode = transport::decode::<Grant, {enrollment::CONFIGURE}>,
    max_bytes = 8192,
    on_error = endpoint_error,
    name = "grant_auth_access",
    encode = transport::encode::<Result<(), Error>, {enrollment::CONFIGURE}>,
)]
fn grant_auth_access(grant: Grant) -> Result<(), Error> {
    let receiver = grant.receiver;
    auth_grants::configure(grant, api::time(), || {
        canic_management::sharding::standby::permits_enrollment(receiver)
    })
}

// Only the Root controller can replace an existing enrollment grant.
canic::__canic_inspect!(wire, "replace_auth_access", update, enrollment::REPLACE, enrollment::Replacement, Result<(), Error>, enrollment::LIMITS, enrollment::LIMITS);
#[runtime::update(
    runtime = runtime,
    guard = controller::<{enrollment::REPLACE}>,
    decode = transport::decode::<enrollment::Replacement, {enrollment::REPLACE}>,
    max_bytes = 8192,
    on_error = endpoint_error,
    name = "replace_auth_access",
    encode = transport::encode::<Result<(), Error>, {enrollment::REPLACE}>,
)]
#[allow(clippy::needless_pass_by_value)]
fn replace_auth_access(input: enrollment::Replacement) -> Result<(), Error> {
    auth_grants::replace(&input, api::time())
}

// revoke_auth_access
// Close the matching receiver grant while preserving grants for other receivers.
// guard  : Root controller
// limits : enrollment::LIMITS (8,192 bytes each way)
canic::__canic_inspect!(wire, "revoke_auth_access", update, enrollment::REVOKE, Grant, Result<(), Error>, enrollment::LIMITS, enrollment::LIMITS);
#[runtime::update(
    runtime = runtime,
    guard = controller::<{enrollment::REVOKE}>,
    decode = transport::decode::<Grant, {enrollment::REVOKE}>,
    max_bytes = 8192,
    on_error = endpoint_error,
    name = "revoke_auth_access",
    encode = transport::encode::<Result<(), Error>, {enrollment::REVOKE}>,
)]
#[allow(clippy::needless_pass_by_value)]
fn revoke_auth_access(grant: Grant) -> Result<(), Error> {
    auth_grants::revoke(&grant, api::time())
}

// fetch_auth_enrollment
// Return the snapshot for the calling receiver and its requested binding.
// guard  : transport::admit (enrollment frame)
// limits : enrollment::LIMITS (8,192 bytes each way)
canic::__canic_inspect!(wire, "fetch_auth_enrollment", update, enrollment::SNAPSHOT, Request, Result<Snapshot, Error>, enrollment::LIMITS, enrollment::LIMITS);
#[runtime::update(
    runtime = runtime,
    guard = transport::admit::<{enrollment::SNAPSHOT}>,
    decode = transport::decode::<Request, {enrollment::SNAPSHOT}>,
    max_bytes = 8192,
    on_error = endpoint_error,
    name = "fetch_auth_enrollment",
    encode = transport::encode::<Result<Snapshot, Error>, {enrollment::SNAPSHOT}>,
)]
fn fetch_auth_enrollment(request: Request) -> Result<Snapshot, Error> {
    auth_grants::snapshot(api::caller(), request, api::time())
}

// refresh_auth_receiver
// Ask a receiver controlled by this Root to pull its current grant.
// guard  : Root controller
// limits : enrollment::LIMITS (8,192 bytes each way)
canic::__canic_inspect!(wire, "refresh_auth_receiver", update, enrollment::TRIGGER_REFRESH, Principal, Result<(), Error>, enrollment::LIMITS, enrollment::LIMITS);
#[runtime::update(
    runtime = runtime,
    guard = controller::<{enrollment::TRIGGER_REFRESH}>,
    decode = transport::decode::<Principal, {enrollment::TRIGGER_REFRESH}>,
    max_bytes = 8192,
    on_error = endpoint_error,
    name = "refresh_auth_receiver",
    encode = transport::encode::<Result<(), Error>, {enrollment::TRIGGER_REFRESH}>,
)]
async fn refresh_auth_receiver(receiver: Principal) -> Result<(), Error> {
    if !auth_grants::contains(receiver) {
        return Err(Error::Binding);
    }
    transport::trigger_refresh(receiver).await
}

fn endpoint_error(error: impl std::fmt::Debug) -> ! {
    ic_platform_runtime::system::trap(&format!("endpoint refused: {error:?}"))
}

/// Check that this worker has no retained receiver authority before recycling it.
pub(crate) fn require_no_worker_grant(worker: Principal) -> Result<(), String> {
    if auth_grants::contains(worker) {
        Err("worker has retained Auth grant history".into())
    } else {
        Ok(())
    }
}
