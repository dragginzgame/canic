//! Mounted positional-record contract shared by the exported client and the Rust witness.
use canic::method::Contract;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(canic::method::WireSchema))]
#[cfg_attr(feature = "inspection", wire(crate = "canic::method"))]
/// Two positional strings with different meanings.
pub struct Address {
    /// City of the address.
    pub city: String,
    /// Street within the city.
    pub street: String,
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(canic::method::WireSchema))]
#[cfg_attr(feature = "inspection", wire(crate = "canic::method"))]
/// Nested application value.
pub struct Record {
    /// Mailing address.
    pub address: Address,
}

/// Contract used by the actor and the native CI witness.
pub struct AddressBook;
impl Contract for AddressBook {
    const NAME: &'static str = "address_book";
    const ID: u64 = 704;
    type Input = Record;
    type Output = Record;
}

#[canic::update(contract = AddressBook)]
fn address_book(_record: Record) -> Record {
    known_record()
}

/// A fixed reply chosen independently of the request.
pub fn known_record() -> Record {
    Record {
        address: Address {
            city: "Bath".into(),
            street: "Queen Square".into(),
        },
    }
}

#[canic::query(contract = canic::topology::routing::ReadCachedRoutingGroups)]
fn canic_read_routing_groups(_known: Option<u64>) -> Option<canic::topology::routing::Roster> {
    None
}
