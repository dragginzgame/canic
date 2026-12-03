//! Operator-reviewed stages for one managed fleet installation.
pub(crate) mod steps;
pub(crate) mod subnet;
pub use subnet::{SubnetDeployment, SubnetStatus};

use crate::{
    ApplyOutcome, Error, FleetPlan, FleetPlanning, Plan, Result, SelectedFleet, application,
    artifact, fleet_plan, operation, plan,
    store::{self, Store},
    supplier,
};
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, path::Path};

fn original(journal: &Path, fleet: &SelectedFleet) -> Result<Option<(String, FleetPlan)>> {
    let selected = original_for(journal, &fleet.app, &fleet.fleet, &fleet.config.network)?;
    if let Some((id, plan)) = &selected {
        fleet_plan::verify_artifacts(&journal.join(id), id, plan)?;
    }
    Ok(selected)
}
fn original_for(
    journal: &Path,
    app: &str,
    fleet: &str,
    network: &crate::Network,
) -> Result<Option<(String, FleetPlan)>> {
    let (ids, issues) = crate::fleet::operation_ids(journal, true)?;
    if !issues.is_empty() {
        return Err(Error::Blocked(issues.join(", ")));
    }
    let mut retained = None;
    for id in ids {
        let dir = journal.join(&id);
        if fleet_plan::exists(&dir)? {
            let value = fleet_plan::load_header(&dir, &id)?;
            if value.root.network == *network
                && value
                    .root
                    .deployment
                    .as_ref()
                    .is_some_and(|n| n.app == app && n.fleet == fleet)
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

fn enrollment(dir: &Path, bootstrap: &FleetPlan) -> Result<Option<Enrollment>> {
    let Some(plan) = &bootstrap.coordinator else {
        return Ok(None);
    };
    let receipt = fleet_plan::coordinator_receipt(dir, plan)?
        .ok_or_else(|| Error::Blocked("Coordinator installation is pending".into()))?;
    root_enrollment(dir, bootstrap, receipt.canister, receipt.module_hash).map(Some)
}

fn root_enrollment(
    dir: &Path,
    bootstrap: &FleetPlan,
    coordinator: String,
    coordinator_module: String,
) -> Result<Enrollment> {
    let root = fleet_plan::root_receipt(dir, bootstrap)?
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
    Ok(Enrollment {
        coordinator,
        coordinator_module,
        root: root.canister,
        root_module: root.module_hash,
        subnet: subnet.to_text(),
    })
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

fn installed(
    dir: &Path,
    id: &str,
    plan: &FleetPlan,
    fleet: &SelectedFleet,
) -> Result<SelectedFleet> {
    let mut bound = fleet.clone();
    let receipts = fleet_plan::installed_ids(dir, id, plan)?;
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
    {
        let held = Store::open(journal)?;
        if let Some((id, plan)) = original(journal, fleet)? {
            if plan.root.signer != controller || plan.fleet_origin.is_some() {
                return Err(Error::Blocked(
                    "resume requires the original fleet and operator".into(),
                ));
            }
            let root_slot = fleet.config.infrastructure_slot("root")?;
            if plan.coordinator.is_some() != fleet.config.policy.coordinator.is_some()
                || plan.root.action.root_subnet()
                    != fleet.config.canisters[root_slot].subnet.as_deref()
            {
                return Err(Error::Blocked(format!(
                    "Coordinator selection or Root subnet differs from bootstrap {id}"
                )));
            }
            let dir = held.operation(&id)?;
            let receipts = fleet_plan::bootstrap_receipts(&dir, &plan)?;
            for (slot, declaration) in &fleet.config.canisters {
                if let Some(target) = &declaration.id
                    && receipts
                        .get(slot)
                        .and_then(Option::as_ref)
                        .map(|r| &r.canister)
                        != Some(target)
                {
                    return Err(Error::Blocked(format!(
                        "declared {slot} principal differs from bootstrap {id}"
                    )));
                }
            }
            let complete = receipts.values().all(Option::is_some)
                && match &plan.coordinator {
                    Some(c) => fleet_plan::coordinator_receipt(&dir, c)?.is_some(),
                    None => true,
                };
            return Ok(if complete {
                FleetPlanning::Unchanged { operation: id }
            } else {
                FleetPlanning::Create {
                    operation: id,
                    fleet_plan: Box::new(plan),
                }
            });
        }
    }
    if fleet
        .config
        .canisters
        .values()
        .any(|slot| slot.id.is_some())
    {
        return Err(Error::Blocked(
            "bootstrap requires a fresh fleet or its original installation journal".into(),
        ));
    }
    match fleet_plan::plan_bootstrap(journal, config, fleet, controller)? {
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
    /// The unused review lacks enough time to sign and can be explicitly discarded.
    pub needs_new_review: bool,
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

fn verify_completed_steps(journal: &Path, steps: &[Plan]) -> Result<()> {
    for step in steps {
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
    Ok(())
}

fn report(journal: &Path, dir: &Path, parent: &str) -> Result<PlacementReview> {
    let (record, id) = read_placement(dir, parent)?;
    let complete = marker(&dir.join("complete"), &id)?;
    if complete {
        verify_completed_steps(journal, &record.steps)?;
    }
    let needs_new_review = !complete && unused_signing_window_elapsed(journal, dir, &record)?;
    let PlacementTerms::PlacementPools(terms) = record.terms;
    Ok(PlacementReview {
        needs_new_review,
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

impl crate::PlacementPlan {
    pub(crate) fn local_window_deadline(&self) -> Option<u64> {
        self.shards
            .first()
            .map(|g| g.approval.expires_at_ns)
            .or_else(|| self.instances.as_ref().map(|g| g.approval.expires_at_ns))
    }
    fn expired_growth(&self, now: u64) -> Vec<String> {
        self.shards
            .iter()
            .map(|g| (g.approval.pool.as_str(), g.approval.expires_at_ns))
            .chain(
                self.instances
                    .iter()
                    .map(|g| (g.approval.component.as_str(), g.approval.expires_at_ns)),
            )
            .chain(
                self.workers
                    .iter()
                    .map(|g| (g.approval.component.as_str(), g.approval.expires_at_ns)),
            )
            .chain(
                self.standby
                    .iter()
                    .map(|g| ("standby", g.approval.expires_at_ns)),
            )
            .chain(
                self.pool_auth
                    .iter()
                    .map(|(name, grant)| (name.as_str(), grant.terms.expires_at_ns)),
            )
            .filter(|(_, deadline)| *deadline <= now)
            .map(|(name, _)| name.to_owned())
            .collect()
    }
}

pub(crate) fn retained_local_window(
    journal: &Path,
    app: &str,
    fleet: &str,
    network: &crate::Network,
) -> Result<Option<u64>> {
    let Some((id, _)) = original_for(journal, app, fleet, network)? else {
        return Ok(None);
    };
    let dir = journal.join(&id).join("placement");
    if !dir.try_exists().map_err(supplier)? {
        return Ok(None);
    }
    let (record, _) = read_placement(&dir, &id)?;
    let PlacementTerms::PlacementPools(terms) = record.terms;
    Ok(terms.local_window_deadline())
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
    placement_review(journal, config, fleet, controller, None)
}

// The old JSON record wrote Wire byte strings as arrays. Restore their byte-string
// representation at the three grant fields that own bounded install arguments.
fn read_legacy_terms(path: &Path) -> Result<PlacementTerms<crate::PlacementPlan>> {
    use serde_cbor::Value;

    fn restore_bytes(value: &mut Value) -> Result<()> {
        match value {
            Value::Map(fields) => {
                for (key, field) in fields {
                    if matches!(key, Value::Text(name) if matches!(name.as_str(), "arguments" | "application" | "receiver"))
                        && matches!(field, Value::Array(_))
                    {
                        let bytes =
                            serde_cbor::value::from_value(std::mem::replace(field, Value::Null))
                                .map_err(supplier)?;
                        *field = Value::Bytes(bytes);
                    } else {
                        restore_bytes(field)?;
                    }
                }
            }
            Value::Array(values) => {
                for item in values {
                    restore_bytes(item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let original: serde_json::Value = store::json(path)?;
    let mut value = serde_cbor::value::to_value(&original).map_err(supplier)?;
    restore_bytes(&mut value)?;
    let terms = serde_cbor::value::from_value(value).map_err(supplier)?;
    if serde_json::to_value(&terms).map_err(supplier)? != original {
        return Err(Error::Blocked(
            "historical local placement terms differ after decoding".into(),
        ));
    }
    Ok(terms)
}

// Older local starts retained the terms and individual operations before the shared stage existed.
fn legacy_placement(
    local: &Path,
    journal: &Path,
) -> Result<Option<(PlacementTerms<crate::PlacementPlan>, Vec<Plan>)>> {
    let path = local.join("pool-approvals.json");
    let bound = path.try_exists().map_err(supplier)?;
    let (ids, issues) = crate::fleet::operation_ids(journal, false)?;
    if !issues.is_empty() {
        return Err(Error::Blocked(issues.join(", ")));
    }
    let mut prior = Vec::new();
    for id in ids {
        let path = journal.join(&id);
        if fleet_plan::exists(&path)? {
            continue;
        }
        let plan = plan::load_header(&path, &id)?;
        if plan
            .application_call()
            .is_some_and(|c| c.command.first().is_some_and(|s| s == "fleet-start"))
            || bound && plan.publication().is_some()
        {
            prior.push(plan);
        }
    }
    if bound {
        return Ok(Some((read_legacy_terms(&path)?, prior)));
    }
    let connection = local.join("connection.json");
    if !prior.is_empty()
        || connection.try_exists().map_err(supplier)?
            && store::json::<serde_json::Value>(&connection)?
                .get("placement_approvals")
                .and_then(|v| v.as_array())
                .is_some_and(|v| !v.is_empty())
    {
        return Err(Error::Blocked(
            "restore the original local pool-approvals.json".into(),
        ));
    }
    Ok(None)
}

fn placement_review(
    journal: &Path,
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
    coordinator: Option<&Enrollment>,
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
    let bound = installed(&base, &parent, &bootstrap, fleet)?;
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
    let local = crate::local_fleet::directory(config, &fleet.app, &fleet.fleet);
    let legacy = if bootstrap.fleet_origin.is_none()
        && matches!(fleet.config.network, crate::Network::Local { .. })
        && local.try_exists().map_err(supplier)?
    {
        legacy_placement(&local, journal)?
    } else {
        None
    };
    if coordinator.is_none()
        && bootstrap.coordinator.is_none()
        && bound.config.policy.dynamic_components().is_empty()
        && bound.config.standby_pool.is_none()
    {
        if legacy.is_some() {
            return Err(Error::Blocked(
                "restore the original local placement declaration".into(),
            ));
        }
        return Ok(None);
    }
    let mut bound = bound;
    bound.config.policy.begin_review_window(crate::now()?)?;
    bootstrap.bind_retained_modules(&base, &mut bound)?;
    let mut artifacts = std::collections::BTreeMap::new();
    let now = crate::now()?;
    // An expired legacy grant can only be imported from a fully completed set of original steps.
    let historical = legacy
        .as_ref()
        .filter(|(PlacementTerms::PlacementPools(terms), _)| !terms.expired_growth(now).is_empty());
    let mut preview = if let Some((PlacementTerms::PlacementPools(terms), _)) = historical {
        if terms.app != fleet.app
            || terms.fleet != fleet.fleet
            || terms.network != fleet.config.network
            || terms.controller != controller
        {
            return Err(Error::Blocked(
                "historical local placement belongs to a different fleet or operator".into(),
            ));
        }
        terms.clone()
    } else {
        crate::config::sharding::placement_plan(
            config,
            &bound,
            controller,
            shard_pin(journal, &bound, controller)?,
            |name, bytes| {
                artifacts.insert(name.to_owned(), bytes);
            },
        )?
    };
    preview.enrollment = if let Some(owner) = coordinator {
        Some(root_enrollment(
            &base,
            &bootstrap,
            owner.coordinator.clone(),
            owner.coordinator_module.clone(),
        )?)
    } else {
        enrollment(&base, &bootstrap)?
    };
    if let Some((PlacementTerms::PlacementPools(terms), _)) = &legacy
        && terms != &preview
    {
        return Err(Error::Blocked(
            "placement differs from the retained local approvals".into(),
        ));
    }
    let mut expires = now + 3_600_000_000_000;
    if historical.is_none() {
        for grant in bound.config.policy.pool_auth.values() {
            expires = expires.min(grant.expires_at_ns);
        }
        for deadline in crate::config::sharding::placement_deadlines(&bound.config.policy)?.values()
        {
            expires = expires.min(*deadline);
        }
        if let Some(policy) = &bound.config.standby_pool {
            expires = expires.min(crate::config::sharding::check_deadline(
                "standby_pool",
                Some(policy.expires_at_ns),
                now,
            )?);
        }
    }
    let parent_dir = crate::output_publication::prepare(&base, 0o700)?;
    let (name, staged) = crate::staging_directory::allocate(&parent_dir, ".placement")?;
    let mut plans = Vec::new();
    let steps = steps::prepare(config, &bound, controller, &preview, |name, manifest| {
        if let Some((_, prior)) = historical {
            let hash = crate::hex(&manifest.hash);
            let old = prior
                .iter()
                .find(|p| {
                    p.signer == controller
                        && p.network == bound.config.network
                        && p.artifact.sha256 == hash
                        && p.publication()
                            .is_some_and(|v| v.release == manifest.release)
                })
                .ok_or_else(|| Error::Blocked(format!("missing original publication of {name}")))?;
            return plan::load_payload(&held.operation(&old.digest()?)?, old);
        }
        artifacts
            .remove(name)
            .ok_or_else(|| Error::Invalid(format!("missing inspected Wasm for {name}")))
    })?;
    for (mut plan, bytes) in steps {
        plan.created_at_ns = now;
        plan.expires_at_ns = expires;
        if let Some((_, prior)) = &legacy
            && let Some(original) = prior.iter().find(|old| plan::same_authority(old, &plan))
        {
            plan = original.clone();
        } else if historical.is_some() {
            return Err(Error::Blocked(
                "expired local placement lacks an original step".into(),
            ));
        }
        let digest = plan.digest()?;
        store::put_in(&staged, OsStr::new(&digest), &bytes)?;
        plans.push(plan);
    }
    let record = Placement {
        bootstrap: parent.clone(),
        terms: PlacementTerms::PlacementPools(preview),
        steps: plans,
    };
    if base
        .join(format!("discarded-placement-{}", record.digest()?))
        .try_exists()
        .map_err(supplier)?
    {
        return Err(Error::Blocked(
            "placement digest was discarded; review again".into(),
        ));
    }
    if historical.is_some() {
        verify_completed_steps(journal, &record.steps)?;
        let digest = record.digest()?;
        for marker in ["approved", "complete"] {
            store::put_in(&staged, OsStr::new(marker), digest.as_bytes())?;
        }
    }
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

fn placement_prepared(journal: &Path, dir: &Path, record: &Placement) -> Result<bool> {
    for step in &record.steps {
        let op = step.digest()?;
        if journal.join(&op).try_exists().map_err(supplier)?
            || marker(&dir.join(format!("prepared-{op}")), &op)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn unused_signing_window_elapsed(journal: &Path, dir: &Path, record: &Placement) -> Result<bool> {
    let floor = crate::now()? + crate::signed::SIGNING_WINDOW_NS;
    Ok(record.steps.iter().any(|s| s.expires_at_ns <= floor)
        && !placement_prepared(journal, dir, record)?)
}

/// Retire an unused review under the same journal lock used for approval and dispatch.
/// # Errors
/// Refuses a different fleet, operator, digest or any evidence of effect preparation.
pub fn discard_placement(
    journal: &Path,
    fleet: &SelectedFleet,
    id: &str,
    controller: &str,
) -> Result<()> {
    crate::decode_hash(id)?;
    let held = Store::open(journal)?;
    let (parent, bootstrap) = original(journal, fleet)?
        .ok_or_else(|| Error::Blocked("missing bootstrap journal".into()))?;
    if bootstrap.root.signer != controller {
        return Err(Error::Blocked(
            "placement requires the bootstrap controller".into(),
        ));
    }
    let base = held.operation(&parent)?;
    let retired = format!("discarded-placement-{id}");
    if base.join(&retired).try_exists().map_err(supplier)? {
        let (_, prior) = read_placement(&base.join(&retired), &parent)?;
        if prior == id {
            return Ok(());
        }
        return Err(Error::Blocked("discarded placement digest mismatch".into()));
    }
    let dir = base.join("placement");
    let (record, digest) = read_placement(&dir, &parent)?;
    if digest != id {
        return Err(Error::Invalid(
            "digest does not identify the current placement review".into(),
        ));
    }
    marker(&dir.join("approved"), id)?;
    if marker(&dir.join("complete"), id)? || placement_prepared(journal, &dir, &record)? {
        return Err(Error::Blocked(
            "placement effects are already prepared; resume the original approval".into(),
        ));
    }
    let approval = base.join("placement-approved");
    if marker(&approval, id)? {
        // No step was prepared. A crash before the rename leaves the same review in place.
        std::fs::remove_file(approval).map_err(supplier)?;
    }
    let directory = crate::output_publication::prepare(&base, 0o700)?;
    let review = crate::output_publication::prepare(&dir, 0o700)?;
    directory
        .publish_directory(OsStr::new("placement"), &review, OsStr::new(&retired))
        .map_err(supplier)?;
    Ok(())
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
    if unused_signing_window_elapsed(journal, &dir, &record)? {
        return Err(Error::Blocked(format!(
            "placement {id} has too little time to sign; use fleet placement discard, then review again"
        )));
    }
    let bound = installed(&base, &parent, &bootstrap, fleet)?;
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
    /// Infrastructure additions recorded in this installation journal.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subnets: Vec<SubnetStatus>,
    /// Components whose retained growth grant has expired.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub expired_growth: Vec<String>,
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
            subnets: Vec::new(),
            expired_growth: Vec::new(),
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
    let subnets = if plan.coordinator.is_some() {
        subnet::additions(&base, &id)?
    } else {
        Vec::new()
    };
    if complete
        && subnets.is_empty()
        && !approved
        && !has_placement
        && matches!(fleet.config.network, crate::Network::Local { .. })
    {
        return Ok(None);
    }
    let mut expired_growth = Vec::new();
    let placement = if has_placement {
        let r = report(journal, &placement_dir, &id)?;
        if r.complete {
            if let FleetPlanning::PlacementPools(terms) = r.terms {
                expired_growth = terms.expired_growth(crate::now()?);
            }
            "complete"
        } else if r.needs_new_review {
            "unused review needs replacement"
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
        subnets,
        expired_growth,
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
    fn historical_json_reopens_the_exact_bounded_install_bytes() {
        let temp = crate::tests::temp_workspace();
        let path = temp.path().join("pool-approvals.json");
        let release = ic_wasm_store_protocol::Release {
            name: "project".into(),
            version: "1".into(),
        };
        let manifest = crate::publication::release_manifest(release, b"wasm");
        let mut record = serde_json::json!({
            "action": "placement_pools", "app": "app", "fleet": "fleet",
            "network": {"kind": "Mainnet"}, "controller": "owner", "routes": {},
            "instances": {"request": [1,2], "approval": {
                "root": "root", "hub": "hub", "component": "project",
                "max_instances": 2, "creation_budget": 123, "expires_at_ns": u64::MAX,
                "reference": {"upgrade_hooks": false, "store": "store", "manifest": manifest},
                "arguments": [0, 128, 255]
            }}
        });
        store::put_json(&path, &record).unwrap();
        let reopened = read_legacy_terms(&path).unwrap();
        assert_eq!(serde_json::to_value(reopened).unwrap(), record);
        record["instances"]["approval"]["arguments"] = serde_json::json!([256]);
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(read_legacy_terms(&path).is_err());
    }

    #[test]
    fn stale_review_can_only_be_replaced_before_its_first_step_is_prepared() {
        let temp = crate::tests::temp_workspace();
        let journal = temp.path();
        let dir = journal.join("placement");
        std::fs::create_dir(&dir).unwrap();
        let wasm = journal.join("test.wasm");
        std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
        let (step, _) = plan::prepare(&wasm, crate::tests::input(), None, None, 1).unwrap();
        let op = step.digest().unwrap();
        let record = Placement {
            bootstrap: "original".into(),
            terms: serde_json::from_str(r#"{"action":"placement_pools","routes":{},"app":"app","fleet":"fleet","network":{"kind":"Mainnet"},"controller":"owner"}"#).unwrap(),
            steps: vec![step],
        };
        assert!(unused_signing_window_elapsed(journal, &dir, &record).unwrap());
        let marker = dir.join(format!("prepared-{op}"));
        store::put(&marker, op.as_bytes()).unwrap();
        assert!(!unused_signing_window_elapsed(journal, &dir, &record).unwrap());
        std::fs::remove_file(marker).unwrap();
        std::fs::create_dir(journal.join(op)).unwrap();
        assert!(!unused_signing_window_elapsed(journal, &dir, &record).unwrap());
    }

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
