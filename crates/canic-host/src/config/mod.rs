//! Local application declarations. Names describe deployments; they grant no authority.

#[cfg(test)]
mod tests;

mod discovery;
mod edit;
pub(crate) mod preparation;
pub use edit::{
    add_app_canister, bind_canister, init_app, init_config, init_fleet, init_local_fleet,
};
mod funding;
mod snapshots;
pub use snapshots::SnapshotConfig;
mod subnets;
pub use subnets::{RoutingGroup, SubnetInstance, SubnetTemplate};
mod supplied;
pub(super) use supplied::{SourceApp, SourceConfig};
pub(crate) mod sharding;

use crate::{Error, Network, Plan, PlanInput, Result, plan, store, supplier};
pub use discovery::{DiscoveredConfig, discover_configs, init_workspace_app, resolve_config_path};
pub use funding::{ChildTopUp, parse_creation_budget};
use serde::{Deserialize, Serialize};
pub use sharding::{
    PoolGrant, RegistryConfig, ShardPoolConfig, SingletonConfig, StandbyPoolConfig,
    WorkerPoolConfig,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const MAX_CONFIG_BYTES: usize = 32 * 1024;

/// Applications and their independently selected deployment fleets.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "SourceConfig")]
pub struct Config {
    /// Logical applications; each owns zero or more fleets.
    pub apps: BTreeMap<String, AppConfig>,
}

/// One logical application, which may have multiple deployed instances.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    /// Reusable application service subtrees for named fleet subnets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subnet_templates: BTreeMap<String, SubnetTemplate>,
    /// Reusable canister definitions shared by every fleet of this app.
    pub canisters: BTreeMap<String, CanisterDefinition>,
    /// Named deployments; an application can be defined and built without any.
    #[serde(default)]
    pub fleets: BTreeMap<String, FleetDeclaration>,
}

/// Application-owned topology and optional artifact input; never deployment authority.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CanisterDefinition {
    /// Application responsibility, independent of controllers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub canister_type: Option<String>,
    /// Immediate parent definition in this app; no implicit controller or spawn grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Wasm input relative to the config file; exact bytes are retained by planning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm: Option<PathBuf>,
    /// Local Cargo recipe; no build input grants deployment authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildInput>,
}

/// Explicit workspace manifest and package for an app-owned build.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BuildInput {
    /// Provider-owned Candid exports keyed by exact IC method name, with their export modes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub candid_exports: BTreeMap<String, String>,
    /// Workspace manifest, relative to the config file unless absolute.
    pub manifest: PathBuf,
    /// Cargo package producing one Wasm library.
    pub package: String,
    /// Cargo features selected for the Wasm library build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Optional app-owned native command codec binary target, built beside the Wasm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
}

/// Fleet-owned observation binding; no application topology or artifact overrides.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CanisterBinding {
    /// Existing identity for observation; does not prove existence or control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Operator-selected placement for creation of this Root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subnet: Option<String>,
}

/// A local simulator can be declared before it has an address or trust anchor.
/// Only a fully bound network can enter a deployment plan or journal.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FleetNetwork {
    /// Existing network and trust data, with the same encoding as retained plans.
    Bound(Network),
    /// A local simulator that has not been started.
    Unbound(UnboundLocal),
}

/// Exact declaration of a local fleet without runtime bindings.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum UnboundLocal {
    /// Empty by design. Partial trust data is invalid.
    Local {},
}

/// Lifetime policy for a simulator created for one test run.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FleetLifetime {
    /// Start a fresh local simulator and discard it after the run.
    Ephemeral,
}

impl FleetPolicy {
    pub(crate) fn set_local_deadline(&mut self, deadline: u64) {
        for pool in &mut self.shard_pools {
            pool.expires_at_ns = Some(deadline);
        }
        if let Some(registry) = &mut self.registry {
            registry.expires_at_ns = Some(deadline);
        }
    }
    pub(crate) fn begin_review_window(&mut self, now: u64) -> Result<()> {
        if let Some(seconds) = self.review_window_secs {
            let deadline = now
                .checked_add(
                    seconds
                        .checked_mul(1_000_000_000)
                        .ok_or_else(|| Error::Invalid("local placement window overflow".into()))?,
                )
                .ok_or_else(|| Error::Invalid("local placement deadline overflow".into()))?;
            self.set_local_deadline(deadline);
        }
        Ok(())
    }

    pub(crate) fn coordinator_cycles(&self) -> Option<u64> {
        self.coordinator.as_ref().map(|c| c.cycles)
    }

    pub(crate) fn dynamic_components(&self) -> std::collections::BTreeSet<&str> {
        self.shard_pools
            .iter()
            .map(|pool| pool.component.as_str())
            .chain(self.worker_pools.iter().map(|pool| pool.component.as_str()))
            .chain(self.registry.iter().map(|pool| pool.component.as_str()))
            .chain(
                self.registry
                    .iter()
                    .filter_map(|pool| pool.singleton.as_ref())
                    .map(|rule| rule.component.as_str()),
            )
            .collect()
    }
}

/// Presence of the fleet coordinator table selects one operator-controlled Coordinator.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorConfig {
    /// Creation debit ceiling, including fees. Defaults to one trillion cycles.
    #[serde(
        default = "default_coordinator_cycles",
        deserialize_with = "funding::coordinator_cycles"
    )]
    pub cycles: u64,
}

impl CoordinatorConfig {
    pub(crate) fn validate_cycles(cycles: u64) -> std::result::Result<(), String> {
        if !(500_000_000_000..=canic_management_protocol::MAX_CREATION_BUDGET).contains(&cycles) {
            return Err(format!(
                "coordinator.cycles = {cycles}; expected 0.5T through 100T"
            ));
        }
        Ok(())
    }
}

const fn default_coordinator_cycles() -> u64 {
    1_000_000_000_000
}

/// Fleet policy copied unchanged when resolving a deployment configuration.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FleetPolicy {
    /// Direct services included in routing groups on this projected subnet instance.
    #[serde(skip)]
    pub routing_services: std::collections::BTreeSet<String>,
    /// Derived instance identity for an exact subnet deployment approval.
    #[serde(skip)]
    pub subnet_instance: Option<String>,
    /// Total creation allocations for selected permanent local services, in cycles.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub local_service_cycles: BTreeMap<String, u64>,
    /// Reviewed Auth terms keyed by the exact placement component.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pool_auth: BTreeMap<String, crate::PoolAuthConfig>,
    /// Relative growth window validated against the managed local operator binding.
    #[serde(skip)]
    pub review_window_secs: Option<u64>,
    /// Operator-funded creation budget for the optional fleet Coordinator, including fees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<CoordinatorConfig>,
    /// Per-fleet snapshot download policy for application canisters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshots: Option<SnapshotConfig>,
    /// Optional install-time policy for explicitly selected application types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_policy: Option<crate::ReceiverPolicy>,
    /// Fresh application install bytes for permanent services, relative to canic.toml.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub service_install_args: BTreeMap<String, PathBuf>,
    /// Direct child components eligible for subsequent top-ups by their declared parent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top_up_children: Vec<ChildTopUp>,
    /// Named services and topology-installed Auth shards whose installation pins the fleet Root's role key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attestation_receivers: Vec<String>,
    /// Fleet-wide limit on occupied child and reserve slots on this managed subnet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subnet_child_limit: Option<u32>,
    /// Explicit opt-in for a numbered ceiling above the default subnet backstop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_large_subnet: bool,
    /// Registry assigning one dedicated child per application key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<RegistryConfig>,
    /// Named worker allowances, each bound to its component and parent hub.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worker_pools: Vec<WorkerPoolConfig>,
    /// Independent grants for named shared-shard components.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shard_pools: Vec<ShardPoolConfig>,
}

