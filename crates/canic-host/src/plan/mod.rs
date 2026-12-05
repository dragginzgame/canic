mod action;

#[cfg(test)]
mod tests;

use crate::{
    Artifact, Error, Network, Result, artifact,
    network::principal,
    store::{self, Store},
    supplier,
};
pub use action::{PlanAction, StoreMaintenance, UpgradeTarget};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One explicit effect approval, including application calls. No implicit funding conversions.
#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct Plan {
    /// Retained format version.
    pub version: u32,
    /// Exact network trust binding.
    pub network: Network,
    /// Principal required to sign this operation.
    pub signer: String,
    /// Exact retained payload: Wasm for management, request bytes for application calls.
    pub artifact: Artifact,
    /// Explicit effect and its complete authority.
    pub action: PlanAction,
    /// Stable creation deduplication timestamp and plan identity component.
    pub created_at_ns: u64,
    /// Latest time at which a new effect may be signed under this approval.
    pub expires_at_ns: u64,
    /// Named deployment for fleet operations.
    pub deployment: Option<crate::DeploymentName>,
}

/// Exact enduring effect owner for a single approved child.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedOwner {
    /// Nondefault permanent service allocation selected by the local fleet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_cycles: Option<u64>,
    /// The approved role exports both Canic upgrade hooks.
    pub upgrade_hooks: bool,
    /// Observe permanent child evidence separately from other Root custody.
    pub child_evidence_only: bool,
    /// Exact application install or upgrade arguments, including the empty byte sequence.
    pub arguments: Vec<u8>,
    /// Exact empty principal reserved for this installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_child: Option<String>,
    /// Exact hook attempt for a managed upgrade; absent for creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_attempt: Option<u64>,
    /// Root principal, resolved from the selected parent slot.
    pub root: String,
    /// Exact reviewed Root executable hash, checked before admission and observation.
    pub root_module: String,
    /// Earliest autonomous dispatch, as Unix nanoseconds.
    pub execute_at_ns: u64,
    /// Permanent runtime child slot.
    pub slot: canic_management_protocol::children::ChildId,
    /// Exact published Store content.
    pub source: crate::StoredArtifact,
}

impl ManagedOwner {
    pub(crate) fn uses_application_stage(&self) -> bool {
        self.upgrade_hooks || !self.arguments.is_empty()
    }
}

/// Operator-selected inputs for a one-canister plan.
pub struct PlanInput {
    /// Exact network and trust root.
    pub network: Network,
    /// Principal signing this plan. Management operations check controller authority separately.
    pub signer: String,
    /// Upgrade target, or no target for creation.
    pub target: Option<String>,
    /// Previous module hash, required with an upgrade target.
    pub previous_module: Option<String>,
    /// Creation budget including the expected ledger fee; zero for an upgrade.
    pub creation_cycles: u64,
}

pub(crate) const APPROVAL_VERSION: u32 = 1;

#[derive(Deserialize)]
#[serde(remote = "Plan", deny_unknown_fields)]
struct ApprovalRecord {
    #[serde(deserialize_with = "approval_version")]
    version: u32,
    network: Network,
    signer: String,
    artifact: Artifact,
    action: PlanAction,
    created_at_ns: u64,
    expires_at_ns: u64,
    deployment: Option<crate::DeploymentName>,
}

impl<'de> Deserialize<'de> for Plan {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        let plan = ApprovalRecord::deserialize(decoder)?;
        if !plan.has_deployment_scope() {
            return Err(serde::de::Error::custom(
                "operation requires a named deployment",
            ));
        }
        Ok(plan)
    }
}

fn approval_version<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<u32, D::Error> {
    let version = u32::deserialize(decoder)?;
    if version != APPROVAL_VERSION {
        return Err(serde::de::Error::custom(
            "unsupported Host approval version",
        ));
    }
    Ok(version)
}

