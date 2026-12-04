#[cfg(test)]
mod tests;

mod report;

mod metrics;
mod spares;
pub use spares::{fleet_retiring, fleet_standby_pool};
mod stores;

use crate::{Error, Network, Result, network, operation, store, supplier};
use canic_management_protocol::children::{self, ChildId};
pub use metrics::FleetMetrics;
pub use report::save_fleet_report;
use serde::Serialize;
use std::{collections::BTreeMap, path::Path, time::Duration};
pub use stores::FleetStoreMaintenance;

/// One named subnet's retained installation and live reserve observation.
#[derive(Debug, Serialize)]
pub struct SubnetObservation {
    /// Operator-declared instance.
    pub instance: String,
    /// Exact target subnet.
    pub subnet: String,
    /// Installed Root from its receipt.
    pub root: Option<String>,
    /// Direct application services with installation receipts.
    pub installed_services: Option<usize>,
    /// Live ready spares and retirements, when the Root answered.
    pub counts: Option<canic_management_protocol::stored::SpareCounts>,
    /// Reason a row is partial.
    pub error: Option<String>,
}

impl SubnetObservation {
    async fn observe_counts(
        &mut self,
        deadline: tokio::time::Instant,
        query: impl Future<Output = Result<Option<canic_management_protocol::stored::SpareCounts>>>,
    ) {
        match budgeted_observation(
            deadline,
            Duration::from_secs(2),
            "snapshot budget exhausted",
            "Root observation timed out",
            query,
        )
        .await
        {
            Ok(counts) => self.counts = counts,
            Err(reason) => self.error = Some(reason),
        }
    }
}

/// Observe named instances independently, using the fleet's original journal.
/// # Errors
/// Returns partial rows for unavailable installations or Roots.
pub async fn observe_subnets(
    app: &crate::config::AppConfig,
    initial: &crate::SelectedFleet,
    journal: &Path,
) -> Vec<SubnetObservation> {
    subnet_rows(
        app,
        initial,
        journal,
        tokio::time::Instant::now() + Duration::from_secs(30),
    )
    .await
}

async fn subnet_rows(
    app: &crate::config::AppConfig,
    initial: &crate::SelectedFleet,
    journal: &Path,
    deadline: tokio::time::Instant,
) -> Vec<SubnetObservation> {
    let mut rows = Vec::new();
    for (instance, target) in &app.fleets[&initial.fleet].subnets {
        let mut row = SubnetObservation {
            instance: instance.clone(),
            subnet: target.subnet.clone(),
            root: None,
            installed_services: None,
            counts: None,
            error: None,
        };
        let result: Result<()> = async {
            let (selected, _) =
                crate::deployment::installed_instance(journal, initial, app, instance)?;
            let slot = selected.config.infrastructure_slot("root")?;
            let root = selected.config.canisters[slot]
                .id
                .as_deref()
                .ok_or_else(|| Error::Blocked("awaiting Root installation".into()))?;
            row.root = Some(root.into());
            row.installed_services = Some(
                selected
                    .config
                    .canisters
                    .values()
                    .filter(|c| {
                        c.parent.as_deref() == Some(slot)
                            && c.canister_type.as_deref() != Some("wasm-store")
                            && c.id.is_some()
                    })
                    .count(),
            );
            row.observe_counts(
                deadline,
                spares::observe_root(&selected.config.network, root),
            )
            .await;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            row.error = Some(error.to_string().chars().take(500).collect());
        }
        rows.push(row);
    }
    rows
}

/// Read-only observations selected by a local journal and optional configuration.
#[derive(Debug, Serialize)]
pub struct Fleet {
    /// Optional local declaration; separate from observed deployment evidence.
    pub configuration: Option<crate::SelectedFleet>,
    /// Progress of operator-reviewed installation and placement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stages: Option<crate::deployment::StageStatus>,
    /// Difference between the declared and retained local placement terms, if observed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement_warning: Option<String>,
    /// UTC Unix nanoseconds when inventory collection began; observations are not atomic.
    pub started_at_ns: u64,
    /// UTC Unix nanoseconds when this snapshot finished.
    pub finished_at_ns: u64,
    /// Explicit inventory scope; this is not a network-wide discovery result.
    pub scope: &'static str,
    /// Known targets, deduplicated by exact network trust binding and principal.
    pub canisters: Vec<FleetCanister>,
    /// Retained deployment steps, including unknown targets. Fleet steps share their approval digest.
    pub operations: Vec<FleetOperation>,
    /// Rejected local records and incomplete discovery. Other observations remain visible.
    pub issues: Vec<String>,
    /// Planned Roots and explicitly selected managers, each an uncertified query.
    pub managers: Vec<FleetManager>,
    /// Aggregate public metrics, once per selected owner; never operation evidence.
    pub metrics: Vec<FleetMetrics>,
    /// Uncertified Store maintenance reports from owners named by retained Store deployment plans.
    pub stores: Vec<FleetStoreMaintenance>,
    /// Whether the declared loopback port accepted a connection. A listener does not establish application identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontend_listening: Option<bool>,
    /// Anonymous Root query. Absent when the fleet has no observed reserve.
    pub spare_counts: Option<canic_management_protocol::stored::SpareCounts>,
    /// Per-instance observations in a fleet-wide report.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subnets: Vec<SubnetObservation>,
    /// Optional, explicitly selected mainnet default wallet; separate from canister balances.
    pub wallet: Option<crate::Wallet>,
}