/// Trusted application setup for a persistent local development fleet.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalFixture {
    /// Application executable relative to the configuration file.
    pub program: PathBuf,
    /// Application-owned setup inputs. Canic grants no IC authority from these settings.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
}

/// Foreground web server for an explicitly opened persistent local fleet.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalFrontend {
    /// Executable relative to the directory containing canic.toml.
    pub program: PathBuf,
    /// Registered browser origin is http://localhost:PORT/.
    pub port: std::num::NonZeroU16,
}

/// Deployment inputs for one instance of an app's shared definitions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FleetDeclaration {
    /// Named HRW groups spanning all instances of a selected template.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub routing_groups: BTreeMap<String, RoutingGroup>,
    /// Named subnet instance that owns the original fleet bootstrap journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_subnet: Option<String>,
    /// Operator-selected template instances with independent placement approvals.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subnets: BTreeMap<String, SubnetInstance>,
    /// Override the default seven-day window for first-start local shard and registry approvals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_placement_window_secs: Option<u64>,
    /// Application frontend selected by interactive startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_frontend: Option<LocalFrontend>,
    /// Optional application-owned local initialization and readiness check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_fixture: Option<LocalFixture>,
    /// Policies shared by the declaration and the resolved fleet.
    #[serde(flatten)]
    pub policy: FleetPolicy,
    /// Opt in to a run-owned local simulator and temporary journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifetime: Option<FleetLifetime>,
    /// Subnet standby pool maintenance and unassigned external candidates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standby_pool: Option<StandbyPoolConfig>,
    /// Exact receiver enrollments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<crate::AuthConfig>,
    /// Explicit deployment network and trust anchor.
    pub network: FleetNetwork,
    /// Journal path relative to the config file unless absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<PathBuf>,
    /// Existing identities by app definition name; absent entries remain unbound.
    #[serde(default)]
    pub canisters: BTreeMap<String, CanisterBinding>,
}

impl FleetDeclaration {
    fn validate_coordination(&self, app: &str, fleet: &str) -> Result<()> {
        if let Some(cycles) = self.policy.coordinator_cycles() {
            CoordinatorConfig::validate_cycles(cycles)
                .map_err(|e| Error::Invalid(format!("apps.{app}.fleets.{fleet}.{e}")))?;
        } else {
            let subnets: std::collections::BTreeSet<_> = self
                .canisters
                .values()
                .filter_map(|slot| slot.subnet.as_deref())
                .collect();
            if subnets.len() > 1 {
                return Err(Error::Invalid(format!(
                    "apps.{app}.fleets.{fleet} declares multiple placement subnets {subnets:?}; add [apps.{app}.fleets.{fleet}.coordinator]"
                )));
            }
        }
        Ok(())
    }
}

/// Resolved app definitions and fleet bindings used by planning and observation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FleetConfig {
    /// Policies shared by the declaration and the resolved fleet.
    #[serde(flatten)]
    pub policy: FleetPolicy,
    /// Subnet standby pool maintenance and unassigned external candidates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standby_pool: Option<canic_management_protocol::stored::StandbyPolicy>,
    /// Exact receiver enrollments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<crate::AuthConfig>,
    /// Explicit deployment network and trust anchor.
    pub network: Network,
    /// Existing journal, relative to the configuration file unless absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<PathBuf>,
    /// Named canisters belonging to this fleet.
    pub canisters: BTreeMap<String, CanisterConfig>,
}

/// The selected app and fleet, retained in each observation snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SelectedFleet {
    /// Declared local application frontend port, when configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontend_port: Option<std::num::NonZeroU16>,
    /// Logical application name.
    pub app: String,
    /// Fleet name within the application.
    pub fleet: String,
    /// Deployment configuration for this fleet only.
    pub config: FleetConfig,
}

/// A local slot declaration. An existing identity grants no deployment authority.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CanisterConfig {
    /// Existing canister to observe; blocks new creation in this slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Approved target subnet for a new fleet Root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subnet: Option<String>,
    /// Application responsibility, independent of IC controller relationships.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "type")]
    pub canister_type: Option<String>,
    /// Immediate parent slot in this fleet's declared application tree.
    /// This declaration grants no creation, management or routing authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// App-owned Wasm input, relative to the configuration file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm: Option<PathBuf>,
}

/// Names retained inside the approved deployment plan.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentName {
    /// Fleet name at planning time. Field order preserves existing plan digests.
    pub fleet: String,
    /// App name at planning time.
    pub app: String,
    /// Canister slot name at planning time.
    pub canister: String,
}

pub(crate) fn positive_count<T: Copy + Ord + std::fmt::Display + From<u8>>(
    field: &str,
    value: T,
    max: T,
) -> Result<()> {
    if value < T::from(1) || value > max {
        return Err(Error::Invalid(format!(
            "{field} = {value}; supported range is 1..={max}"
        )));
    }
    Ok(())
}

pub(crate) fn name(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::Invalid(format!(
            "{value:?} is invalid; names must be 1–64 ASCII letters, digits, hyphens or underscores"
        )));
    }
    Ok(())
}

impl DeploymentName {
    pub(crate) fn validate(&self) -> Result<()> {
        name(&self.fleet)?;
        name(&self.app)?;
        name(&self.canister)
    }
}

impl AppConfig {
    fn validate_coordination(&self, name: &str) -> Result<()> {
        for (fleet, declaration) in &self.fleets {
            declaration.validate_coordination(name, fleet)?;
        }
        Ok(())
    }
}

impl Config {
    /// Validate bounded application/fleet declarations before use.
    ///
    /// # Errors
    /// Refuses unsupported formats, invalid names, networks or oversized declarations.
    pub fn validate(&self) -> Result<()> {
        for (name, app) in &self.apps {
            app.validate_coordination(name)?;
        }
        self.validate_definitions()
    }

    fn from_source(source: SourceConfig) -> Result<Self> {
        let config = Self::try_from(source)?;
        config.validate_definitions()?;
        Ok(config)
    }

