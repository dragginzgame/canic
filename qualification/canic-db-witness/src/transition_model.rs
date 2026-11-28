//! Before and after declarations for the same application records.
use ic_db::design::prelude::*;

/// Original application schema.
#[canister]
pub struct Before {}
/// Source allocation reserved at installation.
#[store(canister = Before, key = "app.original.v1")]
pub struct Original {}
/// Original persisted record.
#[entity(store = Original, name = "Record", pk(field = "id"), fields(
    field(name = "id", value(item(prim = "Nat64"))),
    field(name = "score", value(item(prim = "Nat64")))
))]
pub struct OriginalRow {}

/// Successor schema with an index on score.
#[canister]
pub struct After {}
/// Destination allocation reserved at installation.
#[store(canister = After, key = "app.indexed.v1")]
pub struct Indexed {}
/// Indexed successor with the same primary key and fields.
#[entity(store = Indexed, name = "Record", pk(field = "id"), index(field = "score"), fields(
    field(name = "id", value(item(prim = "Nat64"))),
    field(name = "score", value(item(prim = "Nat64")))
))]
pub struct IndexedRow {}
