//! Platform executes the message; Wire admits frames; the application supplies its state.
use super::{METHOD, REQUEST_LIMITS, RESPONSE_LIMITS, State};

/// Decode an empty observation request. No request field selects or activates state.
/// # Errors
/// Refuses malformed or over-budget requests; Platform traps the refusal.
pub fn decode(bytes: &[u8]) -> Result<(), ic_wire::Error> {
    crate::frame::decode(bytes, METHOD, REQUEST_LIMITS)
}

/// Encode the application's observation without changing its lifecycle.
/// # Errors
/// Refuses an unencodable response; Platform traps within the same message.
pub fn encode(state: State) -> Result<Vec<u8>, ic_wire::Error> {
    crate::frame::encode(&state, METHOD, RESPONSE_LIMITS)
}

/// Admit the small request header before Platform copies the full argument.
/// # Errors
/// Refuses invalid size, method or direction.
pub fn admit() -> Result<(), String> {
    crate::frame::admit(METHOD, REQUEST_LIMITS, "readiness request size")
}

/// Trap refused endpoint stages within the current message.
/// # Panics
/// Always traps.
pub use crate::frame::fail;