    fn validate_definitions(&self) -> Result<()> {
        positive_count("number of apps", self.apps.len(), 16)?;
        let mut membership = BTreeMap::new();
        for (app, definition) in &self.apps {
            name(app)?;
            for (slot, canister) in &definition.canisters {
                if slot == "coordinator" || canister.canister_type.as_deref() == Some("coordinator")
                {
                    return Err(Error::Invalid(format!(
                        "apps.{app}.canisters.{slot} uses the reserved Coordinator name; enable the fleet coordinator table"
                    )));
                }
                if let Some(build) = &canister.build {
                    name(&build.package)?;
                    for (method, mode) in &build.candid_exports {
                        if method.is_empty()
                            || !matches!(mode.as_str(), "query" | "composite_query" | "update")
                        {
                            return Err(Error::Invalid(format!(
                                "apps.{app}.canisters.{slot}.build.candid_exports[{method:?}] = {mode:?}; expected a nonempty method name and query, composite_query or update"
                            )));
                        }
                    }
                    for feature in &build.features {
                        if let Some((dependency, feature)) = feature.split_once('/') {
                            name(dependency)?;
                            name(feature)?;
                        } else {
                            name(feature)?;
                        }
                    }
                    if let Some(client) = &build.client {
                        name(client)?;
                    }
                    if build.manifest.as_os_str().is_empty() {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.canisters.{slot}.build.manifest = \"\"; expected a workspace manifest path"
                        )));
                    }
                    if canister.wasm.is_none() {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.canisters.{slot}.wasm is missing; a build recipe requires a Wasm output path"
                        )));
                    }
                }
            }
            validate_canisters(&definition.resolve_canisters(&BTreeMap::new()))?;
            definition.validate_templates(app)?;
            if definition.fleets.len() > 16 {
                return Err(Error::Invalid(format!(
                    "apps.{app} has {} fleets; maximum is 16",
                    definition.fleets.len()
                )));
            }
            for (fleet, config) in &definition.fleets {
                name(fleet)?;
                let context = |error| match error {
                    Error::Invalid(message) => {
                        Error::Invalid(format!("apps.{app}.fleets.{fleet}: {message}"))
                    }
                    other => other,
                };
                if !config.subnets.is_empty()
                    || config.initial_subnet.is_some()
                    || !config.routing_groups.is_empty()
                {
                    definition
                        .validate_instances(app, fleet, config)
                        .map_err(context)?;
                    continue;
                }
                for pool in &config.policy.worker_pools {
                    if pool.local_no_expiry
                        && (pool.expires_at_ns.is_some()
                            || config.lifetime.is_some()
                            || matches!(config.network, FleetNetwork::Bound(Network::Mainnet)))
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.worker_pools[{}].local_no_expiry = true requires a persistent local fleet and no expires_at_ns (supplied {:?})",
                            pool.component, pool.expires_at_ns
                        )));
                    }
                }
                if let Some(seconds) = config.local_placement_window_secs {
                    let invalid = |reason| {
                        Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.local_placement_window_secs = {seconds}: {reason}"
                        ))
                    };
                    // Earlier first-start bindings can carry shorter windows. Fresh approvals
                    // pass validate_review_window once the binding is known.
                    if !(1..=DEFAULT_LOCAL_PLACEMENT_WINDOW_SECS).contains(&seconds)
                        || config.lifetime.is_some()
                        || !matches!(config.network, FleetNetwork::Unbound(_))
                    {
                        return Err(invalid(
                            "expected a persistent local fleet with a window up to 604800 seconds; fresh approvals require more than five minutes",
                        ));
                    }
                    if config.policy.shard_pools.is_empty() && config.policy.registry.is_none() {
                        return Err(invalid("expected a shard pool or registry"));
                    }
                    if config.has_absolute_placement_deadline() {
                        return Err(invalid("conflicts with shard or registry expires_at_ns"));
                    }
                }
                for (slot, path) in &config.policy.service_install_args {
                    let service = definition.canisters.get(slot);
                    let selected =
                        service.is_some_and(|s| {
                            s.canister_type.as_deref() != Some("wasm-store")
                                && s.parent
                                    .as_ref()
                                    .and_then(|parent| definition.canisters.get(parent))
                                    .is_some_and(|parent| {
                                        parent.canister_type.as_deref() == Some("root")
                                    })
                                && (!config.policy.attestation_receivers.contains(slot)
                                    || config.policy.receiver_policy.as_ref().is_some_and(
                                        |policy| {
                                            s.canister_type.as_ref().is_some_and(|canister_type| {
                                                policy.canister_types.contains(canister_type)
                                            })
                                        },
                                    ))
                        });
                    if !selected || path.is_absolute() || path.as_os_str().is_empty() {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.service_install_args.{slot} = {path:?}; expected a relative file for a permanent application service directly under Root"
                        )));
                    }
                }
                if let Some(frontend) = &config.local_frontend {
                    if config.lifetime.is_some()
                        || !matches!(
                            config.network,
                            FleetNetwork::Unbound(_) | FleetNetwork::Bound(Network::Local { .. })
                        )
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.local_frontend requires a persistent local fleet"
                        )));
                    }
                    if frontend.program.as_os_str().is_empty() || frontend.program.is_absolute() {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.local_frontend.program = {:?}; expected a relative executable path",
                            frontend.program
                        )));
                    }
                }
                if let Some(fixture) = &config.local_fixture {
                    if config.lifetime.is_some()
                        || matches!(config.network, FleetNetwork::Bound(Network::Mainnet))
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.local_fixture requires a persistent local fleet"
                        )));
                    }
                    if fixture.program.as_os_str().is_empty() || fixture.program.is_absolute() {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.local_fixture.program = {:?}; expected a relative executable path",
                            fixture.program
                        )));
                    }
                }
                if !config.policy.local_service_cycles.is_empty() {
                    if config.lifetime.is_some()
                        || matches!(config.network, FleetNetwork::Bound(Network::Mainnet))
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.local_service_cycles requires a persistent local fleet"
                        )));
                    }
                    let slots = definition.resolve_slots(config)?;
                    for (name, amount) in &config.policy.local_service_cycles {
                        if !slots.get(name).is_some_and(|s| {
                            s.canister_type.as_deref() != Some("wasm-store")
                                && s.parent
                                    .as_ref()
                                    .and_then(|p| slots.get(p))
                                    .is_some_and(|p| p.canister_type.as_deref() == Some("root"))
                        }) || !(canic_management_protocol::CREATION_CYCLES
                            ..=canic_management_protocol::MAX_CREATION_BUDGET)
                            .contains(amount)
                        {
                            return Err(Error::Invalid(format!(
                                "apps.{app}.fleets.{fleet}.local_service_cycles.{name} = {amount}; expected a direct application service and 1T through 100T cycles within the fleet ceiling"
                            )));
                        }
                    }
                }
                for (name, pool) in &config.policy.pool_auth {
                    if pool.uses_installed_issuer()
                        && (config.local_fixture.is_none()
                            || config
                                .policy
                                .receiver_policy
                                .as_ref()
                                .and_then(|p| p.issuer.service())
                                .is_none())
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.pool_auth.{name}.key = installed_issuer requires local_fixture.program and receiver_policy.issuer.service"
                        )));
                    }
                }
                for grant in config.auth.iter().filter(|g| g.uses_installed_issuer()) {
                    if config.local_fixture.is_none()
                        || config
                            .policy
                            .receiver_policy
                            .as_ref()
                            .and_then(|p| p.issuer.service())
                            .is_none()
                        || grant.receiver_controller != crate::ReceiverController::Root
                        || grant.root_wasm.is_some()
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.auth receiver {:?} with key = installed_issuer requires a local fixture, named issuer and Root-controlled service",
                            grant.receiver
                        )));
                    }
                    let slots = definition.resolve_slots(config)?;
                    let policy = config
                        .policy
                        .receiver_policy
                        .as_ref()
                        .expect("validated issuer");
                    if !slots.get(&grant.receiver).is_some_and(|s| {
                        s.parent.as_deref() == Some(&policy.root)
                            && s.canister_type
                                .as_ref()
                                .is_some_and(|t| policy.canister_types.contains(t))
                    }) || config
                        .policy
                        .dynamic_components()
                        .contains(grant.receiver.as_str())
                    {
                        return Err(Error::Invalid(format!(
                            "apps.{app}.fleets.{fleet}.auth.receiver = {:?} must select a permanent service covered by receiver_policy.types",
                            grant.receiver
                        )));
                    }
                }
                if let Some(policy) = &config.policy.snapshots {
                    policy.validate().map_err(context)?;
                }
                if config.lifetime.is_some()
                    && (!matches!(config.network, FleetNetwork::Unbound(_))
                        || config.journal.is_some())
                {
                    return Err(Error::Invalid(
                        "ephemeral fleet requires an unbound local network and a run-owned journal"
                            .into(),
                    ));
                }
                if matches!(config.network, FleetNetwork::Unbound(_)) {
                    if !config.canisters.is_empty()
                        || config.auth.iter().any(|g| !g.uses_installed_issuer())
                    {
                        return Err(Error::Invalid(
                            "bind the local network before adding identities or Auth enrollment"
                                .into(),
                        ));
                    }
                    let slots = definition.resolve_slots(config).map_err(context)?;
                    validate_canisters(&slots).map_err(context)?;
                    config
                        .policy
                        .validate_slots(
                            &slots,
                            config.standby_policy().as_ref(),
                            config.local_fixture.is_some(),
                        )
                        .map_err(context)?;
                    continue;
                }
                let config = definition.resolve(config).map_err(context)?;
                config.validate().map_err(context)?;
                let network = serde_json::to_vec(&config.network).map_err(supplier)?;
                for declaration in config.canisters.values() {
                    if let Some(id) = &declaration.id {
                        let identity = crate::network::principal(id)?.to_text();
                        if let Some(owner) =
                            membership.insert((network.clone(), identity), format!("{app}/{fleet}"))
                        {
                            return Err(Error::Invalid(format!(
                                "canister is already declared in {owner} on this network; one canister cannot be a member of two fleets"
                            )));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Select an app independently of its fleets; only a unique choice may be inferred.
    ///
    /// # Errors
    /// Refuses missing or ambiguous app names and invalid configuration.
    pub fn select_app(&self, app: Option<&str>) -> Result<(&str, &AppConfig)> {
        self.validate()?;
        let (name, definition) = select(&self.apps, app, "app")?;
        Ok((name.as_str(), definition))
    }

    /// Select a fleet within its app; only a unique choice may be inferred.
    ///
    /// # Errors
    /// Refuses missing or ambiguous app/fleet names and invalid configuration.
    pub fn select(&self, app: Option<&str>, fleet: Option<&str>) -> Result<SelectedFleet> {
        let (app, definition) = self.select_app(app)?;
        let (fleet, config) = definition.fleet_declaration(fleet)?;
        Ok(SelectedFleet {
            frontend_port: config.local_frontend.as_ref().map(|frontend| frontend.port),
            app: app.to_owned(),
            fleet: fleet.to_owned(),
            config: definition.resolve(config)?,
        })
    }
}

pub(crate) fn validate_review_window(seconds: u64) -> Result<()> {
    let minimum = crate::signed::SIGNING_WINDOW_NS / 1_000_000_000 + 1;
    if !(minimum..=DEFAULT_LOCAL_PLACEMENT_WINDOW_SECS).contains(&seconds) {
        return Err(Error::Invalid(format!(
            "local_placement_window_secs = {seconds}; fresh placement requires {minimum}–{DEFAULT_LOCAL_PLACEMENT_WINDOW_SECS} seconds to allow more than five minutes for signing"
        )));
    }
    Ok(())
}

const DEFAULT_LOCAL_PLACEMENT_WINDOW_SECS: u64 = 7 * 24 * 60 * 60;

impl FleetDeclaration {
    fn has_absolute_placement_deadline(&self) -> bool {
        self.policy
            .shard_pools
            .iter()
            .any(|pool| pool.expires_at_ns.is_some())
            || self
                .policy
                .registry
                .as_ref()
                .is_some_and(|pool| pool.expires_at_ns.is_some())
    }

    pub(crate) fn placement_window_secs(&self) -> Option<u64> {
        if matches!(self.network, FleetNetwork::Unbound(_))
            && self.lifetime.is_none()
            && (!self.policy.shard_pools.is_empty() || self.policy.registry.is_some())
            && !self.has_absolute_placement_deadline()
        {
            Some(
                self.local_placement_window_secs
                    .unwrap_or(DEFAULT_LOCAL_PLACEMENT_WINDOW_SECS),
            )
        } else {
            None
        }
    }

    fn standby_policy(&self) -> Option<canic_management_protocol::stored::StandbyPolicy> {
        self.standby_pool.as_ref().map(StandbyPoolConfig::resolve)
    }

    /// Bind this ephemeral declaration in memory to the current simulator and its journal.
    /// # Errors
    /// Refuses persistent targets, existing bindings and relative journal paths.
    pub fn bind_ephemeral(&mut self, network: Network, journal: &Path) -> Result<()> {
        if self.lifetime != Some(FleetLifetime::Ephemeral)
            || !matches!(self.network, FleetNetwork::Unbound(_))
            || !matches!(network, Network::Local { .. })
            || !journal.is_absolute()
            || self.journal.is_some()
            || !self.canisters.is_empty()
            || !self.auth.is_empty()
        {
            return Err(Error::Invalid(
                "expected a fresh local fleet and a run-owned journal".into(),
            ));
        }
        network.validate()?;
        self.network = FleetNetwork::Bound(network);
        self.journal = Some(journal.to_owned());
        self.lifetime = None;

        Ok(())
    }
}

impl AppConfig {
    /// Select the declared fleet before binding an ephemeral network.
    /// # Errors
    /// Refuses an absent or ambiguous fleet.
    pub fn fleet_declaration(&self, name: Option<&str>) -> Result<(&str, &FleetDeclaration)> {
        let (name, fleet) = select(&self.fleets, name, "fleet")?;
        Ok((name, fleet))
    }

    fn resolve(&self, fleet: &FleetDeclaration) -> Result<FleetConfig> {
        if let Some(initial) = &fleet.initial_subnet {
            let (app, declaration) = self.project_instance(fleet, initial)?;
            return app.resolve(&declaration);
        }
        let FleetNetwork::Bound(network) = &fleet.network else {
            return Err(Error::Invalid(
                "local fleet requires its simulator URL, trust anchor and routing binding; use canic fleet start for a managed local fleet".into(),
            ));
        };
        let mut config = FleetConfig {
            policy: fleet.policy.clone(),
            standby_pool: fleet.standby_policy(),
            auth: fleet.auth.clone(),
            network: network.clone(),
            journal: fleet.journal.clone(),
            canisters: self.resolve_slots(fleet)?,
        };
        config.resolve_receiver_grants()?;
        Ok(config)
    }

    /// Project configured canisters, including supplied infrastructure, for a local listing.
    /// # Errors
    /// Refuses invalid fleet bindings.
    pub fn resolve_slots(
        &self,
        fleet: &FleetDeclaration,
    ) -> Result<BTreeMap<String, CanisterConfig>> {
        if let Some(initial) = &fleet.initial_subnet {
            let (app, declaration) = self.project_instance(fleet, initial)?;
            return app.resolve_slots(&declaration);
        }
        if let Some((slot, _)) = fleet
            .canisters
            .iter()
            .find(|(_, binding)| binding.id.is_none() && binding.subnet.is_none())
        {
            return Err(Error::Invalid(format!(
                "canisters.{slot} requires id or subnet"
            )));
        }
        let canisters = self.resolve_canisters(&fleet.canisters);
        if let Some(policy) = &fleet.standby_pool
            && !canisters
                .get(&policy.root)
                .is_some_and(|slot| slot.canister_type.as_deref() == Some("root"))
        {
            return Err(Error::Invalid(format!(
                "standby_pool.root = {:?} requires the fleet Root",
                policy.root
            )));
        }
        if let Some(slot) = fleet
            .canisters
            .keys()
            .find(|slot| !canisters.contains_key(*slot))
        {
            return Err(Error::Invalid(format!(
                "fleet binding {slot:?} must name an app canister definition"
            )));
        }
        Ok(canisters)
    }

    fn resolve_canisters(
        &self,
        bindings: &BTreeMap<String, CanisterBinding>,
    ) -> BTreeMap<String, CanisterConfig> {
        self.canisters
            .iter()
            .map(|(slot, definition)| {
                let binding = bindings.get(slot);
                (
                    slot.clone(),
                    CanisterConfig {
                        id: binding.and_then(|b| b.id.clone()),
                        subnet: binding.and_then(|b| b.subnet.clone()),
                        canister_type: definition.canister_type.clone(),
                        parent: definition.parent.clone(),
                        wasm: definition.wasm.clone(),
                    },
                )
            })
            .collect()
    }
}

fn select<'a, T>(
    values: &'a BTreeMap<String, T>,
    selected: Option<&str>,
    kind: &str,
) -> Result<(&'a String, &'a T)> {
    if let Some(selected) = selected {
        if let Some(entry) = values.get_key_value(selected) {
            return Ok(entry);
        }
    } else if values.len() == 1 {
        return Ok(values.first_key_value().expect("one entry"));
    }
    if values.is_empty() {
        return Err(Error::Invalid(format!(
            "no {kind}s configured; use {kind} init to add one"
        )));
    }
    let reason = if selected.is_some() {
        format!("unknown {kind}")
    } else {
        format!("multiple {kind}s configured")
    };
    Err(Error::Invalid(format!(
        "{reason}; select --{kind} from: {}",
        values.keys().cloned().collect::<Vec<_>>().join(", ")
    )))
}

impl FleetConfig {
    pub(crate) fn infrastructure_slot(&self, kind: &str) -> Result<&str> {
        let mut matches = self
            .canisters
            .iter()
            .filter(|(_, slot)| slot.canister_type.as_deref() == Some(kind));
        let (name, _) = matches
            .next()
            .ok_or_else(|| Error::Invalid(format!("fleet requires a {kind} slot")))?;
        if matches.next().is_some() {
            return Err(Error::Invalid(format!(
                "fleet requires exactly one {kind} slot"
            )));
        }
        Ok(name)
    }

    fn validate(&self) -> Result<()> {
        if let Some(seconds) = self.policy.review_window_secs {
            validate_review_window(seconds)?;
            if !matches!(self.network, Network::Local { .. }) {
                return Err(Error::Invalid(format!(
                    "local_placement_window_secs = {seconds}; a new review requires a persistent local fleet"
                )));
            }
        }
        if let Some(policy) = &self.policy.snapshots {
            policy.validate()?;
        }
        self.policy
            .validate_slots(&self.canisters, self.standby_pool.as_ref(), false)?;
        let dynamic = self.policy.dynamic_components();
        for name in self.policy.pool_auth.keys() {
            if !dynamic.contains(name.as_str())
                || !self.receiver_selected(name)
                || self
                    .policy
                    .worker_pools
                    .iter()
                    .any(|p| &p.component == name)
            {
                return Err(Error::Invalid(format!(
                    "pool_auth.{name} requires a shard, registry instance or registry singleton selected by receiver_policy.types"
                )));
            }
        }
        let mut principals = std::collections::BTreeSet::new();
        let mut receivers = std::collections::BTreeSet::new();
        for auth in &self.auth {
            if !auth.uses_installed_issuer() && !principals.insert(auth.grant(self)?.receiver) {
                return Err(Error::Invalid("duplicate Auth receiver binding".into()));
            }
            if !receivers.insert(&auth.receiver) {
                return Err(Error::Invalid("duplicate Auth receiver binding".into()));
            }
        }
        self.network.validate()?;
        if self
            .journal
            .as_ref()
            .is_some_and(|path| path.as_os_str().is_empty())
        {
            return Err(Error::Invalid("journal path must not be empty".into()));
        }
        validate_canisters(&self.canisters)
    }
}

impl FleetConfig {
    /// Resolve a finite payment grant from a declared direct parent-to-child edge.
    /// # Errors
    /// Requires bound principals, a configured threshold and amount, sufficient budget and a future deadline.
    pub fn child_funding(
        &self,
        name: &str,
        budget_cycles: u64,
        expires_at_ns: u64,
    ) -> Result<canic_management_protocol::stored::ChildFunding> {
        let Some(ChildTopUp {
            below_cycles,
            amount_cycles,
            ..
        }) = self.policy.top_up_children.iter().find(|r| r.child == name)
        else {
            return Err(Error::Invalid(format!(
                "no top-up amount and threshold declared for {name:?}"
            )));
        };
        let child = self
            .canisters
            .get(name)
            .ok_or_else(|| Error::Invalid(format!("unknown child {name:?}")))?;
        let parent = child
            .parent
            .as_ref()
            .and_then(|p| self.canisters.get(p))
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "funding {name:?} requires a declared direct parent"
                ))
            })?;
        if budget_cycles < *amount_cycles || expires_at_ns <= crate::now()? {
            return Err(Error::Invalid(format!(
                "budget_cycles={budget_cycles} must cover amount_cycles={amount_cycles} and expires_at_ns={expires_at_ns} must be in the future"
            )));
        }
        let binding = |c: &CanisterConfig| -> Result<_> {
            crate::network::principal(c.id.as_deref().ok_or_else(|| {
                Error::Invalid(format!(
                    "funding {name:?} requires bound parent and child principals"
                ))
            })?)
        };
        Ok(canic_management_protocol::stored::ChildFunding {
            parent: binding(parent)?,
            child: binding(child)?,
            component: name.into(),
            below_cycles: *below_cycles,
            amount_cycles: *amount_cycles,
            budget_cycles,
            expires_at_ns,
        })
    }
}

