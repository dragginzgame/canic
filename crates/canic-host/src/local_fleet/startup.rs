//! Start and verify a persistent fleet through the existing deployment journal.
use super::{exists, select_local, set_running};
use crate::{Error, Network, Result, SelectedFleet, deployment::BootstrapReview, store, supplier};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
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
    let declarations = crate::config::load_fleet_declarations(path, app, fleet)?;
    let (app, fleet, dir, journal) = select_local(path, &declarations, app, fleet)?;
    stage(StartupProgress::Context(
        "Local fleet",
        &format!("{app} / {fleet}"),
    ));
    // Lock retained state before reading the journal. Fresh fleets create no local
    // state until the signer check succeeds.
    let startup_path = dir.join("startup");
    let retained_lock = (exists(&dir)? || exists(&journal)?)
        .then(|| store::Store::open(&startup_path))
        .transpose()?;
    if exists(&dir.join("pool-approvals.json"))? {
        return Err(super::reset_required(
            path,
            &app,
            &fleet,
            &journal,
            "legacy local placement approvals require a fresh fleet",
        ));
    }
    super::require_complete_reset(&dir, &app, &fleet)?;
    if super::state(&dir)? == Some("interrupted") {
        return Err(super::reset_required(
            path,
            &app,
            &fleet,
            &journal,
            super::INTERRUPTED,
        ));
    }
    let network = dir.join("network.json");
    let network: Option<Network> = exists(&network)?
        .then(|| store::json(&network))
        .transpose()?;
    let fresh =
        crate::deployment::original_for(&journal, &app, &fleet, network.as_ref())?.is_none();
    if !fresh && network.is_none() {
        return Err(Error::Blocked(
            "restore the retained local simulator network binding before restarting".into(),
        ));
    }
    if fresh && exists(&dir.join("connection.json"))? {
        return Err(Error::Blocked(
            "restore the installation journal for the existing local fleet".into(),
        ));
    }
    let prepared_identity = if fresh {
        crate::config::preparation::run(path, &app, icp, false, |detail| {
            stage(StartupProgress::Context(
                "Prepare local application",
                detail,
            ))
        })?
    } else {
        None
    };
    stage(StartupProgress::Stage("Check local ICP identity"));
    let (identity, controller) = match prepared_identity {
        Some(identity) => identity,
        None => crate::signed::local_operator(icp)?,
    };
    let _startup = match retained_lock {
        Some(lock) => lock,
        None => store::Store::open(&startup_path)?,
    };
    // Fixture programs run beside canic.toml. Keep relative signer overrides
    // anchored to the CLI caller; bare executable names still resolve on PATH.
    let signer_path = if icp.components().count() > 1 {
        icp.canonicalize().map_err(supplier)?
    } else {
        icp.to_owned()
    };
    let (_, definition) = declarations.select_app(Some(&app))?;
    let mut declaration = definition.fleet_declaration(Some(&fleet))?.1.clone();
    stage(StartupProgress::Stage("Check local fleet configuration"));
    let mut placement_deadline =
        super::operator::bind(&dir, &journal, &controller, &mut declaration).map_err(|error| {
            match error {
                Error::Invalid(msg) => Error::Invalid(format!("{app}/{fleet}: {msg}")),
                other => other,
            }
        })?;
    if let Some(deadline) = placement_deadline {
        stage(StartupProgress::Context(
            "Placement approval expires (Unix ns)",
            &deadline.to_string(),
        ));
    }
    #[cfg(feature = "local-simulator")]
    if super::state(&dir)? != Some("running") {
        stage(StartupProgress::Stage("Check local simulator"));
        super::runtime::server_directory(&path.canonicalize().map_err(supplier)?)?;
    }
    stage(StartupProgress::Working("Resolve fleet artifacts"));
    // Resolve prebuilt inputs directly. Recipes use the same builder as canic app build.
    if fresh
        && definition
            .canisters
            .values()
            .any(|slot| slot.build.is_some())
    {
        crate::app_build::build_definition(
            path,
            &app,
            definition,
            crate::app_build::BuildSelection::All,
        )?;
    }
    stage(StartupProgress::Working("Start local simulator"));
    set_running(path, Some(&app), Some(&fleet), true)?;
    let _transition = store::Store::open(&dir)?;
    let issuer_selected = declaration
        .policy
        .receiver_policy
        .as_ref()
        .is_some_and(|p| p.issuer.local_fixture());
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
    let mut selected = crate::load_fleet_config(path, Some(&app), Some(&fleet))?
        .select(Some(&app), Some(&fleet))?;
    stage(StartupProgress::Working("Plan initial installation"));
    let (operation, pending) =
        match crate::deployment::bootstrap(&journal, path, &selected, &controller)? {
            BootstrapReview::Create { operation, .. } => (operation, true),
            BootstrapReview::Unchanged { operation } => (operation, false),
        };
    if pending {
        stage(StartupProgress::Stage("Install fleet canisters"));
        let result = crate::deployment::wait_for_bootstrap(
            &journal,
            &selected,
            &operation,
            &identity,
            icp,
            Duration::from_secs(90),
            Duration::from_millis(350),
        )
        .await?;
        if !result.bootstrap_complete() {
            return Err(Error::Blocked(format!(
                "installation {operation} pending; rerun fleet start to resume"
            )));
        }
    } else {
        stage(StartupProgress::Stage("Reuse retained fleet installation"));
    }
    stage(StartupProgress::Working("Verify installed canisters"));
    let ids = installed_services(&operation, &selected, &journal, &controller, &mut stage).await?;
    let Network::Local { url, root_key, .. } = &selected.config.network else {
        return Err(Error::Invalid("expected a local network".into()));
    };
    let connection = dir
        .canonicalize()
        .map_err(supplier)?
        .join("connection.json");
    let mut value = serde_json::json!({"app":app,"fleet":fleet,"gateway":url,"root_key":root_key,"controller":controller,"canisters":ids});
    let fixture_input = if let Some(fixture) = &declaration.local_fixture {
        let mut policy = selected.config.policy.receiver_policy.clone();
        if let Some(policy) = &mut policy
            && let Some(slot) = policy.issuer.service()
        {
            policy.issuer = crate::IssuerSelection::Principal(
                ids.get(slot)
                    .ok_or_else(|| Error::Blocked(format!("missing installed issuer {slot}")))?
                    .clone(),
            );
        }
        let request = serde_json::json!({"phase":"initialize","connection":value, "settings":fixture.settings, "identity":identity,
            "network":selected.config.network, "icp_bin":signer_path, "state_dir":dir.canonicalize().map_err(supplier)?,
            "receiver_policy":policy,
            "issuer":policy.as_ref().map(|p| &p.issuer)});
        Some((fixture, request))
    } else {
        None
    };
    let installed_key_pools: Vec<_> = selected
        .config
        .policy
        .pool_auth
        .iter()
        .filter(|(_, terms)| terms.uses_installed_issuer())
        .map(|(name, _)| name.clone())
        .collect();
    let prepared = if !installed_key_pools.is_empty()
        || selected
            .config
            .auth
            .iter()
            .any(crate::AuthConfig::uses_installed_issuer)
    {
        stage(StartupProgress::Working("Prepare installed pool issuer"));
        let (fixture, input) = fixture_input.as_ref().ok_or_else(|| {
            Error::Invalid("installed_issuer requires local_fixture.program".into())
        })?;
        let mut request = input.clone();
        request["phase"] = "prepare_pool_issuer".into();
        let reply: super::fixture::PoolIssuer =
            super::fixture::invoke(fixture, path, &dir, &request)?;
        reply.check(request["issuer"].as_str())?;
        for terms in selected
            .config
            .policy
            .pool_auth
            .values_mut()
            .filter(|t| t.uses_installed_issuer())
        {
            terms.key.clone_from(&reply.key);
        }
        Some(reply)
    } else {
        None
    };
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
    let mut placement_approvals = Vec::new();
    if let Some(review) = crate::deployment::placement_review(
        &journal,
        path,
        &selected,
        &controller,
        None,
        prepared.as_ref().map(|p| p.key.as_str()),
    )? {
        if prepared.is_none() && !review.terms.service_auth.is_empty() {
            return Err(Error::Blocked(
                "restore the approved permanent service Auth declaration before restarting".into(),
            ));
        }
        if let Some(issuer) = &prepared {
            for name in &installed_key_pools {
                issuer.check_review(name, review.terms.pool_auth.get(name))?;
            }
        }
        if selected.config.policy.review_window_secs.is_some() {
            placement_deadline = review.terms.local_window_deadline();
        }
        if !review.complete {
            crate::deployment::apply_placement(
                &journal,
                &selected,
                &review.operation,
                &identity,
                icp,
            )
            .await?;
        }
        for step in &review.steps {
            if let Some(call) = step.application_call() {
                placement_approvals.push(serde_json::json!({
                    "component":call.command[2], "method":call.method,
                    "target":step.deployment.as_ref().expect("named placement call").canister,
                    "operation":step.digest()?,
                }));
            }
        }
    }
    if let Some(deadline) = placement_deadline {
        value["placement_expires_at_ns"] = deadline.into();
    }
    if !placement_approvals.is_empty() {
        value["placement_approvals"] =
            serde_json::to_value(placement_approvals).map_err(supplier)?;
    }
    if let Some((fixture, mut request)) = fixture_input {
        stage(StartupProgress::Working("Initialize application fixture"));
        request["connection"] = value.clone();
        let result: serde_json::Map<String, serde_json::Value> =
            super::fixture::invoke(fixture, path, &dir, &request)?;
        value["fixture"] = result.into();
    }
    let session = crate::InspectionSession::new(None)?;
    let applications: Vec<_> = ids
        .iter()
        .filter(|(name, _)| {
            !matches!(
                selected
                    .config
                    .canisters
                    .get(*name)
                    .and_then(|s| s.canister_type.as_deref()),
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

async fn installed_services(
    operation: &str,
    selected: &SelectedFleet,
    journal: &Path,
    controller: &str,
    stage: &mut impl FnMut(StartupProgress<'_>),
) -> Result<BTreeMap<String, String>> {
    let installed = crate::fleet_plan::installed_services(journal, operation)?;
    let ids: BTreeMap<_, _> = installed
        .iter()
        .map(|(slot, target)| (slot.clone(), target.canister.clone()))
        .collect();
    let root_slot = selected.config.infrastructure_slot("root")?;
    let root_id = ids
        .get(root_slot)
        .ok_or_else(|| Error::Blocked("missing installed Root".into()))?;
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
    for (completed, (name, _)) in services.into_iter().enumerate() {
        stage(StartupProgress::Checks {
            stage: "Verify installed canisters",
            completed,
            total,
            next: Some(name),
        });
        let target = ids
            .get(name)
            .ok_or_else(|| Error::Blocked(format!("missing installed service {name}")))?;

        let expected = if name == root_slot {
            controller
        } else {
            root_id
        };
        crate::operation::verify_install(
            &client,
            crate::network::principal(target)?,
            expected,
            &installed[name].module,
        )
        .await?;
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
        let dir = crate::tests::temp_workspace();
        let journal = dir.path().join("journal");
        let config: crate::Config =
            toml::from_str(include_str!("../../../../apps/examples/counter/canic.toml")).unwrap();
        let declaration = &config.apps["counter"].fleets["local"];
        let bind_operator = |dir: &Path, journal: &Path, who: &str| {
            super::super::operator::bind(dir, journal, who, &mut declaration.clone())
        };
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