/// Management protocol observation; reports do not grant authority or output custody.
#[derive(Debug, Serialize)]
pub struct FleetManager {
    /// Service whose journal was observed.
    pub slot: ChildId,
    /// Exact network binding from the manager's local plan or configuration.
    pub network_id: String,
    /// Known manager principal.
    pub manager: String,
    /// Uncertified operation projection; child metadata is independently observed.
    pub reported: Option<canic_management_protocol::Status>,
    /// Observation failure, never interpreted as an empty slot.
    pub observation_error: Option<String>,
    /// Upgrade report only when a retained plan selects this owner and network.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<FleetUpgrade>,
}

/// Public progress matched to a retained upgrade plan; never completion custody.
#[derive(Debug, Serialize)]
pub struct FleetUpgrade {
    /// Digest of the local upgrade operation being observed.
    pub operation: String,
    /// Uncertified report, admitted only if its approval matches the selected plan.
    pub reported: Option<canic_management_protocol::upgrade::Status>,
    /// Unavailable or mismatched reports remain unknown, never empty or complete.
    pub observation_error: Option<String>,
}

/// Retained authority used to check a managed child's fleet report.
#[derive(Debug, Serialize)]
pub enum ChildApproval {
    /// Root's original creation approval.
    #[serde(rename = "management")]
    Creation(canic_management_protocol::Approval),
    /// Root's approval for a specific upgrade.
    #[serde(rename = "upgrade")]
    Upgrade(canic_management_protocol::upgrade::Approval),
}

/// One admitted deployment step's public observation projection, excluding signed requests.
#[derive(Debug, Serialize)]
pub struct FleetOperation {
    /// Root selected by a Store bootstrap approval; configuration roles alone select no query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store_root: Option<String>,
    /// Runtime slot bound by the retained plan, never inferred from config order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<ChildId>,
    /// Managed child authority selected by this operation, when applicable.
    #[serde(flatten)]
    pub child_approval: Option<ChildApproval>,
    /// Names committed in the approved plan, if created through a fleet configuration.
    pub deployment: Option<crate::DeploymentName>,
    /// Digest of the original approval; whole-fleet steps share this status/apply address.
    pub operation: String,
    /// Digest of the exact network trust binding.
    pub network_id: String,
    /// Human-readable network label.
    pub network: String,
    /// Known principal, or no target while creation remains unresolved.
    pub canister: Option<String>,
    /// Approved module hash, not a claim about the current installation.
    pub approved_module: String,
    /// Byte length of the retained artifact with this hash.
    pub approved_bytes: usize,
    /// Approved sole controller, not a current controller observation.
    pub approved_controller: String,
    /// Exact local effect evidence classes from the status command.
    pub effects: BTreeMap<String, crate::AttemptState>,
    /// Whether an internally consistent terminal receipt has been retained.
    pub receipt_retained: bool,
    /// Whether this plan's original admission deadline has passed.
    pub approval_expired: bool,
}

impl FleetOperation {
    /// Enduring owner explicitly named by creation or upgrade authority.
    #[must_use]
    pub fn management_owner(&self) -> Option<&str> {
        match self.child_approval.as_ref()? {
            ChildApproval::Creation(a) => Some(&a.manager),
            ChildApproval::Upgrade(a) => Some(&a.manager),
        }
    }

    pub(crate) fn creation(&self) -> Option<&canic_management_protocol::Approval> {
        match &self.child_approval {
            Some(ChildApproval::Creation(a)) => Some(a),
            _ => None,
        }
    }

    fn upgrade(&self) -> Option<&canic_management_protocol::upgrade::Approval> {
        match &self.child_approval {
            Some(ChildApproval::Upgrade(a)) => Some(a),
            _ => None,
        }
    }
}

