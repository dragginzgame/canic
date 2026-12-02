//! Installed hub witness. Its verified ingress identity supplies the private placement key.
mod actor;
mod routes;

canic::mount_hub_routes!();

extern crate canic_paid_fixture as _;
