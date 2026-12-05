//! Build the offline pool approval from the selected fleet and its exact Wasm inputs.
use super::{FleetConfig, PoolGrant, RegistryConfig, WorkerPoolConfig, parent, topology};
use crate::{Error, PlacementPlan, Result, SelectedFleet, artifact, store, supplier};
use canic_management_protocol::{application::Arguments, stored};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

fn checked_wasm(
    selected: &SelectedFleet,
    config: &Path,
    component: &str,
    inspect_hooks: bool,
) -> Result<(Vec<u8>, bool)> {
    let bytes = store::read(
        &selected.wasm_path(config, component, None)?,
        artifact::MAX_ARTIFACT_BYTES,
    )?;
    let funding = selected.config.funding_operator_type(component).is_some();
    if !funding && !inspect_hooks {
        // Already installed services can have opaque inputs. Only their declared pool
        // requirements participate in this placement approval.
        const PREFIX: &str = "canic:pool:";
        if bytes
            .windows(PREFIX.len())
            .any(|window| window == PREFIX.as_bytes())
        {
            for payload in wasmparser::Parser::new(0).parse_all(&bytes) {
                if let wasmparser::Payload::CustomSection(section) = payload.map_err(supplier)?
                    && let Some(binding) = section.name().strip_prefix(PREFIX)
                {
                    check_pool_requirement(binding, component, selected)?;
                }
            }
        }
        return Ok((bytes, false));
    }
    let methods = artifact::placement_exports(&bytes, |binding| {
        check_pool_requirement(binding, component, selected)
    })?;
    if funding {
        use canic::method::Contract;
        for required in [
            stored::ConfigureChildFunding::NAME,
            stored::StopChildFunding::NAME,
            "request_child_funding",
            canic::funding::ObserveChildFunding::NAME,
        ] {
            if !methods
                .iter()
                .any(|method| method.mode == "update" && method.name == required)
            {
                return Err(Error::Invalid(format!(
                    "fleet {:?} declares {component:?} as a top_up_children payer, but its Wasm is missing update {required:?}",
                    selected.fleet
                )));
            }
        }
    }
    let hooks = inspect_hooks && artifact::hooks_from_exports(&methods)?;
    Ok((bytes, hooks))
}

fn install_args(config: &Path, args: Option<&Path>) -> Result<Arguments> {
    let input = args
        .map(|path| {
            store::read(
                &config.with_file_name(path),
                canic_management_protocol::application::MAX_ARGUMENT_BYTES,
            )
        })
        .transpose()?
        .unwrap_or_default();
    Arguments::new(input).map_err(supplier)
}

struct InstanceInstall<'a> {
    component: &'a str,
    root: &'a str,
    store: &'a str,
    maximum: u8,
    creation_budget: u64,
    expires_at_ns: u64,
}

impl InstanceInstall<'_> {
    fn resolve(
        &self,
        selected: &SelectedFleet,
        release: (ic_wasm_store_protocol::Manifest, bool),
        args: Vec<u8>,
    ) -> Result<stored::InstancePool> {
        let args = Arguments::new(args).map_err(supplier)?;
        let fleet = &selected.config;
        let (manifest, upgrade_hooks) = release;
        let (root, hub, store) = fleet.pool_bindings(self.component, self.root, self.store)?;
        let arguments = topology(&fleet.canisters, self.component, &root, &hub, &args)?;
        let arguments =
            fleet.pool_receiver_arguments(self.component, self.root, &root, arguments)?;
        Ok(stored::InstancePool {
            root,
            hub,
            reference: stored::Reference {
                upgrade_hooks,
                store,
                manifest,
            },
            arguments,
            component: self.component.to_owned(),
            max_instances: self.maximum,
            creation_budget: self.creation_budget,
            expires_at_ns: self.expires_at_ns,
        })
    }
}

