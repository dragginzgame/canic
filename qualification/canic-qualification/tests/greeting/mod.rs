//! Direct greeting observation for retained management regressions; not the user CLI.
use ic_testkit::pocket_ic::{CanisterId, nonblocking::PocketIc};

pub async fn call(pic: &PocketIc, canister: CanisterId, name: &str) -> String {
    let request = canic::method::encode_frame(
        &name,
        canic::method::Frame {
            method: canic_greeting_witness::GREET,
            direction: ic_wire::Direction::Request,
        },
        canic_greeting_witness::LIMITS,
    )
    .unwrap();
    let bytes = pic
        .query_call(canister, CanisterId::anonymous(), "greet", request)
        .await
        .unwrap();
    let greeting: canic_greeting_witness::Greeting = canic::method::decode_frame(
        &bytes,
        canic::method::Frame {
            method: canic_greeting_witness::GREET,
            direction: ic_wire::Direction::Response,
        },
        canic_greeting_witness::LIMITS,
    )
    .unwrap();
    greeting.message
}
