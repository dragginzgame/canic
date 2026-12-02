//! Contracts and frames for Canic endpoints. The `endpoints` feature adds actor calls and mounts.
//!
//! A shared contract binds a request and reply to one endpoint.
//! ```
//! use canic::method::{Contract, method_id};
//!
//! struct Count;
//! impl Contract for Count {
//!     const NAME: &'static str = "count";
//!     const ID: u64 = method_id("example.count.v1");
//!     type Input = ();
//!     type Output = u64;
//! }
//! let reply = Count::encode_reply(&42)?;
//! assert_eq!(Count::decode_reply(&reply)?, 42);
//! # Ok::<(), canic::method::Error>(())
//! ```
#[cfg(feature = "endpoints")]
mod actor;
#[cfg(all(test, feature = "endpoints"))]
mod tests;

#[cfg(feature = "endpoints")]
pub use actor::{CallError, admit_request, call, call_unbounded, call_with_cycles};

use crate::wire;
#[doc(hidden)]
pub use ic_wire::__wire_evolution_schema;
pub use ic_wire::{
    ByteArray, ByteBuf, Bytes, BytesRef, Direction, Error, FiniteF32, FiniteF64, Limits, List,
    Packed, Text, TextRef, WireFieldOrder, WireSchema, method_id, serde_packed,
};
ic_wire::__wire_evolution_schema! { #[doc(hidden)] pub use ic_wire::typescript; }

// WireSchema expands through these supplier paths in downstream crates.
#[doc(hidden)]
pub mod evolution {
    ic_wire::__wire_evolution_schema! { pub use ic_wire::evolution::SchemaFields; }
    pub mod inline {
        pub use ic_wire::evolution::inline::Fixed;
    }
}

/// The identity and direction of a Canic endpoint frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    /// Contract identifier carried in the frame header.
    pub method: u64,
    /// Request or reply.
    pub direction: Direction,
}
impl From<Frame> for ic_wire::Encoding {
    fn from(frame: Frame) -> Self {
        Self::Frame {
            method: frame.method,
            direction: frame.direction,
        }
    }
}
/// Encode a framed endpoint value with the declared directional budget.
/// # Errors
/// Returns the Wire serialization or budget failure.
pub fn encode_frame<T: serde::Serialize + ?Sized>(
    value: &T,
    frame: Frame,
    limits: Limits,
) -> Result<Vec<u8>, Error> {
    wire::encode(value, frame.into(), limits)
}
/// Decode an endpoint value, checking the header, closed body and directional budget.
/// # Errors
/// Returns the Wire framing, body or budget failure.
pub fn decode_frame<'de, T: serde::Deserialize<'de>>(
    bytes: &'de [u8],
    frame: Frame,
    limits: Limits,
) -> Result<T, Error> {
    wire::decode(bytes, frame.into(), limits)
}

/// Abort the current endpoint execution on a refused stage.
/// # Panics
/// Traps the current IC message or panics when executing a native handler.
#[doc(hidden)]
#[cfg(feature = "endpoints")]
pub fn fail(error: impl std::fmt::Debug) -> ! {
    ic_platform_runtime::system::trap(&format!("endpoint refused: {error:?}"))
}

/// Default Wire budgets for application requests and replies.
pub const LIMITS: Limits = Limits {
    bytes: 16 * 1024,
    allocation: 384 * 1024,
    nodes: 4_096,
    depth: 16,
};

const fn frame<M: Contract + ?Sized>(direction: Direction) -> Frame {
    Frame {
        method: M::ID,
        direction,
    }
}

/// Application-owned protocol for one named Wire call.
pub trait Contract {
    /// Exported canister method.
    const NAME: &'static str;
    /// Stable Wire method identity.
    const ID: u64;
    /// Request budget, defaulting to the standard endpoint limits.
    const REQUEST: Limits = LIMITS;
    /// Reply budget, defaulting to the request budget.
    const REPLY: Limits = Self::REQUEST;
    /// Public input shape, including unit for empty requests.
    type Input: serde::Serialize + serde::de::DeserializeOwned;
    /// Public reply shape.
    type Output: serde::Serialize + serde::de::DeserializeOwned;

    /// Measure the complete request frame without allocating output or issuing a call.
    /// A borrowed representation must serialize identically to `Self::Input`.
    /// Encoding also meters the write pass and can refuse a value after sizing.
    /// # Errors
    /// Propagates the Wire codec refusal.
    fn request_len<T: serde::Serialize + ?Sized>(value: &T) -> Result<usize, Error> {
        wire::encoded_len(
            value,
            frame::<Self>(Direction::Request).into(),
            Self::REQUEST,
        )
    }

    /// Encode the request using this method's directional frame and limits.
    /// # Errors
    /// Propagates the Wire codec refusal.
    fn encode_request(value: &Self::Input) -> Result<Vec<u8>, Error> {
        encode_frame(value, frame::<Self>(Direction::Request), Self::REQUEST)
    }

    /// Decode the request using this method's directional frame and limits.
    /// # Errors
    /// Propagates the Wire codec refusal.
    fn decode_request(bytes: &[u8]) -> Result<Self::Input, Error> {
        decode_frame(bytes, frame::<Self>(Direction::Request), Self::REQUEST)
    }

    /// Encode the reply using this method's directional frame and limits.
    /// # Errors
    /// Propagates the Wire codec refusal.
    fn encode_reply(value: &Self::Output) -> Result<Vec<u8>, Error> {
        encode_frame(value, frame::<Self>(Direction::Response), Self::REPLY)
    }

    /// Decode the reply using this method's directional frame and limits.
    /// # Errors
    /// Propagates the Wire codec refusal.
    fn decode_reply(bytes: &[u8]) -> Result<Self::Output, Error> {
        decode_frame(bytes, frame::<Self>(Direction::Response), Self::REPLY)
    }
}

// Inference has one candidate for a plain contract. A role method has a second
// candidate, so a plain mount fails to type-check even through a type alias.
#[doc(hidden)]
pub trait PlainMount<Marker> {
    const CHECK: () = ();
}
impl<M: Contract> PlainMount<()> for M {}
#[cfg(feature = "endpoints")]
impl<M: crate::topology::attestation::RoleMethod> PlainMount<AttestedMount> for M {}
#[doc(hidden)]
pub enum AttestedMount {}

#[doc(hidden)]
#[must_use]
pub const fn same_name(left: &str, right: &str) -> bool {
    let (a, b) = (left.as_bytes(), right.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}
