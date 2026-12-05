//! Materialize publications and direct calls from the typed placement preview.
use crate::{
    Error, PlacementPlan, Plan, Result, SelectedFleet, application, publication, supplier,
};
use canic::method::Contract;
use canic_management_protocol::stored;
use std::path::Path;

pub(crate) fn retain(
    held: &crate::store::Store,
    step: Plan,
    bytes: &[u8],
) -> Result<(String, Plan)> {
    if step.application_call().is_some() {
        application::retain_call_locked(held, step, bytes, true)
    } else {
        crate::plan::retain_locked(held, step, bytes)
    }
}

pub(super) async fn validate_enrollment(
    step: &Plan,
    call: &application::Approval,
    enrollment: Option<&super::Enrollment>,
) -> Result<()> {
    use canic_management_protocol::coordinator::PrepareRootEnrollment;
    let e = enrollment
        .ok_or_else(|| Error::Invalid("missing approved Coordinator enrollment".into()))?;
    let client = step.network.client()?;
    let root = crate::network::principal(&e.root)?;
    if crate::network::subnet(&client, &e.root).await?.to_text() != e.subnet {
        return Err(Error::Blocked(
            "Root placement differs from enrollment approval".into(),
        ));
    }
    for (id, module) in [
        (root, &e.root_module),
        (
            crate::network::principal(&e.coordinator)?,
            &e.coordinator_module,
        ),
    ] {
        crate::operation::verify_install(&client, id, &step.signer, module).await?;
    }
    let target = if call.method == PrepareRootEnrollment::NAME {
        &e.coordinator
    } else {
        &e.root
    };
    if &call.canister != target {
        return Err(Error::Invalid(
            "enrollment target differs from approval".into(),
        ));
    }
    Ok(())
}

pub(super) async fn apply(
    journal: &Path,
    location: &Path,
    operation: &str,
    step: &Plan,
    identity: &str,
    icp: &Path,
) -> Result<()> {
    match crate::operation::apply_at(journal, location, operation, identity, icp).await? {
        crate::ApplyOutcome::Publication { publication }
            if publication.status.as_ref().is_some_and(|s| s.published) =>
        {
            Ok(())
        }
        crate::ApplyOutcome::Call { call } => {
            let request = step
                .application_call()
                .ok_or_else(|| Error::Invalid("unexpected application reply".into()))?;
            check_reply(&request.method, &call.bytes)
        }
        _ => Err(Error::Blocked(format!(
            "placement step {operation} is pending; resume the original placement approval"
        ))),
    }
}

