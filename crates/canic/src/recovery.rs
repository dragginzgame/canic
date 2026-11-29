//! Application-owned fenced recovery. A successful call returns the exact accepted command.
use serde::{Deserialize, Serialize};

/// Replicated application recovery contract.
pub const METHOD: u64 = 83;
/// Fixed command and acknowledgement ceiling.
pub const LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 128,
    allocation: 8192,
    nodes: 64,
    depth: 8,
};

/// Commands require the application's retained recovery authority.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum Command {
    /// Close public writes at this fresh generation.
    Fence(u64),
    /// Replace the restored checkpoint fence while keeping public writes closed.
    Accept {
        /// Generation present in the original checkpoint.
        checkpoint: u64,
        /// Fresh generation assigned outside the rollback set.
        generation: u64,
    },
    /// Open writes for this exact generation.
    Open(u64),
}

#[cfg(feature = "endpoints")]
impl crate::method::Contract for Command {
    const NAME: &'static str = "recovery";
    const ID: u64 = METHOD;
    const REQUEST: ic_wire::Limits = LIMITS;
    type Input = Self;
    type Output = Self;
}

/// Encode an original invocation or its matching acknowledgement.
/// # Errors
/// Returns a Wire error if the fixed command exceeds its bound.
pub fn encode(command: Command, direction: ic_wire::Direction) -> Result<Vec<u8>, ic_wire::Error> {
    crate::wire::encode(
        &command,
        ic_wire::Encoding::Frame {
            method: METHOD,
            direction,
        },
        LIMITS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_recovery_command_fits_in_both_directions() {
        for command in [
            Command::Fence(u64::MAX),
            Command::Accept {
                checkpoint: u64::MAX - 1,
                generation: u64::MAX,
            },
            Command::Open(u64::MAX),
        ] {
            for direction in [ic_wire::Direction::Request, ic_wire::Direction::Response] {
                let frame = ic_wire::Encoding::Frame {
                    method: METHOD,
                    direction,
                };
                let bytes = encode(command, direction).unwrap();
                assert_eq!(
                    crate::wire::decode::<Command>(&bytes, frame, LIMITS).unwrap(),
                    command
                );
            }
        }
    }
}
