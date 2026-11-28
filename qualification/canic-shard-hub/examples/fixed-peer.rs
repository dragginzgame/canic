//! Minimal immutable installation binding used to qualify Root provisioning.
use ic_platform_types::Principal;
use std::cell::Cell;

const KEY: &str = "fixed.peer.v1";
thread_local! { static PEER: Cell<Option<Principal>> = const { Cell::new(None) }; }

fn open(peer: Option<Principal>) {
    let runtime = canic::storage::bootstrap(
        ic_storage::DefaultMemoryImpl::default(),
        peer.is_some(),
        "fixed",
        &[KEY],
        16,
    );
    let row = canic::storage::cell(&runtime, KEY, 29, peer.map(|p| p.as_slice().to_vec()));
    PEER.set(Some(
        Principal::try_from_slice(row.get()).expect("retained peer"),
    ));
}
fn install(peer: Principal) {
    open(Some(peer));
}
fn reopen() {
    open(None);
}
canic::mount_lifecycle!(
    input = Principal,
    max_bytes = 29,
    decode = Principal::try_from_slice,
    install = install,
    reopen = reopen
);

#[canic::query]
fn peer() -> Principal {
    PEER.get().expect("installed")
}

fn readiness() -> canic::readiness::State {
    canic::readiness::State::Ready
}
canic::mount_readiness_endpoint!(readiness);
