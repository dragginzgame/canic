//! Add infrastructure on another subnet under the original operator's fleet lock.
use super::{Enrollment, PlacementReview, enrollment, original, placement_review};
use crate::{Error, FleetPlan, Network, Result, SelectedFleet, fleet_plan, store, supplier};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// A subnet addition scoped to the original installation, operator and network.
pub struct SubnetDeployment {
    _owner: store::Store,
    parent: String,
    operator: String,
    coordinator: Enrollment,
    fleet: SelectedFleet,
    journal: PathBuf,
    reservation: PathBuf,
    retained: Option<(String, Box<FleetPlan>)>,
}

fn read_reservation(path: &Path) -> Result<String> {
    let id: String = store::json(path)?;
    crate::decode_hash(&id)?;
    Ok(id)
}

impl SubnetDeployment {
    /// Select a new subnet under the existing coordinated fleet's operator lock.
    /// A local simulator needs a routing canister on the target subnet.
    /// # Errors
    /// Refuses a missing original installation, another operator, or conflicting retained terms.
    pub fn open(
        journal: &Path,
        fleet: &SelectedFleet,
        operator: &str,
        subnet: &str,
        route: Option<&str>,
    ) -> Result<Self> {
        Self::open_target(journal, fleet, operator, subnet, route, None)
    }

    /// Deploy the service topology and approved placement policy of a resolved subnet instance.
    /// # Errors
    /// Requires an exact target subnet and the original coordinated fleet journal.
    pub fn open_instance(
        journal: &Path,
        initial: &SelectedFleet,
        fleet: &SelectedFleet,
        operator: &str,
        route: Option<&str>,
    ) -> Result<Self> {
        let root = fleet.config.infrastructure_slot("root")?;
        let subnet = fleet.config.canisters[root]
            .subnet
            .as_deref()
            .ok_or_else(|| Error::Invalid("subnet instance requires a target principal".into()))?;
        Self::open_target(journal, fleet, operator, subnet, route, Some(initial))
    }

