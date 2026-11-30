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
        return Err(Error::Invalid(
            "conflicting standby pool Root bindings".into(),
        ));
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
    use canic_management_protocol::stored::ListStandby;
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
        let request = ListStandby::encode_request(&start).map_err(supplier)?;
        let reply = client
            .query(ListStandby::NAME, &request, Duration::from_secs(5))
            .await?;
        let (page, next) = ListStandby::decode_reply(&reply).map_err(supplier)?;
        rows.extend(page);
        match next {
            None => return Ok(rows),
            Some(n) if n > start && n as usize == rows.len() => start = n,
            _ => return Err(Error::Invalid("invalid standby inventory cursor".into())),
        }
    }
}
