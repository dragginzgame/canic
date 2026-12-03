//! Root controllers approve per-receiver grants. Root retains each grant on its management backing.
use canic::auth::enrollment::{
    self as enrollment, AccessChange, Error, Request, Snapshot, transport,
};
use canic_management::auth_grants;
use enrollment::types::Principal;
use ic_platform_runtime::{self as runtime, system as api};

/// Require a current controller of this Root.
fn controller<const ID: u64>() -> Result<(), String> {
    canic::guard::require_controller()?;
    transport::admit::<ID>()
}

#[canic::update(contract = enrollment::ChangeAuthAccess, guard = canic::guard::require_controller)]
fn change_auth_access(change: AccessChange) -> Result<(), Error> {
    match change {
        AccessChange::GrantPool(grant) => auth_grants::pool::configure(grant, api::time()),
        AccessChange::ReplacePool(change) => auth_grants::pool::replace(change, api::time()),
        AccessChange::RevokePool(grant) => auth_grants::pool::revoke(&grant),
        AccessChange::Grant(grant) => {
            let receiver = grant.receiver;
            auth_grants::configure(grant, api::time(), || {
                canic_management::sharding::standby::permits_enrollment(receiver)
            })
        }
        AccessChange::Replace(input) => auth_grants::replace(&input, api::time()),
        AccessChange::Revoke(grant) => auth_grants::revoke(&grant, api::time()),
    }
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

#[canic::update(contract=enrollment::PoolEnrollment)]
fn pool_auth_enrollment(input: enrollment::PoolRequest) -> Result<enrollment::PoolReply, Error> {
    auth_grants::pool::exchange(api::caller(), input, api::time())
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
    if auth_grants::contains(worker) && !auth_grants::pool::returned(worker) {
        Err("worker has retained Auth grant history".into())
    } else {
        Ok(())
    }
}
