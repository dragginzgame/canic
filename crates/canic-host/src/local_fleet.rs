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
mod pools;
mod startup;
pub use startup::{StartupProgress, start, start_with_progress};

fn directory(config: &Path, app: &str, fleet: &str) -> PathBuf {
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
    for (app, definition) in &mut config.apps {
        for (fleet, decl) in &mut definition.fleets {
            let dir = directory(path, app, fleet);
            if matches!(decl.network, FleetNetwork::Unbound(_))
                && decl.lifetime.is_none()
                && state(&dir)? == Some("running")
            {
                let binding: Network = store::json(&dir.join("network.json"))?;
                if !matches!(binding, Network::Local { .. }) {
                    return Err(Error::Blocked("expected a local simulator binding".into()));
                }
                if let Some(policy) = &mut decl.policy.receiver_policy
                    && policy.issuer == FIXTURE_ISSUER
                {
                    if !exists(&dir.join("issuer.json"))? {
                        // Other fleets remain selectable during a first reservation.
                        continue;
                    }
                    let controller = store::json::<String>(&dir.join("controller.json"))?;
                    policy.issuer = fixture::retained(&dir, &binding, &controller)?
                        .ok_or_else(|| Error::Blocked(format!("issuer reservation for {app}/{fleet} is incomplete; run canic fleet start")))?;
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
    let config = config::load_declarations(path)?;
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
    let current = state(&dir)?;
    if current == Some("interrupted") {
        return Err(Error::Blocked(
            "local simulator shutdown was interrupted; preserve its state directory and journal"
                .into(),
        ));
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
                return Err(Error::Blocked(format!(
                    "local simulator exited ({exit}); see {}",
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
        return Err(Error::Blocked(
            "local simulator checkpoint incomplete".into(),
        ));
    }
    Ok(report("stopped"))
}
