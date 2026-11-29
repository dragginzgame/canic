//! Generate workload inputs using the pinned supplier fixture's own contract.
use canic::method::Contract;
use relay_counter_demo::{Action, Drive};

#[derive(clap::Parser)]
#[command(about = "Generate Relay workload inputs")]
struct Args {
    /// Destination directory for generated files.
    directory: std::path::PathBuf,
}

fn main() {
    let Args { directory } = clap::Parser::parse();
    std::fs::write(directory.join("method"), Drive::NAME).unwrap();
    for (name, expected) in [
        ("unpublished", Err("peer unpublished".to_owned())),
        ("one", Ok(1)),
        ("two", Ok(2)),
    ] {
        std::fs::write(directory.join(name), Drive::encode_reply(&expected).unwrap()).unwrap();
    }
    for (name, action) in [
        ("queue", Action::Queue),
        ("discard", Action::Deliver { ignore_ack: true }),
        ("retry", Action::Deliver { ignore_ack: false }),
        ("consume", Action::Consume),
    ] {
        std::fs::write(directory.join(name), Drive::encode_request(&action).unwrap()).unwrap();
    }
}
