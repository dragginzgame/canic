//! Resolve the one issuer output authorized by a receiver-enabled fleet plan.
use super::{FleetPlan, Receipt, invalid};
use crate::{Result, network::principal, signed, store, supplier};
use canic::{method::Contract, topology::attestation::PrepareRoleKey};
use std::path::Path;

pub(crate) const METHOD: &str = PrepareRoleKey::NAME;

pub(crate) fn request() -> Result<Vec<u8>> {
    PrepareRoleKey::encode_request(&()).map_err(supplier)
}

fn call(root: &Receipt) -> Result<signed::Call<'static>> {
    let id = principal(&root.canister)?;
    Ok(signed::Call {
        canister: id,
        effective: id,
        method: METHOD,
        args: request()?,
    })
}

pub(crate) fn retained(dir: &Path, fleet: &FleetPlan, root: &Receipt) -> Result<[u8; 32]> {
    fleet.verify_root_receipt(root)?;
    let path = dir.join("role-key");
    signed::validate_retained(&path, &fleet.root, &call(root)?)?;
    decode(&store::read(&path.join("reply.bin"), 512)?)
}

pub(crate) fn decode(reply: &[u8]) -> Result<[u8; 32]> {
    let key: <PrepareRoleKey as Contract>::Output = canic::method::decode_frame(
        reply,
        canic::method::Frame {
            method: PrepareRoleKey::ID,
            direction: ic_wire::Direction::Response,
        },
        canic_management_protocol::LIMITS,
    )
    .map_err(supplier)?;
    let key = key
        .map_err(|e| crate::Error::Blocked(e.to_string()))?
        .into_vec();
    key.try_into().map_err(|_| invalid())
}

pub(super) async fn prepare(
    dir: &Path,
    fleet: &FleetPlan,
    root: &Receipt,
    identity: &str,
    icp: &Path,
) -> Result<()> {
    fleet.verify_root_receipt(root)?;
    let path = dir.join("role-key");
    super::prepare_root_call(&path, fleet, identity, icp, || call(root)).await?;
    retained(dir, fleet, root).map(drop)
}