impl FleetPolicy {
    fn validate_slots(
        &self,
        slots: &BTreeMap<String, CanisterConfig>,
        standby: Option<&canic_management_protocol::stored::StandbyPolicy>,
        fixture: bool,
    ) -> Result<()> {
        if let Some(policy) = &self.snapshots {
            policy.validate_types(slots)?;
        }
        validate_top_up_children(slots, &self.top_up_children)?;
        validate_attestation_receivers(slots, self)?;
        if let Some(policy) = &self.receiver_policy {
            policy.validate_declaration(slots, fixture)?;
        }
        sharding::validate_pools(
            slots,
            self.subnet_child_limit,
            self.allow_large_subnet,
            &self.shard_pools,
            self.registry.as_ref(),
            &self.worker_pools,
            standby,
        )
    }
}

fn validate_top_up_children(
    slots: &BTreeMap<String, CanisterConfig>,
    children: &[ChildTopUp],
) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for rule in children {
        let child = rule.child.as_str();
        let ChildTopUp {
            below_cycles,
            amount_cycles,
            ..
        } = rule;
        if *below_cycles == 0 || *amount_cycles == 0 {
            return Err(Error::Invalid(format!(
                "top_up_children {child:?} has below_cycles={below_cycles}, amount_cycles={amount_cycles}; both must be positive"
            )));
        }
        let slot = slots.get(child).ok_or_else(|| {
            Error::Invalid(format!(
                "top_up_children references unknown component {child:?}"
            ))
        })?;
        if slot.parent.is_none() {
            return Err(Error::Invalid(format!(
                "top_up_children entry {child:?} has no declared parent"
            )));
        }
        if !seen.insert(child) {
            return Err(Error::Invalid(format!(
                "top_up_children contains duplicate component {child:?}"
            )));
        }
    }
    Ok(())
}

