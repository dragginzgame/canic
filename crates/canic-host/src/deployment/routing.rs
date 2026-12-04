//! Review one complete fleet roster from retained installations before activation.
use super::{enrollment, installed_instance, original};
use crate::{
    Error, Result, SelectedFleet, config::AppConfig, network, operation, signed, store::Store,
    supplier,
};
use canic::{
    method::Contract,
    topology::routing::{
        ActivateRoutingGroups, Destination, Group, ReadRoutingGroups, RefreshRoutingGroups, Roster,
    },
};
use ic_platform_types::Principal;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Exact operator review held under the fleet journal lock until applied or dropped.
pub struct RoutingReview {
    _lock: Store,
    dir: PathBuf,
    network: crate::Network,
    signer: String,
    coordinator: Principal,
    roots: Vec<Principal>,
    original: Roster,
    proposed: Roster,
}

impl RoutingReview {
    /// Current and proposed membership, in canonical order.
    #[must_use]
    pub const fn membership(&self) -> (&Roster, &Roster) {
        (&self.original, &self.proposed)
    }

    /// Apply this exact roster and refresh the declared Roots. Repeating the same
    /// activation is safe after a lost reply. Each Root independently checks its Coordinator.
    /// # Errors
    /// Reports concurrent activation, missing installation evidence or unavailable Roots.
    pub async fn apply(self, identity: &str, icp: &Path) -> Result<()> {
        let client = self.network.client()?;
        let _ = crate::output_publication::prepare(&self.dir, 0o700)?;
        // Generation comparison on the Coordinator owns replay protection. A fresh
        // signature for the same snapshot cannot resurrect a superseded generation.
        let temp = tempfile::tempdir_in(&self.dir).map_err(supplier)?;
        let send = async |to: Principal, method: &'static str, args: Vec<u8>| {
            signed::operator_call(
                &temp.path().join(to.to_text()),
                &self.network,
                &self.signer,
                identity,
                icp,
                &signed::Call {
                    canister: to,
                    effective: to,
                    method,
                    args,
                },
                &client,
            )
            .await
        };
        if self.original != self.proposed {
            let reply = send(
                self.coordinator,
                ActivateRoutingGroups::NAME,
                ActivateRoutingGroups::encode_request(&self.proposed).map_err(supplier)?,
            )
            .await?;
            ActivateRoutingGroups::decode_reply(&reply)
                .map_err(supplier)?
                .map_err(|e| {
                    Error::Blocked(format!("Coordinator refused routing activation: {e:?}"))
                })?;
        }
        let mut pending = Vec::new();
        for root in self.roots {
            let reply = send(
                root,
                RefreshRoutingGroups::NAME,
                RefreshRoutingGroups::encode_request(&()).map_err(supplier)?,
            )
            .await;
            if !matches!(reply.as_deref().ok().and_then(|bytes| RefreshRoutingGroups::decode_reply(bytes).ok()), Some(Ok(g)) if g == self.proposed.generation)
            {
                pending.push(root.to_text());
            }
        }
        if pending.is_empty() {
            Ok(())
        } else {
            Err(Error::Blocked(format!(
                "routing generation {} is active; rerun fleet deploy to refresh Roots {}",
                self.proposed.generation,
                pending.join(", ")
            )))
        }
    }
}

/// Review all declared members from bootstrap receipts. A missing member blocks the change.
/// # Errors
/// Requires the original coordinated deployment, operator and certified Coordinator.
pub async fn review(
    journal: &Path,
    initial: &SelectedFleet,
    app: &AppConfig,
    signer: &str,
) -> Result<Option<RoutingReview>> {
    let declaration = &app.fleets[&initial.fleet];
    let lock = Store::open(journal)?;
    let (id, plan) = original(journal, initial)?
        .ok_or_else(|| Error::Blocked("missing original fleet bootstrap".into()))?;
    let base = journal.join(id);
    let dir = base.join("routing");
    if declaration.routing_groups.is_empty() && !dir.try_exists().map_err(supplier)? {
        return Ok(None);
    }
    if !plan.belongs(initial) || plan.root.signer != signer {
        return Err(Error::Blocked(
            "routing requires the original operator and initial subnet".into(),
        ));
    }
    let binding = enrollment(&base, &plan)?
        .ok_or_else(|| Error::Blocked("routing requires an installed Coordinator".into()))?;
    let coordinator = network::principal(&binding.coordinator)?;
    let client = initial.config.network.client()?;
    operation::controllers(&client, coordinator, signer).await?;
    if operation::module(&client, coordinator).await? != binding.coordinator_module {
        return Err(Error::Blocked(
            "Coordinator differs from verified installation".into(),
        ));
    }
    let mut groups = BTreeMap::new();
    let mut roots = Vec::new();
    for (name, instance) in &declaration.subnets {
        let (fleet, _) = installed_instance(journal, initial, app, name)?;
        let target = |slot: &str| {
            let address = fleet
                .config
                .canisters
                .get(slot)
                .and_then(|c| c.id.as_deref())
                .ok_or_else(|| {
                    Error::Blocked(format!(
                        "subnet {name} has no verified installation for {slot}"
                    ))
                })?;
            network::principal(address)
        };
        roots.push(target(fleet.config.infrastructure_slot("root")?)?);
        for (group, rule) in &declaration.routing_groups {
            if rule.template == instance.template {
                groups
                    .entry(group.clone())
                    .or_insert_with(|| Group {
                        name: group.clone(),
                        service: rule.service.clone(),
                        members: vec![],
                    })
                    .members
                    .push(Destination {
                        subnet: network::placement_subnet(&instance.subnet)?,
                        hub: target(&rule.service)?,
                    });
            }
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    for group in &mut groups {
        group
            .members
            .sort_by(|a, b| a.subnet.as_slice().cmp(b.subnet.as_slice()));
    }
    let query = ReadRoutingGroups::encode_request(&None).map_err(supplier)?;
    let reply = network::query(&client, coordinator, ReadRoutingGroups::NAME, &query).await?;
    let original = ReadRoutingGroups::decode_reply(&reply)
        .map_err(supplier)?
        .ok_or_else(|| Error::Blocked("missing Coordinator roster".into()))?;
    original.validate().map_err(|s| Error::Invalid(s.into()))?;
    let generation = if groups == original.groups {
        original.generation
    } else {
        original
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::Blocked("routing generation exhausted".into()))?
    };
    let proposed = Roster { generation, groups };
    proposed.validate().map_err(|s| Error::Invalid(s.into()))?;
    Ok(Some(RoutingReview {
        _lock: lock,
        dir,
        network: initial.config.network.clone(),
        signer: signer.into(),
        coordinator,
        roots,
        original,
        proposed,
    }))
}
