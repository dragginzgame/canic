//! Fleet-wide enrollment approvals for operator-installed subnet Roots.
use canic::guard::require_controller;
use canic_management_protocol::coordinator::{
    AcknowledgeRootEnrollment, Enrollment, EnrollmentError, PrepareRootEnrollment, ReadActiveRoot,
    ReadPreparedRoot,
};
use ic_platform_types::Principal;
use ic_storage::{DefaultMemoryImpl, adapter::StableBTreeMap};
use std::cell::RefCell;

const BY_SUBNET: &str = "coordinator.members.v1";
const BY_ROOT: &str = "coordinator.by_root.v1";

struct Enrollments {
    by_subnet: StableBTreeMap<Vec<u8>, (Vec<u8>, bool)>,
    by_root: StableBTreeMap<Vec<u8>, Vec<u8>>,
}

thread_local! {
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
        &[BY_SUBNET, BY_ROOT],
        64,
    );
    ENROLLMENTS.replace(Some(Enrollments {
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
    ENROLLMENTS.with_borrow(|state| {
        state
            .as_ref()
            .expect("open enrollments")
            .by_subnet
            .get(&subnet.as_slice().to_vec())
            .and_then(|(id, active)| active.then(|| Principal::from_slice(&id)))
    })
}
