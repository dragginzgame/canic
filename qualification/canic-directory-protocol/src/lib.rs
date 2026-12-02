//! Shared attested query contract for the directory witness.

/// Read the number of visits recorded by the receiver.
#[canic::attested_method(canister_types = &["user_shard"])]
pub fn visits() -> u64 {}