    fn open_target(
        journal: &Path,
        fleet: &SelectedFleet,
        operator: &str,
        subnet: &str,
        route: Option<&str>,
        initial: Option<&SelectedFleet>,
    ) -> Result<Self> {
        crate::network::placement_subnet(subnet)?;
        let owner = store::Store::open(journal)?;
        let (parent, plan) = original(journal, fleet)?.ok_or_else(|| {
            Error::Blocked("adding a subnet requires the original coordinated fleet journal".into())
        })?;
        if plan.root.signer != operator
            || plan.fleet_origin.is_some()
            || !plan.belongs(initial.unwrap_or(fleet))
        {
            return Err(Error::Blocked(
                "adding a subnet requires the original fleet operator and journal".into(),
            ));
        }
        let base = owner.operation(&parent)?;
        let coordinator = enrollment(&base, &plan)?
            .ok_or_else(|| Error::Blocked("adding a subnet requires a coordinated fleet".into()))?;
        if coordinator.subnet == subnet {
            return Err(Error::Invalid(format!(
                "subnet {subnet} already hosts the fleet's initial Root"
            )));
        }
        let mut fleet = fleet.clone();
        match (&mut fleet.config.network, route) {
            (Network::Mainnet, Some(_)) => {
                return Err(Error::Invalid(
                    "--local-routing-canister requires a local fleet".into(),
                ));
            }
            (
                Network::Local {
                    routing_canister, ..
                },
                Some(route),
            ) => {
                *routing_canister = crate::network::principal(route)?.to_text();
            }
            (Network::Local { .. }, None) => return Err(Error::Invalid(
                "a local subnet addition requires --local-routing-canister on the target subnet"
                    .into(),
            )),
            (Network::Mainnet, None) => {}
        }
        if initial.is_none() {
            let policy = &fleet.config.policy;
            fleet.config.policy = crate::FleetPolicy {
                coordinator: policy.coordinator.clone(),
                subnet_child_limit: policy.subnet_child_limit,
                allow_large_subnet: policy.allow_large_subnet,
                ..Default::default()
            };
            fleet.config.standby_pool = None;
            fleet.config.auth.clear();
            fleet.config.canisters.retain(|_, slot| {
                matches!(slot.canister_type.as_deref(), Some("wasm-store" | "root"))
            });
            for slot in fleet.config.canisters.values_mut() {
                slot.id = None;
                slot.subnet = Some(subnet.to_owned());
            }
        }
        let journal = base.join(format!("subnet-{subnet}"));
        let reservation = base.join(format!("subnet-{subnet}.json"));
        let retained = if reservation.try_exists().map_err(supplier)? {
            let id = read_reservation(&reservation)?;
            let retained = fleet_plan::load(&journal.join(&id), &id)?;
            if retained.fleet_origin.as_ref() != Some(&parent)
                || !retained.belongs(&fleet)
                || retained.root.action.root_subnet() != Some(subnet)
            {
                return Err(Error::Blocked(
                    "subnet reservation differs from its original approval".into(),
                ));
            }
            Some((id, Box::new(retained)))
        } else {
            if let Some(instance) = &fleet.config.policy.subnet_instance
                && (plan.subnet_instance.as_ref() == Some(instance)
                    || additions(&base, &parent)?
                        .iter()
                        .any(|r| r.instance.as_ref() == Some(instance) && r.subnet != subnet))
            {
                return Err(Error::Blocked(format!(
                    "subnet instance {instance} already has a reservation on another subnet"
                )));
            }
            None
        };
        Ok(Self {
            _owner: owner,
            parent,
            operator: operator.into(),
            coordinator,
            fleet,
            journal,
            reservation,
            retained,
        })
    }
    /// Nested journal for this subnet alone.
    #[must_use]
    pub fn journal(&self) -> &Path {
        &self.journal
    }
    /// Infrastructure slots and verified network selection for this subnet.
    #[must_use]
    pub fn fleet(&self) -> &SelectedFleet {
        &self.fleet
    }
    /// Review the original bounded infrastructure installation.
    /// # Errors
    /// Refuses a changed or missing reservation.
    pub fn bootstrap(&self, config: &Path) -> Result<super::BootstrapReview> {
        let retained = match &self.retained {
            Some(retained) => Some(Cow::Borrowed(retained)),
            // The same handle may have published the reservation on a previous review.
            None if self.reservation.try_exists().map_err(supplier)? => {
                let id = read_reservation(&self.reservation)?;
                let plan = fleet_plan::load(&self.journal.join(&id), &id)?;
                Some(Cow::Owned((id, Box::new(plan))))
            }
            None => None,
        };
        if let Some(retained) = retained {
            let (id, plan) = retained.as_ref();
            let dir = self.journal.join(id);
            if fleet_plan::cancelled(&dir, id)? {
                return Err(Error::Blocked(
                    "the original subnet approval was cancelled".into(),
                ));
            }
            let receipts = fleet_plan::bootstrap_receipts(&dir, plan)?;
            return Ok(if super::bootstrap_complete(&dir, plan, &receipts)? {
                super::BootstrapReview::Unchanged {
                    operation: id.clone(),
                }
            } else {
                let (operation, fleet_plan) = retained.into_owned();
                super::BootstrapReview::Create {
                    operation,
                    fleet_plan,
                }
            });
        }
        let review: super::BootstrapReview = fleet_plan::plan_subnet(
            &self.journal,
            config,
            &self.fleet,
            &self.operator,
            &self.parent,
        )?
        .try_into()?;
        let id = match &review {
            super::BootstrapReview::Create { operation, .. }
            | super::BootstrapReview::Unchanged { operation } => operation,
        };
        store::put_json(&self.reservation, id)?;
        Ok(review)
    }
    /// Check that the requested creation digest owns this subnet before spending.
    /// # Errors
    /// Refuses an absent or conflicting reservation.
    pub fn check_bootstrap(&self, digest: &str) -> Result<()> {
        if read_reservation(&self.reservation)? != digest {
            return Err(Error::Blocked(
                "subnet bootstrap digest differs from the original reservation".into(),
            ));
        }
        Ok(())
    }
    /// Review enrollment for the installed Root with the original Coordinator.
    /// # Errors
    /// Refuses incomplete or conflicting installation evidence.
    pub fn placement(&self, config: &Path) -> Result<Option<PlacementReview>> {
        placement_review(
            &self.journal,
            config,
            &self.fleet,
            &self.operator,
            Some(&self.coordinator),
        )
    }
}

