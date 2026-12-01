//! Run the shared role against the frozen predecessor engine.
extern crate ic_db_previous as ic_db;
#[path = "../canic-schema-role/src/shared.rs"]
mod role;
pub use role::*;