/// Live runtime query outcome. Protected replies and network failures keep their diagnostics.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    /// The actor answered its runtime metrics query.
    Running {
        /// Current IC canister version.
        version: u64,
        /// Controller-visible balance, decimal for JSON portability.
        liquid_cycles: Option<String>,
    },
    /// The application answered readiness while access to runtime metrics was unavailable.
    Responding {
        /// Application-defined admission state at observation time.
        readiness: canic::readiness::State,
        /// Independent refusal or transport error for the metrics query.
        metrics_error: String,
    },
    /// The replica explicitly rejected a query because the target is stopped.
    Stopped,
    /// The replica explicitly reported the target is stopping.
    Stopping,
    /// The query was refused, unavailable or exceeded its observation budget.
    Unknown(String),
}

/// One canister's current certified management metadata, or an explicit unknown observation.
#[derive(Debug, Serialize)]
pub struct FleetCanister {
    /// Direct bounded runtime observation during authenticated inspection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub availability: Option<Availability>,
    /// Protected Root installation record, when the operator queried the inventory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installation: Option<children::InstalledChild>,
    /// Exact network trust binding digest; local replicas never merge by principal alone.
    pub network_id: String,
    /// Human-readable network label.
    pub network: String,
    /// Canister principal.
    pub canister: String,
    /// UTC Unix nanoseconds at the end of this observation attempt.
    pub observed_at_ns: u64,
    /// Certified module hash when both metadata reads succeed.
    pub module_hash: Option<String>,
    /// Wasm byte length from an artifact matching the certified module hash.
    pub wasm_bytes: Option<usize>,
    /// Certified controllers when both metadata reads succeed; absent means unknown.
    pub controllers: Option<Vec<String>>,
    /// Observation failure or budget exhaustion, never evidence of canister failure.
    pub observation_error: Option<String>,
}

fn label(network: &Network) -> String {
    match network {
        Network::Mainnet => "ic / mainnet".into(),
        Network::Local { url, .. } => format!("local / {url}"),
    }
}

pub(crate) fn local_operation(
    root: &Path,
    id: &str,
    now: u64,
) -> Result<(FleetOperation, Network)> {
    let store = crate::store::Store::open(root)?;
    local_operation_at(&store.operation(id)?, id, now)
}

pub(crate) fn local_operation_at(
    dir: &Path,
    id: &str,
    now: u64,
) -> Result<(FleetOperation, Network)> {
    let state = operation::status_at(dir, id)?;
    local_operation_status(dir, id, now, state)
}

