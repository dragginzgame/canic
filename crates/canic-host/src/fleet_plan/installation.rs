//! Construct a permanent installation from declared roles and their exact Wasm inputs.
use super::{
    CHILD_WINDOW_NS, CreatedCanister, FleetChild, FleetPlan, FleetReceiver, FleetStore,
    STORE_CYCLES, invalid,
};
use crate::{DeploymentName, Error, Plan, Result, SelectedFleet, artifact, plan, store};
use canic_management_protocol::children::ChildId;
use std::path::Path;

pub(super) struct Installation {
    pub(super) plan: FleetPlan,
    pub(super) coordinator_bytes: Option<Vec<u8>>,
    pub(super) root_bytes: Vec<u8>,
    pub(super) child_bytes: Vec<Vec<u8>>,
    pub(super) store_bytes: Vec<u8>,
}

pub(super) fn prepare(
    config_path: &Path,
    selected: &SelectedFleet,
    controller: &str,
    cycles: Option<u64>,
    execute_at_ns: Option<u64>,
    fleet_origin: Option<&str>,
) -> Result<Installation> {
    let slots = &selected.config.canisters;
    let store_name = selected.config.infrastructure_slot("wasm-store")?;
    let root_name = selected.config.infrastructure_slot("root")?;
    if slots[root_name].parent.is_some() || slots.values().any(|s| s.id.is_some()) {
        return Err(invalid());
    }
    let children: Vec<_> = slots
        .iter()
        .filter(|(_, s)| {
            s.parent.as_deref() == Some(root_name)
                && s.canister_type.as_deref() != Some("wasm-store")
        })
        .collect();
    let limit = selected
        .config
        .policy
        .subnet_child_limit
        .unwrap_or(canic_management_protocol::stored::DEFAULT_SUBNET_CHILD_LIMIT);
    if (children.is_empty() && fleet_origin.is_none()) || children.len() > limit as usize {
        return Err(Error::Invalid(format!(
            "fleet declares {} direct application children under {root_name}; supported range is 1..={limit} (Wasm Store is separate)",
            children.len()
        )));
    }
    let dynamic = selected.config.policy.dynamic_components();
    for (name, slot) in slots {
        let nested = slot
            .parent
            .as_ref()
            .is_some_and(|parent| parent != root_name);
        if (slot.parent.is_none() && name != root_name) || nested != dynamic.contains(name.as_str())
        {
            return Err(Error::Invalid(format!(
                "{name} must be a direct service under {root_name} or a nested component with a declared allocation policy"
            )));
        }
    }
    if slots[store_name].parent.as_deref() != Some(root_name) {
        return Err(invalid());
    }
    let root_bytes = store::read(
        &selected.wasm_path(config_path, root_name, None)?,
        artifact::MAX_ARTIFACT_BYTES,
    )?;
    let methods = artifact::exported_methods(&root_bytes)?;
    if selected
        .config
        .policy
        .local_service_cycles
        .values()
        .any(|cycles| *cycles != canic_management_protocol::CREATION_CYCLES)
    {
        use canic::method::Contract as _;
        for method in [
            canic_management_protocol::application::StageFundedService::NAME,
            canic_management_protocol::application::ReserveFundedService::NAME,
        ] {
            if !methods
                .iter()
                .any(|m| m.mode == "update" && m.name == method)
            {
                return Err(Error::Invalid(format!(
                    "local_service_cycles requires a Root exporting {method}"
                )));
            }
        }
    }
    if !selected.config.policy.attestation_receivers.is_empty()
        && [
            super::role_key::METHOD,
            "issue_role_proof",
            "close_role_issuance",
            "observe_child_deployments",
        ]
        .iter()
        .any(|required| {
            !methods
                .iter()
                .any(|m| m.mode == "update" && m.name == *required)
        })
    {
        return Err(Error::Invalid(
            "the selected Root is missing required role issuance endpoints".into(),
        ));
    }
    if let Some(service) = selected
        .config
        .policy
        .receiver_policy
        .as_ref()
        .and_then(|p| p.issuer.service())
        && !methods
            .iter()
            .any(|m| m.mode == "update" && m.name == "reserve_service")
    {
        return Err(Error::Invalid(format!(
            "receiver_policy.issuer.service = {service:?} requires Root with reserve_service"
        )));
    }
    let child_bytes: Vec<_> = children
        .iter()
        .map(|(name, _)| {
            let bytes = store::read(
                &selected.wasm_path(config_path, name, None)?,
                artifact::MAX_ARTIFACT_BYTES,
            )?;
            Ok(bytes)
        })
        .collect::<Result<_>>()?;
    let store_bytes = store::read(
        &selected.wasm_path(config_path, store_name, None)?,
        artifact::MAX_WASM,
    )?;
    let now = crate::now()?;
    let dispatch = execute_at_ns.unwrap_or(now);
    let name = |slot: &str| DeploymentName {
        app: selected.app.clone(),
        fleet: selected.fleet.clone(),
        canister: slot.into(),
    };
    let issuer_service = selected
        .config
        .policy
        .receiver_policy
        .as_ref()
        .and_then(|p| p.issuer.service())
        .map(str::to_owned);
    let service_cycles = |name: &str| {
        selected
            .config
            .policy
            .local_service_cycles
            .get(name)
            .copied()
            .unwrap_or(canic_management_protocol::CREATION_CYCLES)
    };
    let root = Plan {
        version: plan::APPROVAL_VERSION,
        network: selected.config.network.clone(),
        signer: controller.into(),
        artifact: artifact::admit_bounded(&root_bytes, artifact::MAX_ARTIFACT_BYTES)?,
        action: crate::PlanAction::Create {
            bootstrap: (fleet_origin.is_some()
                || issuer_service.is_some()
                || selected.config.policy.subnet_child_limit.is_some()
                || children.len() > 3)
                .then_some(canic_management_protocol::stored::RootBootstrap {
                    services: u32::try_from(children.len()).map_err(|_| invalid())?,
                    max_children: limit,
                    allow_large_subnet: selected.config.policy.allow_large_subnet,
                }),
            cycles: match cycles {
                Some(total) => total
                    .checked_sub(selected.config.policy.coordinator_cycles().unwrap_or(0))
                    .and_then(|remaining| remaining.checked_sub(STORE_CYCLES)),
                None => children.iter().try_fold(
                    2 * canic_management_protocol::CREATION_CYCLES,
                    |total, (name, _)| total.checked_add(service_cycles(name)),
                ),
            }
            .ok_or_else(invalid)?,
        }
        .with_root_subnet(slots[root_name].subnet.as_deref()),
        created_at_ns: now,
        expires_at_ns: dispatch.checked_add(CHILD_WINDOW_NS).ok_or_else(invalid)?,
        deployment: Some(name(root_name)),
    };
    let definition = |index: usize| -> Result<FleetChild> {
        let component = children[index].0;
        let mut install_input = selected
            .config
            .policy
            .service_install_args
            .get(component)
            .map(|path| {
                store::read(
                    &config_path.with_file_name(path),
                    canic_management_protocol::application::MAX_ARGUMENT_BYTES,
                )
            })
            .transpose()?;

        if selected.config.policy.routing_services.contains(component)
            && !selected
                .config
                .policy
                .attestation_receivers
                .contains(component)
            && selected.config.route_operator_type(component).is_none()
            && selected.config.funding_operator_type(component).is_none()
        {
            // Retain the slot name in Root's normal service evidence without granting administration.
            let args = canic::topology::directory::ServiceInstall {
                name: component.clone(),
                canister_type: children[index]
                    .1
                    .canister_type
                    .clone()
                    .unwrap_or_else(|| component.clone()),
                hub_operator: None,
                funding_operator: None,
                application: install_input.take().unwrap_or_default(),
            };
            install_input = Some(args.encode().map_err(|e| Error::Invalid(e.into()))?);
        }
        let bytes = &child_bytes[index];
        let methods = artifact::placement_exports(bytes, |binding| {
            crate::config::sharding::check_pool_requirement(binding, component, selected)
        })?;
        let upgrade_hooks = artifact::hooks_from_exports(&methods)?;
        let hash = ic_wasm_store_protocol::digest(bytes);
        let version = crate::hex(&hash);
        Ok(FleetChild {
            upgrade_hooks,
            slot: ChildId::service(index).ok_or_else(invalid)?,
            deployment: name(children[index].0),
            parent: CreatedCanister {
                operation: String::new(),
            },
            artifact: crate::artifact::Artifact {
                sha256: version.clone(),
                bytes: bytes.len(),
            },
            release: crate::publication::manifest_with_digest(
                ic_wasm_store_protocol::Release {
                    name: children[index].0.clone(),
                    version,
                },
                bytes,
                hash,
            ),
            funding_operator_type: selected
                .config
                .funding_operator_type(children[index].0)
                .map(str::to_owned),
            route_operator_type: selected
                .config
                .route_operator_type(children[index].0)
                .map(str::to_owned),
            receiver: if selected.config.receiver_selected(children[index].0) {
                let application = install_input.take().unwrap_or_default();
                if selected
                    .config
                    .policy
                    .attestation_receivers
                    .contains(component)
                    && (application.len() != 16 || application == [0; 16])
                {
                    return Err(Error::Invalid(format!(
                        "service_install_args.{component} must supply a nonzero 16-byte DB service nonce"
                    )));
                }
                Some(FleetReceiver {
                    policy: selected
                        .config
                        .policy
                        .receiver_policy
                        .clone()
                        .ok_or_else(invalid)?,
                    application,
                })
            } else {
                None
            },
            install_input,
            receiver_type: selected
                .config
                .policy
                .attestation_receivers
                .contains(children[index].0)
                .then(|| children[index].1.canister_type.clone())
                .flatten(),
            creation_cycles: service_cycles(component),
            execute_at_ns: dispatch,
        })
    };
    let coordinator_bytes = selected
        .config
        .policy
        .coordinator_cycles()
        .filter(|_| fleet_origin.is_none())
        .map(|_| {
            store::read(
                &config_path
                    .with_file_name("artifacts")
                    .join("coordinator.wasm"),
                artifact::MAX_WASM,
            )
        })
        .transpose()?;
    let coordinator = coordinator_bytes
        .as_ref()
        .map(|bytes| -> Result<Plan> {
            Ok(Plan {
                action: crate::PlanAction::Create {
                    bootstrap: None,
                    cycles: selected
                        .config
                        .policy
                        .coordinator_cycles()
                        .ok_or_else(invalid)?,
                },
                artifact: artifact::admit(bytes)?,
                deployment: Some(name("coordinator")),
                created_at_ns: root.created_at_ns.checked_add(1).ok_or_else(invalid)?,
                ..root.clone()
            })
        })
        .transpose()?;
    let plan = FleetPlan {
        subnet_instance: selected.config.policy.subnet_instance.clone(),
        fleet_origin: fleet_origin.map(str::to_owned),
        coordinator: coordinator.map(Box::new),
        shard_verifier: selected.config.policy.has_attested_shards(),
        issuer_service,
        version: plan::APPROVAL_VERSION,
        children: (0..children.len()).map(definition).collect::<Result<_>>()?,
        root,
        store: FleetStore {
            deployment: name(store_name),
            parent: CreatedCanister {
                operation: String::new(),
            },
            artifact: artifact::admit(&store_bytes)?,
            creation_cycles: STORE_CYCLES,
        },
    };
    Ok(Installation {
        coordinator_bytes,
        plan,
        root_bytes,
        child_bytes,
        store_bytes,
    })
}
