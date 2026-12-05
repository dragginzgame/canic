//! Resolve the named issuer through the Root signed under this fleet approval.
use super::{FleetPlan, Receipt, invalid};
use crate::{Error, Result, network::principal, signed, store, supplier};
use canic::method::Contract;
use canic_management_protocol::{
    Approval,
    application::{ReserveFundedService, ReserveService, ServiceReservation},
    children::Request,
};
use std::path::Path;

fn call(fleet: &FleetPlan, root: &Receipt) -> Result<signed::Call<'static>> {
    fleet.verify_root_receipt(root)?;
    let name = fleet.issuer_service.as_ref().ok_or_else(invalid)?;
    let child = fleet
        .children
        .iter()
        .find(|child| &child.deployment.canister == name)
        .ok_or_else(invalid)?;
    let id = principal(&root.canister)?;
    let args = Request {
        slot: child.slot,
        value: ServiceReservation {
            fleet: crate::decode_hash(&fleet.digest()?).map_err(|_| invalid())?,
            creation: Approval {
                manager: root.canister.clone(),
                module_hash: child.release.hash,
                creation_cycles: child.creation_cycles,
                execute_at_ns: child.execute_at_ns,
                expires_at_ns: fleet.root.expires_at_ns,
            },
        },
    };
    let (method, bytes) = if child.creation_cycles == canic_management_protocol::CREATION_CYCLES {
        (ReserveService::NAME, ReserveService::encode_request(&args))
    } else {
        (
            ReserveFundedService::NAME,
            ReserveFundedService::encode_request(&args),
        )
    };
    Ok(signed::Call {
        canister: id,
        effective: id,
        method,
        args: bytes.map_err(supplier)?,
    })
}

pub(super) fn retained(dir: &Path, fleet: &FleetPlan, root: &Receipt) -> Result<String> {
    let path = dir.join("issuer-service");
    let original = call(fleet, root)?;
    signed::validate_retained(&path, &fleet.root, &original)?;
    let reply = store::read(&path.join("reply.bin"), 512)?;
    let value = if original.method == ReserveFundedService::NAME {
        ReserveFundedService::decode_reply(&reply)
    } else {
        ReserveService::decode_reply(&reply)
    }
    .map_err(supplier)?
    .map_err(|e| Error::Blocked(format!("Root refused the service reservation: {e:?}")))?
    .ok_or_else(|| {
        Error::Blocked(
            "Root issued the approved service creation; its principal is unresolved".into(),
        )
    })?;
    let id = principal(&value)?;
    if id.to_text() != value || id.as_slice().last() != Some(&1) || value == root.canister {
        return Err(invalid());
    }
    Ok(value)
}

pub(super) async fn prepare(
    dir: &Path,
    fleet: &FleetPlan,
    root: &Receipt,
    identity: &str,
    icp: &Path,
) -> Result<()> {
    let path = dir.join("issuer-service");
    super::prepare_root_call(&path, fleet, identity, icp, || {
        if !path.join("signed.json").try_exists().map_err(supplier)?
            && crate::now()? < fleet.dispatch_at_ns()
        {
            return Err(Error::Blocked(format!(
                "issuer service creation is approved from {} ns; resume the original apply then",
                fleet.dispatch_at_ns()
            )));
        }
        call(fleet, root)
    })
    .await?;
    retained(dir, fleet, root).map(drop)
}