/// Resolve a named instance against its retained bootstrap before operating on its journal.
/// # Errors
/// Refuses missing reservations and differences in origin, network, target or service roster.
pub fn installed_instance(
    journal: &Path,
    initial: &SelectedFleet,
    app: &crate::config::AppConfig,
    name: &str,
) -> Result<(SelectedFleet, PathBuf)> {
    let declaration = &app.fleets[&initial.fleet];
    let mut selected = app.select_subnet(initial, name)?;
    let (origin, primary) = super::original_for(
        journal,
        &initial.app,
        &initial.fleet,
        Some(&initial.config.network),
    )?
    .ok_or_else(|| Error::Blocked("missing original fleet installation".into()))?;
    if !primary.belongs(initial) || primary.fleet_origin.is_some() {
        return Err(Error::Blocked(
            "initial subnet differs from retained installation".into(),
        ));
    }
    let (dir, id, plan) = if declaration.initial_subnet.as_deref() == Some(name) {
        (journal.to_path_buf(), origin, primary)
    } else {
        let target = &declaration.subnets[name];
        if let (
            Network::Local {
                routing_canister, ..
            },
            Some(route),
        ) = (&mut selected.config.network, &target.local_routing_canister)
        {
            routing_canister.clone_from(route);
        }
        let base = journal.join(&origin);
        let reservation = base.join(format!("subnet-{}.json", target.subnet));
        if !reservation.try_exists().map_err(supplier)? {
            return Err(Error::Blocked(format!(
                "subnet {name} awaits bootstrap review"
            )));
        }
        let id = read_reservation(&reservation)?;
        let nested = base.join(format!("subnet-{}", target.subnet));
        let plan = fleet_plan::load_header(&nested.join(&id), &id)?;
        if plan.fleet_origin.as_ref() != Some(&origin) || !plan.belongs(&selected) {
            return Err(Error::Blocked(format!(
                "subnet {name} differs from its retained reservation"
            )));
        }
        (nested, id, plan)
    };
    let receipts = fleet_plan::bootstrap_receipts(&dir.join(&id), &plan)?;
    Ok((super::bind_receipts(selected, &id, &receipts)?, dir))
}

/// Additional subnet receipts held by the original fleet journal.
#[derive(Debug, serde::Serialize)]
pub struct SubnetStatus {
    /// Configured instance owning this subnet, when deployed from a template.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// Target subnet of the approved installation.
    pub subnet: String,
    /// Installed principal from Root's creation receipt.
    pub root: Option<String>,
    /// Installed principal from the Store receipt.
    pub store: Option<String>,
    /// Whether both reviewed enrollment calls returned success.
    pub enrolled: bool,
}