impl Plan {
    fn has_deployment_scope(&self) -> bool {
        self.deployment.is_some()
            || matches!(
                self.action,
                PlanAction::Create {
                    bootstrap: None,
                    ..
                }
            )
    }

    pub(crate) fn chunked_root_install(&self) -> bool {
        self.deployment.is_some()
            && self.artifact.bytes > artifact::MAX_WASM
            && matches!(
                self.action,
                PlanAction::Create { .. }
                    | PlanAction::CreateRootOnSubnet { .. }
                    | PlanAction::BootstrapRoot { .. }
                    | PlanAction::MaintainRoot { .. }
            )
    }

    pub(crate) fn artifact_limit(&self) -> usize {
        if self.chunked_root_install() {
            artifact::MAX_ARTIFACT_BYTES
        } else if self.store_upgrade_root().is_some() {
            canic_management_protocol::store_maintenance::MAX_MODULE_BYTES
        } else if self.publication().is_some()
            || self.removal().is_some()
            || self.auth().is_some()
            || self.management().is_some()
        {
            artifact::MAX_ARTIFACT_BYTES
        } else {
            artifact::MAX_WASM
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.network.validate()?;
        if let Some(subnet) = self.action.root_subnet() {
            crate::network::placement_subnet(subnet)?;
        }
        let signer = principal(&self.signer)?;
        if self.version != APPROVAL_VERSION
            || !self.has_deployment_scope()
            || self.artifact.bytes > self.artifact_limit()
            || !crate::is_lower_hex_32(&self.artifact.sha256)
            || self.expires_at_ns <= self.created_at_ns
            || self.expires_at_ns - self.created_at_ns > 3_600_000_000_000
        {
            return Err(Error::Invalid(
                "unsupported or unbounded deployment plan".into(),
            ));
        }
        if let Some(deployment) = &self.deployment {
            deployment.validate()?;
        }
        if self.maintenance().is_some() {
            crate::maintenance::validate(self)?;
        }
        if self.store_upgrade_root().is_some() {
            crate::store_upgrade::validate(self)?;
        }
        if let Some(root) = self.store_root() {
            let id = principal(&root.canister)?;
            if id.to_text() != root.canister
                || id == principal("aaaaa-aa")?
                || id == principal("2vxsx-fae")?
                || crate::decode_hash(&root.module).is_err()
                || root.module != root.module.to_ascii_lowercase()
            {
                return Err(Error::Invalid(
                    "Store bootstrap requires canonical Root identity and exact code".into(),
                ));
            }
        }
        if self.network == Network::Mainnet && signer == principal("2vxsx-fae")? {
            return Err(Error::Invalid(
                "mainnet requires an authenticated signer".into(),
            ));
        }
        if let Some(managed) = self.management() {
            let root = principal(&managed.root)?;
            crate::managed::stored::validate(self, &managed.source)?;
            if let PlanAction::UpgradeChild { target, .. } = &self.action
                && (target.module == self.artifact.sha256 || principal(&target.canister)? == root)
            {
                return Err(Error::Invalid("invalid child upgrade target".into()));
            }
            if crate::decode_hash(&managed.root_module).is_err()
                || root == principal("aaaaa-aa")?
                || root == principal("2vxsx-fae")?
                || managed.execute_at_ns < self.created_at_ns
                || self.expires_at_ns.checked_sub(managed.execute_at_ns) != Some(600_000_000_000)
            {
                return Err(Error::Invalid("invalid Root-owned child approval".into()));
            }
            if managed.arguments.len() > canic_management_protocol::application::MAX_ARGUMENT_BYTES
            {
                return Err(Error::Invalid(format!(
                    "managed arguments contain {} bytes, maximum {}",
                    managed.arguments.len(),
                    canic_management_protocol::application::MAX_ARGUMENT_BYTES
                )));
            }
            if let Some(id) = &managed.reserved_child
                && (self.target().is_some()
                    || principal(id)?.to_text() != *id
                    || !managed.child_evidence_only)
            {
                return Err(Error::Invalid(
                    "reserved child creation requires an exact principal and child evidence".into(),
                ));
            }
            if self.target().is_some() && managed.service_cycles.is_some() {
                return Err(Error::Invalid(
                    "a child upgrade cannot authorize a startup allocation".into(),
                ));
            }
            if managed.upgrade_attempt.is_some()
                != (managed.upgrade_hooks && self.target().is_some())
                || (self.target().is_some()
                    && !managed.upgrade_hooks
                    && !managed.arguments.is_empty())
                || managed.upgrade_attempt == Some(0)
            {
                return Err(Error::Invalid(
                    "a role with upgrade hooks requires an exact nonzero --upgrade-attempt for upgrade; an ordinary role reopens with empty arguments".into(),
                ));
            }
        }
        match &self.action {
            PlanAction::Call(value) => crate::application::validate(self, value)?,
            PlanAction::Auth(value) => crate::auth::validate(self, value)?,
            PlanAction::Publish(value) => crate::publication::validate(self, value)?,
            PlanAction::Remove(value) => crate::publication::removal::validate(self, value)?,
            PlanAction::Create {
                cycles,
                bootstrap: Some(policy),
            }
            | PlanAction::CreateRootOnSubnet {
                cycles,
                bootstrap: Some(policy),
                ..
            } => {
                if !policy.valid() {
                    return Err(Error::Invalid(
                        "invalid Root bootstrap subnet policy".into(),
                    ));
                }
                validate_creation_debit(*cycles)?;
            }
            PlanAction::Create {
                cycles,
                bootstrap: None,
            }
            | PlanAction::CreateRootOnSubnet {
                cycles,
                bootstrap: None,
                ..
            }
            | PlanAction::BootstrapRoot { cycles }
            | PlanAction::CreateStore { cycles, .. } => validate_creation_debit(*cycles)?,
            PlanAction::UpgradeStore { target, .. }
            | PlanAction::UpgradeChild { target, .. }
            | PlanAction::MaintainRoot { target, .. } => {
                principal(&target.canister)?;
                if crate::decode_hash(&target.module).is_err() {
                    return Err(Error::Invalid(
                        "upgrade needs an exact predecessor module hash".into(),
                    ));
                }
            }
            PlanAction::CreateChild(owner) => {
                if let Some(amount) = owner.service_cycles
                    && (!matches!(self.network, Network::Local { .. })
                        || !(canic_management_protocol::CREATION_CYCLES + 1
                            ..=canic_management_protocol::MAX_CREATION_BUDGET)
                            .contains(&amount))
                {
                    return Err(Error::Invalid(format!(
                        "local service_cycles = {amount} is outside its approved range"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Digest of the versioned typed plan, independent of its presentation whitespace.
    ///
    /// # Errors
    /// Refuses an invalid plan or serialization failure.
    pub fn digest(&self) -> Result<String> {
        self.validate()?;
        let mut bytes = self.action.contract().as_bytes().to_vec();
        bytes.push(0);
        bytes.extend(serde_json::to_vec(self).map_err(supplier)?);
        Ok(artifact::digest(&bytes))
    }

    /// Sole controller of the resulting application canister.
    #[must_use]
    pub fn application_controller(&self) -> &str {
        if let Some(root) = self.store_upgrade_root() {
            return &root.canister;
        }
        if let Some(root) = self.store_root() {
            return &root.canister;
        }
        self.management().map_or(&self.signer, |owner| &owner.root)
    }
}

/// Retain a reviewable plan and its immutable artifact without network mutations.
///
/// # Errors
/// Refuses invalid budgets, occupied records, concurrent operators or failed durable publication.
#[cfg(test)]
pub(crate) fn create_plan(root: &Path, wasm: &Path, input: PlanInput) -> Result<(String, Plan)> {
    retain(root, wasm, input, None, None, crate::now()?)
}

// Equality is the ready-to-dispatch plan. Historical future schedules retain their
// original pre-dispatch admission cutoff; no serialized authority is rewritten.
pub(crate) fn admission_deadline(created: u64, dispatch: u64, expires: u64) -> u64 {
    if dispatch == created {
        expires
    } else {
        dispatch
    }
}

#[cfg(test)]
pub(crate) fn retain(
    root: &Path,
    wasm: &Path,
    input: PlanInput,
    deployment: Option<crate::DeploymentName>,
    management: Option<ManagedOwner>,
    now: u64,
) -> Result<(String, Plan)> {
    let (plan, bytes) = prepare(wasm, input, deployment, management, now)?;
    retain_locked(&Store::open(root)?, plan, &bytes)
}

fn validate_creation_debit(cycles: u64) -> Result<()> {
    if !(500_000_000_000..=canic_management_protocol::MAX_CREATION_BUDGET).contains(&cycles) {
        return Err(Error::Invalid(format!(
            "creation debit {cycles} cycles must be within 0.5T through 100T"
        )));
    }
    Ok(())
}

pub(crate) fn prepare(
    wasm: &Path,
    input: PlanInput,
    deployment: Option<crate::DeploymentName>,
    management: Option<ManagedOwner>,
    now: u64,
) -> Result<(Plan, Vec<u8>)> {
    let limit = if management.is_some()
        || (deployment.is_some() && management.is_none() && input.target.is_none())
    {
        artifact::MAX_ARTIFACT_BYTES
    } else {
        artifact::MAX_WASM
    };
    let (bytes, artifact) = artifact::read_payload(wasm, limit)?;
    let mut management = management;
    if let Some(owner) = &mut management {
        owner.upgrade_hooks = artifact::upgrade_hooks(&bytes)?;
    }
    let expires_at_ns = management
        .as_ref()
        .map_or(Ok(now + 3_600_000_000_000), |owner| {
            owner
                .execute_at_ns
                .checked_add(600_000_000_000)
                .ok_or_else(|| Error::Invalid("dispatch deadline overflow".into()))
        })?;
    let mut action = match (input.target, input.previous_module, management) {
        (None, None, None) => PlanAction::Create {
            bootstrap: None,
            cycles: input.creation_cycles,
        },
        (None, None, Some(owner))
            if input.creation_cycles == canic_management_protocol::CREATION_CYCLES =>
        {
            PlanAction::CreateChild(owner)
        }
        (Some(canister), Some(module), Some(owner)) if input.creation_cycles == 0 => {
            PlanAction::UpgradeChild {
                target: UpgradeTarget { canister, module },
                owner,
            }
        }
        _ => {
            return Err(Error::Invalid(
                "incomplete creation or upgrade authority".into(),
            ));
        }
    };
    if let PlanAction::CreateChild(owner) = &mut action {
        owner.child_evidence_only |= canic::topology::directory::DbService::from_receiver(
            &owner.arguments,
            principal(&owner.root)?,
        )
        .map_err(|e| Error::Invalid(e.into()))?
        .is_some();
    }
    artifact::check_wasm_header_and_size(&bytes, limit)?;
    let plan = Plan {
        version: APPROVAL_VERSION,
        deployment,
        network: input.network,
        signer: input.signer,
        artifact,
        action,
        created_at_ns: now,
        expires_at_ns,
    };
    Ok((plan, bytes))
}

/// Lookup and publication share the caller's journal lock.
pub(crate) fn retain_locked(store: &Store, mut plan: Plan, bytes: &[u8]) -> Result<(String, Plan)> {
    let root = &store.path;
    let publication_predecessors = if plan.publication().is_some() {
        crate::publication::removal::publication_predecessors(root, &plan)?
    } else {
        Vec::new()
    };
    let mut retained = None;
    let mut fleet_predecessors = None;
    if let Some(name) = plan.deployment.clone() {
        // The journal lock spans lookup and publication, including an interrupted earlier plan.
        let (entries, issues) = crate::fleet::operation_ids(root, false)?;
        if !issues.is_empty() {
            return Err(Error::Invalid(issues.join(", ")));
        }
        // Resolve inherited maintenance custody before comparing a retained named approval.
        let mut individual = Vec::new();
        let mut fleets = Vec::new();
        for id in entries {
            let dir = root.join(&id);
            if crate::fleet_plan::exists(&dir)? {
                fleets.push(id);
            } else {
                let header = load_header(&dir, &id)?;
                if header.application_call().is_none()
                    && header.auth().is_none()
                    && header.removal().is_none()
                    && !publication_predecessors.contains(&id)
                {
                    individual.push((id, header));
                }
            }
        }
        for existing_id in fleets {
            let dir = root.join(&existing_id);
            if plan.publication().is_some() {
                continue;
            }
            let fleet = crate::fleet_plan::load(&dir, &existing_id)?;
            if crate::fleet_plan::cancelled(&dir, &existing_id)? {
                continue;
            }
            if fleet.reserves(&name) {
                let predecessors = crate::fleet_plan::permits_upgrade(store, &existing_id, &fleet, &individual, &mut plan)?
                    .ok_or_else(|| Error::Blocked(format!("fleet already belongs to operation {existing_id}; resume that whole-fleet approval")))?;
                if fleet_predecessors.replace(predecessors).is_some() {
                    return Err(Error::Blocked(
                        "multiple approvals reserve this fleet; inspect the original journal"
                            .into(),
                    ));
                }
            }
        }
        for (existing_id, existing) in individual {
            let dir = root.join(&existing_id);
            // Only the shared history owner can prove that these earlier upgrades completed.
            if fleet_predecessors
                .as_ref()
                .is_some_and(|ids| ids.contains(&existing_id))
            {
                continue;
            }
            if existing.publication().is_some() || plan.publication().is_some() {
                if let (Some(old), Some(new)) = (existing.publication(), plan.publication())
                    && existing.network == plan.network
                    && old.store.canister == new.store.canister
                    && old.release == new.release
                {
                    load_payload(&dir, &existing)?;
                    if existing.publication() == plan.publication()
                        && existing.signer == plan.signer
                        && existing.artifact == plan.artifact
                        && existing.deployment == plan.deployment
                    {
                        if retained.replace((existing_id, existing)).is_some() {
                            return Err(Error::Blocked(
                                "multiple approvals reserve this release; inspect the original journal".into(),
                            ));
                        }
                        continue;
                    }
                    return Err(Error::Blocked(format!(
                        "release already belongs to operation {existing_id}; retained authority cannot be replaced"
                    )));
                }
                continue;
            }
            if existing.deployment.as_ref() != Some(&name)
                && existing.network == plan.network
                && existing
                    .management()
                    .zip(plan.management())
                    .is_some_and(|(old, new)| old.root == new.root && old.slot == new.slot)
            {
                return Err(Error::Blocked(format!(
                    "Root's child slot already belongs to operation {existing_id}"
                )));
            }
            if existing.deployment.as_ref() == Some(&name) {
                if fleet_predecessors.is_none() {
                    load_payload(&dir, &existing)?;
                }
                // Creation remains immutable alongside upgrades. Fleet history above
                // owns successor admission; standalone named children keep the first-upgrade bound.
                if existing.network == plan.network
                    && existing
                        .management()
                        .zip(plan.management())
                        .is_some_and(|(old, new)| old.root == new.root)
                    && existing.target().is_some() != plan.target().is_some()
                {
                    if fleet_predecessors.is_none()
                        && existing.target().is_none()
                        && plan.previous_module() != Some(&existing.artifact.sha256)
                    {
                        return Err(Error::Blocked(
                            "upgrade requires its retained predecessor module".into(),
                        ));
                    }
                    continue;
                }
                if same_authority(&existing, &plan) {
                    if retained.replace((existing_id, existing)).is_some() {
                        return Err(Error::Blocked(
                            "multiple approvals reserve this named slot; inspect the original journal".into(),
                        ));
                    }
                    continue;
                }
                return Err(Error::Blocked(format!(
                    "named slot already belongs to operation {existing_id}; inspect its status instead of creating new authority"
                )));
            }
        }
    }
    // Every reservation is checked under the lock before reusing any matching authority.
    // Reopening returns the original authority before checking a new schedule.
    // A past requested dispatch cannot renew or replace that retained operation.
    if let Some(retained) = retained {
        return Ok(retained);
    }
    publish_locked(store, plan, bytes)
}

/// A retry may request a different schedule, but cannot change the retained authority.
pub(crate) fn same_authority(existing: &Plan, proposed: &Plan) -> bool {
    let mut proposed = proposed.clone();
    proposed.created_at_ns = existing.created_at_ns;
    proposed.expires_at_ns = existing.expires_at_ns;
    if let Some(old) = existing.management() {
        match &mut proposed.action {
            PlanAction::CreateChild(owner) | PlanAction::UpgradeChild { owner, .. } => {
                owner.execute_at_ns = old.execute_at_ns;
            }
            _ => {}
        }
    }
    *existing == proposed
}

/// Publish after the caller validates its reservation under this same lock.
pub(crate) fn publish_locked(store: &Store, plan: Plan, bytes: &[u8]) -> Result<(String, Plan)> {
    crate::auth::permit_upgrade(&store.path, &plan)?;
    let id = plan.digest()?;
    let dir = store.operation(&id)?;
    let held = crate::output_publication::prepare(&dir, 0o700)?;
    let file = if plan.application_call().is_some() {
        "request.bin"
    } else {
        "module.wasm"
    };
    store::put_in(&held, std::ffi::OsStr::new(file), bytes)?;
    let plan_bytes = serde_json::to_vec_pretty(&plan).map_err(supplier)?;
    store::put_in(&held, std::ffi::OsStr::new("plan.json"), &plan_bytes)?;
    Ok((id, plan))
}

pub(crate) fn standalone_plans(
    journal: &Path,
    load: impl Fn(&Path, &str) -> Result<Plan>,
) -> Result<Vec<(String, Plan)>> {
    let (ids, issues) = crate::fleet::operation_ids(journal, true)?;
    if !issues.is_empty() {
        return Err(Error::Blocked(format!(
            "repair unreadable journal evidence: {}",
            issues.join(", ")
        )));
    }
    let mut plans = Vec::new();
    for id in ids {
        let dir = journal.join(&id);
        if !crate::fleet_plan::exists(&dir)? {
            let plan = load(&dir, &id)?;
            plans.push((id, plan));
        }
    }
    Ok(plans)
}

pub(crate) fn load_header(dir: &Path, digest: &str) -> Result<Plan> {
    let plan: Plan = store::json(&dir.join("plan.json"))?;
    if plan.digest()? != digest {
        return Err(Error::Invalid(
            "retained plan differs from the approved digest".into(),
        ));
    }
    Ok(plan)
}

pub(crate) fn load(dir: &Path, digest: &str) -> Result<(Plan, Vec<u8>)> {
    let plan = load_header(dir, digest)?;
    let bytes = load_payload(dir, &plan)?;
    Ok((plan, bytes))
}

pub(crate) fn load_payload(dir: &Path, plan: &Plan) -> Result<Vec<u8>> {
    let (bytes, actual) = if plan.application_call().is_some() {
        artifact::read_payload(
            &dir.join("request.bin"),
            crate::application::MAX_REQUEST_BYTES,
        )?
    } else {
        artifact::read_wasm(&dir.join("module.wasm"), plan.artifact_limit())?
    };
    if actual != plan.artifact {
        return Err(Error::Invalid(
            "retained plan or artifact differs from the approved digest".into(),
        ));
    }
    Ok(bytes)
}
