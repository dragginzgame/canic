//! Authenticated directory membership on a named service with one active application cell.
use canic::{auth::install::Install, role::RoleStorage, topology::directory::retained::DIRECTORY};
use ic_platform_types::Principal;
use ic_storage::{StableKey, adapter::StableCell};
use std::cell::RefCell;

const MEMBERS: &str = "directory.members.v1";
thread_local! {
    static MEMBER: RefCell<Option<StableCell<Vec<u8>>>> = const {RefCell::new(None)};
}
canic::mount_receiver_lifecycle! {
    service, config_key = "directory.config.v1", authority = "directory",
    active_keys = [MEMBERS], reserved_keys = ["directory.retired.v1"], attach = attach,
    auth_read = "read",
}
fn attach(host: &RoleStorage, install: Option<&Install>) {
    for key in ["directory.shard_roster.v1", "directory.shard_owners.v1"] {
        assert!(host.open_memory(&StableKey::parse(key).unwrap()).is_err());
    }
    assert!(
        host.open_memory(&StableKey::parse("directory.retired.v1").unwrap())
            .is_ok()
    );
    let cell = canic::storage::cell(host, MEMBERS, 29, install.map(|_| Vec::new()));
    MEMBER.set(Some(cell));
}

// registries
// Read the local registry from retained topology and a remote member from the app cell.
// guard  : public
// limits : default
#[canic::query]
fn registries() -> (Option<Principal>, Vec<u8>) {
    (
        DIRECTORY.with_borrow(|i| i.as_ref()?.current()?.by_name("registry")),
        MEMBER.with_borrow(|c| c.as_ref().unwrap().get().clone()),
    )
}

// set_member
// Replace the remote registry named by the signed-in administrator.
// scope  : admin
// limits : default
#[canic::update(scope = "admin")]
fn set_member(member: Principal) {
    MEMBER.with_borrow_mut(|c| c.as_mut().unwrap().set(member.as_slice().to_vec()));
}