pub(super) fn additions(base: &Path, origin: &str) -> Result<Vec<SubnetStatus>> {
    let mut statuses = Vec::new();
    for entry in std::fs::read_dir(base).map_err(supplier)? {
        let entry = entry.map_err(supplier)?;
        let name = entry.file_name();
        let Some(subnet) = name
            .to_str()
            .and_then(|s| s.strip_prefix("subnet-"))
            .and_then(|s| s.strip_suffix(".json"))
        else {
            continue;
        };
        crate::network::placement_subnet(subnet)?;
        let id = read_reservation(&entry.path())?;
        let journal = base.join(format!("subnet-{subnet}"));
        let dir = journal.join(&id);
        let plan = fleet_plan::load(&dir, &id)?;
        if plan.fleet_origin.as_deref() != Some(origin)
            || plan.root.action.root_subnet() != Some(subnet)
        {
            return Err(Error::Blocked(
                "subnet receipt differs from fleet reservation".into(),
            ));
        }
        let enrolled = super::retained_placement(&journal, &dir, &id)?.is_some_and(|r| r.complete);
        statuses.push(SubnetStatus {
            instance: plan.subnet_instance.clone(),
            subnet: subnet.into(),
            root: fleet_plan::root_receipt(&dir, &plan)?.map(|r| r.canister),
            store: fleet_plan::store_receipt(&dir, &plan)?.map(|r| r.canister),
            enrolled,
        });
    }
    statuses.sort_by(|a, b| a.subnet.cmp(&b.subnet));
    Ok(statuses)
}

/// Check the owning reservation even when a caller addresses the operation by digest.
pub(crate) async fn before_create(
    dir: &Path,
    id: &str,
    plan: &crate::FleetPlan,
    origin: &str,
) -> Result<()> {
    use canic::method::Contract;
    use canic_management_protocol::coordinator::ReadActiveRoot;
    let subnet = plan
        .root
        .action
        .root_subnet()
        .ok_or_else(|| Error::Invalid("missing approved subnet".into()))?;
    let base = dir
        .ancestors()
        .nth(2)
        .ok_or_else(|| Error::Invalid("missing original fleet journal".into()))?;
    let reserved = read_reservation(&base.join(format!("subnet-{subnet}.json")))?;
    if reserved != id || base.file_name().and_then(|name| name.to_str()) != Some(origin) {
        return Err(Error::Blocked(
            "subnet creation requires its original fleet reservation".into(),
        ));
    }
    let primary = fleet_plan::load(base, origin)?;
    let owner = primary
        .coordinator
        .as_ref()
        .ok_or_else(|| Error::Blocked("original fleet has no Coordinator".into()))?;
    if primary.root.signer != plan.root.signer || primary.root.deployment != plan.root.deployment {
        return Err(Error::Blocked(
            "subnet approval differs from original fleet operator or Root slot".into(),
        ));
    }
    if dir
        .join("root/create/signed.json")
        .try_exists()
        .map_err(supplier)?
    {
        return Ok(());
    }
    let receipt = fleet_plan::coordinator_receipt(base, owner)?
        .ok_or_else(|| Error::Blocked("missing original Coordinator receipt".into()))?;
    let client = primary.root.network.client()?;
    let coordinator = crate::network::principal(&receipt.canister)?;
    crate::operation::controllers(&client, coordinator, &plan.root.signer).await?;
    if crate::operation::module(&client, coordinator).await? != receipt.module_hash {
        return Err(Error::Blocked(
            "Coordinator module differs from original installation".into(),
        ));
    }
    let lookup = async |subnet: &str| {
        let args = ReadActiveRoot::encode_request(&crate::network::placement_subnet(subnet)?)
            .map_err(supplier)?;
        let reply =
            crate::network::query(&client, coordinator, ReadActiveRoot::NAME, &args).await?;
        ReadActiveRoot::decode_reply(&reply).map_err(supplier)
    };
    let initial = super::root_enrollment(base, &primary, receipt.canister, receipt.module_hash)?;
    if lookup(&initial.subnet).await? != Some(crate::network::principal(&initial.root)?)
        || lookup(subnet).await?.is_some()
    {
        return Err(Error::Blocked(
            "subnet addition requires the original active Root and an unoccupied target subnet"
                .into(),
        ));
    }
    Ok(())
}
