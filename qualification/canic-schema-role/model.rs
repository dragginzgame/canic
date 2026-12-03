use ic_db::design::prelude::*;

///
/// Hub
/// Owns both witness stores.
///

#[canister]
pub struct Hub {}

///
/// Routes
/// Retains the route row.
///

#[store(canister = Hub, key = "witness.routes.v1")]
pub struct Routes {}

///
/// Catalog
/// Retains the project row.
///

#[store(canister = Hub, key = "witness.catalog.v1")]
pub struct Catalog {}

///
/// Route
/// Identifies the value written to the routes store.
///

#[entity(
    store = Routes,
    index(fields = ["value"]),
    pk(field = "id"),
    fields(
        field(name = "id", value(item(prim = "Nat64"))),
        field(name = "value", value(item(prim = "Nat64"))),
    )
)]
pub struct Route {}

///
/// Project
/// Identifies the value written to the project catalog.
///

#[entity(
    store = Catalog,
    pk(field = "id"),
    fields(
        field(name = "id", value(item(prim = "Nat64"))),
        field(name = "value", value(item(prim = "Nat64"))),
    ),
    timestamps
)]
pub struct Project {}

/// Additional entity used to exercise an incompatible second store on upgrade.
#[cfg(feature = "incompatible-routes")]
#[entity(store = Routes, pk(field = "id"), fields(field(name = "id", value(item(prim = "Nat64")))))]
pub struct AdditionalRoute {}

/// Unit labels in the compound-key browse witness.
#[enum_(variant(name = "Opened"), variant(name = "Closed"))]
pub struct EventKind {}

/// A browse row addressed by its displayed label and signed milliseconds.
#[entity(
    store = Catalog,
    pk(fields = ["kind", "time"]),
    fields(
        field(name = "kind", value(item(is = "EventKind"))),
        field(name = "time", value(item(prim = "Timestamp")))
    )
)]
pub struct Event {}