fn local_operation_status(
    dir: &Path,
    id: &str,
    now: u64,
    state: crate::CanisterStatus,
) -> Result<(FleetOperation, Network)> {
    let crate::CanisterStatus {
        plan,
        receipt,
        management: evidence,
        effects,
        ..
    } = state;
    let canister = if let Some(target) = plan.target() {
        Some(target.clone())
    } else if plan.management().is_some() {
        match evidence {
            Some(crate::ManagementStatus::Creation(status)) => status.worker,
            _ => None,
        }
    } else if dir
        .join("create/reply.bin")
        .try_exists()
        .map_err(supplier)?
    {
        match operation::created(
            &plan,
            &store::read(&dir.join("create/reply.bin"), 2 * 1024 * 1024)?,
        ) {
            Ok(principal) => Some(principal.to_text()),
            Err(Error::Blocked(_)) => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    if let Some(receipt) = &receipt
        && (receipt.operation != id
            || Some(&receipt.canister) != canister.as_ref()
            || receipt.module_hash != plan.artifact.sha256
            || receipt.controller != plan.application_controller()
            || !crate::maintenance::retained(dir, &plan)?)
    {
        return Err(Error::Invalid(
            "receipt does not match retained plan and target evidence".into(),
        ));
    }
    let child_approval = match plan.action {
        crate::PlanAction::CreateChild(_) => {
            Some(ChildApproval::Creation(crate::managed::approval(&plan)?))
        }
        crate::PlanAction::UpgradeChild { .. } => Some(ChildApproval::Upgrade(
            crate::managed::upgrade::approval(&plan)?,
        )),
        _ => None,
    };
    let network_id = plan.network.binding_id()?;
    let approved_controller = plan.application_controller().to_owned();
    Ok((
        FleetOperation {
            store_root: plan
                .store_root()
                .or_else(|| plan.store_upgrade_root())
                .map(|root| root.canister.clone()),
            slot: plan.management().map(|owner| owner.slot),
            child_approval,
            deployment: plan.deployment,
            operation: id.into(),
            network_id,
            network: label(&plan.network),
            canister,
            approved_module: plan.artifact.sha256,
            approved_bytes: plan.artifact.bytes,
            approved_controller,
            effects,
            receipt_retained: receipt.is_some(),
            approval_expired: now >= plan.expires_at_ns,
        },
        plan.network,
    ))
}

pub(crate) async fn observe(
    client: &ic_platform::native::ReadClient,
    canister: &str,
) -> Result<(String, Vec<String>)> {
    let principal = network::principal(canister)?;
    let module = crate::operation::module(client, principal).await?;
    let (expiry, time) = network::context()?;
    let observation = network::bounded(client.read_canister(principal, expiry, time, 10)).await?;
    Ok((
        module,
        observation
            .controllers()
            .iter()
            .map(|value| value.to_text())
            .collect(),
    ))
}

fn select_managers(
    operations: &[FleetOperation],
    targets: &BTreeMap<(String, String), Network>,
    mut selected: BTreeMap<(String, String), Network>,
) -> Result<BTreeMap<(String, String), Network>> {
    for operation in operations {
        if let Some(manager) = operation.management_owner() {
            let key = (operation.network_id.clone(), manager.to_owned());
            let network = targets
                .get(&key)
                .ok_or_else(|| Error::Invalid("planned Root has no network binding".into()))?;
            selected.insert(key, network.clone());
        }
    }
    if selected.len() > 16 {
        return Err(Error::Invalid(
            "at most sixteen network-bound managers per snapshot".into(),
        ));
    }
    Ok(selected)
}

fn empty_report(report: &canic_management_protocol::Status) -> bool {
    report
        == &canic_management_protocol::Status {
            stable_pages: report.stable_pages,
            ..Default::default()
        }
}

fn check_report(
    operations: &[&FleetOperation],
    manager: &str,
    upgrades: &SlotUpgrades<'_>,
    report: &canic_management_protocol::Status,
) -> Result<()> {
    if report
        .approval
        .as_ref()
        .is_some_and(|approval| approval.manager != manager)
    {
        return Err(Error::Invalid(
            "reported approval names another manager".into(),
        ));
    }
    let empty = empty_report(report);
    if !empty
        && operations
            .iter()
            .filter_map(|operation| operation.creation())
            .any(|approval| report.approval.as_ref() != Some(approval))
    {
        return Err(Error::Invalid("Root report differs from retained child approval; reported child not admitted to inventory".into()));
    }
    let first = upgrades
        .first
        .map_err(|reason| Error::Invalid(reason.into()))?;
    if !empty
        && first.is_some_and(|approval| {
            report.worker.as_ref() != Some(&approval.child)
                || report
                    .approval
                    .as_ref()
                    .is_none_or(|creation| creation.module_hash != approval.previous_module)
        })
    {
        return Err(Error::Invalid("Root creation report differs from retained upgrade target; reported child not admitted to inventory".into()));
    }
    if let Some(child) = &report.worker {
        let child = network::principal(child)?;
        if child == network::principal(manager)?
            || child == network::principal("aaaaa-aa")?
            || child == network::principal("2vxsx-fae")?
        {
            return Err(Error::Invalid(
                "reported child is not a distinct canister".into(),
            ));
        }
    }
    Ok(())
}

fn check_upgrade_report(
    expected: &canic_management_protocol::upgrade::Approval,
    report: &canic_management_protocol::upgrade::Status,
) -> Result<()> {
    if report != &Default::default() && report.approval.as_ref() != Some(expected) {
        return Err(Error::Invalid(
            "Root upgrade report differs from retained approval".into(),
        ));
    }
    Ok(())
}

type RetainedUpgrade<'a> = (
    &'a FleetOperation,
    &'a canic_management_protocol::upgrade::Approval,
);

struct SlotUpgrades<'a> {
    first:
        std::result::Result<Option<&'a canic_management_protocol::upgrade::Approval>, &'static str>,
    tip: Option<RetainedUpgrade<'a>>,
}

type SlotHistory<'a> = BTreeMap<ChildId, Vec<&'a FleetOperation>>;

fn operation_index(
    operations: &[FleetOperation],
) -> BTreeMap<&str, BTreeMap<&str, SlotHistory<'_>>> {
    let mut owners = BTreeMap::<_, BTreeMap<_, SlotHistory>>::new();
    for op in operations {
        if let (Some(manager), Some(slot)) = (op.management_owner(), op.slot) {
            owners
                .entry(op.network_id.as_str())
                .or_default()
                .entry(manager)
                .or_default()
                .entry(slot)
                .or_default()
                .push(op);
        }
    }
    owners
}