impl FleetPolicy {
    pub(crate) fn has_attested_shards(&self) -> bool {
        self.shard_pools
            .iter()
            .any(|pool| self.attestation_receivers.contains(&pool.component))
    }
}

fn validate_attestation_receivers(
    slots: &BTreeMap<String, CanisterConfig>,
    policy: &FleetPolicy,
) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for receiver in &policy.attestation_receivers {
        let slot = slots
            .get(receiver)
            .ok_or_else(|| Error::Invalid(format!("unknown attestation receiver {receiver}")))?;
        let parent = slot.parent.as_ref().and_then(|p| slots.get(p));
        if !seen.insert(receiver) {
            return Err(Error::Invalid(format!(
                "attestation_receivers contains duplicate slot {receiver:?}"
            )));
        }
        if let Some(pool) = policy.shard_pools.iter().find(|p| &p.component == receiver) {
            if parent.and_then(|hub| hub.parent.as_ref()) != Some(&pool.root)
                || !slots.get(&pool.store).is_some_and(|s| {
                    s.canister_type.as_deref() == Some("wasm-store")
                        && s.parent.as_ref() == Some(&pool.root)
                })
                || !pool.install_topology
                || !policy.receiver_policy.as_ref().is_some_and(|p| {
                    p.root == pool.root
                        && slot
                            .canister_type
                            .as_ref()
                            .is_some_and(|ty| p.canister_types.contains(ty))
                })
            {
                return Err(Error::Invalid(format!(
                    "attestation_receivers entry {receiver:?} requires install_topology = true and a receiver_policy selecting its type under Root {:?}",
                    pool.root
                )));
            }
            continue;
        }
        if !parent.is_some_and(|p| p.parent.is_none() && p.canister_type.as_deref() == Some("root"))
            || slot
                .canister_type
                .as_deref()
                .is_none_or(|r| r == "wasm-store")
        {
            return Err(Error::Invalid(format!(
                "attestation_receivers entry {receiver:?} requires an application service type and a direct top-level Root parent; found type {:?}, parent {:?}",
                slot.canister_type, slot.parent
            )));
        }
        if !slots
            .values()
            .any(|s| s.canister_type.as_deref() == Some("wasm-store") && s.parent == slot.parent)
        {
            return Err(Error::Invalid(format!(
                "attestation_receivers entry {receiver:?} requires a wasm-store under its parent {:?}",
                slot.parent
            )));
        }
    }
    Ok(())
}