pub(crate) fn prepare(
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
    terms: &PlacementPlan,
    mut artifact: impl FnMut(&str, &ic_wasm_store_protocol::Manifest) -> Result<Vec<u8>>,
) -> Result<Vec<(Plan, Vec<u8>)>> {
    let PlacementPlan {
        routes,
        capacity,
        shards,
        instances,
        workers,
        singleton,
        standby,
        increases,
        ..
    } = terms;
    if !increases.is_empty() {
        return Err(Error::Blocked(
            "pool limit increases require a separate maintenance approval".into(),
        ));
    }
    let root = fleet.config.infrastructure_slot("root")?;
    let store = fleet.config.infrastructure_slot("wasm-store")?;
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
    let grants = shards
        .iter()
        .map(|g| (&g.approval.pool, &g.approval.reference.manifest, &g.request))
        .chain(instances.iter().map(|g| {
            (
                &g.approval.component,
                &g.approval.reference.manifest,
                &g.request,
            )
        }))
        .chain(workers.iter().map(|g| {
            (
                &g.approval.component,
                &g.approval.reference.manifest,
                &g.request,
            )
        }))
        .chain(singleton.map(|(g, r)| (&r.component, &g.approval.reference.manifest, &g.request)));
    let mut steps = Vec::new();
    let call_plan = |slot: &str, target: String, method: &str, component: &str, arguments| {
        application::call_plan(
            fleet,
            slot,
            target,
            controller.into(),
            vec!["fleet-start".into(), method.into(), component.into()],
            application::Request {
                method: method.into(),
                arguments,
            },
        )
    };
    if let Some(e) = &terms.enrollment {
        use canic_management_protocol::coordinator::{
            CoordinatorBinding, EnrollFleetRoot as Enroll, Enrollment,
            PrepareRootEnrollment as Prepare,
        };
        let subnet = crate::network::principal(&e.subnet)?;
        let pair = Enrollment {
            subnet,
            root: crate::network::principal(&e.root)?,
        };
        let binding = CoordinatorBinding {
            subnet,
            coordinator: crate::network::principal(&e.coordinator)?,
        };
        for (slot, target, method, arguments) in [
            (
                "coordinator",
                &e.coordinator,
                Prepare::NAME,
                Prepare::encode_request(&pair).map_err(supplier)?,
            ),
            (
                root,
                &e.root,
                Enroll::NAME,
                Enroll::encode_request(&binding).map_err(supplier)?,
            ),
        ] {
            steps.push(call_plan(slot, target.clone(), method, slot, arguments)?);
        }
    }
    for (name, manifest, _) in grants.clone() {
        if manifest.release.name != *name {
            return Err(Error::Invalid(format!(
                "publication of {name} requires release.name = {name:?}"
            )));
        }
        steps.push(publication::prepare_publication(
            artifact(name, manifest)?,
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
        steps.push(call_plan(slot, target, method, component, args.to_vec())?);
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
    for (name, _, request) in grants {
        call(stored::ApproveChildCreation::NAME, root, name, request)?;
        if let Some(g) = terms.pool_auth.get(name) {
            use canic::auth::enrollment::{AccessChange, ChangeAuthAccess};
            let args = ChangeAuthAccess::encode_request(&AccessChange::GrantPool(g.grant()?))
                .map_err(supplier)?;
            call(ChangeAuthAccess::NAME, root, name, &args)?;
        }
    }
    for (name, service) in &terms.service_auth {
        let grant = service.terms.grant(&fleet.config)?;
        use canic::auth::enrollment::{AccessChange, ChangeAuthAccess};
        let args = ChangeAuthAccess::encode_request(&AccessChange::Grant(grant.clone()))
            .map_err(supplier)?;
        call(ChangeAuthAccess::NAME, root, name, &args)?;
        let args = RefreshReceiver::encode_request(&grant.receiver).map_err(supplier)?;
        call(RefreshReceiver::NAME, root, name, &args)?;
    }
    if let Some(g) = standby {
        call(stored::ConfigureStandby::NAME, root, root, &g.request)?;
    }
    Ok(steps)
}

struct RefreshReceiver;
impl Contract for RefreshReceiver {
    const NAME: &'static str = "refresh_auth_receiver";
    const ID: u64 = canic::auth::enrollment::TRIGGER_REFRESH;
    const REQUEST: ic_wire::Limits = canic::auth::enrollment::LIMITS;
    const REPLY: ic_wire::Limits = Self::REQUEST;
    type Input = canic::auth::enrollment::types::Principal;
    type Output = std::result::Result<(), canic::auth::enrollment::Error>;
}

pub(crate) fn check_reply(method: &str, bytes: &[u8]) -> Result<()> {
    fn check<M: Contract<Output = std::result::Result<(), E>>, E: std::fmt::Debug>(
        bytes: &[u8],
    ) -> Result<()> {
        M::decode_reply(bytes)
            .map_err(supplier)?
            .map_err(|e| Error::Blocked(format!("{} refused placement: {e:?}", M::NAME)))
    }
    use canic_management_protocol::coordinator::{EnrollFleetRoot, PrepareRootEnrollment};
    match method {
        canic::auth::enrollment::ChangeAuthAccess::NAME => {
            check::<canic::auth::enrollment::ChangeAuthAccess, _>(bytes)
        }
        RefreshReceiver::NAME => check::<RefreshReceiver, _>(bytes),
        PrepareRootEnrollment::NAME => check::<PrepareRootEnrollment, _>(bytes),
        EnrollFleetRoot::NAME => check::<EnrollFleetRoot, _>(bytes),
        stored::ConfigureSubnetCapacity::NAME => check::<stored::ConfigureSubnetCapacity, _>(bytes),
        stored::ConfigureStandby::NAME => check::<stored::ConfigureStandby, _>(bytes),
        stored::ApproveChildCreation::NAME => check::<stored::ApproveChildCreation, _>(bytes),
        canic::sharding::ConfigureShardRoutes::NAME => {
            check::<canic::sharding::ConfigureShardRoutes, _>(bytes)
        }
        _ => Err(Error::Invalid("unexpected placement method".into())),
    }
}
