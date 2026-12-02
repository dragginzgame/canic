//! Canic counter fixture installed once at each end of a Relay channel.

mod storage;

use canic::method::{Contract, call};
use canic::topology::directory::{ServiceInstall, retained::DIRECTORY};
use ic_platform_runtime::system;
use ic_platform_types::Principal;
use ic_relay::Frame;
use serde::{Deserialize, Serialize};
use storage::{open, with_state};

// Each service knows its own name and workload driver at installation.
canic::mount_lifecycle!(
    input = ServiceInstall,
    max_bytes = 4096,
    decode = ServiceInstall::decode,
    install = install,
    reopen = reopen
);
canic::mount_service_directory!();
canic::mount_readiness_endpoint!(readiness);

fn readiness() -> canic::readiness::State {
    DIRECTORY.with_borrow(|index| {
        if index.is_some() {
            canic::readiness::State::Ready
        } else {
            canic::readiness::State::Unavailable
        }
    })
}

fn peer() -> Option<Principal> {
    DIRECTORY.with_borrow(|index| {
        let index = index.as_ref().expect("directory open");
        let name = match index.canister_type() {
            "counter_a" => "counter_b",
            "counter_b" => "counter_a",
            _ => unreachable!("validated counter canister type"),
        };
        index
            .current()
            .and_then(|directory| directory.by_name(name))
    })
}

// Only the configured peer may enqueue a frame into the durable inbox.
#[canic::update(contract = Receive)]
fn receive(frame: Frame) -> u64 {
    with_state(|state| {
        state
            .channel(peer().expect("peer unpublished"))
            .accept(system::caller(), frame)
            .expect("peer frame")
    })
}

// Only the approved test driver may drive the manual scenario, including its lost-ACK injection.
#[canic::update(contract = Drive, guard = driver)]
async fn drive(action: Action) -> Result<u64, String> {
    let peer = peer().ok_or("peer unpublished")?;
    Ok(match action {
        Action::Queue => {
            with_state(|state| state.channel(peer).enqueue(vec![1]).expect("free outbox"))
        }
        Action::Deliver { ignore_ack } => {
            let frame = with_state(|state| {
                state
                    .channel(peer)
                    .outbound()
                    .expect("queued frame")
                    .clone()
            });
            let ack = call::<Receive>(peer, 30, &frame)
                .await
                .map_err(|error| format!("delivery failed: {error:?}"))?;
            assert_eq!(ack, frame.sequence, "acknowledged attempted frame");
            if !ignore_ack {
                with_state(|state| {
                    state
                        .channel(peer)
                        .acknowledge(peer, ack)
                        .expect("valid receipt")
                });
            }

            ack
        }
        Action::Counter => with_state(|state| *state.counter.get()),
        Action::Consume | Action::ConsumeThenTrap => with_state(|state| {
            if let Some(frame) = state.channel(peer).consume() {
                assert_eq!(frame.payload, [1], "expected increment");
                state.counter.set(
                    state
                        .counter
                        .get()
                        .checked_add(1)
                        .expect("counter overflow"),
                );
                if matches!(action, Action::ConsumeThenTrap) {
                    system::trap("demo trap after counter write");
                }
            }

            *state.counter.get()
        }),
    })
}

///
/// Action
///
/// Manual operations available to the approved test driver.
///

#[derive(Serialize, Deserialize)]
pub enum Action {
    /// Queue a single increment.
    Queue,
    /// Attempt delivery and optionally discard a successful receipt.
    Deliver {
        /// Leave the sender's frame pending after a successful call.
        ignore_ack: bool,
    },
    /// Consume any pending increment and read the durable counter.
    Consume,
    /// Inject a trap after removing an increment and writing the counter.
    ConsumeThenTrap,
    /// Read the counter without consuming an increment.
    Counter,
}

///
/// Drive
///
/// Workload endpoint contract shared with the native driver.
///

pub struct Drive;

impl Contract for Drive {
    const ID: u64 = 1;
    const NAME: &'static str = "drive";
    type Input = Action;
    type Output = Result<u64, String>;
}

///
/// Receive
///
/// Authenticated delivery endpoint used between installed peers.
///

pub struct Receive;

impl Contract for Receive {
    const ID: u64 = 2;
    const NAME: &'static str = "receive";
    type Input = Frame;
    type Output = u64;
}

#[allow(clippy::needless_pass_by_value)] // The lifecycle mount passes the decoded installation by value.
fn install(service: ServiceInstall) {
    assert!(
        service.name == service.canister_type
            && matches!(service.name.as_str(), "counter_a" | "counter_b"),
        "unknown counter service"
    );
    let driver = Principal::try_from_slice(&service.application).expect("driver principal");
    assert!(
        driver != Principal::anonymous() && driver != Principal::management_canister(),
        "invalid driver"
    );
    open(Some((&service.canister_type, driver)));
}

fn reopen() {
    open(None);
}

fn driver() -> Result<(), &'static str> {
    with_state(|state| {
        (state.driver == system::caller())
            .then_some(())
            .ok_or("test driver required")
    })
}
