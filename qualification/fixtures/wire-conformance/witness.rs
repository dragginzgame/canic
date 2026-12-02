//! Rust side of a downstream CI check. The swapped DTO represents a stale peer.
use canic::method::Contract;
use serde::{Deserialize, Serialize};
use starter_app::{AddressBook, known_record};
use std::io::{Read as _, Write as _};

#[derive(Deserialize, Serialize)]
struct SwappedAddress {
    street: String,
    city: String,
}

#[derive(Deserialize, Serialize)]
struct SwappedRecord {
    address: SwappedAddress,
}

struct StaleAddressBook;
impl Contract for StaleAddressBook {
    const NAME: &'static str = AddressBook::NAME;
    const ID: u64 = AddressBook::ID;
    type Input = SwappedRecord;
    type Output = SwappedRecord;
}

fn main() {
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes).unwrap();
    match std::env::args().nth(1).unwrap().as_str() {
        "observe" => serde_json::to_writer(
            std::io::stdout(),
            &AddressBook::decode_request(&bytes).unwrap(),
        )
        .unwrap(),
        "observe-swapped" => serde_json::to_writer(
            std::io::stdout(),
            &StaleAddressBook::decode_request(&bytes).unwrap(),
        )
        .unwrap(),
        mode @ ("reply" | "reply-swapped") => {
            let reply = known_record();
            let bytes = if mode == "reply" {
                AddressBook::encode_reply(&reply)
            } else {
                StaleAddressBook::encode_reply(&SwappedRecord {
                    address: SwappedAddress {
                        city: reply.address.city,
                        street: reply.address.street,
                    },
                })
            }
            .unwrap();
            std::io::stdout().write_all(&bytes).unwrap();
        }
        other => panic!("unknown fixture direction {other}"),
    }
}