fn validate_canisters(canisters: &BTreeMap<String, CanisterConfig>) -> Result<()> {
    let mut identities = std::collections::BTreeSet::new();
    for (slot, declaration) in canisters {
        name(slot)?;
        if let Some(subnet) = &declaration.subnet {
            if declaration.canister_type.as_deref() != Some("root") {
                return Err(Error::Invalid(format!(
                    "canisters.{slot}.subnet = {subnet:?} requires a Root slot"
                )));
            }
            crate::network::placement_subnet(subnet).map_err(|error| {
                Error::Invalid(format!("canisters.{slot}.subnet = {subnet:?}: {error}"))
            })?;
        }
        if let Some(path) = &declaration.wasm
            && (path.as_os_str().is_empty() || path.as_os_str().len() > 4096)
        {
            return Err(Error::Invalid(format!(
                "canisters.{slot}.wasm path has {} bytes; supported length is 1..=4096",
                path.as_os_str().len()
            )));
        }
        if let Some(canister_type) = &declaration.canister_type {
            name(canister_type)?;
        }
        let mut ancestors = std::collections::BTreeSet::from([slot.as_str()]);
        let mut parent = declaration.parent.as_deref();
        while let Some(next) = parent {
            name(next)?;
            if !ancestors.insert(next) {
                return Err(Error::Invalid(format!(
                    "canister parent cycle at slot {slot}"
                )));
            }
            parent = canisters
                .get(next)
                .ok_or_else(|| {
                    Error::Invalid(format!("parent slot {next} must exist in the same app"))
                })?
                .parent
                .as_deref();
        }
        if let Some(id) = &declaration.id {
            crate::network::principal(id)?;
            if !identities.insert(id) {
                return Err(Error::Invalid(format!(
                    "canisters.{slot}.id = {id:?} is declared in multiple slots of one fleet"
                )));
            }
        }
    }
    Ok(())
}
pub(crate) fn journal_path(path: &Path, app: &str, fleet: &str, journal: Option<&Path>) -> PathBuf {
    path.parent()
        .unwrap_or(Path::new("."))
        .join(journal.map_or_else(
            || {
                PathBuf::from(".canic/apps")
                    .join(app)
                    .join("fleets")
                    .join(fleet)
            },
            Path::to_owned,
        ))
}

