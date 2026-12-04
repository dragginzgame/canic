//! Fleet-wide enrollment approvals for operator-installed subnet Roots.
use canic::{
    guard::require_controller,
    method::Contract,
    topology::routing::{
        ActivateRoutingGroups, ReadRoutingGroups, ReadRoutingService, Roster, RoutingError,
    },
};
use canic_management_protocol::coordinator::{
    AcknowledgeRootEnrollment, Enrollment, EnrollmentError, PrepareRootEnrollment, ReadActiveRoot,
    ReadPreparedRoot, ReadRoleMembership, RoleMembership, RoleMembershipApproval,
    RoleMembershipError, SetRoleMembership,
};
use ic_platform_types::Principal;
use ic_storage::{DefaultMemoryImpl, adapter::StableBTreeMap};
use std::cell::RefCell;

const BY_SUBNET: &str = "coordinator.members.v1";
const ROLE_MEMBERS: &str = "coordinator.role_members.v1";
const BY_ROOT: &str = "coordinator.by_root.v1";

struct Enrollments {
    role_members: StableBTreeMap<Vec<u8>, Vec<u8>>,
    by_subnet: StableBTreeMap<Vec<u8>, (Vec<u8>, bool)>,
    by_root: StableBTreeMap<Vec<u8>, Vec<u8>>,
}

thread_local! {
    static ROUTING: RefCell<Option<ic_storage::adapter::StableCell<Vec<u8>>>> = const { RefCell::new(None) };
    static ENROLLMENTS: RefCell<Option<Enrollments>> = const { RefCell::new(None) };
}

canic::mount_lifecycle!(install = install, reopen = reopen);

fn install() {
    open(true);
}

fn reopen() {
    open(false);
}

fn open(fresh: bool) {
    let runtime = canic::storage::bootstrap(
        DefaultMemoryImpl::default(),
        fresh,
        "coordinator",
        &[BY_SUBNET, BY_ROOT, ROLE_MEMBERS, "coordinator.routing.v1"],
        64,
    );
    let initial = fresh
        .then(|| ActivateRoutingGroups::encode_request(&Roster::default()).expect("empty roster"));
    let cell = canic::storage::cell(&runtime, "coordinator.routing.v1", 65536, initial);
    ActivateRoutingGroups::decode_request(cell.get())
        .expect("retained routing groups")
        .validate()
        .expect("valid retained roster");
    ROUTING.set(Some(cell));
    ENROLLMENTS.replace(Some(Enrollments {
        role_members: canic::storage::map(&runtime, ROLE_MEMBERS, fresh),
        by_subnet: canic::storage::map(&runtime, BY_SUBNET, fresh),
        by_root: canic::storage::map(&runtime, BY_ROOT, fresh),
    }));
}

#[canic::update(contract = PrepareRootEnrollment, guard = require_controller)]
fn prepare_root_enrollment(pair: Enrollment) -> Result<(), EnrollmentError> {
    let coordinator = ic_platform_runtime::system::canister_self();
    if pair.root.as_slice().last() != Some(&1)
        || pair.subnet == pair.root
        || [pair.subnet, pair.root].iter().any(|p| {
            *p == coordinator
                || *p == Principal::anonymous()
                || *p == Principal::management_canister()
        })
    {
        return Err(EnrollmentError::InvalidIdentity);
    }
    ENROLLMENTS.with_borrow_mut(|state| {
        let state = state.as_mut().expect("open enrollments");
        let subnet = pair.subnet.as_slice().to_vec();
        let root = pair.root.as_slice().to_vec();
        let previous = state.by_subnet.get(&subnet);
        if previous.as_ref().is_some_and(|(id, _)| id != &root) {
            return Err(EnrollmentError::SubnetOccupied);
        }
        let reserved = state.by_root.get(&root);
        if reserved.as_ref().is_some_and(|id| id != &subnet) {
            return Err(EnrollmentError::RootReserved);
        }
        assert_eq!(
            previous.is_some(),
            reserved.is_some(),
            "inconsistent enrollment"
        );
        if previous.is_none() {
            state
                .by_subnet
                .insert(subnet.clone(), (root.clone(), false));
            state.by_root.insert(root, subnet);
        }
        Ok(())
    })
}

#[canic::query(contract = ReadPreparedRoot, guard = require_controller)]
fn read_prepared_root(subnet: Principal) -> Option<Principal> {
    ENROLLMENTS.with_borrow(|state| {
        state
            .as_ref()
            .expect("open enrollments")
            .by_subnet
            .get(&subnet.as_slice().to_vec())
            .and_then(|(id, active)| (!active).then(|| Principal::from_slice(&id)))
    })
}

#[canic::update(contract = AcknowledgeRootEnrollment)]
fn acknowledge_root_enrollment(subnet: Principal) -> Result<(), EnrollmentError> {
    let caller = ic_platform_runtime::system::caller();
    ENROLLMENTS.with_borrow_mut(|state| {
        let members = &mut state.as_mut().expect("open enrollments").by_subnet;
        let key = subnet.as_slice().to_vec();
        let (root, active) = members.get(&key).ok_or(EnrollmentError::NotPrepared)?;
        if root != caller.as_slice() {
            return Err(EnrollmentError::NotPrepared);
        }
        if !active {
            members.insert(key, (root, true));
        }
        Ok(())
    })
}

