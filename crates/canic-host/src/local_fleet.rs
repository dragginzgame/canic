//! Workspace-local persistent simulators. A detached CLI owns each replica until an explicit stop.
use crate::{Config, Error, FleetNetwork, Network, Result, config, store, supplier};
use std::{
    fs::{self, File},
    os::unix::{fs::OpenOptionsExt as _, process::CommandExt as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(feature = "local-simulator")]
mod runtime;
#[cfg(feature = "local-simulator")]
pub use runtime::serve;

mod fixture;
pub(crate) const FIXTURE_ISSUER: &str = "local_fixture";
mod operator;

mod startup;
pub use startup::{StartupProgress, start, start_with_progress};

/// Repair the app's declared browser assets before opening its local frontend.
/// # Errors
/// Returns declaration, build or verification errors from the owning app.
pub fn prepare_frontend(
    path: &Path,
    app: &str,
    icp: &Path,
    report: impl FnMut(&str),
) -> Result<()> {
    config::preparation::run(path, app, icp, true, report).map(|_| ())
}

pub(crate) fn directory(config: &Path, app: &str, fleet: &str) -> PathBuf {
    config
        .parent()
        .unwrap_or(Path::new("."))
        .join(".canic/local")
        .join(app)
        .join(fleet)
}

fn exists(path: &Path) -> Result<bool> {
    path.try_exists().map_err(supplier)
}

fn owner_alive(dir: &Path) -> Result<bool> {
    let file = match File::open(dir.join("owner.lock")) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(supplier(e)),
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(supplier(e)),
    }
}

pub(crate) fn bind(path: &Path, config: &mut Config) -> Result<()> {
    bind_local(path, config, None)
}

/// Resolve one fleet for a read-only report, retaining a placement discrepancy as a diagnostic.
/// # Errors
/// Refuses invalid declarations, unusable network bindings and incomplete local issuer evidence.
pub fn select_for_status(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
) -> Result<(crate::SelectedFleet, Option<String>)> {
    let mut config = config::load_fleet_declarations(path, app, fleet)?;
    let mut discrepancy = None;
    bind_local(path, &mut config, Some(&mut discrepancy))?;
    Ok((config.select(app, fleet)?, discrepancy))
}

fn bind_local(
    path: &Path,
    config: &mut Config,
    mut report: Option<&mut Option<String>>,
) -> Result<()> {
    for (app, definition) in &mut config.apps {
        for (fleet, decl) in &mut definition.fleets {
            let dir = directory(path, app, fleet);
            if matches!(decl.network, FleetNetwork::Unbound(_))
                && decl.lifetime.is_none()
                && let Some(binding) = running_network(path, app, fleet)?
            {
                let operator_path = dir.join("controller.json");
                let operator: Option<operator::Operator> = if exists(&operator_path)? {
                    Some(store::json(&operator_path)?)
                } else {
                    None
                };
                if let Some(operator) = &operator {
                    if let Err(error) = operator.resolve(decl) {
                        let Some(report) = report.as_deref_mut() else {
                            return Err(error);
                        };
                        *report = Some(format!(
                            "{app}/{fleet}: configured placement terms differ from the original local approval. Startup requires the originally approved terms."
                        ));
                        // The relative window applies only to an unbound declaration. Inspection
                        // never supplies replacement deadlines or updates the retained approval.
                        decl.local_placement_window_secs = None;
                    }
                    if decl.policy.review_window_secs.is_some()
                        && let Some(deadline) = crate::deployment::retained_local_window(
                            &config::journal_path(path, app, fleet, decl.journal.as_deref()),
                            app,
                            fleet,
                            &binding,
                        )?
                    {
                        decl.policy.set_local_deadline(deadline);
                    }
                } else if decl.placement_window_secs().is_some() {
                    return Err(Error::Blocked(format!(
                        "restore the original controller.json for {app}/{fleet}"
                    )));
                }
                if let Some(policy) = &mut decl.policy.receiver_policy
                    && policy.issuer.local_fixture()
                {
                    if !exists(&dir.join("issuer.json"))? {
                        // Other fleets remain selectable during a first reservation.
                        continue;
                    }
                    let controller = operator
                        .as_ref()
                        .ok_or_else(|| Error::Blocked("missing local controller binding".into()))?
                        .principal();
                    policy.issuer = crate::IssuerSelection::Principal(fixture::retained(&dir, &binding, controller)?
                        .ok_or_else(|| Error::Blocked(format!("issuer reservation for {app}/{fleet} is incomplete; run canic fleet start")))?);
                } else if exists(&dir.join("issuer-intent.json"))?
                    || exists(&dir.join("issuer.json"))?
                {
                    return Err(Error::Blocked(format!(
                        "{app}/{fleet} must use its retained local issuer reservation"
                    )));
                }
                decl.network = FleetNetwork::Bound(binding);
            }
        }
    }
    Ok(())
}

