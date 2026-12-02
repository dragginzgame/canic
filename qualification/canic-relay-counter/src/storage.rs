//! Fixture-owned directory, driver and durable counter.
use canic::topology::directory::retained::{DIRECTORY, Index};
use ic_platform_types::Principal;
use ic_relay::Channel;
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, StableKey, adapter::StableCell};
use std::cell::RefCell;

const INDEX: &str = "demo.directory.v1";
const DRIVER: &str = "demo.driver.v1";
const COUNT: &str = "demo.counter.v1";
const CHANNEL: &str = "demo.channel.v1";

pub(super) struct State {
    pub(super) driver: Principal,
    pub(super) counter: StableCell<u64, DefaultMemoryImpl>,
    runtime: MemoryRuntime<DefaultMemoryImpl>,
    channel: Option<Channel<DefaultMemoryImpl>>,
}

impl State {
    pub(super) fn channel(&mut self, peer: Principal) -> &mut Channel<DefaultMemoryImpl> {
        self.channel.get_or_insert_with(|| {
            let lease = self
                .runtime
                .open_memory(&StableKey::parse(CHANNEL).unwrap())
                .expect("channel lease");
            Channel::open(lease, peer).expect("open channel for published peer")
        })
    }
}

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub(super) fn with_state<T>(operation: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(|slot| operation(slot.as_mut().expect("installed relay fixture")))
}

pub(super) fn open(install: Option<(&str, Principal)>) {
    let runtime = canic::storage::bootstrap(
        DefaultMemoryImpl::default(),
        install.is_some(),
        "demo",
        &[INDEX, DRIVER, COUNT, CHANNEL],
        64,
    );
    DIRECTORY.set(Some(match install {
        Some((canister_type, _)) => Index::install(&runtime, INDEX, canister_type),
        None => Index::open(&runtime, INDEX),
    }));
    let driver_cell = canic::storage::cell(
        &runtime,
        DRIVER,
        Principal::MAX_LENGTH_IN_BYTES,
        install.map(|(_, driver)| driver.as_slice().to_vec()),
    );
    let driver = Principal::from_slice(driver_cell.get());
    let lease = runtime
        .open_memory(&StableKey::parse(COUNT).unwrap())
        .expect("counter lease");
    let counter = if install.is_some() {
        StableCell::create(lease, 0)
    } else {
        StableCell::load(lease).expect("retained counter")
    };
    STATE.set(Some(State {
        driver,
        counter,
        runtime,
        channel: None,
    }));
}
