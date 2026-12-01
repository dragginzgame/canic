//! Shared account schema and the hub-to-shard Wire contract.
pub mod model;

ic_db::include_schema!();

use canic::sharding::provisioning::{AuthSubject, Resource};
use ic_db::CanisterSession;
use model::{
    user_hub::{Hub, Route, RouteByIssuerAndSubject},
    user_shard::{Shard, User, UserByIssuerAndSubject},
};

/// Read the hub's unique route for this authenticated account.
/// # Panics
/// Traps if IC DB cannot read the route index.
#[must_use]
pub fn route_for_account(db: &CanisterSession<Hub>, account: AuthSubject) -> Option<Route> {
    db.get_unique(&RouteByIssuerAndSubject {
        issuer: account.issuer,
        subject: account.subject,
    })
    .expect("lookup account route")
}

/// Read the shard's unique user for this authenticated account.
/// # Panics
/// Traps if IC DB cannot read the user index.
#[must_use]
pub fn user_for_account(db: &CanisterSession<Shard>, account: AuthSubject) -> Option<User> {
    db.get_unique(&UserByIssuerAndSubject {
        issuer: account.issuer,
        subject: account.subject,
    })
    .expect("lookup account user")
}

///
/// Users
/// Each signup provisions one private ID, with no additional profile payload.
///

pub struct Users;

impl Resource for Users {
    type Id = [u8; 16];
    type Data = ();
    type Refusal = ProvisionRefusal;
    const METHOD: &'static str = "provision_user";
    const DOMAIN: &'static [u8] = b"example.user-directory.account.v1";
}

///
/// ProvisionRefusal
/// Reasons the directory shard declined a registration.
///

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum ProvisionRefusal {
    /// The account, ID or destination differs from the requested binding.
    BindingConflict,
    /// The account row could not be inserted.
    Database,
}

/// Retry-safe reservation of an account's project identifier at the named service.
#[cfg(feature = "role-service")]
pub struct ReserveProject;

#[cfg(feature = "role-service")]
impl canic::method::Contract for ReserveProject {
    const NAME: &'static str = "reserve_project";
    const ID: u64 = canic::method::method_id(Self::NAME);
    type Input = canic::sharding::provisioning::AuthSubject;
    type Output = [u8; 16];
}
#[cfg(feature = "role-service")]
impl canic::topology::attestation::RoleMethod for ReserveProject {
    const CANISTER_TYPES: &'static [&'static str] = &["user_shard"];
}

/// The project registry can resolve the account's confirmed shard at the user hub.
#[cfg(feature = "role-service")]
#[canic::attested_method(canister_types = &["project_registry"])]
pub fn confirmed_shard(
    account: canic::sharding::provisioning::AuthSubject,
) -> Option<ic_db::Principal> {
}

#[cfg(test)]
mod tests {
    use super::*;
    use ic_db::{Entity, Principal, Ulid};

    #[test]
    fn largest_directory_rows_fit_the_provisioning_budget() {
        let principal = Principal::from_slice(&[255; 29]);
        let id = Ulid::from_bytes([255; 16]);
        let route = Route {
            id,
            issuer: principal,
            subject: principal,
            shard: principal,
            ready: true,
        };
        let user = User {
            id,
            issuer: principal,
            subject: principal,
        };
        assert!(route.encode().unwrap().len() <= 1024);
        assert!(user.encode().unwrap().len() <= 1024);
    }
}
