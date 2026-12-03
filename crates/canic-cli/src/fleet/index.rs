//! Resolve display identities once per fleet report, preserving conflicting observations.
use canic_host::{DeploymentName, Fleet, FleetManager, FleetOperation};
use canic_management_protocol::children::ChildId;
use std::collections::{BTreeMap, BTreeSet};

pub(super) enum SlotState<'a> {
    Configured(&'a str),
    Retained(&'a str),
    Pending(&'a str),
    Unplanned,
    Issue(String),
}

impl<'a> SlotState<'a> {
    pub(super) fn identity(&self) -> Option<&'a str> {
        match self {
            Self::Configured(id) | Self::Retained(id) => Some(id),
            Self::Pending(_) | Self::Unplanned | Self::Issue(_) => None,
        }
    }
}

pub(super) struct ReportIndex<'a> {
    network: Option<String>,
    slots: BTreeMap<&'a str, SlotState<'a>>,
    by_principal: BTreeMap<&'a str, Option<&'a str>>,
    owners: BTreeSet<(&'a str, &'a str)>,
    declared_roots: BTreeSet<&'a str>,
    children: BTreeMap<(&'a str, &'a str, ChildId), Option<&'a DeploymentName>>,
}

impl<'a> ReportIndex<'a> {
    pub(super) fn new(snapshot: &'a Fleet) -> Self {
        let mut owners = BTreeSet::new();
        let mut children = BTreeMap::new();
        let mut named = BTreeMap::<_, Vec<_>>::new();
        for op in &snapshot.operations {
            if let Some(owner) = op.management_owner() {
                owners.insert((op.network_id.as_str(), owner));
                if let (Some(slot), Some(name)) = (op.slot, &op.deployment) {
                    children
                        .entry((op.network_id.as_str(), owner, slot))
                        .and_modify(|existing| {
                            if *existing != Some(name) {
                                *existing = None;
                            }
                        })
                        .or_insert(Some(name));
                }
            }
            if let Some(name) = &op.deployment
                && snapshot
                    .configuration
                    .as_ref()
                    .is_some_and(|c| c.app == name.app && c.fleet == name.fleet)
            {
                named.entry(name.canister.as_str()).or_default().push(op);
            }
        }
        let mut slots = BTreeMap::new();
        let mut by_principal = BTreeMap::new();
        let mut declared_roots = BTreeSet::new();
        let network = snapshot.configuration.as_ref().and_then(|config| {
            let network = config.config.network.binding_id();
            let declared = config.config.canisters.iter().map(|(name, slot)| {
                (
                    name.as_str(),
                    slot.id.as_ref(),
                    slot.canister_type.as_deref(),
                )
            });
            let coordinator = config
                .config
                .policy
                .coordinator
                .as_ref()
                .map(|_| ("coordinator", None, Some("coordinator")));
            for (name, configured_id, canister_type) in declared.chain(coordinator) {
                let state = match &network {
                    Ok(id) => resolve_slot(
                        configured_id,
                        id,
                        named.get(name).map_or(&[], Vec::as_slice),
                    ),
                    Err(error) => SlotState::Issue(format!("Invalid configured network: {error}")),
                };
                if let Some(id) = state.identity() {
                    by_principal
                        .entry(id)
                        .and_modify(|alias| *alias = None)
                        .or_insert(Some(name));
                    if canister_type == Some("root") {
                        declared_roots.insert(id);
                    }
                }
                slots.insert(name, state);
            }
            network.ok()
        });
        Self {
            network,
            slots,
            by_principal,
            owners,
            declared_roots,
            children,
        }
    }

    pub(super) fn slot_state(&self, slot: &str) -> &SlotState<'a> {
        self.slots.get(slot).unwrap_or(&SlotState::Unplanned)
    }

    pub(super) fn name(&self, network: &str, principal: &str) -> Option<String> {
        if self.network.as_deref() != Some(network) {
            return None;
        }
        self.by_principal
            .get(principal)
            .copied()
            .flatten()
            .map(str::to_owned)
    }

    pub(super) fn manager_kind(&self, manager: &FleetManager) -> &'static str {
        if self
            .owners
            .contains(&(manager.network_id.as_str(), manager.manager.as_str()))
            || (self.network.as_deref() == Some(&manager.network_id)
                && self.declared_roots.contains(manager.manager.as_str()))
        {
            "Root"
        } else {
            "Manager"
        }
    }

    pub(super) fn child_identity(&self, manager: &FleetManager) -> Option<String> {
        let planned = self
            .children
            .get(&(
                manager.network_id.as_str(),
                manager.manager.as_str(),
                manager.slot,
            ))
            .copied()
            .flatten();
        let reported = manager.reported.as_ref().and_then(|s| s.worker.as_deref());
        planned
            .map(|name| name.canister.clone())
            .or_else(|| reported.and_then(|id| self.name(&manager.network_id, id)))
            .or_else(|| reported.map(str::to_owned))
    }

    pub(super) fn slot_status(&self, slot: &str) -> String {
        match self.slot_state(slot) {
            SlotState::Configured(id) => format!("{id} (configured identity; metadata below)"),
            SlotState::Retained(id) => format!("{id} (retained deployment identity)"),
            SlotState::Pending(id) => format!("Awaiting deployment; operation {id}"),
            SlotState::Unplanned => "Not planned".into(),
            SlotState::Issue(message) => message.clone(),
        }
    }
}

fn resolve_slot<'a>(
    configured_id: Option<&'a String>,
    network_id: &str,
    matches: &[&'a FleetOperation],
) -> SlotState<'a> {
    if matches
        .iter()
        .any(|operation| operation.network_id != network_id)
    {
        return SlotState::Issue("Network conflict; retained operation uses a different network binding. Inspect original evidence below".into());
    }
    if let Some(id) = configured_id {
        if matches
            .iter()
            .any(|operation| operation.canister.as_ref() != Some(id))
        {
            return SlotState::Issue("Identity conflict; configured ID disagrees with retained operation. Inspect original evidence below".into());
        }
        return SlotState::Configured(id);
    }
    if matches.len() > 1 {
        return SlotState::Issue("Conflicting named operations; inspect JSON evidence".into());
    }
    let Some(operation) = matches.first() else {
        return SlotState::Unplanned;
    };
    match &operation.canister {
        Some(id) => SlotState::Retained(id),
        None => SlotState::Pending(&operation.operation),
    }
}
