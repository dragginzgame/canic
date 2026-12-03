//! One bounded catalog for app listings and selection; no saved context or registry.
use super::{Config, name};
use crate::{Error, Result, supplier};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// One validated local config and its source location.
#[derive(Debug)]
pub struct DiscoveredConfig {
    /// Location used for relative artifacts and journal paths.
    pub path: PathBuf,
    /// Validated declarations; directory names never establish app identity.
    pub config: Config,
}

/// Read explicit configuration, or workspace app and example `canic.toml` files.
/// Automatic discovery skips symlinked directories and generated/hidden trees.
/// # Errors
/// Refuses malformed configs, duplicate app identities and more than 1024 entries or 64 configs.
pub fn discover_configs(
    directory: &Path,
    explicit: Option<&Path>,
) -> Result<Vec<DiscoveredConfig>> {
    let paths = workspace_paths(&workspace_root(directory)?)?;
    let requested = explicit.map(|path| directory.join(path));
    let discovered = requested
        .as_ref()
        .and_then(|path| {
            let requested = path.canonicalize().ok()?;
            paths
                .iter()
                .find(|entry| entry.canonicalize().ok().as_ref() == Some(&requested))
        })
        .cloned();
    let paths = match (&requested, &discovered) {
        (Some(path), None) => vec![path.clone()],
        _ => paths,
    };
    let mut owners = BTreeMap::new();
    let mut configs = Vec::new();
    for path in paths {
        let config = super::load_declarations(&path)
            .map_err(|error| Error::Invalid(format!("{}: {error}", path.display())))?;
        for app in config.apps.keys() {
            if let Some(first) = owners.insert(app.clone(), path.clone()) {
                return Err(Error::Invalid(format!(
                    "multiple configs declare app {app}: {first:?} and {path:?}; keep one workspace declaration"
                )));
            }
        }
        if discovered.as_ref().is_none_or(|selected| selected == &path) {
            configs.push(DiscoveredConfig { path, config });
        }
    }
    Ok(configs)
}

fn checkout_marker(dir: &Path) -> bool {
    let marker = dir.join(".git");
    marker.is_file() || marker.join("HEAD").is_file()
}

// Resolve the nearest checkout, including worktrees with a .git file.
// At the root retain the caller's relative spelling for CLI output.
fn workspace_root(directory: &Path) -> Result<PathBuf> {
    let start = if directory.as_os_str().is_empty() {
        Path::new(".")
    } else {
        directory
    };
    let absolute = start.canonicalize().map_err(supplier)?;
    let mut nearest_config = None;
    for ancestor in absolute.ancestors() {
        if checkout_marker(ancestor) {
            return Ok(if ancestor == absolute {
                directory.into()
            } else {
                ancestor.into()
            });
        }
        if nearest_config.is_none() && ancestor.join("canic.toml").is_file() {
            nearest_config = Some(ancestor);
        }
    }
    Ok(match nearest_config {
        Some(path) if path != absolute => path.into(),
        _ => directory.into(),
    })
}

// Read only the app keys here. A semantic error in an unrelated app's
// deployment settings need not prevent selection. Invalid TOML cannot
// establish ownership, so identify the file and fail closed.
fn app_keys(path: &Path) -> Result<BTreeMap<String, serde::de::IgnoredAny>> {
    #[derive(serde::Deserialize)]
    struct Owners {
        apps: BTreeMap<String, serde::de::IgnoredAny>,
    }
    let bytes = crate::store::read(path, super::MAX_CONFIG_BYTES)?;
    toml::from_str::<Owners>(std::str::from_utf8(&bytes).map_err(supplier)?)
        .map(|o| o.apps)
        .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
}

fn app_owner(root: &Path, app: &str) -> Result<Option<PathBuf>> {
    name(app)?;
    let mut owner = None;
    for path in workspace_paths(root)? {
        if app_keys(&path)?.contains_key(app)
            && let Some(first) = owner.replace(path.clone())
        {
            return Err(Error::Invalid(format!(
                "multiple configs declare app {app}: {first:?} and {path:?}; keep one workspace declaration"
            )));
        }
    }
    Ok(owner)
}