impl PlacementPlan {
    /// Encode grants for explicitly bound recipients and collect inspected Wasms and the signing deadline.
    /// This constructs request data only. Operator review binds these inputs to bootstrap evidence.
    /// # Errors
    /// Returns invalid placement declarations, missing artifact or recipient bindings, and expired grants.
    pub fn from_bindings(
        config_path: &Path,
        selected: &SelectedFleet,
        controller: &str,
        pin: Option<[u8; 32]>,
        now: u64,
        mut inspected: impl FnMut(&str, Vec<u8>),
    ) -> Result<(PlacementPlan, u64)> {
        let principal = crate::network::principal(controller)?;
        if principal.to_text() != controller
            || principal == ic_platform_types::Principal::anonymous()
            || principal.as_slice().is_empty()
        {
            return Err(Error::Invalid(
                "expected a canonical controller principal".into(),
            ));
        }
        let fleet = &selected.config;
        let (deadlines, signing_cap) = placement_deadlines(&fleet.policy, now)?;
        check_permanent_wasm(selected, config_path)?;
        use canic::{method::Contract, sharding::ConfigureShardRoutes};
        let mut manifest =
            |component: &str, release: &ic_wasm_store_protocol::Release| -> Result<_> {
                let (bytes, hooks) = checked_wasm(selected, config_path, component, true)?;
                let manifest = crate::publication::release_manifest(release.clone(), &bytes);
                inspected(component, bytes);
                Ok((manifest, hooks))
            };
        let mut routes = BTreeMap::new();
        let mut increases = Vec::new();
        let mut shards = Vec::with_capacity(fleet.policy.shard_pools.len());
        for pool in &fleet.policy.shard_pools {
            let (manifest, upgrade_hooks) = manifest(&pool.component, &pool.release)?;
            let args = install_args(config_path, pool.install_args.as_deref())?;
            let approval = fleet.approve_shard_policy(pool, manifest, upgrade_hooks, args, pin)?;
            if let Some(old) = pool.increase_from {
                let mut prior = approval.clone();
                prior.max_shards = old;
                increases.push(grant(
                    stored::IncreasePoolLimit::Shards(prior, approval.max_shards),
                    stored::INCREASE_POOL_LIMIT,
                )?);
            }
            let input = (approval.pool.clone(), pool.keys_per_shard);
            routes.insert(
                approval.pool.clone(),
                PoolGrant {
                    request: ConfigureShardRoutes::encode_request(&input).map_err(supplier)?,
                    approval: input,
                },
            );
            shards.push(creation_grant(
                approval,
                stored::ChildCreationGrant::Shared,
            )?);
        }
        let instances = if let Some(pool) = &fleet.policy.registry {
            let instance = registry_grant(
                controller,
                pool,
                manifest(&pool.component, &pool.release)?,
                selected,
                config_path,
                deadlines[pool.component.as_str()],
            )?;
            if let Some(old) = pool.increase_from {
                let mut prior = instance.approval.clone();
                prior.max_instances = old;
                increases.push(grant(
                    stored::IncreasePoolLimit::Instances(prior, instance.approval.max_instances),
                    stored::INCREASE_POOL_LIMIT,
                )?);
            }
            Some(instance)
        } else {
            None
        };
        let workers = fleet
            .policy
            .worker_pools
            .iter()
            .map(|p| {
                worker_grant(
                    p,
                    manifest(&p.component, &p.release)?,
                    selected,
                    deadlines[p.component.as_str()],
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let standby = fleet
            .standby_pool
            .as_ref()
            .map(|p| standby_grant(fleet, p))
            .transpose()?;
        let root = instances
            .as_ref()
            .or(workers.first())
            .map(|g| &g.approval.root)
            .or_else(|| standby.as_ref().map(|g| &g.approval.root))
            .or_else(|| shards.first().map(|g| &g.approval.root));
        if root.is_none() && fleet.policy.coordinator.is_none() {
            return Err(Error::Invalid("no placement pools".into()));
        }
        let max_children = fleet
            .policy
            .subnet_child_limit
            .unwrap_or(stored::DEFAULT_SUBNET_CHILD_LIMIT);
        let capacity = root
            .map(|root| {
                grant(
                    stored::SubnetCapacity {
                        root: root.clone(),
                        max_children,
                        allow_large_subnet: fleet.policy.allow_large_subnet,
                    },
                    stored::CONFIGURE_SUBNET_CAPACITY,
                )
            })
            .transpose()?;

        let singleton = if let (Some(policy), Some(registry)) = (&fleet.policy.registry, &instances)
            && let Some(rule) = &policy.singleton
        {
            let receiver = fleet
                .receiver_selected(&rule.component)
                .then(|| {
                    fleet.pool_receiver_arguments(
                        &rule.component,
                        &policy.root,
                        &registry.approval.root,
                        Arguments::new(Vec::new()).map_err(supplier)?,
                    )
                })
                .transpose()?;
            let canister_type = fleet.canisters[&rule.component]
                .canister_type
                .clone()
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "singleton {:?} needs a declared type",
                        rule.component
                    ))
                })?;
            super::super::positive_count("registry.singleton.maximum", rule.maximum, max_children)?;
            let (manifest, upgrade_hooks) = manifest(&rule.component, &rule.release)?;
            Some(Box::new(creation_grant(
                stored::SingletonGrant {
                    receiver,
                    registry: registry.approval.hub.clone(),
                    canister_type,
                    reference: stored::Reference {
                        upgrade_hooks,
                        store: registry.approval.reference.store.clone(),
                        manifest,
                    },
                    application: install_args(config_path, rule.install_args.as_deref())?,
                    creation_budget: rule.creation_budget,
                    maximum: rule.maximum,
                    expires_at_ns: registry.approval.expires_at_ns,
                },
                stored::ChildCreationGrant::PerParent,
            )?))
        } else {
            None
        };
        let mut pool_auth = BTreeMap::new();
        for (name, config) in &fleet.policy.pool_auth {
            let input = shards
                .iter()
                .find(|g| &g.approval.pool == name)
                .map(|g| (&g.approval.arguments, &g.request))
                .or_else(|| {
                    instances
                        .iter()
                        .chain(workers.iter())
                        .find(|g| &g.approval.component == name)
                        .map(|g| (&g.approval.arguments, &g.request))
                })
                .or_else(|| {
                    let rule = fleet.policy.registry.as_ref()?.singleton.as_ref()?;
                    let g = singleton.as_ref()?;
                    (&rule.component == name).then_some((g.approval.receiver.as_ref()?, &g.request))
                })
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "pool_auth.{name} requires a declared placement pool with an Auth receiver"
                    ))
                })?;
            pool_auth.insert(
                name.clone(),
                config.resolve(name, input.0.as_slice(), input.1)?,
            );
        }
        let plan = PlacementPlan {
            pool_auth,
            service_auth: Default::default(),
            enrollment: None,
            routes,
            singleton,
            capacity,
            standby,
            increases,
            app: selected.app.clone(),
            fleet: selected.fleet.clone(),
            network: fleet.network.clone(),
            controller: controller.to_owned(),
            shards,
            instances: instances.map(Box::new),
            workers,
        };
        Ok((plan, signing_cap))
    }
}

