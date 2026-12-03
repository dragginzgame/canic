//! Anonymous availability and controller-visible inventory of a fleet's Root.
use super::{FleetOperation, network};
use crate::{Error, Result, SelectedFleet, supplier};
use canic::method::Contract;
use canic_management_protocol::stored::{ReadStandbyStatus, SpareCounts};
use std::{collections::BTreeSet, time::Duration};

pub(super) async fn observe(
    selected: &SelectedFleet,
    operations: &[FleetOperation],
) -> Result<Option<SpareCounts>> {
    let Some(id) = root_binding(selected, operations.iter())? else {
        return Ok(None);
    };
    let network = &selected.config.network;
    let request = ReadStandbyStatus::encode_request(&()).map_err(supplier)?;
    let reply = tokio::time::timeout(
        Duration::from_secs(2),
        network::query(
            &network.client()?,
            network::principal(&id)?,
            ReadStandbyStatus::NAME,
            &request,
        ),
    )
    .await
    .map_err(|_| Error::Blocked("standby pool observation timed out".into()))??;
    ReadStandbyStatus::decode_reply(&reply).map_err(supplier)
}

fn root_binding<'a>(
    selected: &SelectedFleet,
    operations: impl Iterator<Item = &'a FleetOperation>,
) -> Result<Option<String>> {
    let Some((root, slot)) =
        selected.config.canisters.iter().find(|(_, slot)| {
            slot.canister_type.as_deref() == Some("root") && slot.parent.is_none()
        })
    else {
        return Ok(None);
    };
    let network = &selected.config.network;
    let binding = network.binding_id()?;
    let mut ids = BTreeSet::new();
    if let Some(id) = slot.id.as_deref() {
        ids.insert(id);
    }
    for op in operations {
        if op.network_id == binding
            && op.deployment.as_ref().is_some_and(|d| {
                d.app == selected.app && d.fleet == selected.fleet && &d.canister == root
            })
            && let Some(id) = op.canister.as_deref()
        {
            ids.insert(id);
        }
    }
    if ids.len() > 1 {
        return Err(Error::Invalid("conflicting fleet Root bindings".into()));
    }
    Ok(ids.first().map(|id| (*id).to_owned()))
}

/// Query consecutive inventory pages using the selected Root controller.
/// # Errors
/// Refuses missing or conflicting identities, unreadable journals and failed queries.
pub async fn fleet_standby_pool(
    selected: &SelectedFleet,
    journal: &std::path::Path,
    pem: &std::path::Path,
) -> Result<Vec<canic_management_protocol::stored::StandbyRow>> {
    inventory_pages::<canic_management_protocol::stored::ListStandby, _>(
        selected,
        journal,
        pem,
        |next, count| next as usize == count,
    )
    .await
}

/// List active retirements on the selected Root.
/// # Errors
/// Requires a resolved Root and a controller-signed query on every page.
pub async fn fleet_retiring(
    selected: &SelectedFleet,
    journal: &std::path::Path,
    pem: &std::path::Path,
) -> Result<Vec<canic_management_protocol::stored::RetiringRow>> {
    inventory_pages::<canic_management_protocol::stored::ListRetiring, _>(
        selected,
        journal,
        pem,
        |_, _| true,
    )
    .await
}

async fn inventory_pages<C, Row>(
    selected: &SelectedFleet,
    journal: &std::path::Path,
    pem: &std::path::Path,
    valid_cursor: impl Fn(u32, usize) -> bool,
) -> Result<Vec<Row>>
where
    C: Contract<Input = u32, Output = (Vec<Row>, Option<u32>)>,
{
    let inventory = super::inventory(journal, true, crate::now()?)?;
    if !inventory.issues.is_empty() {
        return Err(Error::Blocked(inventory.issues.join(", ")));
    }
    let root = root_binding(selected, inventory.records.iter().map(|(op, _)| op))?
        .ok_or_else(|| Error::Blocked("no deployed Root binding for this fleet".into()))?;
    let client =
        crate::InspectionSession::new(Some(pem))?.client(&selected.config.network, &root)?;
    let mut rows = Vec::new();
    let mut start = 0;
    loop {
        let request = C::encode_request(&start).map_err(supplier)?;
        let reply = client
            .query(C::NAME, &request, Duration::from_secs(5))
            .await?;
        let (page, next) = C::decode_reply(&reply).map_err(supplier)?;
        rows.extend(page);
        match next {
            None => return Ok(rows),
            Some(n) if n > start && valid_cursor(n, rows.len()) => start = n,
            _ => return Err(Error::Invalid(format!("invalid {} cursor", C::NAME))),
        }
    }
}
