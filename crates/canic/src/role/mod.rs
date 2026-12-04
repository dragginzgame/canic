//! Compose application types from their explicitly selected actor adapters.
mod mount;

mod actor;
#[cfg(feature = "role-attestation")]
pub use actor::open_service;
pub use actor::{
    admit_child_db_target, hub_readiness, open_child, open_hub, root, shard_readiness,
};

// Select the directory inside the role mount so linking Canic alone adds no endpoint.
#[cfg(feature = "role-attestation")]
#[doc(hidden)]
pub use crate::mount_service_directory as mount_directory;
#[cfg(not(feature = "role-attestation"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __canic_no_role_directory {
    () => {};
}
#[cfg(not(feature = "role-attestation"))]
#[doc(hidden)]
pub use crate::__canic_no_role_directory as mount_directory;

#[doc(hidden)]
pub type RoleStorage = ic_storage::MemoryRuntime<ic_storage::DefaultMemoryImpl>;
