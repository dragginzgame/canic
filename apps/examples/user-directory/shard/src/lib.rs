//! The user shard owns its account records.

use canic::{
    db,
    sharding::provisioning::{Binding, Provision, Request},
};
use ic_db::Ulid;
use user_directory_schema::{ProvisionRefusal, Users, model::user_shard::User};

canic::mount_db!(schema = user_directory_schema::model::user_shard::Shard);

canic::mount_receiver_lifecycle! {
    parent_storage_key = "directory.hub.v1",
    authority = "directory",
    auth_read = "read",
}

// provision_user
// Insert the private account row or confirm an exact replay.
// guard  : canic::guard::require_parent
// limits : Provision<Users>
#[canic::update(
    contract = Provision<Users>,
    guard = canic::guard::require_parent,
)]
fn provision_user(request: Request<[u8; 16], ()>) -> Result<Binding<[u8; 16]>, ProvisionRefusal> {
    let binding = request.binding;
    binding
        .check_target()
        .map_err(|_| ProvisionRefusal::BindingConflict)?;
    let account = binding.account;
    if let Some(user) = user_directory_schema::account_row::<User>(&db!(), account) {
        if user.id.to_bytes() != binding.id {
            return Err(ProvisionRefusal::BindingConflict);
        }
    } else {
        db!()
            .insert(&User {
                id: Ulid::from_bytes(binding.id),
                issuer: account.issuer,
                subject: account.subject,
            })
            .map_err(|error| match error {
                ic_db::Error::Exists | ic_db::Error::UniqueViolation => {
                    ProvisionRefusal::BindingConflict
                }
                _ => ProvisionRefusal::Database,
            })?;
    }

    Ok(binding)
}

// my_id
// Look up at most one private user ID for the signed-in account.
// scope  : read
// limits : default
#[canic::query(scope = "read")]
fn my_id() -> Option<[u8; 16]> {
    user_directory_schema::account_row::<User>(&db!(), (&auth).into()).map(|row| row.id.to_bytes())
}

// request_project
// Ask the project hub to reserve for a signed-in account registered on this shard.
// scope  : write
// limits : default
#[cfg(feature = "role-service")]
#[canic::update(scope = "write")]
async fn request_project() -> Result<[u8; 16], String> {
    let account = canic::sharding::provisioning::AuthSubject::from(&auth);
    canic::topology::call_service::<user_directory_schema::ReserveProject>(
        "project_hub",
        5,
        account,
        || {
            auth.reauthorize().map_err(|e| format!("{e:?}"))?;
            user_directory_schema::account_row::<User>(&db!(), account)
                .ok_or("unregistered account")?;
            Ok(())
        },
    )
    .await
    .map_err(|e| format!("{e:?}"))
}
