//! Apply fresh local pool declarations using the same requests as fleet plan.
use crate::{
    ApplyOutcome, Error, FleetPlanning, Result, SelectedFleet, application, artifact, store,
    supplier,
};
use canic::method::Contract;
use canic_management_protocol::stored;
use std::{collections::BTreeMap, path::Path};

#[derive(serde::Serialize)]
pub(super) struct ApprovalReceipt {
    component: String,
    target: String,
    method: &'static str,
    operation: String,
}

pub(super) struct Setup<'a> {
    pub config: &'a Path,
    pub journal: &'a Path,
    pub state: &'a Path,
    pub identity: &'a str,
    pub controller: &'a str,
    pub icp: &'a Path,
}

impl Setup<'_> {
    pub async fn apply(
        &self,
        selected: &SelectedFleet,
        ids: &BTreeMap<String, String>,
    ) -> Result<Vec<ApprovalReceipt>> {
        let mut fleet = selected.clone();
        for (name, slot) in &mut fleet.config.canisters {
            slot.id = ids.get(name).cloned();
        }
        let policy = &fleet.config.policy;
        let binding = self.state.join("pool-approvals.json");
        let bound = super::exists(&binding)?;
        if !bound && self.has_retained_setup()? {
            return Err(Error::Blocked("pool-approvals.json is missing for an established placement setup; restore its original binding".into()));
        }
        if policy.dynamic_components().is_empty() && fleet.config.standby_pool.is_none() {
            if bound {
                return Err(Error::Blocked(
                    "removing established pool approvals requires explicit maintenance".into(),
                ));
            }
            return Ok(Vec::new());
        }
        let preview =
            crate::config::sharding::placement_plan(self.config, &fleet, self.controller, false)?;
        let terms = serde_json::to_value(&preview).map_err(supplier)?;
        let FleetPlanning::PlacementPools {
            routes,
            capacity,
            shards,
            instances,
            workers,
            singleton,
            standby,
            increases,
            ..
        } = preview
        else {
            return Err(Error::Invalid("expected local placement approvals".into()));
        };
        if !increases.is_empty() {
            return Err(Error::Blocked(
                "pool limit increases require a separate maintenance approval".into(),
            ));
        }
        if bound {
            if store::json::<serde_json::Value>(&binding)? != terms {
                return Err(Error::Blocked("placement terms differ from the retained startup approvals; inspect fleet status".into()));
            }
        } else {
            store::put_json(&binding, &terms)?;
        }
        let slot_for = |canister_type: &str| {
            fleet
                .config
                .canisters
                .iter()
                .find(|(_, s)| s.canister_type.as_deref() == Some(canister_type))
                .map(|(n, _)| n.as_str())
                .ok_or_else(|| Error::Invalid(format!("missing {canister_type}")))
        };
        let root = slot_for("root")?;
        let store_slot = slot_for("wasm-store")?;
        let module =
            |name| artifact::inspect(&fleet.wasm_path(self.config, name, None)?).map(|a| a.sha256);
        let root_module = module(root)?;
        let store_module = module(store_slot)?;
        let releases = shards
            .iter()
            .map(|g| (&g.approval.pool, &g.approval.reference.manifest))
            .chain(
                instances
                    .iter()
                    .map(|g| (&g.approval.component, &g.approval.reference.manifest)),
            )
            .chain(
                workers
                    .iter()
                    .map(|g| (&g.approval.component, &g.approval.reference.manifest)),
            )
            .chain(
                singleton
                    .iter()
                    .zip(policy.registry.iter().filter_map(|p| p.singleton.as_ref()))
                    .map(|(g, rule)| (&rule.component, &g.approval.reference.manifest)),
            );
        for (component, manifest) in releases {
            let release = &manifest.release;
            if release.name != *component {
                return Err(Error::Invalid(format!(
                    "publication of {component} requires release.name = {component:?}"
                )));
            }
            let (operation, _) = crate::publication::retain_publication(
                self.journal,
                &fleet.wasm_path(self.config, component, None)?,
                &fleet,
                self.controller,
                crate::PublicationInput {
                    canister: component.clone(),
                    version: release.version.clone(),
                    store: store_slot.into(),
                    root_module: root_module.clone(),
                    store_module: store_module.clone(),
                },
                Some(manifest),
            )?;
            let outcome = crate::apply(self.journal, &operation, self.identity, self.icp).await?;
            if !matches!(outcome, ApplyOutcome::Publication { publication } if publication.status.as_ref().is_some_and(|s| s.published))
            {
                return Err(Error::Blocked(format!(
                    "pool publication {operation} is incomplete"
                )));
            }
        }
        let mut approvals = Vec::new();
        if let Some(grant) = capacity {
            approvals.push(
                self.call::<stored::ConfigureSubnetCapacity, _>(&fleet, root, root, grant.request)
                    .await?,
            );
        }
        for (name, grant) in routes {
            let hub = fleet.config.canisters[&name]
                .parent
                .as_deref()
                .ok_or_else(|| Error::Invalid(format!("missing hub for {name}")))?;
            approvals.push(
                self.call::<canic::sharding::ConfigureShardRoutes, _>(
                    &fleet,
                    hub,
                    &name,
                    grant.request,
                )
                .await?,
            );
        }
        let creations = shards
            .into_iter()
            .map(|g| (g.approval.pool, g.request))
            .chain(
                instances
                    .into_iter()
                    .chain(workers.into_iter().map(Box::new))
                    .map(|g| (g.approval.component, g.request)),
            )
            .chain(singleton.into_iter().map(|g| {
                (
                    policy
                        .registry
                        .as_ref()
                        .and_then(|p| p.singleton.as_ref())
                        .expect("planned singleton")
                        .component
                        .clone(),
                    g.request,
                )
            }));
        for (component, request) in creations {
            approvals.push(
                self.call::<stored::ApproveChildCreation, _>(&fleet, root, &component, request)
                    .await?,
            );
        }
        if let Some(grant) = standby {
            approvals.push(
                self.call::<stored::ConfigureStandby, _>(&fleet, root, root, grant.request)
                    .await?,
            );
        }
        Ok(approvals)
    }

    fn has_retained_setup(&self) -> Result<bool> {
        let connection = self.state.join("connection.json");
        if super::exists(&connection)?
            && store::json::<serde_json::Value>(&connection)?
                .get("placement_approvals")
                .and_then(|v| v.as_array())
                .is_some_and(|v| !v.is_empty())
        {
            return Ok(true);
        }
        let (ids, issues) = crate::fleet::operation_ids(self.journal, false)?;
        if !issues.is_empty() {
            return Err(Error::Blocked(issues.join(", ")));
        }
        for id in ids {
            let dir = self.journal.join(&id);
            if !crate::fleet_plan::exists(&dir)? {
                let (plan, _) = crate::plan::load(&dir, &id)?;
                if plan
                    .application_call()
                    .and_then(|a| a.command.first())
                    .is_some_and(|s| s == "fleet-start")
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    async fn call<M, E>(
        &self,
        fleet: &SelectedFleet,
        slot: &str,
        component: &str,
        arguments: Vec<u8>,
    ) -> Result<ApprovalReceipt>
    where
        M: Contract<Output = std::result::Result<(), E>>,
        E: std::fmt::Debug,
    {
        let operation = application::prepare_startup(
            self.journal,
            fleet,
            slot,
            self.controller,
            component,
            application::Request {
                method: M::NAME.into(),
                arguments,
            },
        )?;
        let ApplyOutcome::Call { call } =
            crate::apply(self.journal, &operation, self.identity, self.icp).await?
        else {
            return Err(Error::Blocked(format!("missing reply for {operation}")));
        };
        M::decode_reply(&call.bytes)
            .map_err(supplier)?
            .map_err(|e| {
                Error::Blocked(format!("{slot}.{} refused {component}: {e:?}", M::NAME))
            })?;
        Ok(ApprovalReceipt {
            component: component.into(),
            target: slot.into(),
            method: M::NAME,
            operation,
        })
    }
}
