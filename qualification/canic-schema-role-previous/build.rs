//! Compile the shared schema with the frozen predecessor engine.
extern crate ic_db_previous as ic_db;
ic_db::build_schema!(model);
