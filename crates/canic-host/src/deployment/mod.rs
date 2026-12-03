//! Operator-reviewed stages for one managed fleet installation.
pub(crate) mod steps;

use crate::{
    ApplyOutcome, Error, FleetPlan, FleetPlanning, Plan, Result, SelectedFleet, application,
    artifact, fleet_plan, operation, plan,
    store::{self, Store},
    supplier,
};
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, path::Path};

fn original(journal: &Path, fleet: &SelectedFleet) -> Result<Option<(String, FleetPlan)>> {
    let (ids, issues) = crate::fleet::operation_ids(journal, true)?;
    if !issues.is_empty() {
        return Err(Error::Blocked(issues.join(", ")));
    }
    let mut retained = None;
    for id in ids {
        let dir = journal.join(&id);
        if fleet_plan::exists(&dir)? {
            let value = fleet_plan::load(&dir, &id)?;
            if value.belongs(fleet)
                && !fleet_plan::cancelled(&dir, &id)?
                && retained.replace((id, value)).is_some()
            {
                return Err(Error::Blocked(
                    "multiple retained fleet installations".into(),
                ));
            }
        }
    }
    Ok(retained)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
/// Immutable installation evidence selected by the enrollment approval.
pub struct Enrollment {
    /// Installed fleet Coordinator.
    pub coordinator: String,
    /// Approved Coordinator module hash.
    pub coordinator_module: String,
    /// Installed subnet Root.
    pub root: String,
    /// Approved Root module hash.
    pub root_module: String,
    /// Certified Root placement retained during Store bootstrap.
    pub subnet: String,
}

pub(crate) fn enrollment(journal: &Path, selected: &SelectedFleet) -> Result<Option<Enrollment>> {
    if selected.config.policy.coordinator.is_none() {
        return Ok(None);
    }
    let (id, bootstrap) = original(journal, selected)?
        .ok_or_else(|| Error::Blocked("enrollment requires the original bootstrap".into()))?;
    let plan = bootstrap
        .coordinator
        .as_ref()
        .ok_or_else(|| Error::Blocked("bootstrap has no Coordinator approval".into()))?;
    if Some(plan.creation_cycles()) != selected.config.policy.coordinator_cycles() {
        return Err(Error::Blocked(
            "Coordinator budget differs from bootstrap".into(),
        ));
    }
    let dir = journal.join(id);
    let receipt = fleet_plan::coordinator_receipt(&dir, plan)?
        .ok_or_else(|| Error::Blocked("Coordinator installation is pending".into()))?;
    let root = fleet_plan::root_receipt(&dir, &bootstrap)?
        .ok_or_else(|| Error::Blocked("Root installation is pending".into()))?;
    let subnet =
        crate::store_bootstrap::placement(&dir.join("store"), &bootstrap.store_plan(&root)?)?
            .ok_or_else(|| Error::Invalid("missing certified Root subnet".into()))?;
    if bootstrap
        .root
        .action
        .root_subnet()
        .is_some_and(|requested| requested != subnet.to_text())
    {
        return Err(Error::Blocked(
            "retained Root subnet differs from approval".into(),
        ));
    }
    Ok(Some(Enrollment {
        coordinator: receipt.canister,
        coordinator_module: receipt.module_hash,
        root: root.canister,
        root_module: root.module_hash,
        subnet: subnet.to_text(),
    }))
}

pub(crate) fn shard_pin(
    journal: &Path,
    fleet: &SelectedFleet,
    controller: &str,
) -> Result<Option<[u8; 32]>> {
    if !fleet.config.policy.has_attested_shards() {
        return Ok(None);
    }
    let (id, plan) = original(journal, fleet)?
        .ok_or_else(|| Error::Blocked("shard verifier requires the bootstrap role key".into()))?;
    let root = plan
        .root
        .deployment
        .as_ref()
        .and_then(|d| fleet.config.canisters.get(&d.canister))
        .and_then(|s| s.id.as_ref());
    let dir = journal.join(id);
    let receipt = fleet_plan::root_receipt(&dir, &plan)?
        .ok_or_else(|| Error::Blocked("missing bootstrap Root receipt".into()))?;
    if controller != plan.root.signer || root != Some(&receipt.canister) {
        return Err(Error::Blocked(
            "shard verifier requires the approved controller and bootstrap Root".into(),
        ));
    }
    fleet_plan::role_key::retained(&dir, &plan, &receipt).map(Some)
}

fn installed(dir: &Path, id: &str, fleet: &SelectedFleet) -> Result<SelectedFleet> {
    let plan = fleet_plan::load(dir, id)?;
    if plan.coordinator.as_deref().map(Plan::creation_cycles)
        != fleet.config.policy.coordinator_cycles()
    {
        return Err(Error::Blocked(
            "Coordinator selection differs from the original bootstrap approval".into(),
        ));
    }
    let mut bound = fleet.clone();
    let receipts = fleet_plan::installed_ids(dir, id, &plan)?;
    if let Some(name) = receipts
        .keys()
        .find(|name| !bound.config.canisters.contains_key(*name))
    {
        return Err(Error::Blocked(format!(
            "bootstrap slot {name} is missing from the declaration"
        )));
    }
    for (name, slot) in &mut bound.config.canisters {
        let retained = receipts.get(name);
        if slot.id.as_ref().is_some_and(|v| Some(v) != retained) {
            return Err(Error::Blocked(format!(
                "declared {name} principal differs from bootstrap {id}"
            )));
        }
        slot.id = retained.cloned();
    }
    Ok(bound)
}

/// Review only the permanent installation, reusing its retained digest on restart.
/// # Errors
/// Refuses conflicting identity, artifacts, configuration, or incomplete bindings.
pub fn bootstrap(
    journal: &Path,
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
) -> Result<FleetPlanning> {
    let mut unbound = fleet.clone();
    if fleet.config.canisters.values().any(|s| s.id.is_some()) {
        let held = Store::open(journal)?;
        let (id, _) = original(journal, fleet)?.ok_or_else(|| {
            Error::Blocked(
                "bootstrap requires a fresh fleet or its original installation journal".into(),
            )
        })?;
        installed(&held.operation(&id)?, &id, fleet)?;
        for slot in unbound.config.canisters.values_mut() {
            slot.id = None;
        }
    }
    match fleet_plan::plan_bootstrap(journal, config, &unbound, controller)? {
        review @ (FleetPlanning::Create { .. } | FleetPlanning::Unchanged { .. }) => Ok(review),
        _ => Err(Error::Blocked(
            "bootstrap already exists with different installation inputs; inspect fleet status"
                .into(),
        )),
    }
}

/// Apply only an original bootstrap approval for the selected fleet.
/// # Errors
/// Refuses another stage, fleet, or signer and preserves the original signed attempts.
pub async fn apply_bootstrap(
    journal: &Path,
    fleet: &SelectedFleet,
    id: &str,
    identity: &str,
    icp: &Path,
) -> Result<ApplyOutcome> {
    let held = Store::open(journal)?;
    let dir = held.operation(id)?;
    if !fleet_plan::exists(&dir)? {
        return Err(Error::Invalid(
            "digest does not identify a bootstrap approval".into(),
        ));
    }
    let plan = fleet_plan::load(&dir, id)?;
    if !plan.belongs(fleet) || crate::signing_principal(identity, icp)? != plan.root.signer {
        return Err(Error::Invalid(
            "bootstrap digest or signer does not match the selected fleet".into(),
        ));
    }
    if fleet_plan::cancelled(&dir, id)? {
        return Err(Error::Blocked("bootstrap was cancelled".into()));
    }
    if !marker(&dir.join("bootstrap-approved"), id)? {
        store::put(&dir.join("bootstrap-approved"), id.as_bytes())?;
    }
    fleet_plan::execute(&dir, id, identity, icp, false).await
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum PlacementTerms<T> {
    PlacementPools(T),
}

#[derive(Debug, Serialize, Deserialize)]
struct Placement {
    bootstrap: String,
    terms: PlacementTerms<crate::PlacementPlan>,
    steps: Vec<Plan>,
}

impl Placement {
    fn digest(&self) -> Result<String> {
        let mut bytes = b"canic:fleet-placement.v1\0".to_vec();
        bytes.extend(serde_json::to_vec(self).map_err(supplier)?);
        Ok(artifact::digest(&bytes))
    }
}

/// A retained, offline placement review.
#[derive(Serialize)]
pub struct PlacementReview {
    /// Digest accepted by placement apply.
    pub operation: String,
    /// Bound grants including budgets, manifests, targets and policy deadlines.
    pub terms: FleetPlanning,
    /// Exclusive deadline for signing new setup effects.
    pub expires_at_ns: u64,
    /// All ordered publication and direct-call approvals.
    pub steps: Vec<Plan>,
    /// Every step has a successful retained result.
    pub complete: bool,
    /// The operator has initiated this exact approval.
    pub started: bool,
}

fn marker(path: &Path, id: &str) -> Result<bool> {
    if !path.try_exists().map_err(supplier)? {
        return Ok(false);
    }
    if store::read(path, 64)? != id.as_bytes() {
        return Err(Error::Blocked(
            "deployment marker differs from its approval".into(),
        ));
    }
    Ok(true)
}

fn read_placement(dir: &Path, parent: &str) -> Result<(Placement, String)> {
    let record: Placement =
        serde_cbor::from_slice(&store::read(&dir.join("review.cbor"), store::MAX_RECORD)?)
            .map_err(supplier)?;
    let digest = record.digest()?;
    if record.bootstrap != parent || !marker(&dir.join("digest"), &digest)? {
        return Err(Error::Blocked(
            "placement approval binding is invalid".into(),
        ));
    }
    Ok((record, digest))
}

fn report(journal: &Path, dir: &Path, parent: &str) -> Result<PlacementReview> {
    let (record, id) = read_placement(dir, parent)?;
    let complete = marker(&dir.join("complete"), &id)?;
    if complete {
        for step in &record.steps {
            let op = step.digest()?;
            let location = journal.join(&op);
            let (_, bytes) = plan::load(&location, &op)?;
            if let Some(call) = step.application_call() {
                let reply = application::receipt(&location, step, &bytes)?
                    .ok_or_else(|| Error::Blocked(format!("missing placement reply for {op}")))?;
                steps::check_reply(&call.method, &reply.bytes)?;
            } else {
                let manifest = crate::publication::manifest(step, &bytes)?;
                if crate::publication::receipt(&location, step, &op, &manifest)?.is_none() {
                    return Err(Error::Blocked(format!(
                        "missing publication receipt for {op}"
                    )));
                }
            }
        }
    }
    let PlacementTerms::PlacementPools(terms) = record.terms;
    Ok(PlacementReview {
        complete,
        started: marker(&dir.join("approved"), &id)?,
        expires_at_ns: record
            .steps
            .first()
            .ok_or_else(|| Error::Invalid("empty placement approval".into()))?
            .expires_at_ns,
        operation: id,
        terms: FleetPlanning::PlacementPools(terms),
        steps: record.steps,
    })
}

/// Review exact publications, routes and grants after permanent installation.
/// Subsequent reviews return the original immutable inputs.
/// # Errors
/// Requires installation receipts, an authenticated controller and valid deadlines.
pub fn placement(
    journal: &Path,
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
) -> Result<Option<PlacementReview>> {
    let held = Store::open(journal)?;
    let (parent, bootstrap) = original(journal, fleet)?.ok_or_else(|| {
        Error::Blocked(
            "placement requires a completed bootstrap; run fleet bootstrap review".into(),
        )
    })?;
    if controller != bootstrap.root.signer {
        return Err(Error::Blocked(
            "placement requires the bootstrap controller".into(),
        ));
    }
    let base = held.operation(&parent)?;
    let bound = installed(&base, &parent, fleet)?;
    let dir = base.join("placement");
    let approval = base.join("placement-approved");
    if dir.try_exists().map_err(supplier)? {
        let review = report(journal, &dir, &parent)?;
        marker(&approval, &review.operation)?;
        return Ok(Some(review));
    }
    if approval.try_exists().map_err(supplier)? {
        return Err(Error::Blocked(
            "approved placement review is missing; restore its original journal".into(),
        ));
    }
    if bound.config.policy.coordinator.is_none()
        && bound.config.policy.dynamic_components().is_empty()
        && bound.config.standby_pool.is_none()
    {
        return Ok(None);
    }
    let root = bootstrap
        .root
        .deployment
        .as_ref()
        .ok_or_else(|| Error::Invalid("missing bootstrap Root slot".into()))?;
    for (slot, artifact) in [
        (root, &bootstrap.root.artifact),
        (&bootstrap.store.deployment, &bootstrap.store.artifact),
    ] {
        if crate::inspect(&bound.wasm_path(config, &slot.canister, None)?)? != *artifact {
            return Err(Error::Blocked(format!(
                "{} Wasm differs from bootstrap {parent}",
                slot.canister
            )));
        }
    }
    let mut artifacts = std::collections::BTreeMap::new();
    let mut preview = crate::config::sharding::placement_plan(
        config,
        &bound,
        controller,
        shard_pin(journal, &bound, controller)?,
        |name, bytes| {
            artifacts.insert(name.to_owned(), bytes);
        },
    )?;
    preview.enrollment = enrollment(journal, &bound)?;
    let deadlines = crate::config::sharding::placement_deadlines(&bound.config.policy)?;
    let now = crate::now()?;
    let expires = deadlines
        .values()
        .copied()
        .chain(bound.config.standby_pool.iter().map(|p| p.expires_at_ns))
        .fold(now + 3_600_000_000_000, u64::min);
    let parent_dir = crate::output_publication::prepare(&base, 0o700)?;
    let (name, staged) = crate::staging_directory::allocate(&parent_dir, ".placement")?;
    let mut plans = Vec::new();
    for (mut plan, bytes) in steps::prepare(config, &bound, controller, &preview, artifacts)? {
        plan.created_at_ns = now;
        plan.expires_at_ns = expires;
        let digest = plan.digest()?;
        store::put_in(&staged, OsStr::new(&digest), &bytes)?;
        plans.push(plan);
    }
    let record = Placement {
        bootstrap: parent.clone(),
        terms: PlacementTerms::PlacementPools(preview),
        steps: plans,
    };
    store::put_in(
        &staged,
        OsStr::new("review.cbor"),
        &serde_cbor::to_vec(&record).map_err(supplier)?,
    )?;
    store::put_in(&staged, OsStr::new("digest"), record.digest()?.as_bytes())?;
    parent_dir
        .publish_directory(&name, &staged, OsStr::new("placement"))
        .map_err(supplier)?;
    report(journal, &dir, &parent).map(Some)
}

/// Apply the retained placement inputs in order under the fleet journal lock.
/// # Errors
/// Refuses stale or conflicting authority and stops at the first unresolved effect.
pub async fn apply_placement(
    journal: &Path,
    fleet: &SelectedFleet,
    id: &str,
    identity: &str,
    icp: &Path,
) -> Result<()> {
    let held = Store::open(journal)?;
    let (parent, bootstrap) = original(journal, fleet)?
        .ok_or_else(|| Error::Blocked("missing bootstrap journal".into()))?;
    let base = held.operation(&parent)?;
    let dir = base.join("placement");
    let (record, digest) = read_placement(&dir, &parent)?;
    if id != digest || bootstrap.root.signer != crate::signing_principal(identity, icp)? {
        return Err(Error::Invalid(
            "placement digest or signer differs from the review".into(),
        ));
    }
    let bound = installed(&base, &parent, fleet)?;
    if !marker(&base.join("placement-approved"), id)? {
        store::put(&base.join("placement-approved"), id.as_bytes())?;
    }
    if !marker(&dir.join("approved"), id)? {
        store::put(&dir.join("approved"), id.as_bytes())?;
    }
    let PlacementTerms::PlacementPools(terms) = &record.terms;
    for step in record.steps {
        let operation = step.digest()?;
        let payload = store::read(&dir.join(&operation), store::MAX_RECORD)?;
        if artifact::digest(&payload) != step.artifact.sha256
            || payload.len() != step.artifact.bytes
        {
            return Err(Error::Blocked(
                "placement input differs from its reviewed bytes".into(),
            ));
        }
        let location = held.operation(&operation)?;
        let prepared = dir.join(format!("prepared-{operation}"));
        if marker(&prepared, &operation)? {
            plan::load(&location, &operation)?;
        } else {
            let (actual, _) = steps::retain(&held, step.clone(), &payload)?;
            if actual != operation {
                return Err(Error::Blocked(format!(
                    "step already has a different retained approval {actual}"
                )));
            }
            store::put(&prepared, operation.as_bytes())?;
        }
        if let Some(call) = step.application_call()
            && !matches!(
                call.method.as_str(),
                "prepare_root_enrollment" | "enroll_fleet_root"
            )
            && !location
                .join("call/signed.json")
                .try_exists()
                .map_err(supplier)?
        {
            let root = bootstrap
                .root
                .deployment
                .as_ref()
                .ok_or_else(|| Error::Invalid("missing bootstrap Root slot".into()))?;
            let slot = step
                .deployment
                .as_ref()
                .ok_or_else(|| Error::Invalid("missing placement target".into()))?;
            let principal = |name: &str| {
                bound
                    .config
                    .canisters
                    .get(name)
                    .and_then(|s| s.id.as_deref())
                    .ok_or_else(|| Error::Blocked(format!("missing bootstrap receipt for {name}")))
            };
            if principal(&slot.canister)? != call.canister {
                return Err(Error::Blocked(
                    "placement target differs from bootstrap".into(),
                ));
            }
            let (owner, module) = if slot == root {
                (bootstrap.root.signer.as_str(), &bootstrap.root.artifact)
            } else {
                let child = bootstrap
                    .children
                    .iter()
                    .find(|c| c.deployment == *slot)
                    .ok_or_else(|| Error::Invalid("unknown placement target".into()))?;
                (principal(&root.canister)?, &child.artifact)
            };
            let client = step.network.client()?;
            let target = crate::network::principal(&call.canister)?;
            operation::controllers(&client, target, owner).await?;
            if operation::module(&client, target).await? != module.sha256 {
                return Err(Error::Blocked(format!(
                    "placement target {} differs from its installed module",
                    slot.canister
                )));
            }
        }
        steps::apply(
            journal,
            &location,
            &operation,
            &step,
            terms.enrollment.as_ref(),
            identity,
            icp,
        )
        .await?;
    }
    if !marker(&dir.join("complete"), id)? {
        store::put(&dir.join("complete"), id.as_bytes())?;
    }
    Ok(())
}

/// Whether the operator has already requested this exact bootstrap.
/// # Errors
/// Refuses invalid journal evidence.
pub fn bootstrap_started(journal: &Path, id: &str) -> Result<bool> {
    marker(
        &Store::open(journal)?
            .operation(id)?
            .join("bootstrap-approved"),
        id,
    )
}

/// Read-only stage progress from this fleet's original installation journal.
#[derive(Debug, Serialize)]
pub struct StageStatus {
    /// Historical bootstrap progress.
    pub bootstrap: &'static str,
    /// Historical placement progress.
    pub placement: &'static str,
}

pub(crate) fn stage_status(journal: &Path, fleet: &SelectedFleet) -> Result<Option<StageStatus>> {
    let configured = fleet.config.policy.coordinator.is_some()
        || !fleet.config.policy.dynamic_components().is_empty()
        || fleet.config.standby_pool.is_some();
    let Some((id, plan)) = original(journal, fleet)? else {
        return Ok(Some(StageStatus {
            bootstrap: if fleet.config.canisters.values().any(|s| s.id.is_some()) {
                "no retained installation"
            } else {
                "awaiting review"
            },
            placement: if configured {
                "awaiting bootstrap"
            } else {
                "not configured"
            },
        }));
    };
    let base = journal.join(&id);
    let coordinator_complete = match &plan.coordinator {
        Some(c) => fleet_plan::coordinator_receipt(&base, c)?.is_some(),
        None => true,
    };
    let complete = coordinator_complete
        && fleet_plan::bootstrap_receipts(&base, &plan)?
            .values()
            .all(Option::is_some);
    let approved = marker(&base.join("bootstrap-approved"), &id)?;
    let placement_dir = base.join("placement");
    let has_placement = placement_dir.try_exists().map_err(supplier)?;
    if !has_placement
        && base
            .join("placement-approved")
            .try_exists()
            .map_err(supplier)?
    {
        return Err(Error::Blocked(
            "approved placement review is missing; restore its original journal".into(),
        ));
    }
    if complete
        && !approved
        && !has_placement
        && matches!(fleet.config.network, crate::Network::Local { .. })
    {
        return Ok(None);
    }
    let placement = if has_placement {
        let r = report(journal, &placement_dir, &id)?;
        if r.complete {
            "complete"
        } else if r.started {
            "in progress"
        } else {
            "awaiting approval"
        }
    } else if !configured {
        "not configured"
    } else if !complete {
        "awaiting bootstrap"
    } else {
        "awaiting review"
    };
    Ok(Some(StageStatus {
        bootstrap: if complete {
            "complete"
        } else if approved
            || base
                .join("root/create/signed.json")
                .try_exists()
                .map_err(supplier)?
        {
            "in progress"
        } else {
            "awaiting approval"
        },
        placement,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_record_keeps_its_original_digest_input_and_action_tag() {
        let terms = r#"{"action":"placement_pools","routes":{},"app":"app","fleet":"fleet","network":{"kind":"Mainnet"},"controller":"owner"}"#;
        let original = format!(r#"{{"bootstrap":"original","terms":{terms},"steps":[]}}"#);
        let record: Placement = serde_json::from_str(&original).unwrap();
        assert_eq!(serde_json::to_string(&record).unwrap(), original);
        let expected =
            artifact::digest(&[b"canic:fleet-placement.v1\0", original.as_bytes()].concat());
        let reopened: Placement =
            serde_cbor::from_slice(&serde_cbor::to_vec(&record).unwrap()).unwrap();
        assert_eq!(reopened.digest().unwrap(), expected);
        let PlacementTerms::PlacementPools(plan) = reopened.terms;
        assert_eq!(
            serde_json::to_string(&FleetPlanning::PlacementPools(plan)).unwrap(),
            terms
        );
        assert!(
            serde_json::from_str::<Placement>(&original.replace("placement_pools", "unchanged"))
                .is_err()
        );
    }
}
