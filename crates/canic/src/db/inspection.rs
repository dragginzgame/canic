//! Passive database upgrade diagnostic for an application-authorized caller.
//!
//! The application designates one store and documents its stable key. A client
//! can use this contract with `canic` configured with `default-features = false`.
//!
//! ```
//! use canic::db::inspection::{Admission, INSPECT, LIMITS, Response};
//! use canic::method::{Direction, Frame, decode_frame, encode_frame};
//!
//! let frame = Frame { method: INSPECT, direction: Direction::Response };
//! for admission in [
//!     Admission::Readable { incarnation: [255; 16] },
//!     Admission::Maintenance, Admission::Incompatible, Admission::Unavailable,
//! ] {
//!     let status = Response { schema: [255; 32], admission };
//!     let bytes = encode_frame(&status, frame, LIMITS)?;
//!     assert_eq!(decode_frame::<Response>(&bytes, frame, LIMITS)?, status);
//! }
//! # Ok::<(), canic::method::Error>(())
//! ```
use serde::{Deserialize, Serialize};

/// Empty request for a single status observation.
pub type Request = ();

/// Wire method for the executable fingerprint and ordinary database admission.
pub const INSPECT: u64 = ic_wire::method_id("canic.db.status.v1");
/// Stored admission, separate from the executable schema identity.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Admission {
    /// Ordinary database open succeeded; this is its readable incarnation.
    Readable {
        /// Database incarnation, not a schema hash or row revision.
        incarnation: [u8; 16],
    },
    /// Ordinary reads are fenced by maintenance; no incarnation was read.
    Maintenance,
    /// The executable cannot admit this stored layout; bytes remain untouched.
    Incompatible,
    /// Missing, corrupt or unavailable state; no initialization or repair is implied.
    Unavailable,
}
/// One observation. Schema identity does not attest storage admission or integrity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Executable compiled-schema identity.
    pub schema: [u8; 32],
    /// Independently obtained ordinary storage admission.
    pub admission: Admission,
}

/// Wire budget for the unit status request and fixed-size admission response.
pub const LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 256,
    allocation: 32 * 1024,
    nodes: 4096,
    depth: 16,
};