fn slot_upgrades<'a>(operations: &[&'a FleetOperation]) -> SlotUpgrades<'a> {
    let mut matching: Vec<_> = operations
        .iter()
        .copied()
        .filter_map(|op| Some((op, op.upgrade()?)))
        .collect();
    matching.sort_by_key(|(_, approval)| approval.execute_at_ns);
    SlotUpgrades {
        first: validate_upgrade_order(&matching).map(|()| matching.first().map(|(_, a)| *a)),
        tip: matching.last().copied(),
    }
}

fn validate_upgrade_order(
    operations: &[RetainedUpgrade<'_>],
) -> std::result::Result<(), &'static str> {
    for [(operation, previous), (_, next)] in operations.array_windows() {
        if !operation.receipt_retained
            || previous.child != next.child
            || previous.module_hash != next.previous_module
            || previous.execute_at_ns >= next.execute_at_ns
        {
            return Err(
                "multiple retained upgrades do not form a completed predecessor chain; no upgrade queried",
            );
        }
    }
    Ok(())
}

async fn query_status<I: serde::Serialize, O: serde::de::DeserializeOwned>(
    client: &ic_platform::native::ReadClient,
    manager: &str,
    name: &str,
    method: u64,
    input: &I,
) -> Result<O> {
    let frame = |direction| canic::method::Frame { method, direction };
    let args = canic::method::encode_frame(
        input,
        frame(ic_wire::Direction::Request),
        canic_management_protocol::LIMITS,
    )
    .map_err(supplier)?;
    let reply = network::query(client, network::principal(manager)?, name, &args).await?;
    canic::method::decode_frame(
        &reply,
        frame(ic_wire::Direction::Response),
        canic_management_protocol::LIMITS,
    )
    .map_err(supplier)
}

async fn observe_upgrade(
    upgrades: &SlotUpgrades<'_>,
    manager: &str,
    slot: ChildId,
    client: &ic_platform::native::ReadClient,
    deadline: tokio::time::Instant,
) -> Option<FleetUpgrade> {
    let (operation, approval) = upgrades.tip?;
    let result = if let Err(reason) = upgrades.first {
        Err(Error::Invalid(reason.into()).to_string())
    } else {
        budgeted_observation(
            deadline,
            Duration::from_secs(5),
            "manager observation budget exhausted; upgrade not observed",
            "upgrade observation timed out",
            async {
                let selector = children::StatusRequest::Upgrade(children::Request {
                    slot,
                    value: Some(approval.clone()),
                });
                let children::ObservedStatus::Upgrade(report) = query_status(
                    client,
                    manager,
                    "child_status",
                    children::READ_STATUS,
                    &selector,
                )
                .await?
                else {
                    return Err(Error::Invalid("expected child upgrade status".into()));
                };
                check_upgrade_report(approval, &report)?;
                Ok(report)
            },
        )
        .await
    };
    let (reported, observation_error) = match result {
        Ok(report) => (Some(report), None),
        Err(error) => (None, Some(error)),
    };
    // Public upgrade reports never add identities or mutate operation custody.
    Some(FleetUpgrade {
        operation: operation.operation.clone(),
        reported,
        observation_error,
    })
}

pub(crate) struct Inventory {
    pub records: Vec<(FleetOperation, Network)>,
    pub issues: Vec<String>,
}

pub(crate) fn inventory(
    root: &Path,
    missing_allowed: bool,
    started_at_ns: u64,
) -> Result<Inventory> {
    let (ids, mut issues) = operation_ids(root, missing_allowed)?;
    let mut records = Vec::new();
    for id in ids {
        let result = (|| {
            if crate::fleet_plan::exists(&root.join(&id))? {
                let _store = crate::store::Store::open(root)?;
                crate::fleet_plan::inventory(&root.join(&id), &id, started_at_ns)
            } else {
                // Publication has no deployed identity or deployment-slot reservation.
                // Admit its retained plan/bytes before excluding it from canister inventory.
                let _store = crate::store::Store::open(root)?;
                let dir = root.join(&id);
                let (plan, bytes) = crate::plan::load(&dir, &id)?;
                if plan.application_call().is_some()
                    || plan.auth().is_some()
                    || plan.publication().is_some()
                    || plan.removal().is_some()
                {
                    return Ok(vec![]);
                }
                let state = operation::status_loaded(&dir, &id, plan, &bytes)?;
                local_operation_status(&dir, &id, started_at_ns, state).map(|record| vec![record])
            }
        })();
        match result {
            Ok(mut found) => records.append(&mut found),
            Err(error) => issues.push(format!("{id}: {error}")),
        }
    }
    Ok(Inventory { records, issues })
}