/// Read the retained local network of a running simulator for this app and fleet.
/// # Errors
/// Refuses invalid names or an unreadable or non-local binding.
pub fn running_network(path: &Path, app: &str, fleet: &str) -> Result<Option<Network>> {
    status_with_network(path, app, fleet).map(|(_, network)| network)
}

/// Observe the local lifecycle state and read the binding only when the owner is running.
/// # Errors
/// Refuses invalid names or an unreadable or non-local running binding.
pub fn status_with_network(
    path: &Path,
    app: &str,
    fleet: &str,
) -> Result<(Option<&'static str>, Option<Network>)> {
    let state = status(path, app, fleet)?;
    if state != Some("running") {
        return Ok((state, None));
    }
    let binding: Network = store::json(&directory(path, app, fleet).join("network.json"))?;
    if !matches!(binding, Network::Local { .. }) {
        return Err(Error::Blocked("expected a local simulator binding".into()));
    }
    binding.validate()?;
    Ok((state, Some(binding)))
}

fn state(dir: &Path) -> Result<Option<&'static str>> {
    if owner_alive(dir)? {
        return Ok(Some(if exists(&dir.join("stop"))? {
            "stopping"
        } else if exists(&dir.join("ready"))? {
            "running"
        } else {
            "starting"
        }));
    }
    if exists(&dir.join("dirty"))? {
        return Ok(Some("interrupted"));
    }
    Ok(exists(&dir.join("network.json"))?.then_some("stopped"))
}

/// Observe the background owner's lock and retained lifecycle state.
/// # Errors
/// Refuses invalid fleet names and unreadable records.
pub fn status(path: &Path, app: &str, fleet: &str) -> Result<Option<&'static str>> {
    config::name(app)?;
    config::name(fleet)?;
    state(&directory(path, app, fleet))
}

fn selection(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
) -> Result<(String, String, PathBuf, PathBuf)> {
    let config = config::load_fleet_declarations(path, app, fleet)?;
    select_local(path, &config, app, fleet)
}

fn select_local(
    path: &Path,
    config: &Config,
    app: Option<&str>,
    fleet: Option<&str>,
) -> Result<(String, String, PathBuf, PathBuf)> {
    let (app, def) = config.select_app(app)?;
    let (fleet, decl) = def.fleet_declaration(fleet)?;
    if !matches!(decl.network, FleetNetwork::Unbound(_)) || decl.lifetime.is_some() {
        return Err(Error::Invalid(format!(
            "{app}/{fleet} requires a persistent local declaration: network = {{ kind = \"Local\" }}"
        )));
    }
    Ok((
        app.into(),
        fleet.into(),
        directory(path, app, fleet),
        config::journal_path(path, app, fleet, decl.journal.as_deref()),
    ))
}