fn check_permanent_wasm(selected: &SelectedFleet, config_path: &Path) -> Result<()> {
    let fleet = &selected.config;
    let dynamic = fleet.policy.dynamic_components();
    for (name, slot) in &fleet.canisters {
        if slot.wasm.is_some()
            && !dynamic.contains(name.as_str())
            && !matches!(slot.canister_type.as_deref(), Some("root" | "wasm-store"))
        {
            checked_wasm(selected, config_path, name, false)?;
        }
    }
    Ok(())
}

pub(crate) fn placement_deadlines(
    policy: &crate::config::FleetPolicy,
    now: u64,
) -> Result<(BTreeMap<&str, u64>, u64)> {
    let mut earliest = u64::MAX;
    for (name, grant) in &policy.pool_auth {
        if now < grant.not_before_ns || now >= grant.expires_at_ns {
            return Err(Error::Invalid(format!(
                "pool_auth.{name} window {}..{} must include review time {now}",
                grant.not_before_ns, grant.expires_at_ns
            )));
        }
        earliest = earliest.min(grant.expires_at_ns);
    }
    let mut deadlines = BTreeMap::new();
    let shards = policy
        .shard_pools
        .iter()
        .map(|p| ("shard_pool", &p.component, p.expires_at_ns));
    let registry = policy
        .registry
        .iter()
        .map(|p| ("registry", &p.component, p.expires_at_ns));
    let workers = policy.worker_pools.iter().map(|p| {
        (
            "worker_pool",
            &p.component,
            if p.local_no_expiry {
                Some(u64::MAX)
            } else {
                p.expires_at_ns
            },
        )
    });
    for (kind, name, deadline) in shards.chain(registry).chain(workers) {
        let deadline = check_deadline(kind, deadline, now)?;
        earliest = earliest.min(deadline);
        deadlines.insert(name.as_str(), deadline);
    }
    Ok((deadlines, earliest))
}

fn registry_grant(
    operator: &str,
    p: &RegistryConfig,
    release: (ic_wasm_store_protocol::Manifest, bool),
    selected: &SelectedFleet,
    config_path: &Path,
    expires_at_ns: u64,
) -> Result<PoolGrant<stored::InstancePool>> {
    let inner = install_args(config_path, p.install_args.as_deref())?;
    let args =
        selected
            .config
            .bind_hub_operator(&p.component, operator, inner.as_slice().to_vec())?;
    let pool = InstanceInstall {
        component: &p.component,
        root: &p.root,
        store: &p.store,
        maximum: p.max_instances,
        creation_budget: p.creation_budget,
        expires_at_ns,
    }
    .resolve(selected, release, args)?;
    creation_grant(pool, stored::ChildCreationGrant::Dedicated)
}

