//! Platform hooks for the authorized database status query.
use super::inspection::{INSPECT, LIMITS, Request, Response};
pub use crate::frame::fail;

/// Decode the inspection request.
/// # Errors
/// Refuses malformed or over-budget input.
pub fn decode(bytes: &[u8]) -> Result<Request, ic_wire::Error> {
    crate::frame::decode(bytes, INSPECT, LIMITS)
}

/// Encode the designated store's status.
/// # Errors
/// Refuses an over-budget response.
#[allow(clippy::needless_pass_by_value)]
pub fn encode(value: Response) -> Result<Vec<u8>, ic_wire::Error> {
    crate::frame::encode(&value, INSPECT, LIMITS)
}

/// Check the inspection frame before copying its payload.
/// # Errors
/// Refuses an invalid size or header.
pub fn admit() -> Result<(), String> {
    crate::frame::admit(INSPECT, LIMITS, "Database inspection request size")
}
