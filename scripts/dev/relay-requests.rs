//! Generate workload inputs using the pinned supplier fixture's own contract.
use canic::method::Contract;
use relay_counter_demo::{Action, Drive};

fn main() {
    let output = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    std::fs::write(output.join("method"), Drive::NAME).unwrap();
    for (name, expected) in [
        ("unpublished", Err("peer unpublished".to_owned())),
        ("one", Ok(1)),
        ("two", Ok(2)),
    ] {
        std::fs::write(output.join(name), Drive::encode_reply(&expected).unwrap()).unwrap();
    }
    for (name, action) in [
        ("queue", Action::Queue),
        ("discard", Action::Deliver { ignore_ack: true }),
        ("retry", Action::Deliver { ignore_ack: false }),
        ("consume", Action::Consume),
    ] {
        std::fs::write(output.join(name), Drive::encode_request(&action).unwrap()).unwrap();
    }
}