pub(crate) fn operation_ids(
    root: &Path,
    missing_allowed: bool,
) -> Result<(Vec<String>, Vec<String>)> {
    let mut ids = Vec::new();
    let mut issues = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && missing_allowed => None,
        Err(error) => return Err(supplier(error)),
    };
    for entry in entries.into_iter().flatten() {
        let entry = entry.map_err(supplier)?;
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue };
        if !crate::is_lower_hex_32(id) {
            continue;
        }
        if !entry.file_type().map_err(supplier)?.is_dir() {
            issues.push(format!("{id}: operation path is not a regular directory"));
        } else {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    Ok((ids, issues))
}

/// Observe locally retained deployments using anonymous certified metadata reads.
///
/// No signer, update call, reconciliation or retry is invoked. Each target has a
/// five-second observation limit inside a thirty-second total network budget.
/// Local records are sampled separately; this is neither an atomic snapshot nor
/// complete Fleet discovery. Application readiness and cycles are not observed.
///
/// # Errors
/// Refuses unreadable inventory. Individual
/// corrupt records and unavailable targets are retained as explicit partial results.
pub async fn fleet(root: &Path) -> Result<Fleet> {
    fleet_with_config(root, None).await
}

async fn budgeted_observation<T>(
    deadline: tokio::time::Instant,
    cap: Duration,
    exhausted: &str,
    timed_out: &str,
    query: impl Future<Output = Result<T>>,
) -> std::result::Result<T, String> {
    let now = tokio::time::Instant::now();
    let cutoff = deadline.min(now + cap);
    let result = if cutoff <= now {
        Err(Error::Blocked(exhausted.into()))
    } else {
        tokio::time::timeout_at(cutoff, query)
            .await
            .map_err(|_| Error::Blocked(timed_out.into()))
            .and_then(|value| value)
    };
    result.map_err(|error| error.to_string().chars().take(500).collect())
}

/// Observe a configured fleet, including undeployed named slots in its declaration.
///
/// # Errors
/// Refuses invalid configuration and unreadable inventory.
pub async fn fleet_with_config(
    root: &Path,
    configuration: Option<&crate::SelectedFleet>,
) -> Result<Fleet> {
    fleet_with_identity(root, configuration, None).await
}

/// Collect the same fleet view with optional controller-authenticated child discovery.
/// # Errors
/// Returns configuration, identity and journal errors.
pub async fn fleet_with_identity(
    root: &Path,
    configuration: Option<&crate::SelectedFleet>,
    identity: Option<&crate::InspectionSession>,
) -> Result<Fleet> {
    fleet_snapshot(root, configuration, identity, None).await
}

