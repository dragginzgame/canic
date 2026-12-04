//! Operator approval of a specific installed Root on a specific subnet.
use canic::method::Contract;
use ic_platform_types::Principal;
use serde::{Deserialize, Serialize};

/// An operator-attested placement. Preparing it grants no creation authority.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Enrollment {
    /// Subnet selected for this Root.
    pub subnet: Principal,
    /// Exact Root returned by the operator's installation.
    pub root: Principal,
}

/// Reasons the Coordinator cannot reserve this membership.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum EnrollmentError {
    /// Expected distinct concrete subnet and canister principals.
    InvalidIdentity,
    /// This subnet already has a different approved Root.
    SubnetOccupied,
    /// This Root is already reserved for a different subnet.
    RootReserved,
    /// The caller has no approval for the supplied subnet.
    NotPrepared,
}

/// Retain the operator-approved pair or acknowledge its exact replay.
pub struct PrepareRootEnrollment;
impl Contract for PrepareRootEnrollment {
    const NAME: &'static str = "prepare_root_enrollment";
    const ID: u64 = ic_wire::method_id("canic.coordinator.prepare_root_enrollment.v1");
    type Input = Enrollment;
    type Output = Result<(), EnrollmentError>;
}

/// Look up the pending Root for a subnet under controller authority.
pub struct ReadPreparedRoot;
impl Contract for ReadPreparedRoot {
    const NAME: &'static str = "read_prepared_root";
    const ID: u64 = ic_wire::method_id("canic.coordinator.read_prepared_root.v1");
    type Input = Principal;
    type Output = Option<Principal>;
}

/// Accept the prepared membership for the calling Root's own subnet.
pub struct AcknowledgeRootEnrollment;
impl Contract for AcknowledgeRootEnrollment {
    const NAME: &'static str = "acknowledge_root_enrollment";
    const ID: u64 = ic_wire::method_id("canic.coordinator.acknowledge_root_enrollment.v1");
    type Input = Principal;
    type Output = Result<(), EnrollmentError>;
}

/// Discover the active Root for one subnet. Prepared entries are private.
pub struct ReadActiveRoot;
impl Contract for ReadActiveRoot {
    const NAME: &'static str = "read_active_root";
    const ID: u64 = ic_wire::method_id("canic.coordinator.read_active_root.v1");
    type Input = Principal;
    type Output = Option<Principal>;
}

/// Operator-approved lifetime membership of the addressed Root.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinatorBinding {
    /// Fleet's permanent Coordinator canister.
    pub coordinator: Principal,
    /// Subnet verified by the operator during installation.
    pub subnet: Principal,
}

impl CoordinatorBinding {
    /// Check identities before retention and again on reopen.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.coordinator.as_slice().last() == Some(&1)
            && self.subnet != self.coordinator
            && self.subnet != Principal::anonymous()
            && self.subnet != Principal::management_canister()
    }
}

/// Outcome of an operator's attempt to enroll the addressed Root.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RootEnrollmentError {
    /// The proposed binding has invalid identities.
    InvalidIdentity,
    /// Root has retained a different binding.
    AlreadyBound,
    /// The Coordinator returned an explicit refusal.
    Refused(EnrollmentError),
    /// The acknowledgement did not leave Root.
    NotSubmitted,
    /// Root could not confirm the reply. Replay only the retained binding.
    Unconfirmed,
}

/// Permanently bind the addressed Root, then acknowledge at that Coordinator.
pub struct EnrollFleetRoot;
impl Contract for EnrollFleetRoot {
    const NAME: &'static str = "enroll_fleet_root";
    const ID: u64 = ic_wire::method_id("canic.root.enroll_fleet_root.v1");
    type Input = CoordinatorBinding;
    type Output = Result<(), RootEnrollmentError>;
}

/// Inspect the local operator approval independently of Coordinator availability.
pub struct ReadCoordinatorBinding;
impl Contract for ReadCoordinatorBinding {
    const NAME: &'static str = "read_coordinator_binding";
    const ID: u64 = ic_wire::method_id("canic.root.read_coordinator_binding.v1");
    type Input = ();
    type Output = Option<CoordinatorBinding>;
}

/// Fleet operator's role-signing pin for one active subnet Root.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoleIssuerPin {
    /// Operator-approved subnet group, shared by matching subnet instances.
    pub group: String,
    /// Exact Ed25519 verifying key approved for this Root.
    pub key: [u8; 32],
}

/// Retained membership revision. Withdrawal keeps the revision and clears the pin.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoleMembership {
    /// Starts at one on first approval and advances on every change.
    pub revision: u64,
    /// Current issuer approval.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub pin: Option<RoleIssuerPin>,
}

/// A controller-approved membership revision for one enrolled subnet and Root.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoleMembershipApproval {
    /// Permanent enrolled pair to which this revision applies.
    pub member: Enrollment,
    /// Exact successor or exact replay of the current revision.
    pub membership: RoleMembership,
}

/// Coordinator refusal of a role issuer membership change.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RoleMembershipError {
    /// Root is not active on the supplied subnet.
    NotEnrolled,
    /// Group name, signing key or initial revision is invalid.
    Invalid,
    /// Root did not confirm the proposed public key.
    KeyUnconfirmed,
    /// The approving principal lost controller authority before commit.
    Unauthorized,
    /// Approval neither repeats the current revision nor selects its successor.
    Conflict,
}

/// Approve, rotate or withdraw one enrolled Root's role signing pin.
pub struct SetRoleMembership;
impl Contract for SetRoleMembership {
    const NAME: &'static str = "set_role_membership";
    const ID: u64 = ic_wire::method_id("canic.coordinator.set_role_membership.v1");
    type Input = RoleMembershipApproval;
    type Output = Result<(), RoleMembershipError>;
}

/// Read the fleet-approved role membership for one source Root.
pub struct ReadRoleMembership;
impl Contract for ReadRoleMembership {
    const NAME: &'static str = "read_role_membership";
    const ID: u64 = ic_wire::method_id("canic.coordinator.read_role_membership.v1");
    type Input = Principal;
    type Output = RoleMembership;
}

/// Active destination Roots may resolve the source membership for receiver trust.
pub struct ResolveRoleMembership;
impl Contract for ResolveRoleMembership {
    const NAME: &'static str = "resolve_role_membership";
    const ID: u64 = ic_wire::method_id("canic.coordinator.resolve_role_membership.v1");
    /// Destination subnet followed by source Root.
    type Input = (Principal, Principal);
    type Output = Option<RoleMembership>;
}