/// Initialize an app under a checkout-wide ownership check, including generated starters.
/// Relative explicit destinations are resolved from the invocation directory.
/// # Errors
/// Refuses duplicate ownership, invalid declarations, and filesystem or publication failures.
pub fn init_workspace_app(
    directory: &Path,
    app: &str,
    explicit: Option<&Path>,
    starter: Option<(&Path, &Path)>,
) -> Result<PathBuf> {
    let caller_root = workspace_root(directory)?;
    let path = match (explicit, starter) {
        (Some(_), Some(_)) => {
            return Err(Error::Invalid(
                "choose a config or a starter destination".into(),
            ));
        }
        (_, Some((destination, _))) => directory.join(destination).join("canic.toml"),
        (Some(path), _) => directory.join(path),
        _ => caller_root.join("canic.toml"),
    };
    let base = path
        .ancestors()
        .skip(1)
        .find(|p| p.is_dir())
        .unwrap_or(Path::new("."));
    let base = base.canonicalize().map_err(supplier)?;
    let target_root = workspace_root(&base)?;
    let caller_absolute = if caller_root.as_os_str().is_empty() {
        std::env::current_dir().map_err(supplier)?
    } else {
        caller_root.canonicalize().map_err(supplier)?
    };
    let root = if base.starts_with(&caller_absolute) && !checkout_marker(&target_root) {
        caller_absolute
    } else {
        target_root
    };
    let lock = std::fs::File::open(&root).map_err(supplier)?;
    lock.lock().map_err(supplier)?;
    if let Some(owner) = app_owner(&root, app)? {
        return Err(Error::Invalid(format!(
            "app {app} already exists in {}; use fleet init --app {app} to add a fleet",
            owner.display()
        )));
    }
    if let Some((destination, source)) = starter {
        crate::create_starter(&directory.join(destination), app, source)
    } else {
        super::init_app(&path, app)?;
        Ok(path)
    }
}

fn workspace_paths(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let local = directory.join("canic.toml");
    if local.try_exists().map_err(supplier)? {
        paths.push(local);
    }
    let scan = if directory.as_os_str().is_empty() {
        Path::new(".")
    } else {
        directory
    };
    let mut visited = 0;
    scan_children(scan, &mut paths, &mut visited)?;
    let apps = scan.join("apps");
    if real_directory(&apps)? && !checkout_marker(&apps) {
        scan_children(&apps, &mut paths, &mut visited)?;
        let examples = apps.join("examples");
        if real_directory(&examples)? && !checkout_marker(&examples) {
            scan_children(&examples, &mut paths, &mut visited)?;
        }
    }
    paths.sort();
    Ok(paths)
}

fn real_directory(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(supplier(e)),
    }
}

fn scan_children(scan: &Path, paths: &mut Vec<PathBuf>, visited: &mut usize) -> Result<()> {
    for entry in std::fs::read_dir(scan).map_err(supplier)? {
        *visited += 1;
        if *visited > 1024 {
            return Err(Error::Invalid(
                "app discovery exceeds 1024 entries; reduce the workspace discovery scope".into(),
            ));
        }
        let entry = entry.map_err(supplier)?;
        let file_name = entry.file_name();
        let Some(child) = file_name.to_str() else {
            continue;
        };
        if name(child).is_err()
            || matches!(child, "target" | "node_modules" | "vendor")
            || !entry.file_type().map_err(supplier)?.is_dir()
        {
            continue;
        }
        if checkout_marker(&scan.join(child)) {
            continue;
        }
        let path = scan
            .strip_prefix(".")
            .unwrap_or(scan)
            .join(child)
            .join("canic.toml");
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => paths.push(path),
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(supplier(error)),
        }
        if paths.len() > 64 {
            return Err(Error::Invalid(
                "app discovery exceeds 64 configs; reduce the workspace discovery scope".into(),
            ));
        }
    }
    Ok(())
}

/// Locate an app using the same catalog as listings. Explicit selections within the workspace share its uniqueness checks.
/// # Errors
/// Refuses missing/ambiguous apps, duplicate identities and malformed discovered configs.
pub fn resolve_config_path(
    directory: &Path,
    explicit: Option<&Path>,
    app: Option<&str>,
) -> Result<PathBuf> {
    let root = workspace_root(directory)?;
    if let Some(path) = explicit {
        let selected = directory.join(path);
        if let Ok(absolute) = selected.canonicalize()
            && workspace_paths(&root)?
                .iter()
                .any(|p| p.canonicalize().ok().as_ref() == Some(&absolute))
        {
            for key in app_keys(&selected)?.keys() {
                app_owner(&root, key)?;
            }
        }
        return Ok(selected);
    }
    if let Some(app) = app {
        return app_owner(&root, app)?.ok_or_else(|| Error::Invalid(format!(
            "app {app:?} was not found in this workspace. Run `canic app list` in the workspace that owns the app."
        )));
    }
    let paths = workspace_paths(&root)?;
    match paths.as_slice() {
        [] => Ok(root.join("canic.toml")),
        [path] => Ok(path.clone()),
        _ => Err(Error::Invalid(
            "multiple app configs found; select --app".into(),
        )),
    }
}
