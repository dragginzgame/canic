//! Platform hooks for the fixed Blob adapter. Wire alone admits/encodes frames.
use super::{RPC_LIMITS, supplier::protocol::frame};
pub use crate::frame::fail;
pub use ic_platform_runtime::system as api;
use ic_wire::{Direction, Encoding};
use serde::{Serialize, de::DeserializeOwned};

/// Decode the supplier DTO without adding caller claims.
/// # Errors
/// Refuses malformed or over-budget input; the endpoint traps this refusal.
pub fn decode<T: DeserializeOwned, const ID: u64>(bytes: &[u8]) -> Result<T, ic_wire::Error> {
    frame::decode(
        bytes,
        Encoding::Frame {
            method: ID,
            direction: Direction::Request,
        },
        RPC_LIMITS,
    )
}

/// Encode after the synchronous handler; failure rolls back all local owners.
/// # Errors
/// Refuses unencodable or over-budget replies; the endpoint traps this refusal.
pub fn encode<T: Serialize, const ID: u64>(value: T) -> Result<Vec<u8>, ic_wire::Error> {
    frame::encode(
        &value,
        Encoding::Frame {
            method: ID,
            direction: Direction::Response,
        },
        RPC_LIMITS,
    )
}

/// Guard before Platform copies the request payload.
/// # Errors
/// Refuses oversize or invalid method/direction framing.
pub fn admit<const ID: u64>() -> Result<(), String> {
    crate::frame::admit(ID, RPC_LIMITS, "Blob request size")
}
