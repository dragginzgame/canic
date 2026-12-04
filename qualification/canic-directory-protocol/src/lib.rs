//! Shared attested methods for directory and cross-subnet delivery qualification.

/// Read the number of visits recorded by the receiver.
#[canic::attested_method(canister_types = &["user_shard"])]
pub fn visits() -> u64 {}

/// Resolve the fixture wallet to its Discovery Shard.
#[canic::attested_method(canister_types = &["project_ledger"])]
pub fn ledger_route(wallet: ic_platform_types::Principal) -> Option<ic_platform_types::Principal> {}

/// Record the wallet hinted by the attested Ledger.
#[canic::attested_method(canister_types = &["project_ledger"])]
pub fn ledger_hint(wallet: ic_platform_types::Principal) {}