#[canic::query(contract = ReadActiveRoot)]
fn read_active_root(subnet: Principal) -> Option<Principal> {
    active_root(subnet)
}

fn active_root(subnet: Principal) -> Option<Principal> {
    ENROLLMENTS.with_borrow(|state| {
        state
            .as_ref()
            .expect("open enrollments")
            .by_subnet
            .get(&subnet.as_slice().to_vec())
            .and_then(|(id, active)| active.then(|| Principal::from_slice(&id)))
    })
}

fn roster() -> Roster {
    ROUTING.with_borrow(|slot| {
        ActivateRoutingGroups::decode_request(slot.as_ref().expect("open coordinator").get())
            .expect("retained roster")
    })
}

#[canic::query(contract = ReadRoutingGroups)]
fn read_routing_groups(known: Option<u64>) -> Option<Roster> {
    let current = roster();
    (known != Some(current.generation)).then_some(current)
}

#[canic::update(contract = ActivateRoutingGroups, guard = require_controller)]
async fn activate_routing_groups(next: Roster) -> Result<(), RoutingError> {
    next.validate().map_err(|_| RoutingError::Invalid)?;
    let original = roster();
    if original == next {
        return Ok(());
    }
    if original.generation.checked_add(1) != Some(next.generation) {
        return Err(RoutingError::Conflict);
    }
    for group in &next.groups {
        for member in &group.members {
            let root = active_root(member.subnet).ok_or(RoutingError::Unverified)?;
            let installed = canic::method::call::<ReadRoutingService>(root, 10, &group.service)
                .await
                .map_err(|_| RoutingError::Unverified)?;
            if installed != Some(member.hub) {
                return Err(RoutingError::Unverified);
            }
        }
    }
    let current = roster();
    if current == next {
        return Ok(());
    }
    if current.generation != original.generation {
        return Err(RoutingError::Conflict);
    }
    let bytes = ActivateRoutingGroups::encode_request(&next).map_err(|_| RoutingError::Invalid)?;
    ROUTING.with_borrow_mut(|slot| slot.as_mut().expect("open coordinator").set(bytes));
    Ok(())
}

#[canic::query(contract = ReadRoleMembership)]
fn read_role_membership(root: Principal) -> RoleMembership {
    ENROLLMENTS.with_borrow(|state| {
        state
            .as_ref()
            .expect("open enrollments")
            .role_members
            .get(&root.as_slice().to_vec())
            .map(|bytes| {
                ReadRoleMembership::decode_reply(&bytes).expect("retained role membership")
            })
            .unwrap_or_default()
    })
}

#[canic::update(contract = SetRoleMembership, guard = require_controller)]
async fn set_role_membership(approval: RoleMembershipApproval) -> Result<(), RoleMembershipError> {
    let member = approval.member;
    if active_root(member.subnet) != Some(member.root) {
        return Err(RoleMembershipError::NotEnrolled);
    }
    let next = approval.membership;
    if next.revision == 0 {
        return Err(RoleMembershipError::Invalid);
    }
    if let Some(pin) = &next.pin
        && (pin.group.is_empty()
            || pin.group.len() > 64
            || !pin
                .group
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    {
        return Err(RoleMembershipError::Invalid);
    }
    let current = read_role_membership(member.root);
    if current == next {
        return Ok(());
    }
    if current.revision.checked_add(1) != Some(next.revision) || current.pin == next.pin {
        return Err(RoleMembershipError::Conflict);
    }
    if let Some(pin) = &next.pin {
        let approver = ic_platform_runtime::system::caller();
        let key =
            canic::method::call::<canic::topology::attestation::ReadRoleKey>(member.root, 10, &())
                .await
                .map_err(|_| RoleMembershipError::KeyUnconfirmed)?;
        if key.as_ref().map(|key| key.as_slice()) != Some(pin.key.as_slice()) {
            return Err(RoleMembershipError::KeyUnconfirmed);
        }
        if !ic_platform_runtime::system::is_controller(&approver) {
            return Err(RoleMembershipError::Unauthorized);
        }
        let observed = read_role_membership(member.root);
        if observed == next {
            return Ok(());
        }
        if observed != current {
            return Err(RoleMembershipError::Conflict);
        }
    }
    let bytes =
        ReadRoleMembership::encode_reply(&next).map_err(|_| RoleMembershipError::Invalid)?;
    ENROLLMENTS.with_borrow_mut(|state| {
        state
            .as_mut()
            .expect("open enrollments")
            .role_members
            .insert(member.root.as_slice().to_vec(), bytes);
    });
    Ok(())
}

#[canic::query(contract = canic_management_protocol::coordinator::ResolveRoleMembership)]
fn resolve_role_membership(
    (destination, source): (Principal, Principal),
) -> Option<RoleMembership> {
    (active_root(destination) == Some(ic_platform_runtime::system::caller()))
        .then(|| read_role_membership(source))
}
