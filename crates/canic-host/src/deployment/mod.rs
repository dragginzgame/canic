//! Operator-reviewed stages for one managed fleet installation.
pub mod role_membership;
pub mod routing;
pub(crate) mod steps;
pub(crate) mod subnet;
pub use subnet::{SubnetDeployment, SubnetStatus, installed_instance};

use crate::{
    ApplyOutcome, Error, FleetPlan, FleetPlanning, Plan, Result, SelectedFleet, application,
    artifact, fleet_plan, operation, plan,
    store::{self, Store},
    supplier,
};
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, path::Path};

fn bootstrap_complete(
    dir: &Path,
    plan: &FleetPlan,
    receipts: &std::collections::BTreeMap<String, Option<crate::Receipt>>,
) -> Result<bool> {
    let coordinator = match &plan.coordinator {
        Some(c) => fleet_plan::coordinator_receipt(dir, c)?.is_some(),
        None => true,
    };
    Ok(coordinator && receipts.values().all(Option::is_some))
}

fn original(journal: &Path, fleet: &SelectedFleet) -> Result<Option<(String, FleetPlan)>> {
    let selected = original_for(
        journal,
        &fleet.app,
        &fleet.fleet,
        Some(&fleet.config.network),
    )?;
    if let Some((id, plan)) = &selected {
        fleet_plan::verify_artifacts(&journal.join(id), id, plan)?;
    }
    Ok(selected)
}
pub(crate) fn original_for(
    journal: &Path,
    app: &str,
    fleet: &str,
    network: Option<&crate::Network>,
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
            if network.map_or_else(
                || matches!(value.root.network, crate::Network::Local { .. }),
                |n| &value.root.network == n,
            ) && value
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

fn retained_shard_pin(
    dir: &Path,
    plan: &FleetPlan,
    fleet: &SelectedFleet,
    controller: &str,
) -> Result<[u8; 32]> {
    let root = plan
        .root
        .deployment
        .as_ref()
        .and_then(|d| fleet.config.canisters.get(&d.canister))
        .and_then(|s| s.id.as_ref());
    let receipt = fleet_plan::root_receipt(dir, plan)?
        .ok_or_else(|| Error::Blocked("missing bootstrap Root receipt".into()))?;
    if controller != plan.root.signer || root != Some(&receipt.canister) {
        return Err(Error::Blocked(
            "shard verifier requires the approved controller and bootstrap Root".into(),
        ));
    }
    fleet_plan::role_key::retained(dir, plan, &receipt)
}

fn installed(
    dir: &Path,
    id: &str,
    plan: &FleetPlan,
    fleet: &SelectedFleet,
) -> Result<SelectedFleet> {
    let receipts = fleet_plan::bootstrap_receipts(dir, plan)?;
    if let Some((slot, _)) = receipts.iter().find(|(_, receipt)| receipt.is_none()) {
        return Err(Error::Blocked(format!(
            "bootstrap {id} needs installation receipts for {slot}; resume bootstrap apply"
        )));
    }
    bind_receipts(fleet.clone(), id, &receipts)
}

fn bind_receipts(
    mut bound: SelectedFleet,
    id: &str,
    receipts: &std::collections::BTreeMap<String, Option<crate::Receipt>>,
) -> Result<SelectedFleet> {
    if let Some(name) = receipts
        .keys()
        .find(|name| !bound.config.canisters.contains_key(*name))
    {
        return Err(Error::Blocked(format!(
            "bootstrap slot {name} is missing from the declaration"
        )));
    }
    for (name, slot) in &mut bound.config.canisters {
        let retained = receipts
            .get(name)
            .and_then(Option::as_ref)
            .map(|r| &r.canister);
        if slot.id.as_ref().is_some_and(|v| Some(v) != retained) {
            return Err(Error::Blocked(format!(
                "declared {name} principal differs from bootstrap {id}"
            )));
        }
        slot.id = retained.cloned();
    }
    Ok(bound)
}

/// An original installation approval or its verified completion.
#[derive(Debug, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BootstrapReview {
    /// Installation may be applied under this approval.
    Create {
        /// Digest of the original approval.
        operation: String,
        /// Bound installation inputs.
        fleet_plan: Box<FleetPlan>,
    },
    /// All permanent installation receipts have been verified.
    Unchanged {
        /// Digest of the completed bootstrap.
        operation: String,
    },
}

