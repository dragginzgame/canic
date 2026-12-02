//! Apply fresh local pool declarations using the same requests as fleet plan.
use crate::{ApplyOutcome, Error, Result, SelectedFleet, application, store, supplier};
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
        if policy.dynamic_components().is_empty() && fleet.config.standby_pool.is_none() {
            if bound {
                return Err(Error::Blocked(
                    "removing established pool approvals requires explicit maintenance".into(),
                ));
            }
            return Ok(Vec::new());
        }
        let preview = crate::config::sharding::placement_plan(
            self.config,
            &fleet,
            self.controller,
            false,
            crate::deployment::shard_pin(self.journal, &fleet, self.controller)?,
        )?;
        let terms = serde_json::to_value(&preview).map_err(supplier)?;
        let steps =
            crate::deployment::steps::prepare(self.config, &fleet, self.controller, &preview)?;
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
            let (id, retained) = if plan.application_call().is_some() {
                application::retain_call_locked(&held, plan, &bytes, true)?
            } else {
                crate::plan::retain_locked(&held, plan, &bytes)?
            };
            let outcome = crate::operation::apply_at(
                self.journal,
                &held.operation(&id)?,
                &id,
                self.identity,
                self.icp,
            )
            .await?;
            match outcome {
                ApplyOutcome::Publication { publication }
                    if publication.status.as_ref().is_some_and(|s| s.published) => {}
                ApplyOutcome::Call { call } => {
                    let request = retained.application_call().expect("retained call");
                    crate::deployment::steps::check_reply(&request.method, &call.bytes)?;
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
                _ => return Err(Error::Blocked(format!("pool approval {id} is incomplete"))),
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