/// Collect one snapshot, optionally including the named subnet Roots in its observation deadline.
/// # Errors
/// Returns configuration, identity and journal errors.
pub async fn fleet_snapshot(
    root: &Path,
    configuration: Option<&crate::SelectedFleet>,
    identity: Option<&crate::InspectionSession>,
    app: Option<&crate::AppConfig>,
) -> Result<Fleet> {
    if let Some(config) = configuration {
        config.validate()?;
    }
    let anonymous;
    let session = if let Some(session) = identity {
        session
    } else {
        anonymous = crate::InspectionSession::new(None)?;
        &anonymous
    };
    let started_at_ns = crate::now()?;
    let Inventory {
        records,
        mut issues,
    } = inventory(root, configuration.is_some(), started_at_ns)?;
    let known = configuration
        .map(|config| config.known_targets(&records))
        .unwrap_or_default();
    let mut operations = Vec::new();
    let mut targets = BTreeMap::new();
    for (operation, network) in records {
        let id = &operation.operation;
        if let Some(config) = configuration {
            if !config.contains(&operation, &network, &known) {
                if operation.deployment.is_none() && operation.canister.is_none() {
                    issues.push(format!("{id}: unassigned legacy operation remains in this journal; inspect with canic fleet status --state-dir JOURNAL {id}"));
                }
                continue;
            }
            if config.config.network != network {
                issues.push(format!("{id}: retained deployment network differs from fleet configuration; original evidence is preserved"));
            }
        }
        if let Some(manager) = operation.management_owner() {
            targets.insert(
                (operation.network_id.clone(), manager.to_owned()),
                network.clone(),
            );
        }
        if let Some(owner) = &operation.store_root {
            targets.insert(
                (operation.network_id.clone(), owner.clone()),
                network.clone(),
            );
        }
        if let Some(canister) = &operation.canister {
            targets.insert((operation.network_id.clone(), canister.clone()), network);
        }
        operations.push(operation);
    }
    let mut selected = BTreeMap::new();
    if let Some(config) = configuration {
        let network_id = config.config.network.binding_id()?;
        for (slot, declaration) in &config.config.canisters {
            if let Some(id) = &declaration.id {
                if declaration.canister_type.as_deref() == Some("root")
                    && declaration.parent.is_none()
                {
                    selected.insert(
                        (network_id.clone(), id.clone()),
                        config.config.network.clone(),
                    );
                }
                targets.insert(
                    (network_id.clone(), id.clone()),
                    config.config.network.clone(),
                );
                if operations.iter().any(|operation| {
                    operation.deployment.as_ref().is_some_and(|name| {
                        name.fleet == config.fleet
                            && name.app == config.app
                            && name.canister == *slot
                    }) && (operation.network_id != network_id
                        || operation.canister.as_ref() != Some(id))
                }) {
                    issues.push(format!("{slot}: configured identity conflicts with a retained named operation; original evidence is preserved"));
                }
            }
        }
    }
    let selected = select_managers(&operations, &targets, selected)?;
    let metric_targets = selected.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut installations = BTreeMap::new();
    let mut completed_inventories = std::collections::BTreeSet::new();
    if let Some(identity) = identity {
        if selected.is_empty() {
            return Err(Error::Invalid(
                "authenticated inventory needs a bound Root".into(),
            ));
        }
        for ((binding, root), network) in &selected {
            use canic::method::Contract;
            use children::ListChildren;
            let client = identity.client(network, root)?;
            let mut cursor = None;
            loop {
                let page = budgeted_observation(
                    deadline,
                    Duration::from_secs(5),
                    "inventory budget exhausted",
                    "inventory query timed out",
                    async {
                        let request = ListChildren::encode_request(&cursor).map_err(supplier)?;
                        let bytes = client
                            .query(ListChildren::NAME, &request, Duration::from_secs(5))
                            .await?;
                        ListChildren::decode_reply(&bytes).map_err(supplier)
                    },
                )
                .await;
                let (rows, next) = match page {
                    Ok(page) => page,
                    Err(error) => {
                        issues.push(format!("{root}: child inventory incomplete: {error}"));
                        break;
                    }
                };
                if next.is_some_and(|next| Some(next) <= cursor)
                    || rows.windows(2).any(|pair| pair[0].slot >= pair[1].slot)
                    || rows.iter().any(|child| {
                        Some(child.slot) <= cursor
                            || next.is_some_and(|last| child.slot > last)
                            || network::principal(&child.canister).is_err()
                            || &child.canister == root
                    })
                {
                    issues.push(format!("{root}: invalid child inventory page"));
                    break;
                }
                for child in rows {
                    let key = (binding.clone(), child.canister.clone());
                    targets.insert(key.clone(), network.clone());
                    installations.insert(key, child);
                }
                if next.is_none() {
                    completed_inventories.insert((binding.clone(), root.clone()));
                    break;
                }
                cursor = next;
            }
        }
    }
    let spare_counts = if let Some(config) = configuration {
        match budgeted_observation(
            deadline,
            Duration::from_secs(2),
            "snapshot budget exhausted; standby pool not observed",
            "standby pool observation timed out",
            spares::observe(config, &operations),
        )
        .await
        {
            Ok(value) => value,
            Err(error) => {
                issues.push(format!("Fleet spares: {error}"));
                None
            }
        }
    } else {
        None
    };
    let mut histories = operation_index(&operations);
    let mut managers = Vec::new();
    for ((network_id, manager), network) in selected {
        let client = session.network_client(&network)?;
        // Creation and upgrade share this owner's existing five-second budget.
        let owner_deadline = deadline.min(tokio::time::Instant::now() + Duration::from_secs(5));
        let mut retained = histories
            .get_mut(network_id.as_str())
            .and_then(|owners| owners.remove(manager.as_str()))
            .unwrap_or_default();
        let complete = completed_inventories.contains(&(network_id.clone(), manager.clone()));
        let mut discovery = (!complete).then_some(0usize);
        while let Some(id) = discovery
            .and_then(ChildId::service)
            .or_else(|| retained.first_key_value().map(|(slot, _)| *slot))
        {
            let records = retained.remove(&id);
            let requested = records.is_some();
            let records = records.as_deref().unwrap_or_default();
            let ordinal = discovery;
            if let Some(index) = &mut discovery {
                *index += 1;
            }
            let upgrades = slot_upgrades(records);
            let report = budgeted_observation(
                owner_deadline,
                Duration::from_secs(5),
                "manager observation budget exhausted; creation not observed",
                "manager observation timed out",
                async {
                    let children::ObservedStatus::Creation(report) = query_status(
                        &client,
                        &manager,
                        "child_status",
                        children::READ_STATUS,
                        &children::StatusRequest::Creation(id),
                    )
                    .await?
                    else {
                        return Err(Error::Invalid("expected child creation status".into()));
                    };
                    check_report(records, &manager, &upgrades, &report)?;
                    Ok::<_, Error>(report)
                },
            )
            .await;
            if report.as_ref().map_or(true, empty_report) {
                discovery = None;
                if !requested {
                    if let (Err(error), Some(index)) = (&report, ordinal) {
                        issues.push(format!(
                            "{manager} on {network_id}: permanent service slot {} unknown: {error}",
                            index + 1
                        ));
                    }
                    continue;
                }
            }
            let (reported, observation_error) = match report {
                Ok(report) => {
                    if let Some(child) = &report.worker {
                        targets.insert((network_id.clone(), child.clone()), network.clone());
                    }
                    (Some(report), None)
                }
                Err(error) => (None, Some(error)),
            };
            let upgrade = observe_upgrade(&upgrades, &manager, id, &client, owner_deadline).await;
            managers.push(FleetManager {
                slot: id,
                network_id: network_id.clone(),
                manager: manager.clone(),
                reported,
                observation_error,
                upgrade,
            });
        }
    }
    let sizes: BTreeMap<_, _> = operations
        .iter()
        .map(|op| (op.approved_module.as_str(), op.approved_bytes))
        .collect();
    let mut canisters = Vec::new();
    let stores = stores::collect(&operations, &targets, deadline).await?;
    for ((network_id, canister), network) in targets {
        let result = budgeted_observation(
            deadline,
            Duration::from_secs(5),
            "snapshot network budget exhausted; target not observed",
            "observation timed out; current state is unknown",
            async { observe(&session.network_client(&network)?, &canister).await },
        )
        .await;
        let (module_hash, controllers, observation_error) = match result {
            Ok((module, controllers)) => (Some(module), Some(controllers), None),
            Err(error) => (None, None, Some(error)),
        };
        let availability = if let Some(identity) = identity {
            let result = budgeted_observation(
                deadline,
                Duration::from_secs(3),
                "runtime budget exhausted",
                "runtime query timed out",
                async { Ok(identity.client(&network, &canister)?.runtime().await) },
            )
            .await;
            Some(result.unwrap_or_else(Availability::Unknown))
        } else {
            None
        };
        canisters.push(FleetCanister {
            availability,
            installation: installations.remove(&(network_id.clone(), canister.clone())),
            network_id,
            network: label(&network),
            canister,
            observed_at_ns: crate::now()?,
            wasm_bytes: module_hash
                .as_deref()
                .and_then(|hash| sizes.get(hash).copied()),
            module_hash,
            controllers,
            observation_error,
        });
    }
    let metrics = metrics::collect(&metric_targets, deadline).await;
    let frontend_listening = if let Some(port) = configuration.and_then(|c| c.frontend_port) {
        match tokio::time::timeout(
            std::time::Duration::from_millis(500),
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port.get())),
        )
        .await
        {
            Ok(Ok(_)) => Some(true),
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => Some(false),
            _ => None,
        }
    } else {
        None
    };
    let stages = match configuration
        .map(|f| crate::deployment::stage_status(root, f))
        .transpose()
    {
        Ok(value) => value.flatten(),
        Err(e) => {
            issues.push(e.to_string());
            None
        }
    };
    let subnets = match (app, configuration) {
        (Some(app), Some(initial))
            if app
                .fleets
                .get(&initial.fleet)
                .is_some_and(|f| f.subnets.len() > 1) =>
        {
            subnet_rows(app, initial, root, deadline).await
        }
        _ => Vec::new(),
    };
    Ok(Fleet {
        stages,
        frontend_listening,
        placement_warning: None,
        configuration: configuration.cloned(),
        started_at_ns,
        finished_at_ns: crate::now()?,
        scope: "local deployment journal, configured identities, journaled and configured Roots",
        canisters,
        operations,
        issues,
        managers,
        metrics,
        stores,
        spare_counts,
        subnets,
        wallet: None,
    })
}
