//! Canic frames use one fixed Serde body and Wire's bounded sparse root.
//!
//! ```compile_fail
//! use canic::wire;
//! ```
//!
//! ```compile_fail
//! use canic::method::wire;
//! ```
//!
//! ```compile_fail,E0308
//! use canic::method::{encode_frame, LIMITS};
//! encode_frame(&42, ic_wire::Encoding::Payload, LIMITS).unwrap();
//! ```
use ic_wire::Error;
#[cfg(test)]
use ic_wire::{Direction, method_id};
use ic_wire::{Encoding, Limits, evolution};
use serde::{Deserialize, Serialize};

/// Encode a complete Canic frame or payload.
/// # Errors
/// Propagates Wire serialization and admission errors.
pub(crate) fn encode<T: Serialize + ?Sized>(
    value: &T,
    frame: Encoding,
    limits: Limits,
) -> Result<Vec<u8>, Error> {
    evolution::encode_closed_core(value, frame, limits)
}

/// Measure the identical projection before allocating output.
/// # Errors
/// Propagates sizing errors. Encoding also meters the subsequent write.
pub(crate) fn encoded_len<T: Serialize + ?Sized>(
    value: &T,
    frame: Encoding,
    limits: Limits,
) -> Result<usize, Error> {
    evolution::projected_len(&evolution::Projected::empty(value), frame, limits)
}

/// Decode a Canic frame with its complete bounded sparse block.
/// # Errors
/// Rejects malformed input, unrecognized fields and resource limit violations.
pub(crate) fn decode<'de, T: Deserialize<'de>>(
    bytes: &'de [u8],
    frame: Encoding,
    limits: Limits,
) -> Result<T, Error> {
    evolution::decode_projected(bytes, frame, limits, |record, context| {
        record
            .extensions
            .visit(context, |_, _| Err(Error::Trailing))?;
        Ok(record.core)
    })
}

#[cfg(test)]
mod tests;
