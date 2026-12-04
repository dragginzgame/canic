//! Operator-approved enrollment of this Root with one fleet Coordinator.
use canic::{
    guard::require_controller,
    method::{CallError, call},
};
use canic_management::coordinator;
use canic_management_protocol::coordinator::{
    AcknowledgeRootEnrollment, CoordinatorBinding, EnrollFleetRoot, ReadCoordinatorBinding,
    RootEnrollmentError,
};

#[canic::update(contract = EnrollFleetRoot, guard = require_controller)]
async fn enroll_fleet_root(pair: CoordinatorBinding) -> Result<(), RootEnrollmentError> {
    coordinator::bind(pair)?;
    call::<AcknowledgeRootEnrollment>(pair.coordinator, 10, &pair.subnet)
        .await
        .map_err(|error| match error {
            CallError::Request(_) | CallError::Dispatch(_) => RootEnrollmentError::NotSubmitted,
            CallError::Rejected(_) | CallError::Unknown(_) | CallError::Reply(_) => {
                RootEnrollmentError::Unconfirmed
            }
        })?
        .map_err(RootEnrollmentError::Refused)
}

#[canic::query(contract = ReadCoordinatorBinding, guard = require_controller)]
fn read_coordinator_binding() -> Option<CoordinatorBinding> {
    coordinator::binding()
}

use canic::topology::routing::{ReadRoutingService, RefreshRoutingGroups, RoutingError};

#[canic::query(contract = ReadRoutingService)]
fn read_routing_service(name: String) -> Option<ic_platform_types::Principal> {
    coordinator::service(&name)
}

#[canic::update(contract = RefreshRoutingGroups, guard = require_controller)]
async fn refresh_routing_groups((): ()) -> Result<u64, RoutingError> {
    coordinator::refresh().await
}

use canic::topology::attestation::trust::{
    ReadRoleTrust, ResolveRoleTrust, RoleTrust, RoleTrustPolicy, SetRoleTrust, TrustError,
};

#[canic::update(contract = SetRoleTrust, guard = require_controller)]
fn set_role_trust(next: RoleTrustPolicy) -> Result<(), TrustError> {
    coordinator::set_role_trust(next)
}

#[canic::query(contract = ReadRoleTrust, guard = require_controller)]
fn read_role_trust() -> RoleTrustPolicy {
    coordinator::role_trust()
}

#[canic::update(contract = ResolveRoleTrust)]
async fn resolve_role_trust(source: ic_platform_types::Principal) -> Result<RoleTrust, TrustError> {
    coordinator::resolve_role_trust(source).await
}
