//! Apply fresh local pool declarations using the same requests as fleet plan.
use crate::{Error, Result, SelectedFleet, deployment::steps, store, supplier};
use std::{collections::BTreeMap, path::Path};

#[derive(serde::Serialize)]
pub(super) struct ApprovalReceipt {
    component: String,
    target: String,
    method: String,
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
        if policy.coordinator.is_none()
            && policy.dynamic_components().is_empty()
            && fleet.config.standby_pool.is_none()
        {
            if bound {
                return Err(Error::Blocked(
                    "removing established pool approvals requires explicit maintenance".into(),
                ));
            }
            return Ok(Vec::new());
        }
        let mut artifacts = std::collections::BTreeMap::new();
        let mut preview = crate::config::sharding::placement_plan(
            self.config,
            &fleet,
            self.controller,
            crate::deployment::shard_pin(self.journal, &fleet, self.controller)?,
            |name, bytes| {
                artifacts.insert(name.to_owned(), bytes);
            },
        )?;
        preview.enrollment = crate::deployment::enrollment(self.journal, &fleet)?;
        let terms =
            serde_json::to_value(crate::deployment::PlacementTerms::PlacementPools(&preview))
                .map_err(supplier)?;
        let steps = steps::prepare(self.config, &fleet, self.controller, &preview, artifacts)?;
        if bound {
            if store::json::<serde_json::Value>(&binding)? != terms {
                return Err(Error::Blocked("placement terms differ from the retained startup approvals; inspect fleet status".into()));
            }
        } else {
            store::put_json(&binding, &terms)?;
        }
        let mut approvals = Vec::new();
        for (plan, bytes) in steps {
            let held = store::Store::open(self.journal)?;
            let (id, retained) = steps::retain(&held, plan, &bytes)?;
            if let Some(request) = steps::apply(
                self.journal,
                &held.operation(&id)?,
                &id,
                &retained,
                preview.enrollment.as_ref(),
                self.identity,
                self.icp,
            )
            .await?
            {
                approvals.push(ApprovalReceipt {
                    component: request.command[2].clone(),
                    target: retained
                        .deployment
                        .as_ref()
                        .expect("named call")
                        .canister
                        .clone(),
                    method: request.method.clone(),
                    operation: id,
                });
            }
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
}
