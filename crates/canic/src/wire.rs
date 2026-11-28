//! Canic frames use one fixed Serde body and Wire's bounded sparse root.
ic_wire::__wire_evolution_schema! { pub use ic_wire::typescript; }
pub use ic_wire::{
    __wire_evolution_schema, ByteArray, ByteBuf, Bytes, BytesRef, Direction, Encoding, Error,
    FiniteF32, FiniteF64, LimitKind, Limits, List, Message, Packed, Text, TextRef, WireSchema,
    evolution, method_id, serde_packed, validate_request_header,
};
use serde::{Deserialize, Serialize};

/// Encode a complete Canic frame or payload.
/// # Errors
/// Propagates Wire serialization and admission errors.
pub fn encode<T: Serialize + ?Sized>(
    value: &T,
    frame: Encoding,
    limits: Limits,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    evolution::encode_projected_into(&mut bytes, frame, limits, |_| {
        Ok(evolution::Projected::empty(value))
    })?;
    Ok(bytes)
}

/// Measure the identical projection before allocating output.
/// # Errors
/// Propagates sizing errors. Encoding also meters the subsequent write.
pub fn encoded_len<T: Serialize + ?Sized>(
    value: &T,
    frame: Encoding,
    limits: Limits,
) -> Result<usize, Error> {
    evolution::projected_len(&evolution::Projected::empty(value), frame, limits)
}

/// Decode a Canic frame with its complete bounded sparse block.
/// # Errors
/// Rejects malformed input, unrecognized fields and resource limit violations.
pub fn decode<'de, T: Deserialize<'de>>(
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
