//! Project an instance onto the existing single-Root configuration and validation path.
use super::{
    AppConfig, CanisterBinding, Config, Error, FleetDeclaration, FleetNetwork, FleetPolicy,
    Network, Result, SelectedFleet, name,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::BTreeSet;

/// Direct application services and their descendants under one Root.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SubnetTemplate {
    /// Direct services to install. Descendants require instance placement policy.
    pub services: Vec<String>,
}

/// All instances of one template contribute the same named service slot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoutingGroup {
    /// App-owned subnet template.
    pub template: String,
    /// Direct service installed on every participating subnet.
    pub service: String,
}

/// An exact subnet and its operator-approved service and growth policy.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SubnetInstance {
    /// Application-owned subnet template.
    pub template: String,
    /// Exact target subnet principal.
    pub subnet: String,
    /// Simulator route on this additional subnet of an explicitly bound local network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_routing_canister: Option<String>,
    /// Optional standby maintenance policy on this instance's Root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standby_pool: Option<super::StandbyPoolConfig>,
    /// Receiver enrollments scoped to this Root.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth: Vec<crate::AuthConfig>,
    /// Independent service install inputs and creation allowances for this instance.
    #[serde(flatten)]
    pub policy: FleetPolicy,
}

impl AppConfig {
    pub(super) fn validate_templates(&self, app: &str) -> Result<()> {
        for (template, declaration) in &self.subnet_templates {
            name(template)?;
            let mut seen = BTreeSet::new();
            if declaration.services.is_empty() {
                return Err(Error::Invalid(format!(
                    "apps.{app}.subnet_templates.{template}.services requires at least one direct service"
                )));
            }
            for service in &declaration.services {
                if !seen.insert(service)
                    || !self.canisters.get(service).is_some_and(|c| {
                        c.canister_type.as_deref() != Some("wasm-store")
                            && c.parent
                                .as_ref()
                                .and_then(|p| self.canisters.get(p))
                                .is_some_and(|p| p.canister_type.as_deref() == Some("root"))
                    })
                {
                    return Err(Error::Invalid(format!(
                        "apps.{app}.subnet_templates.{template}.services contains {service:?}; expected distinct direct application services"
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn project_instance(
        &self,
        fleet: &FleetDeclaration,
        instance: &str,
    ) -> Result<(Self, FleetDeclaration)> {
        let target = fleet.subnets.get(instance).ok_or_else(|| {
            Error::Invalid(format!(
                "unknown subnet instance {instance:?}; expected a name in the fleet subnets table"
            ))
        })?;
        let template = self.subnet_templates.get(&target.template).ok_or_else(|| {
            Error::Invalid(format!(
                "subnets.{instance}.template = {:?} must name an app subnet template",
                target.template
            ))
        })?;
        let slots: BTreeMap<_, _> = self
            .canisters
            .iter()
            .filter(|(name, slot)| {
                matches!(slot.canister_type.as_deref(), Some("root" | "wasm-store"))
                    || std::iter::successors(Some(*name), |key| {
                        self.canisters.get(*key)?.parent.as_ref()
                    })
                    .any(|ancestor| template.services.contains(ancestor))
            })
            .map(|(name, slot)| (name.clone(), slot.clone()))
            .collect();
        let root = slots
            .iter()
            .find(|(_, c)| c.canister_type.as_deref() == Some("root"))
            .ok_or_else(|| Error::Invalid("missing supplied Root".into()))?
            .0
            .clone();
        let mut declaration = FleetDeclaration {
            subnets: BTreeMap::new(),
            routing_groups: BTreeMap::new(),
            initial_subnet: None,
            canisters: fleet.canisters.clone(),
            network: fleet.network.clone(),
            journal: fleet.journal.clone(),
            local_placement_window_secs: fleet.local_placement_window_secs,
            local_frontend: fleet.local_frontend.clone(),
            local_fixture: fleet.local_fixture.clone(),
            lifetime: fleet.lifetime,
            auth: target.auth.clone(),
            standby_pool: target.standby_pool.clone(),
            policy: FleetPolicy {
                routing_services: fleet
                    .routing_groups
                    .values()
                    .filter(|group| group.template == target.template)
                    .map(|group| group.service.clone())
                    .collect(),
                subnet_instance: Some(instance.to_owned()),
                coordinator: fleet.policy.coordinator.clone(),
                ..target.policy.clone()
            },
        };
        declaration.canisters.insert(
            root,
            CanisterBinding {
                id: None,
                subnet: Some(target.subnet.clone()),
            },
        );
        Ok((
            Self {
                canisters: slots,
                fleets: BTreeMap::new(),
                subnet_templates: BTreeMap::new(),
            },
            declaration,
        ))
    }

    pub(super) fn validate_instances(
        &self,
        app: &str,
        fleet: &str,
        declaration: &FleetDeclaration,
    ) -> Result<()> {
        if !declaration
            .initial_subnet
            .as_ref()
            .is_some_and(|n| declaration.subnets.contains_key(n))
        {
            return Err(Error::Invalid(format!(
                "initial_subnet = {:?} must name a declared subnet instance",
                declaration.initial_subnet
            )));
        }
        let shared = FleetPolicy {
            coordinator: declaration.policy.coordinator.clone(),
            ..Default::default()
        };
        if shared != declaration.policy
            || !declaration.canisters.is_empty()
            || !declaration.auth.is_empty()
            || declaration.standby_pool.is_some()
        {
            return Err(Error::Invalid("named subnet instances require their own installation and placement terms; only coordinator is shared".into()));
        }
        if declaration.subnets.len() > 1 && shared.coordinator.is_none() {
            return Err(Error::Invalid(
                "multiple subnet instances require a fleet coordinator".into(),
            ));
        }
        for (group, route) in &declaration.routing_groups {
            name(group)?;
            if shared.coordinator.is_none()
                || !self
                    .subnet_templates
                    .get(&route.template)
                    .is_some_and(|t| t.services.contains(&route.service))
                || !declaration
                    .subnets
                    .values()
                    .any(|s| s.template == route.template)
            {
                return Err(Error::Invalid(format!(
                    "apps.{app}.fleets.{fleet}.routing_groups.{group} selects {:?}/{:?}; expected a fleet Coordinator and an instantiated template containing that direct service",
                    route.template, route.service
                )));
            }
        }
        let mut targets = BTreeSet::new();
        for (instance, target) in &declaration.subnets {
            name(instance)?;
            let local_addition = matches!(
                declaration.network,
                FleetNetwork::Bound(Network::Local { .. })
            ) && declaration.initial_subnet.as_ref() != Some(instance);
            if !matches!(declaration.network, FleetNetwork::Bound(_))
                || local_addition != target.local_routing_canister.is_some()
            {
                return Err(Error::Invalid(format!(
                    "subnets.{instance} requires a bound network; supply local_routing_canister only for additional simulator subnets"
                )));
            }
            if let Some(route) = &target.local_routing_canister {
                crate::network::principal(route)?;
            }
            let subnet = crate::network::placement_subnet(&target.subnet)?;
            if !targets.insert(subnet) || target.policy.coordinator.is_some() {
                return Err(Error::Invalid(format!(
                    "subnets.{instance} requires a unique canonical subnet principal and fleet-owned coordinator; supplied {:?}",
                    target.subnet
                )));
            }
            let (mut projected, config) = self.project_instance(declaration, instance)?;
            projected.fleets.insert(fleet.into(), config);
            Config {
                apps: BTreeMap::from([(app.into(), projected)]),
            }
            .validate()
            .map_err(|e| Error::Invalid(format!("subnets.{instance}: {e}")))?;
        }
        Ok(())
    }

    /// Resolve the named instance for deployment using its subnet-local service names.
    /// # Errors
    /// Refuses undeclared instances or invalid network and policy bindings.
    pub fn select_subnet(&self, fleet: &SelectedFleet, instance: &str) -> Result<SelectedFleet> {
        let (_, declaration) = self.fleet_declaration(Some(&fleet.fleet))?;
        let (projected, config) = self.project_instance(declaration, instance)?;
        Ok(SelectedFleet {
            config: projected.resolve(&config)?,
            frontend_port: fleet.frontend_port,
            app: fleet.app.clone(),
            fleet: fleet.fleet.clone(),
        })
    }
}
