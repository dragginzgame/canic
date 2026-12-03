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
