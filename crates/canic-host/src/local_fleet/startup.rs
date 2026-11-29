//! Start and verify a persistent fleet through the existing deployment journal.
use super::{exists, selection, set_running};
use crate::{
    ApplyOutcome, Error, FleetPlanning, Network, OperationStatus, Result, SelectedFleet, store,
    supplier,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Progress from the active local startup operation.
pub enum StartupProgress<'a> {
    /// The next operation, which can include an interactive signer or fixture.
    Stage(&'static str),
    /// Operation with its selected fleet or components.
    Context(&'static str, &'a str),
    /// Background work that leaves the terminal available for progress.
    Working(&'static str),
    /// Completed checks and the canister currently being inspected.
    Checks {
        /// Kind of check performed for each canister.
        stage: &'static str,
        /// Number of successful checks.
        completed: usize,
        /// Number of canisters selected for this check.
        total: usize,
        /// Next canister, or none after the final successful check.
        next: Option<&'a str>,
    },
}

/// Build or resolve local Wasms, resume the original installation, and publish verified connection details.
/// # Errors
/// Returns signer, build, deployment, readiness and connection publication failures.
pub async fn start(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
    icp: &Path,
    mut stage: impl FnMut(&'static str),
) -> Result<PathBuf> {
    let mut previous = None;
    start_with_progress(path, app, fleet, icp, false, |event| {
        let label = match event {
            StartupProgress::Stage(label)
            | StartupProgress::Working(label)
            | StartupProgress::Context(label, _)
            | StartupProgress::Checks { stage: label, .. } => label,
        };
        if previous != Some(label) {
            stage(label);
            previous = Some(label);
        }
    })
    .await
}

/// Start a local fleet and report progress for individual canister checks.
/// # Errors
/// Returns the same startup failures as [`start`].
pub async fn start_with_progress(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
    icp: &Path,
    verbose: bool,
    stage: impl FnMut(StartupProgress<'_>),
) -> Result<PathBuf> {
    crate::signed::VERBOSE_SIGNER
        .scope(verbose, start_inner(path, app, fleet, icp, stage))
        .await
}

async fn start_inner(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
    icp: &Path,
    mut stage: impl FnMut(StartupProgress<'_>),
) -> Result<PathBuf> {
    let (app, fleet, dir, journal) = selection(path, app, fleet)?;
    stage(StartupProgress::Context(
        "Local fleet",
        &format!("{app} / {fleet}"),
    ));
    crate::config::preparation::run(path, &app, |detail| {
        stage(StartupProgress::Context(
            "Prepare local application",
            detail,
        ))
    })?;
    stage(StartupProgress::Stage("Check local ICP identity"));
    let (identity, controller) = crate::signed::local_operator(icp)?;
    // Fixture programs run beside canic.toml. Keep relative signer overrides
    // anchored to the CLI caller; bare executable names still resolve on PATH.
    let signer_path = if icp.components().count() > 1 {
        icp.canonicalize().map_err(supplier)?
    } else {
        icp.to_owned()
    };
    let declarations = crate::config::load_declarations(path)?;
    let (_, definition) = declarations.select_app(Some(&app))?;
    let declaration = definition.fleet_declaration(Some(&fleet))?.1;
    stage(StartupProgress::Stage("Check local fleet configuration"));
    crate::config::sharding::placement_deadlines(&declaration.policy)
        .map_err(|error| Error::Invalid(format!("{app}/{fleet}: {error}")))?;
    let _startup = store::Store::open(&dir.join("startup"))?;
    bind_operator(&dir, &journal, &controller)?;
    stage(StartupProgress::Working("Resolve fleet artifacts"));
    // Resolve prebuilt inputs directly. Recipes use the same builder as canic app build.
    if definition
        .canisters
        .values()
        .any(|slot| slot.build.is_some())
    {
        crate::build_app(path, Some(&app), None)?;
    }
    stage(StartupProgress::Working("Start local simulator"));
    set_running(path, Some(&app), Some(&fleet), true)?;
    let _transition = store::Store::open(&dir)?;
    let issuer_selected = declaration
        .policy
        .receiver_policy
        .as_ref()
        .is_some_and(|p| p.issuer == super::FIXTURE_ISSUER);
    let retained = dir.join("issuer-intent.json");
    if issuer_selected {
        stage(StartupProgress::Stage("Reserve local sign-in issuer"));
        let fixture = declaration.local_fixture.as_ref().ok_or_else(|| {
            Error::Invalid(
                "receiver_policy.issuer = local_fixture requires local_fixture.program".into(),
            )
        })?;
        let network: Network = store::json(&dir.join("network.json"))?;
        super::fixture::reserve(
            fixture,
            path,
            &dir,
            &journal,
            &network,
            &controller,
            (&identity, &signer_path),
        )
        .await?;
    } else if exists(&retained)? || exists(&dir.join("issuer.json"))? {
        return Err(Error::Blocked(
            "cannot remove the retained local issuer binding from this fleet".into(),
        ));
    }
    let selected = crate::load_config(path)?.select(Some(&app), Some(&fleet))?;
    stage(StartupProgress::Working("Plan initial installation"));
    let operation = match crate::fleet_plan::plan_fleet_for(
        &journal,
        path,
        &selected,
        &controller,
        None,
        None,
        true,
    )? {
        FleetPlanning::Create { operation, .. } => Some(operation),
        FleetPlanning::Unchanged { .. } => None,
        FleetPlanning::ShardPool { .. } | FleetPlanning::PlacementPools { .. } => {
            return Err(Error::Blocked(
                "placement requires service installation and separate pool approvals".into(),
            ));
        }
        _ => {
            return Err(Error::Blocked(
                "fleet deployment changed; review the explicit operation with canic fleet plan"
                    .into(),
            ));
        }
    };
    if let Some(operation) = operation {
        stage(StartupProgress::Stage("Install fleet canisters"));
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let outcome = crate::apply(&journal, &operation, &identity, icp).await?;
            if let ApplyOutcome::Fleet {
                store: Some(_),
                children,
                ..
            } = outcome
                && children
                    .iter()
                    .all(|c| matches!(c.outcome, ApplyOutcome::Complete(_)))
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err(Error::Blocked(format!(
                    "installation {operation} pending; rerun fleet start to resume"
                )));
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    } else {
        stage(StartupProgress::Stage("Reuse retained fleet installation"));
    }
    stage(StartupProgress::Working("Verify installed canisters"));
    let ids = installed_services(path, &selected, &journal, &controller, &mut stage).await?;
    let pools = selected
        .config
        .policy
        .dynamic_components()
        .into_iter()
        .collect::<Vec<_>>()
        .join(", ");
    if pools.is_empty() {
        stage(StartupProgress::Stage("Check placement approvals"));
    } else {
        stage(StartupProgress::Context(
            "Check placement approvals",
            &pools,
        ));
    }
    let placement_approvals = super::pools::Setup {
        config: path,
        journal: &journal,
        state: &dir,
        identity: &identity,
        controller: &controller,
        icp,
    }
    .apply(&selected, &ids)
    .await?;
    let Network::Local { url, root_key, .. } = &selected.config.network else {
        return Err(Error::Invalid("expected a local network".into()));
    };
    let connection = dir
        .canonicalize()
        .map_err(supplier)?
        .join("connection.json");
    let mut value = serde_json::json!({"app":app,"fleet":fleet,"gateway":url,"root_key":root_key,"controller":controller,"canisters":ids});
    if !placement_approvals.is_empty() {
        value["placement_approvals"] =
            serde_json::to_value(placement_approvals).map_err(supplier)?;
    }
    if let Some(fixture) = &declaration.local_fixture {
        stage(StartupProgress::Working("Initialize application fixture"));
        let request = serde_json::json!({"phase":"initialize","connection":value, "settings":fixture.settings, "identity":identity,
            "network":selected.config.network, "icp_bin":signer_path, "state_dir":dir.canonicalize().map_err(supplier)?,
            "receiver_policy":selected.config.policy.receiver_policy,
            "issuer":selected.config.policy.receiver_policy.as_ref().map(|p| &p.issuer)});
        let result: serde_json::Map<String, serde_json::Value> =
            super::fixture::invoke(fixture, path, &dir, &request)?;
        value["fixture"] = result.into();
    }
    let session = crate::InspectionSession::new(None)?;
    let applications: Vec<_> = ids
        .iter()
        .filter(|(name, _)| {
            !matches!(
                selected.config.canisters[*name].role.as_deref(),
                Some("root" | "wasm-store")
            )
        })
        .collect();
    let total = applications.len();
    for (completed, (name, target)) in applications.into_iter().enumerate() {
        stage(StartupProgress::Checks {
            stage: "Check application readiness",
            completed,
            total,
            next: Some(name),
        });
        let readiness = session
            .client(&selected.config.network, target)?
            .readiness()
            .await?;
        if readiness != canic::readiness::State::Ready {
            return Err(Error::Blocked(format!("{name} reports {readiness:?}")));
        }
    }
    stage(StartupProgress::Checks {
        stage: "Check application readiness",
        completed: total,
        total,
        next: None,
    });
    stage(StartupProgress::Stage("Write fleet connection"));
    crate::output_publication::publish(
        &connection,
        &serde_json::to_vec_pretty(&value).map_err(supplier)?,
        ic_host_fs::Destination::Replace,
        0o700,
        0o600,
    )?;
    Ok(connection)
}

// Bind before planning: once an operation exists a missing binding is lost evidence.
fn bind_operator(dir: &Path, journal: &Path, controller: &str) -> Result<()> {
    let binding = dir.join("controller.json");
    if exists(&binding)? {
        if store::json::<String>(&binding)? != controller {
            return Err(Error::Blocked(
                "selected ICP identity differs from the retained local fleet controller".into(),
            ));
        }
        return Ok(());
    }
    let _journal = store::Store::open(journal)?;
    let (operations, issues) = crate::fleet::operation_ids(journal, false)?;
    if !operations.is_empty()
        || !issues.is_empty()
        || exists(&dir.join("connection.json"))?
        || exists(&dir.join("issuer-intent.json"))?
        || exists(&dir.join("issuer.json"))?
    {
        return Err(Error::Blocked("local fleet controller binding is missing; restore the original controller.json before restarting".into()));
    }
    store::put_json(&binding, &controller)
}

async fn installed_services(
    path: &Path,
    selected: &SelectedFleet,
    journal: &Path,
    controller: &str,
    stage: &mut impl FnMut(StartupProgress<'_>),
) -> Result<BTreeMap<String, String>> {
    let (operations, issues) = crate::fleet::operation_ids(journal, false)?;
    if !issues.is_empty() {
        return Err(Error::Blocked(issues.join(", ")));
    }
    let mut ids = BTreeMap::new();
    for operation in operations {
        if let OperationStatus::Fleet(status) = crate::status(journal, &operation)? {
            if status.cancellation.is_some() {
                continue;
            }
            if status.fleet_plan.root.network != selected.config.network
                || status.fleet_plan.root.controller != controller
            {
                return Err(Error::Blocked(
                    "fleet installation has another network or controller".into(),
                ));
            }
            for step in std::iter::once(Some(status.root))
                .chain(std::iter::once(status.store.state))
                .chain(status.children.into_iter().map(|child| child.state))
            {
                let step = step.ok_or_else(|| Error::Blocked("pending installation".into()))?;
                let receipt = step
                    .receipt
                    .ok_or_else(|| Error::Blocked("missing installation receipt".into()))?;
                let deployment = step
                    .plan
                    .deployment
                    .ok_or_else(|| Error::Invalid("missing deployment name".into()))?;
                if deployment.app != selected.app
                    || deployment.fleet != selected.fleet
                    || ids.insert(deployment.canister, receipt.canister).is_some()
                {
                    return Err(Error::Blocked(
                        "conflicting fleet installation evidence".into(),
                    ));
                }
            }
        }
    }
    let network = &selected.config.network;
    let client = network.client()?;
    let dynamic = selected.config.policy.dynamic_components();
    let services: Vec<_> = selected
        .config
        .canisters
        .iter()
        .filter(|(name, _)| !dynamic.contains(name.as_str()))
        .collect();
    let total = services.len();
    for (completed, (name, slot)) in services.into_iter().enumerate() {
        stage(StartupProgress::Checks {
            stage: "Verify installed canisters",
            completed,
            total,
            next: Some(name),
        });
        let target = ids
            .get(name)
            .ok_or_else(|| Error::Blocked(format!("missing installed service {name}")))?;
        let wasm = crate::artifact::inspect(&selected.wasm_path(path, name, None)?)?;
        let root = slot.role.as_deref() == Some("root");
        let expected = if root {
            controller
        } else {
            let root = selected
                .config
                .canisters
                .iter()
                .find(|(_, s)| s.role.as_deref() == Some("root"))
                .and_then(|(n, _)| ids.get(n))
                .ok_or_else(|| Error::Blocked("missing installed Root".into()))?;
            root.as_str()
        };
        let (hash, controllers) = crate::fleet::observe(&client, target).await?;
        if hash != wasm.sha256 || controllers != [expected] {
            return Err(Error::Blocked(format!(
                "{name} differs from its declared Wasm or controller; inspect fleet show"
            )));
        }
    }
    stage(StartupProgress::Checks {
        stage: "Verify installed canisters",
        completed: total,
        total,
        next: None,
    });
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_operator_binding_cannot_be_replaced_on_resume() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        bind_operator(dir.path(), &journal, "first").unwrap();
        bind_operator(dir.path(), &journal, "first").unwrap();
        assert!(matches!(
            bind_operator(dir.path(), &journal, "other"),
            Err(Error::Blocked(_))
        ));
        std::fs::create_dir(journal.join("a".repeat(64))).unwrap();
        let binding = dir.path().join("controller.json");
        std::fs::remove_file(&binding).unwrap();
        assert!(matches!(
            bind_operator(dir.path(), &journal, "first"),
            Err(Error::Blocked(_))
        ));
        assert!(!binding.exists());
    }
}
