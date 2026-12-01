//! Materialize publications and direct calls from the typed placement preview.
use crate::{
    Error, FleetPlanning, Plan, Result, SelectedFleet, application, publication, supplier,
};
use canic::method::Contract;
use canic_management_protocol::stored;
use std::path::Path;

pub(crate) fn prepare(
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
    terms: &FleetPlanning,
) -> Result<Vec<(Plan, Vec<u8>)>> {
    let FleetPlanning::PlacementPools {
        routes,
        capacity,
        shards,
        instances,
        workers,
        singleton,
        standby,
        increases,
        ..
    } = terms
    else {
        return Err(Error::Invalid(
            "expected a complete placement review".into(),
        ));
    };
    if !increases.is_empty() {
        return Err(Error::Blocked(
            "pool limit increases require a separate maintenance approval".into(),
        ));
    }
    let slot = |kind: &str| {
        fleet
            .config
            .canisters
            .iter()
            .find(|(_, s)| s.canister_type.as_deref() == Some(kind))
            .map(|(name, _)| name.as_str())
            .ok_or_else(|| Error::Invalid(format!("missing {kind}")))
    };
    let root = slot("root")?;
    let store = slot("wasm-store")?;
    let module = |name| crate::inspect(&fleet.wasm_path(config, name, None)?).map(|a| a.sha256);
    let root_module = module(root)?;
    let store_module = module(store)?;
    let singleton = singleton.iter().zip(
        fleet
            .config
            .policy
            .registry
            .iter()
            .filter_map(|r| r.singleton.as_ref()),
    );
    let releases = shards
        .iter()
        .map(|g| (&g.approval.pool, &g.approval.reference.manifest))
        .chain(
            instances
                .iter()
                .map(|g| (&g.approval.component, &g.approval.reference.manifest)),
        )
        .chain(
            workers
                .iter()
                .map(|g| (&g.approval.component, &g.approval.reference.manifest)),
        )
        .chain(
            singleton
                .clone()
                .map(|(g, r)| (&r.component, &g.approval.reference.manifest)),
        );
    let mut steps = Vec::new();
    for (name, manifest) in releases {
        if manifest.release.name != *name {
            return Err(Error::Invalid(format!(
                "publication of {name} requires release.name = {name:?}"
            )));
        }
        steps.push(publication::prepare_publication(
            &fleet.wasm_path(config, name, None)?,
            fleet,
            controller,
            crate::PublicationInput {
                canister: name.clone(),
                version: manifest.release.version.clone(),
                store: store.into(),
                root_module: root_module.clone(),
                store_module: store_module.clone(),
            },
            Some(manifest),
        )?);
    }
    let mut call = |method: &str, slot: &str, component: &str, args: &[u8]| -> Result<()> {
        let target = fleet
            .config
            .canisters
            .get(slot)
            .and_then(|s| s.id.clone())
            .ok_or_else(|| Error::Invalid(format!("missing installed identity for {slot}")))?;
        steps.push(application::call_plan(
            fleet,
            slot,
            target,
            controller.into(),
            vec!["fleet-start".into(), method.into(), component.into()],
            application::Request {
                method: method.into(),
                arguments: args.to_vec(),
            },
        )?);
        Ok(())
    };
    if let Some(g) = capacity {
        call(
            stored::ConfigureSubnetCapacity::NAME,
            root,
            root,
            &g.request,
        )?;
    }
    for (name, g) in routes {
        let hub = fleet.config.canisters[name]
            .parent
            .as_deref()
            .ok_or_else(|| Error::Invalid(format!("missing hub for {name}")))?;
        call(
            canic::sharding::ConfigureShardRoutes::NAME,
            hub,
            name,
            &g.request,
        )?;
    }
    for (name, request) in shards
        .iter()
        .map(|g| (&g.approval.pool, &g.request))
        .chain(
            instances
                .iter()
                .map(|g| (&g.approval.component, &g.request)),
        )
        .chain(workers.iter().map(|g| (&g.approval.component, &g.request)))
        .chain(singleton.map(|(g, r)| (&r.component, &g.request)))
    {
        call(stored::ApproveChildCreation::NAME, root, name, request)?;
    }
    if let Some(g) = standby {
        call(stored::ConfigureStandby::NAME, root, root, &g.request)?;
    }
    Ok(steps)
}

pub(crate) fn check_reply(method: &str, bytes: &[u8]) -> Result<()> {
    fn check<M: Contract<Output = std::result::Result<(), E>>, E: std::fmt::Debug>(
        bytes: &[u8],
    ) -> Result<()> {
        M::decode_reply(bytes)
            .map_err(supplier)?
            .map_err(|e| Error::Blocked(format!("{} refused placement: {e:?}", M::NAME)))
    }
    match method {
        stored::ConfigureSubnetCapacity::NAME => check::<stored::ConfigureSubnetCapacity, _>(bytes),
        stored::ConfigureStandby::NAME => check::<stored::ConfigureStandby, _>(bytes),
        stored::ApproveChildCreation::NAME => check::<stored::ApproveChildCreation, _>(bytes),
        canic::sharding::ConfigureShardRoutes::NAME => {
            check::<canic::sharding::ConfigureShardRoutes, _>(bytes)
        }
        _ => Err(Error::Invalid("unexpected placement method".into())),
    }
}