/// Refuse to move a managed fleet's directories if another declaration uses them for a journal.
pub(crate) fn check_archive_paths(
    path: &Path,
    app: &str,
    fleet: &str,
    roots: &[&Path],
) -> Result<()> {
    let source: SourceConfig<toml::Value> = read_source_file(path)?;
    let absolute = |p: &Path| {
        p.canonicalize()
            .or_else(|_| std::path::absolute(p))
            .map_err(supplier)
    };
    let roots = roots
        .iter()
        .map(|root| absolute(root))
        .collect::<Result<Vec<_>>>()?;
    for (other_app, definition) in source.apps {
        for (other_fleet, value) in definition.fleets {
            if other_app == app && other_fleet == fleet {
                continue;
            }
            let Some(custom) = value.get("journal").and_then(toml::Value::as_str) else {
                continue;
            };
            let other = journal_path(path, &other_app, &other_fleet, Some(Path::new(custom)));
            let other = absolute(&other)?;
            for root in &roots {
                if other.starts_with(root) || root.starts_with(&other) {
                    return Err(Error::Blocked(format!(
                        "{other_app}/{other_fleet} also uses this archive scope for its journal"
                    )));
                }
            }
        }
    }
    Ok(())
}

impl SelectedFleet {
    /// Resolve a named canister's app-owned Wasm input beside the config file.
    ///
    /// An explicit CLI path is allowed only when the app has no artifact path.
    /// This selects input bytes, not installed code or approval authority.
    ///
    /// # Errors
    /// Refuses unknown slots, missing input and competing artifact selections.
    pub fn wasm_path(
        &self,
        config_path: &Path,
        slot: &str,
        explicit: Option<&Path>,
    ) -> Result<PathBuf> {
        let declaration = self
            .config
            .canisters
            .get(slot)
            .ok_or_else(|| Error::Invalid("unknown app canister definition".into()))?;
        match (&declaration.wasm, explicit) {
            (Some(_), Some(_)) => Err(Error::Invalid(
                "Wasm input is defined by the app; omit --wasm instead of overriding it".into(),
            )),
            (Some(path), None) => Ok(config_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(path)),
            (None, Some(path)) => Ok(path.into()),
            (None, None) => Err(Error::Invalid(
                "define the app canister's wasm input or supply --wasm".into(),
            )),
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        name(&self.app)?;
        name(&self.fleet)?;
        self.config.validate()
    }

    /// Resolve the journal beside the config, isolated by both app and fleet name.
    #[must_use]
    pub fn journal_path(&self, config_path: &Path) -> PathBuf {
        journal_path(
            config_path,
            &self.app,
            &self.fleet,
            self.config.journal.as_deref(),
        )
    }

    pub(crate) fn known_targets(
        &self,
        records: &[(crate::FleetOperation, Network)],
    ) -> std::collections::BTreeSet<String> {
        self.config
            .canisters
            .values()
            .filter_map(|slot| slot.id.clone())
            .chain(
                records
                    .iter()
                    .filter(|(operation, network)| {
                        *network == self.config.network
                            && operation.deployment.as_ref().is_some_and(|name| {
                                name.app == self.app && name.fleet == self.fleet
                            })
                    })
                    .filter_map(|(operation, _)| operation.canister.clone()),
            )
            .collect()
    }

    pub(crate) fn contains(
        &self,
        operation: &crate::FleetOperation,
        network: &Network,
        known: &std::collections::BTreeSet<String>,
    ) -> bool {
        if let Some(name) = &operation.deployment {
            name.app == self.app && name.fleet == self.fleet
        } else {
            *network == self.config.network
                && operation
                    .canister
                    .as_ref()
                    .is_some_and(|id| known.contains(id))
        }
    }

    /// Check an explicit operation against the selected fleet without changing its authority.
    ///
    /// # Errors
    /// Refuses unreadable evidence or operations outside this app, fleet or network.
    pub fn check_operation(&self, root: &Path, id: &str) -> Result<()> {
        self.validate()?;
        {
            let store = crate::store::Store::open(root)?;
            let dir = store.operation(id)?;
            if crate::fleet_plan::exists(&dir)? {
                return if crate::fleet_plan::load(&dir, id)?.belongs(self) {
                    Ok(())
                } else {
                    Err(Error::Invalid(
                        "operation does not belong to the selected app/fleet".into(),
                    ))
                };
            }
            let (plan, _) = crate::plan::load(&dir, id)?;
            if plan.application_call().is_some() {
                return if plan.network == self.config.network
                    && plan
                        .deployment
                        .as_ref()
                        .is_some_and(|d| d.app == self.app && d.fleet == self.fleet)
                {
                    Ok(())
                } else {
                    Err(Error::Invalid(
                        "call does not belong to selected app/fleet".into(),
                    ))
                };
            }
        }
        let (operation, network) = crate::fleet::local_operation(root, id, crate::now()?)?;
        let records = crate::fleet::inventory(root, false, crate::now()?)?.records;
        if !self.contains(&operation, &network, &self.known_targets(&records))
            || network != self.config.network
        {
            return Err(Error::Invalid("operation does not belong to the selected app/fleet; select its fleet or inspect the original journal with canic fleet status --state-dir JOURNAL OPERATION".into()));
        }
        Ok(())
    }

    /// Check an upgrade target before retaining a plan in the selected fleet.
    ///
    /// This is a local selection check, not proof of controller authority.
    ///
    /// # Errors
    /// Refuses undeclared targets without retained named identity on this network.
    pub fn check_target(&self, root: &Path, target: &str) -> Result<()> {
        self.validate()?;
        crate::network::principal(target)?;
        let records = crate::fleet::inventory(root, true, crate::now()?)?.records;
        if !self.known_targets(&records).contains(target) {
            return Err(Error::Invalid("upgrade target does not belong to the selected app/fleet; select its fleet before planning".into()));
        }
        Ok(())
    }
}

/// Read one bounded local declaration without following a file symlink.
///
/// # Errors
/// Refuses missing, malformed, unsupported or oversized configuration files.
pub fn load_config(path: &Path) -> Result<Config> {
    let mut config = load_declarations(path)?;
    crate::local_fleet::bind(path, &mut config)?;
    config.validate()?;
    Ok(config)
}

/// Load the declared fleet policies without applying local deployment bindings.
/// # Errors
/// Returns an error for unreadable or invalid declarations.
pub fn load_declarations(path: &Path) -> Result<Config> {
    Config::from_source(read_source(path)?)
}

/// Load and validate the selected fleet and its shared app definitions.
/// Sibling fleets participate only in checks for conflicting bound identities.
/// # Errors
/// Refuses ambiguous selection, invalid selected configuration or shared principals.
pub fn load_fleet_declarations(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
) -> Result<Config> {
    let source: SourceConfig<toml::Value> = read_source_file(path)?;
    let (app, definition) = select(&source.apps, app, "app")?;
    if let Some(setup) = &definition.local_prepare {
        setup.validate(app)?;
    }
    let (fleet, value) = select(&definition.fleets, fleet, "fleet")?;
    let declaration: FleetDeclaration = value
        .clone()
        .try_into()
        .map_err(|e| Error::Invalid(format!("apps.{app}.fleets.{fleet}: {e}")))?;
    if let FleetNetwork::Bound(network) = &declaration.network {
        let ids: std::collections::BTreeSet<_> = declaration
            .canisters
            .values()
            .filter_map(|s| s.id.as_deref())
            .map(crate::network::principal)
            .collect::<Result<_>>()?;
        if !ids.is_empty() {
            for (other_app, definition) in &source.apps {
                for (other_fleet, other) in &definition.fleets {
                    if (other_app, other_fleet) == (app, fleet) {
                        continue;
                    }
                    let Some(slots) = other.get("canisters").and_then(toml::Value::as_table) else {
                        continue;
                    };
                    if slots
                        .values()
                        .filter_map(|s| s.get("id")?.as_str())
                        .filter_map(|id| crate::network::principal(id).ok())
                        .any(|id| ids.contains(&id))
                        && other
                            .get("network")
                            .cloned()
                            .map(toml::Value::try_into::<FleetNetwork>)
                            .transpose()
                            .map_err(supplier)?
                            .as_ref()
                            == Some(&FleetNetwork::Bound(network.clone()))
                    {
                        return Err(Error::Invalid(format!(
                            "canister is already declared in {other_app}/{other_fleet} on this network; one canister cannot be a member of two fleets"
                        )));
                    }
                }
            }
        }
    }

    let source = SourceConfig {
        apps: BTreeMap::from([(
            app.clone(),
            supplied::SourceApp {
                subnet_templates: definition.subnet_templates.clone(),
                canisters: definition.canisters.clone(),
                local_prepare: None,
                fleets: BTreeMap::from([(fleet.clone(), declaration)]),
            },
        )]),
    };
    Config::from_source(source)
}

/// Resolve local bindings for one selected fleet.
/// # Errors
/// Refuses invalid selected declarations or retained network bindings.
pub fn load_fleet_config(path: &Path, app: Option<&str>, fleet: Option<&str>) -> Result<Config> {
    let mut config = load_fleet_declarations(path, app, fleet)?;
    crate::local_fleet::bind(path, &mut config)?;
    config.validate()?;
    Ok(config)
}

fn read_source(path: &Path) -> Result<SourceConfig> {
    let source: SourceConfig = read_source_file(path)?;
    for (app, definition) in &source.apps {
        if let Some(setup) = &definition.local_prepare {
            setup.validate(app)?;
        }
    }
    Ok(source)
}

fn read_source_file<F: serde::de::DeserializeOwned>(path: &Path) -> Result<SourceConfig<F>> {
    let bytes = store::read(path, MAX_CONFIG_BYTES)?;
    toml::from_str(std::str::from_utf8(&bytes).map_err(supplier)?).map_err(supplier)
}

pub(super) fn load_build_config(path: &Path, app: Option<&str>) -> Result<Config> {
    let source = read_source(path)?;
    let (name, app) = select(&source.apps, app, "app")?;
    for (slot, definition) in &app.canisters {
        for (field, value) in [
            ("", Some(slot.as_str())),
            (".type", definition.canister_type.as_deref()),
        ] {
            let Some(value) = value else { continue };
            let advice = match value {
                "root" => {
                    "Root is supplied automatically; use parent = \"root\" on managed children"
                }
                "wasm_store" | "wasm-store" => "the Wasm Store is supplied automatically",
                "store" if field.is_empty() => "store is the mandatory supplied Wasm Store slot",
                "coordinator" => "coordinator is reserved for Canic infrastructure",
                _ => continue,
            };
            return Err(Error::Invalid(format!(
                "apps.{name}.canisters.{slot}{field} declares reserved infrastructure {value:?}; remove the explicit definition. {advice}"
            )));
        }
    }
    source.try_into()
}

/// Plan the first deployment of a named slot, retaining its original operation on repetition.
///
/// # Errors
/// Refuses undeclared slots, conflicting plans, or attempts to repurpose an occupied slot.
pub fn create_configured_plan(
    root: &Path,
    wasm: &Path,
    input: PlanInput,
    selection: &SelectedFleet,
    canister: &str,
) -> Result<(String, Plan)> {
    selection.validate()?;
    if selection.config.receiver_selected(canister) {
        return Err(Error::Invalid("selected Auth receiver requires a managed Store release with its approved receiver install arguments".into()));
    }
    if selection
        .config
        .canisters
        .get(canister)
        .is_some_and(|slot| slot.parent.is_some())
    {
        return Err(Error::Invalid(
            "a child slot requires explicit Root-owned planning with --root-module".into(),
        ));
    }
    if !selection
        .config
        .canisters
        .get(canister)
        .is_some_and(|slot| slot.canister_type.as_deref() == Some("root"))
        || !selection.config.canisters.values().any(|slot| {
            slot.canister_type.as_deref() == Some("wasm-store")
                && slot.parent.as_deref() == Some(canister)
        })
    {
        return Err(Error::Invalid(
            "direct bootstrap requires the fleet Root with its declared Wasm Store".into(),
        ));
    }
    if input.network != selection.config.network
        || input.target.is_some()
        || input.previous_module.is_some()
        || !selection
            .config
            .canisters
            .get(canister)
            .is_some_and(|slot| slot.id.is_none())
    {
        return Err(Error::Invalid("select the unbound fleet Root for bootstrap; plan Root maintenance through the whole fleet".into()));
    }
    let (mut plan, bytes) = plan::prepare(
        wasm,
        input,
        Some(DeploymentName {
            fleet: selection.fleet.clone(),
            app: selection.app.clone(),
            canister: canister.into(),
        }),
        None,
        crate::now()?,
    )?;
    plan.action = crate::PlanAction::BootstrapRoot {
        cycles: plan.creation_cycles(),
    }
    .with_root_subnet(selection.config.canisters[canister].subnet.as_deref());
    plan.validate()?;
    plan::retain_locked(&store::Store::open(root)?, plan, &bytes)
}