fn worker_grant(
    p: &WorkerPoolConfig,
    release: (ic_wasm_store_protocol::Manifest, bool),
    selected: &SelectedFleet,
    expires_at_ns: u64,
) -> Result<PoolGrant<stored::InstancePool>> {
    if selected.config.receiver_selected(&p.component) {
        return Err(Error::Invalid(
            "worker pools do not support receiver installation".into(),
        ));
    }
    let args = match p.minimum_reuse_cycles {
        Some(minimum) => canic::topology::worker::reuse_policy(minimum).map_err(supplier)?,
        None => canic::topology::WORKER_GENERATION.to_vec(),
    };
    let pool = InstanceInstall {
        component: &p.component,
        root: &p.root,
        store: &p.store,
        maximum: p.max_workers,
        creation_budget: p.creation_budget,
        expires_at_ns,
    }
    .resolve(selected, release, args)?;
    creation_grant(pool, stored::ChildCreationGrant::Worker)
}

fn standby_grant(
    fleet: &FleetConfig,
    p: &stored::StandbyPolicy,
) -> Result<PoolGrant<stored::StandbyPolicy>> {
    let binding = fleet
        .canisters
        .get(&p.root)
        .filter(|c| c.canister_type.as_deref() == Some("root"))
        .and_then(|c| c.id.clone())
        .ok_or_else(|| {
            Error::Invalid(format!(
                "standby_pool.root = {:?} requires a bound Root",
                p.root
            ))
        })?;
    let mut policy = p.clone();
    policy.root = binding;
    grant(policy, stored::CONFIGURE_STANDBY)
}

/// Match the requirements declared by each built app canister to this fleet and hub.
pub(crate) fn check_pool_requirement(
    binding: &str,
    hub: &str,
    fleet: &SelectedFleet,
) -> Result<()> {
    let (kind, component) = binding.split_once(':').ok_or_else(|| {
        Error::Invalid(format!("{hub} has malformed pool requirement {binding:?}"))
    })?;
    let declared = match kind {
        "shard" => fleet
            .config
            .policy
            .shard_pools
            .iter()
            .any(|pool| pool.component == component),
        "worker" => fleet
            .config
            .policy
            .worker_pools
            .iter()
            .any(|pool| pool.component == component),
        _ => false,
    };
    if !declared || parent(&fleet.config.canisters, component)? != hub {
        return Err(Error::Invalid(format!(
            "hub {hub:?} requires {kind} pool {component:?} in fleet {:?}; declare that pool with {hub:?} as its component's parent",
            fleet.fleet
        )));
    }
    Ok(())
}

fn creation_grant<T: Clone>(
    approval: T,
    kind: fn(T) -> stored::ChildCreationGrant,
) -> Result<PoolGrant<T>> {
    use canic::method::Contract;
    let request =
        stored::ApproveChildCreation::encode_request(&kind(approval.clone())).map_err(supplier)?;
    Ok(PoolGrant { approval, request })
}

fn grant<T: Serialize>(approval: T, method: u64) -> Result<PoolGrant<T>> {
    let request = canic::method::encode_frame(
        &approval,
        canic::method::Frame {
            method,
            direction: ic_wire::Direction::Request,
        },
        stored::LIMITS,
    )
    .map_err(supplier)?;
    Ok(PoolGrant { approval, request })
}

pub(crate) fn check_deadline(pool: &str, deadline: Option<u64>, now: u64) -> Result<u64> {
    let deadline = deadline.ok_or_else(|| {
        Error::Invalid(format!(
            "{pool}.expires_at_ns is missing; a growth approval requires an explicit deadline"
        ))
    })?;
    if deadline <= now {
        return Err(Error::Invalid(format!(
            "{pool}.expires_at_ns = {deadline} has expired; expected a deadline later than {now} (Unix nanoseconds)"
        )));
    }
    if deadline - now <= crate::signed::SIGNING_WINDOW_NS {
        return Err(Error::Invalid(format!(
            "{pool}.expires_at_ns = {deadline}; allow more than five minutes for signing"
        )));
    }
    Ok(deadline)
}