fn clear(dir: &Path, name: &str) -> Result<()> {
    match fs::remove_file(dir.join(name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(supplier(e)),
    }
}

fn archive_scope(path: &Path, app: &str, fleet: &str, journal: &Path) -> Result<()> {
    if journal != config::journal_path(path, app, fleet, None) {
        return Err(Error::Blocked(format!(
            "{app}/{fleet} uses a custom journal; only fleet-owned default journals can be archived automatically"
        )));
    }
    config::check_archive_paths(path, app, fleet, &[&directory(path, app, fleet), journal])
}

pub(crate) fn reset_required(
    path: &Path,
    app: &str,
    fleet: &str,
    journal: &Path,
    reason: &str,
) -> Error {
    match archive_scope(path, app, fleet, journal) {
        Ok(()) => Error::Blocked(format!(
            "{reason}. To archive this fleet and start fresh, run:\n  canic fleet reset --app {app} --fleet {fleet}\n  canic fleet start --app {app} --fleet {fleet}"
        )),
        Err(scope) => Error::Blocked(format!(
            "{reason}. Preserve the simulator state and journal together. Automatic archive unavailable: {scope}"
        )),
    }
}

const INTERRUPTED: &str = "local simulator shutdown was interrupted";

const ARCHIVED_JOURNAL: &str = "archived-journal";

fn require_complete_reset(dir: &Path, app: &str, fleet: &str) -> Result<()> {
    if exists(&dir.join(ARCHIVED_JOURNAL))? {
        return Err(Error::Blocked(format!(
            "resume the interrupted archive with canic fleet reset --app {app} --fleet {fleet}"
        )));
    }
    Ok(())
}

/// Archive the selected managed simulator together with its private deployment journal.
/// # Errors
/// Refuses a live owner, shared or custom journal, concurrent operation or declined confirmation.
pub fn reset(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
    confirm: impl FnOnce(&str, &str) -> Result<bool>,
) -> Result<PathBuf> {
    let (app, fleet, dir, journal) = selection(path, app, fleet)?;
    archive_scope(path, &app, &fleet, &journal)?;
    if !exists(&dir)? && !exists(&journal)? {
        return Err(Error::Invalid(format!(
            "{app}/{fleet} has no local state to archive"
        )));
    }
    let _startup = store::Store::open(&dir.join("startup"))?;
    let _transition = store::Store::open(&dir)?;
    if owner_alive(&dir)? {
        return Err(Error::Blocked(format!(
            "stop the local simulator first with canic fleet stop --app {app} --fleet {fleet}"
        )));
    }
    let _owner = crate::sidecar_lock::acquire(&dir.join("owner.lock")).map_err(supplier)?;
    let staged = dir.join(ARCHIVED_JOURNAL);
    let resuming = exists(&staged)?;
    if resuming && exists(&journal)? {
        return Err(Error::Blocked(
            "both archived and active journals exist; preserve both for inspection".into(),
        ));
    }
    if !confirm(&app, &fleet)? {
        return Err(Error::Blocked("fleet reset cancelled".into()));
    }
    let parent = path
        .parent()
        .unwrap_or(Path::new("."))
        .join(".canic/archives")
        .join(&app)
        .join(&fleet);
    crate::output_publication::prepare(&parent, 0o700)?;
    let destination = tempfile::Builder::new()
        .prefix("reset-")
        .tempdir_in(&parent)
        .map_err(supplier)?;
    let _journal = if resuming {
        store::Store::open(&staged)?
    } else {
        let lock = store::Store::open(&journal)?;
        fs::rename(&journal, &staged).map_err(supplier)?;
        lock
    };
    // The placeholder is private and empty. Disarm TempDir cleanup before moving fleet data.
    let archive = destination.keep();
    fs::rename(&dir, &archive).map_err(supplier)?;
    Ok(archive)
}

/// Result of a persistent simulator lifecycle command.
#[derive(serde::Serialize)]
pub struct FleetState {
    /// Selected application.
    pub app: String,
    /// Selected fleet within that application.
    pub fleet: String,
    /// Observed lifecycle state.
    pub state: &'static str,
}

/// Start or stop one local simulator. Installation remains with the fleet approval.
/// # Errors
/// Refuses external fleets, concurrent transitions, unclean shutdowns and startup failures.
pub fn set_running(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
    running: bool,
) -> Result<FleetState> {
    let (app, fleet, dir, journal) = selection(path, app, fleet)?;
    let report = |state| FleetState {
        app: app.clone(),
        fleet: fleet.clone(),
        state,
    };
    if !running && !exists(&dir)? {
        return Ok(report("stopped"));
    }
    let _transition = store::Store::open(&dir)?;
    require_complete_reset(&dir, &app, &fleet)?;
    let current = state(&dir)?;
    if current == Some("interrupted") {
        return Err(reset_required(path, &app, &fleet, &journal, INTERRUPTED));
    }
    if running && current == Some("running") {
        return Ok(report("running"));
    }
    // Serialize the transition with normal fleet operations that hold the journal lock.
    let _journal = store::Store::open(&journal)?;
    if running && !exists(&dir.join("network.json"))? {
        let (ops, issues) = crate::fleet::operation_ids(&journal, true)?;
        if !ops.is_empty() || !issues.is_empty() {
            return Err(Error::Blocked(
                "missing simulator binding for a populated fleet journal".into(),
            ));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(90);
    if running {
        if owner_alive(&dir)? {
            return Err(Error::Blocked("local simulator is changing state".into()));
        }
        clear(&dir, "ready")?;
        clear(&dir, "stop")?;
        let log_path = dir.join("runtime.log");
        let log = File::options()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&log_path)
            .map_err(supplier)?;
        let mut child = Command::new(std::env::current_exe().map_err(supplier)?)
            .args(["fleet", "local-runtime", "--config"])
            .arg(path.canonicalize().map_err(supplier)?)
            .args(["--app", &app, "--fleet", &fleet])
            .env("POCKET_IC_MUTE_SERVER", "1")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .map_err(supplier)?;
        loop {
            if let Some(exit) = child.try_wait().map_err(supplier)? {
                let diagnostic = store::read(&log_path, 4096)
                    .ok()
                    .filter(|bytes| !bytes.is_empty())
                    .map(|bytes| {
                        format!(
                            ": {}",
                            ic_host_text::escape(String::from_utf8_lossy(&bytes).trim())
                        )
                    })
                    .unwrap_or_default();
                return Err(Error::Blocked(format!(
                    "local simulator exited ({exit}){diagnostic}; see {}",
                    log_path.display()
                )));
            }
            if state(&dir)? == Some("running") {
                return Ok(report("running"));
            }
            if Instant::now() >= deadline {
                return Err(Error::Blocked(format!(
                    "local simulator startup unresolved; see {}",
                    log_path.display()
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if owner_alive(&dir)? && !exists(&dir.join("stop"))? {
        store::put(&dir.join("stop"), b"")?;
    }
    while owner_alive(&dir)? {
        if Instant::now() >= deadline {
            return Err(Error::Blocked("simulator stop pending".into()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if exists(&dir.join("dirty"))? {
        return Err(reset_required(path, &app, &fleet, &journal, INTERRUPTED));
    }
    Ok(report("stopped"))
}

#[cfg(test)]
mod observation_tests {
    use super::*;

    #[test]
    fn reset_archives_interrupted_fleet_and_its_journal_together() {
        let workspace = crate::tests::temp_workspace();
        let path = workspace.path().join("canic.toml");
        fs::write(
            &path,
            include_str!("../../../apps/examples/user-directory/canic.toml"),
        )
        .unwrap();
        let (app, fleet, dir, journal) = selection(&path, None, None).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("dirty"), []).unwrap();
        fs::create_dir_all(&journal).unwrap();
        fs::write(journal.join("receipt"), b"approved").unwrap();
        assert!(reset(&path, None, None, |_, _| Ok(false)).is_err());
        let owner = crate::sidecar_lock::acquire(&dir.join("owner.lock")).unwrap();
        assert!(reset(&path, None, None, |_, _| panic!("running fleet")).is_err());
        drop(owner);
        let busy = store::Store::open(&journal).unwrap();
        assert!(reset(&path, None, None, |_, _| Ok(true)).is_err());
        drop(busy);
        assert!(journal.join("receipt").exists());
        let archive = reset(&path, None, None, |a, f| Ok(a == app && f == fleet)).unwrap();
        assert!(archive.join("dirty").exists());
        assert_eq!(
            fs::read(archive.join(ARCHIVED_JOURNAL).join("receipt")).unwrap(),
            b"approved"
        );
        assert!(!dir.exists() && !journal.exists());
        assert!(reset(&path, None, None, |_, _| panic!("already archived")).is_err());
        // An interrupted reset can resume after the journal move.
        fs::rename(&archive, &dir).unwrap();
        assert!(require_complete_reset(&dir, &app, &fleet).is_err());
        let resumed = reset(&path, None, None, |_, _| Ok(true)).unwrap();
        assert!(resumed.join(ARCHIVED_JOURNAL).join("receipt").exists());
    }
    #[test]
    fn interrupted_custom_journal_explains_why_it_must_be_preserved() {
        let workspace = crate::tests::temp_workspace();
        let path = workspace.path().join("canic.toml");
        fs::write(
            &path,
            "[apps.demo.fleets.local]\nnetwork = {kind='Local'}\njournal = 'shared'\n",
        )
        .unwrap();
        let (_, _, dir, _) = selection(&path, None, None).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("dirty"), []).unwrap();
        let reason = set_running(&path, None, None, false)
            .err()
            .unwrap()
            .to_string();
        assert!(reason.contains("uses a custom journal"));
        assert!(!reason.contains("run:"));
    }

    #[test]
    fn status_can_observe_a_running_fleet_after_placement_edits() {
        let workspace = crate::tests::temp_workspace();
        let path = workspace.path().join("canic.toml");
        fs::write(
            &path,
            include_str!("../../../apps/examples/user-directory/canic.toml"),
        )
        .unwrap();
        let dir = directory(&path, "user-directory", "local");
        fs::create_dir_all(&dir).unwrap();
        let owner = File::create(dir.join("owner.lock")).unwrap();
        owner.lock().unwrap();
        fs::write(dir.join("ready"), []).unwrap();
        let binding = Network::Local {
            url: "http://localhost:4943/".into(),
            routing_canister: "aaaaa-aa".into(),
            root_subnet: None,
            root_key: "00".repeat(133),
        };
        store::put_json(&dir.join("network.json"), &binding).unwrap();
        let controller = dir.join("controller.json");
        store::put_json(&controller, &"operator").unwrap();
        let original = fs::read(&controller).unwrap();
        let (observed, warning) = select_for_status(&path, Some("user-directory"), None).unwrap();
        assert_eq!(observed.config.network, binding);
        assert!(warning.is_some());
        assert!(crate::load_config(&path).is_err());
        assert_eq!(fs::read(controller).unwrap(), original);
    }
}