impl TryFrom<FleetPlanning> for BootstrapReview {
    type Error = Error;

    fn try_from(plan: FleetPlanning) -> Result<Self> {
        match plan {
            FleetPlanning::Create {
                operation,
                fleet_plan,
            } => Ok(Self::Create {
                operation,
                fleet_plan,
            }),
            FleetPlanning::Unchanged { operation } => Ok(Self::Unchanged { operation }),
            _ => Err(Error::Blocked(
                "bootstrap requires its original installation approval; inspect fleet status"
                    .into(),
            )),
        }
    }
}

/// Review only the permanent installation, reusing its retained digest on restart.
/// # Errors
/// Refuses conflicting identity, artifacts, configuration, or incomplete bindings.
pub fn bootstrap(
    journal: &Path,
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
) -> Result<BootstrapReview> {
    {
        let held = Store::open(journal)?;
        if let Some((id, plan)) = original(journal, fleet)? {
            if !plan.belongs(fleet) || plan.root.signer != controller || plan.fleet_origin.is_some()
            {
                return Err(Error::Blocked(
                    "resume requires the original fleet and operator".into(),
                ));
            }
            for child in &plan.children {
                let name = &child.deployment.canister;
                let cycles = fleet
                    .config
                    .policy
                    .local_service_cycles
                    .get(name)
                    .copied()
                    .unwrap_or(canic_management_protocol::CREATION_CYCLES);
                if child.creation_cycles != cycles {
                    return Err(Error::Blocked(format!(
                        "local_service_cycles.{name} = {cycles} differs from bootstrap allocation {}",
                        child.creation_cycles
                    )));
                }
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
            let complete = bootstrap_complete(&dir, &plan, &receipts)?;
            return Ok(if complete {
                BootstrapReview::Unchanged { operation: id }
            } else {
                BootstrapReview::Create {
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
    fleet_plan::plan_bootstrap(journal, config, fleet, controller)?.try_into()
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
    fleet_plan::execute(&dir, id, &plan, identity, icp, false).await
}

/// Apply or resume one bootstrap digest until complete or the wait window elapses.
/// The last outcome can still be pending. Its original approval remains resumable.
/// # Errors
/// Propagates bootstrap verification and execution failures.
pub async fn wait_for_bootstrap(
    journal: &Path,
    fleet: &SelectedFleet,
    id: &str,
    identity: &str,
    icp: &Path,
    timeout: std::time::Duration,
    interval: std::time::Duration,
) -> Result<ApplyOutcome> {
    let start = std::time::Instant::now();
    loop {
        let outcome = apply_bootstrap(journal, fleet, id, identity, icp).await?;
        if outcome.bootstrap_complete() || start.elapsed() >= timeout {
            return Ok(outcome);
        }
        tokio::time::sleep(interval).await;
    }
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
    #[serde(serialize_with = "serialize_terms")]
    pub terms: crate::PlacementPlan,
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

/// Next operator decision for a retained placement.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum PlacementAction {
    /// All steps have completed.
    Complete,
    /// An unused review can only be discarded.
    Discard,
    /// Continue the original started operation.
    Resume,
    /// Obtain approval before signing.
    Approve,
}

impl PlacementReview {
    /// Select the next step from retained placement evidence.
    #[must_use]
    pub fn next_action(&self) -> PlacementAction {
        if self.complete {
            PlacementAction::Complete
        } else if self.needs_new_review {
            PlacementAction::Discard
        } else if self.started {
            PlacementAction::Resume
        } else {
            PlacementAction::Approve
        }
    }
}

fn serialize_terms<S: serde::Serializer>(
    terms: &crate::PlacementPlan,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    PlacementTerms::PlacementPools(terms).serialize(serializer)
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
        terms,
        steps: record.steps,
    })
}

fn retained_placement(
    journal: &Path,
    base: &Path,
    parent: &str,
) -> Result<Option<PlacementReview>> {
    let dir = base.join("placement");
    let approval = base.join("placement-approved");
    if dir.try_exists().map_err(supplier)? {
        let review = report(journal, &dir, parent)?;
        marker(&approval, &review.operation)?;
        Ok(Some(review))
    } else if approval.try_exists().map_err(supplier)? {
        Err(Error::Blocked(
            "approved placement review is missing; restore its original journal".into(),
        ))
    } else {
        Ok(None)
    }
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
    let Some((id, _)) = original_for(journal, app, fleet, Some(network))? else {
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
    placement_review(journal, config, fleet, controller, None, None)
}

// Both journal generations can leave these records. Without their placement review,
// the presence of any startup step fences a new approval, even before signing.
fn refuse_orphaned_local_placement(
    config: &Path,
    local: &Path,
    journal: &Path,
    fleet: &SelectedFleet,
) -> Result<()> {
    let refusal = || {
        crate::local_fleet::reset_required(
            config,
            &fleet.app,
            &fleet.fleet,
            journal,
            "found local placement evidence without its original review",
        )
    };
    let connection = local.join("connection.json");
    if local
        .join("pool-approvals.json")
        .try_exists()
        .map_err(supplier)?
        || connection.try_exists().map_err(supplier)?
            && store::json::<serde_json::Value>(&connection)?
                .get("placement_approvals")
                .and_then(|v| v.as_array())
                .is_some_and(|v| !v.is_empty())
    {
        return Err(refusal());
    }
    let (ids, issues) = crate::fleet::operation_ids(journal, false)?;
    if !issues.is_empty() {
        return Err(Error::Blocked(issues.join(", ")));
    }
    for id in ids {
        let dir = journal.join(&id);
        if !fleet_plan::exists(&dir)?
            && plan::load_header(&dir, &id)?
                .application_call()
                .is_some_and(|c| c.command.first().is_some_and(|s| s == "fleet-start"))
        {
            return Err(refusal());
        }
    }
    Ok(())
}

pub(crate) fn placement_review(
    journal: &Path,
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
    coordinator: Option<&Enrollment>,
    startup_key: Option<&str>,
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
    let mut bound = installed(&base, &parent, &bootstrap, fleet)?;
    bound.config.resolve_receiver_grants()?;
    let mut services = std::collections::BTreeMap::new();
    if let Some(key) = startup_key {
        for decl in bound
            .config
            .auth
            .iter()
            .filter(|g| g.uses_installed_issuer())
        {
            let original = bootstrap
                .children
                .iter()
                .find(|c| c.deployment.canister == decl.receiver)
                .and_then(|c| c.receiver.as_ref());
            if original.map(|r| &r.policy) != bound.config.policy.receiver_policy.as_ref()
                || original.is_none()
            {
                return Err(Error::Blocked(format!(
                    "auth.receiver {:?} does not match the original receiver installation policy",
                    decl.receiver
                )));
            }
            let mut resolved = decl.clone();
            resolved.key = key.to_owned();
            let principal = resolved.grant(&bound.config)?.receiver.to_text();
            services.insert(
                decl.receiver.clone(),
                crate::ServiceAuthApproval {
                    principal,
                    terms: resolved,
                },
            );
        }
    }
    if let Some(review) = retained_placement(journal, &base, &parent)? {
        if startup_key.is_some() && review.terms.service_auth != services {
            return Err(Error::Blocked("permanent service Auth differs from the placement review; restore the original declaration or obtain fresh approval".into()));
        }
        return Ok(Some(review));
    }
    if startup_key.is_none()
        && bound
            .config
            .auth
            .iter()
            .any(crate::AuthConfig::uses_installed_issuer)
    {
        return Err(Error::Blocked(
            "use fleet start to prepare the installed Auth issuer before placement".into(),
        ));
    }
    let dir = base.join("placement");
    let local = crate::local_fleet::directory(config, &fleet.app, &fleet.fleet);
    if bootstrap.fleet_origin.is_none()
        && matches!(fleet.config.network, crate::Network::Local { .. })
        && local.try_exists().map_err(supplier)?
    {
        refuse_orphaned_local_placement(config, &local, journal, fleet)?;
    }
    if coordinator.is_none()
        && bootstrap.coordinator.is_none()
        && bound.config.policy.dynamic_components().is_empty()
        && bound.config.standby_pool.is_none()
        && services.is_empty()
    {
        return Ok(None);
    }
    let now = crate::now()?;
    bound.config.policy.begin_review_window(now)?;
    bootstrap.bind_retained_modules(&base, &mut bound)?;
    let mut artifacts = std::collections::BTreeMap::new();
    let pin = bound
        .config
        .policy
        .has_attested_shards()
        .then(|| retained_shard_pin(&base, &bootstrap, &bound, controller))
        .transpose()?;
    let (mut preview, signing_cap) = crate::PlacementPlan::from_bindings(
        config,
        &bound,
        controller,
        pin,
        now,
        |name, bytes| {
            artifacts.insert(name.to_owned(), bytes);
        },
    )?;
    let mut expires = (now + 3_600_000_000_000).min(signing_cap);
    for (name, service) in &services {
        let grant = &service.terms;
        if now < grant.not_before_ns || now >= grant.expires_at_ns {
            return Err(Error::Invalid(format!(
                "auth receiver {name:?} window {}..{} must include review time {now}",
                grant.not_before_ns, grant.expires_at_ns
            )));
        }
        expires = expires.min(grant.expires_at_ns);
    }
    preview.service_auth = services;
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
    if let Some(grant) = &preview.standby {
        expires = expires.min(crate::config::sharding::check_deadline(
            "standby_pool",
            Some(grant.approval.expires_at_ns),
            now,
        )?);
    }
    let parent_dir = crate::output_publication::prepare(&base, 0o700)?;
    let (name, staged) = crate::staging_directory::allocate(&parent_dir, ".placement")?;
    let mut plans = Vec::new();
    let steps = steps::prepare(config, &bound, controller, &preview, |name, _| {
        artifacts
            .remove(name)
            .ok_or_else(|| Error::Invalid(format!("missing inspected Wasm for {name}")))
    })?;
    for (mut plan, bytes) in steps {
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
    if base
        .join(format!("discarded-placement-{}", record.digest()?))
        .try_exists()
        .map_err(supplier)?
    {
        return Err(Error::Blocked(
            "placement digest was discarded; review again".into(),
        ));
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
    use canic::method::Contract;
    use canic_management_protocol::coordinator::{EnrollFleetRoot, PrepareRootEnrollment};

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
            && !location
                .join("call/signed.json")
                .try_exists()
                .map_err(supplier)?
        {
            if matches!(
                call.method.as_str(),
                PrepareRootEnrollment::NAME | EnrollFleetRoot::NAME
            ) {
                steps::validate_enrollment(&step, call, terms.enrollment.as_ref()).await?;
            } else {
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
                        .ok_or_else(|| {
                            Error::Blocked(format!("missing bootstrap receipt for {name}"))
                        })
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
                if let Some(name) = call.command.get(2)
                    && let Some(grant) = terms.service_auth.get(name)
                {
                    let child = bootstrap
                        .children
                        .iter()
                        .find(|c| &c.deployment.canister == name)
                        .ok_or_else(|| {
                            Error::Invalid("missing permanent Auth receiver installation".into())
                        })?;
                    let receiver = principal(name)?;
                    if receiver != grant.principal {
                        return Err(Error::Blocked(
                            "Auth receiver differs from original installation".into(),
                        ));
                    }
                    operation::verify_install(
                        &client,
                        crate::network::principal(receiver)?,
                        principal(&root.canister)?,
                        &child.artifact.sha256,
                    )
                    .await?;
                }
                let target = crate::network::principal(&call.canister)?;
                operation::verify_install(&client, target, owner, &module.sha256).await?;
            }
        }
        steps::apply(journal, &location, &operation, &step, identity, icp).await?;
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
    let configured = fleet
        .config
        .auth
        .iter()
        .any(crate::AuthConfig::uses_installed_issuer)
        || fleet.config.policy.coordinator.is_some()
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
    let complete =
        bootstrap_complete(&base, &plan, &fleet_plan::bootstrap_receipts(&base, &plan)?)?;
    let approved = marker(&base.join("bootstrap-approved"), &id)?;
    let review = retained_placement(journal, &base, &id)?;
    let subnets = if plan.coordinator.is_some() {
        subnet::additions(&base, &id)?
    } else {
        Vec::new()
    };
    if complete
        && subnets.is_empty()
        && !approved
        && review.is_none()
        && matches!(fleet.config.network, crate::Network::Local { .. })
    {
        return Ok(None);
    }
    let mut expired_growth = Vec::new();
    let placement = if let Some(r) = review {
        match r.next_action() {
            PlacementAction::Complete => {
                expired_growth = r.terms.expired_growth(crate::now()?);
                "complete"
            }
            PlacementAction::Discard => "unused review needs replacement",
            PlacementAction::Resume => "in progress",
            PlacementAction::Approve => "awaiting approval",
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
    fn retained_shard_pin_uses_the_exact_root_and_signed_key_receipt() {
        use crate::{CanisterConfig, Network, Receipt, fleet_plan::role_key, signed};
        use std::collections::BTreeMap;

        let workspace = crate::tests::temp_workspace();
        let config = workspace.path().join("canic.toml");
        let journal = workspace.path().join("journal");
        let module = "module.wasm";
        std::fs::write(workspace.path().join(module), b"\0asm\x01\0\0\0").unwrap();
        let mut fleet = crate::tests::selected_fleet(
            "demo",
            "local",
            Network::Mainnet,
            BTreeMap::from([
                (
                    "root".into(),
                    CanisterConfig {
                        canister_type: Some("root".into()),
                        wasm: Some(module.into()),
                        ..Default::default()
                    },
                ),
                (
                    "wasm_store".into(),
                    CanisterConfig {
                        canister_type: Some("wasm-store".into()),
                        parent: Some("root".into()),
                        wasm: Some(module.into()),
                        ..Default::default()
                    },
                ),
                (
                    "app".into(),
                    CanisterConfig {
                        parent: Some("root".into()),
                        wasm: Some(module.into()),
                        ..Default::default()
                    },
                ),
            ]),
        );
        let controller = signed::tests::controller();
        let FleetPlanning::Create {
            operation,
            fleet_plan,
        } = fleet_plan::plan_bootstrap(&journal, &config, &fleet, &controller).unwrap()
        else {
            panic!("new bootstrap");
        };
        let dir = journal.join(operation);
        let created = crate::tests::wire_fixture("created");
        let root = operation::created(&fleet_plan.root, &created).unwrap();
        std::fs::create_dir(dir.join("root/create")).unwrap();
        store::put(&dir.join("root/create/reply.bin"), &created).unwrap();
        store::put_json(
            &dir.join("root/receipt.json"),
            &Receipt {
                operation: fleet_plan.root.digest().unwrap(),
                canister: root.to_text(),
                module_hash: fleet_plan.root.artifact.sha256.clone(),
                controller: controller.clone(),
            },
        )
        .unwrap();
        fleet.config.canisters.get_mut("root").unwrap().id = Some(root.to_text());
        assert!(retained_shard_pin(&dir, &fleet_plan, &fleet, &controller).is_err());

        let call = signed::Call {
            canister: root,
            effective: root,
            method: role_key::METHOD,
            args: role_key::request().unwrap(),
        };
        let signed =
            signed::tests::signed_fixture(&fleet_plan.root, &call, fleet_plan.root.expires_at_ns);
        std::fs::create_dir(dir.join("role-key")).unwrap();
        store::put(&dir.join("role-key/signed.json"), &signed).unwrap();
        let key = [17; 32];
        let reply = canic::method::encode_frame(
            &Ok::<_, canic::topology::attestation::RoleError>(
                ic_wire::Bytes::<32>::new(key.to_vec()).unwrap(),
            ),
            canic::method::Frame {
                method: ic_wire::method_id(role_key::METHOD),
                direction: ic_wire::Direction::Response,
            },
            canic_management_protocol::LIMITS,
        )
        .unwrap();
        store::put(&dir.join("role-key/reply.bin"), &reply).unwrap();

        assert_eq!(
            retained_shard_pin(&dir, &fleet_plan, &fleet, &controller).unwrap(),
            key
        );
        assert!(retained_shard_pin(&dir, &fleet_plan, &fleet, "2vxsx-fae").is_err());
        fleet.config.canisters.get_mut("root").unwrap().id =
            Some("ryjl3-tyaaa-aaaaa-aaaba-cai".into());
        assert!(retained_shard_pin(&dir, &fleet_plan, &fleet, &controller).is_err());
    }

    #[test]
    fn old_local_placement_evidence_fences_new_authority_even_without_its_terms_file() {
        let temp = crate::tests::temp_workspace();
        let local = temp.path();
        let fleet = crate::tests::selected_fleet(
            "app",
            "local",
            crate::Network::Mainnet,
            Default::default(),
        );
        let config = local.join("canic.toml");
        std::fs::write(&config, "[apps.app.fleets.local]\nnetwork={kind='Local'}").unwrap();
        let journal = crate::config::journal_path(&config, "app", "local", None);
        let terms = local.join("pool-approvals.json");
        std::fs::write(&terms, b"unreadable original").unwrap();
        let refused = || {
            refuse_orphaned_local_placement(&config, local, &journal, &fleet)
                .unwrap_err()
                .to_string()
        };
        assert!(refused().contains("canic fleet reset --app app --fleet local"));
        std::fs::remove_file(terms).unwrap();
        store::put_json(
            &local.join("connection.json"),
            &serde_json::json!({"placement_approvals":[{"operation":"retained"}]}),
        )
        .unwrap();
        assert!(refused().contains("canic fleet reset --app app --fleet local"));
        assert!(!journal.exists());
        std::fs::remove_file(local.join("connection.json")).unwrap();
        let held = Store::open(&journal).unwrap();
        refuse_orphaned_local_placement(&config, local, &journal, &fleet).unwrap();
        let (step, bytes) = application::call_plan(
            &fleet,
            "root",
            "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
            crate::tests::input().signer,
            vec![
                "fleet-start".into(),
                "configure_standby".into(),
                "root".into(),
            ],
            application::Request {
                method: "configure_standby".into(),
                arguments: Vec::new(),
            },
            None,
        )
        .unwrap();
        steps::retain(&held, step, &bytes).unwrap();
        assert!(refused().contains("canic fleet reset --app app --fleet local"));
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
            serde_json::to_string(&PlacementTerms::PlacementPools(plan)).unwrap(),
            terms
        );
        assert!(
            serde_json::from_str::<Placement>(&original.replace("placement_pools", "unchanged"))
                .is_err()
        );
    }
}
