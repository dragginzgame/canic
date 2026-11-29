//! Prepare declared local artifacts and resolve an optional retained fleet catalog.
use super::{FleetNetwork, SourceConfig, read_source_file};
use crate::{Error, Result, supplier};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preparation {
    #[serde(default)]
    catalog: Option<PathBuf>,
    artifacts: Vec<ArtifactBuild>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ArtifactBuild {
    outputs: Vec<PathBuf>,
    command: Vec<String>,
    #[serde(default)]
    verify: Option<Vec<String>>,
}

pub(super) fn resolve(path: &Path, mut source: SourceConfig) -> Result<SourceConfig> {
    for (name, definition) in &mut source.apps {
        let Some(setup) = &definition.local_prepare else {
            continue;
        };
        setup.validate(name)?;
        let Some(catalog_path) = &setup.catalog else {
            continue;
        };
        let invalid = || {
            Error::Invalid(format!(
                "apps.{name}.local_prepare requires one persistent local fleet with the same name, network and frontend declaration in its prepared catalog"
            ))
        };
        let (fleet, launch) = definition.fleets.first_key_value().ok_or_else(invalid)?;
        if definition.fleets.len() != 1
            || !matches!(launch.network, FleetNetwork::Unbound(_))
            || launch.lifetime.is_some()
            || launch.journal.is_some()
        {
            return Err(invalid());
        }
        super::name(name)?;
        super::name(fleet)?;
        if !definition.canisters.is_empty()
            || launch.policy != super::FleetPolicy::default()
            || launch.local_fixture.is_some()
            || launch.standby_pool.is_some()
            || !launch.auth.is_empty()
            || !launch.canisters.is_empty()
        {
            return Err(Error::Invalid(format!(
                "apps.{name}.local_prepare: declare canisters, fixture and deployment policies in the prepared catalog"
            )));
        }
        let catalog = path.with_file_name(catalog_path);
        if !catalog.try_exists().map_err(supplier)? {
            let state = path.with_file_name(".canic/local").join(name).join(fleet);
            if state.try_exists().map_err(supplier)?
                || super::journal_path(path, name, fleet, None)
                    .try_exists()
                    .map_err(supplier)?
            {
                return Err(Error::Blocked(format!(
                    "restore the retained catalog {} for {name}/{fleet}",
                    catalog.display()
                )));
            }
            continue;
        }
        let mut prepared = read_source_file(&catalog)?;
        let mut app = prepared.apps.remove(name).ok_or_else(invalid)?;
        let target = app.fleets.get(fleet).ok_or_else(invalid)?;
        if !prepared.apps.is_empty()
            || app.local_prepare.is_some()
            || app.fleets.len() != 1
            || target.network != launch.network
            || target.lifetime.is_some()
            || target.journal.is_some()
            || target.local_frontend != launch.local_frontend
        {
            return Err(invalid());
        }
        // All relative paths and state still belong to the checked-in declaration.
        app.local_prepare = definition.local_prepare.take();
        *definition = app;
    }
    Ok(source)
}

impl Preparation {
    fn validate(&self, app: &str) -> Result<()> {
        let mut outputs = std::collections::BTreeSet::new();
        if self.artifacts.is_empty() {
            return Err(Error::Invalid(format!(
                "apps.{app}.local_prepare.artifacts requires at least one build"
            )));
        }
        for recipe in &self.artifacts {
            if recipe.command.first().is_none_or(String::is_empty)
                || recipe
                    .verify
                    .as_ref()
                    .is_some_and(|argv| argv.first().is_none_or(String::is_empty))
            {
                return Err(Error::Invalid(format!(
                    "apps.{app}.local_prepare command and verify require a program followed by its arguments"
                )));
            }
            if recipe.outputs.is_empty()
                || recipe
                    .outputs
                    .iter()
                    .any(|p| p.as_os_str().is_empty() || p.is_absolute() || !outputs.insert(p))
            {
                return Err(Error::Invalid(format!(
                    "apps.{app}.local_prepare invalid outputs {:?}; expected distinct relative file paths",
                    recipe.outputs
                )));
            }
            if self
                .catalog
                .as_ref()
                .is_some_and(|p| recipe.outputs.contains(p))
                && recipe.outputs.len() != 1
            {
                return Err(Error::Invalid(format!(
                    "apps.{app}.local_prepare.catalog must have a dedicated build"
                )));
            }
        }
        if let Some(catalog) = &self.catalog
            && (!outputs.contains(catalog)
                || !catalog
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))))
        {
            return Err(Error::Invalid(format!(
                "apps.{app}.local_prepare.catalog = {catalog:?}; expected a declared output inside the app"
            )));
        }
        Ok(())
    }
}

fn run_command(directory: &Path, args: &[String], output: &Path) -> Result<()> {
    let status = Command::new(&args[0])
        .args(&args[1..])
        .current_dir(directory)
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| Error::Invalid(format!("could not run {:?} for {output:?}: {e}", args[0])))?;
    if !status.success() {
        return Err(Error::Blocked(format!(
            "command {:?} for {output:?} exited with {status}",
            args[0]
        )));
    }
    Ok(())
}

fn present(path: &Path) -> Result<bool> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.is_file() && meta.len() > 0),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(supplier(e)),
    }
}

fn check_retained_inputs(catalog: &Path, app: &str, directory: &Path) -> Result<()> {
    let config = read_source_file(catalog)?;
    let definition = config
        .apps
        .get(app)
        .ok_or_else(|| Error::Invalid(format!("expected app {app} in {catalog:?}")))?;
    let check = |path: &Path, allow_empty: bool| {
        if directory.join(path).is_file() && (allow_empty || present(&directory.join(path))?) {
            Ok(())
        } else {
            Err(Error::Blocked(format!(
                "restore the retained input {path:?} for {app}"
            )))
        }
    };
    for wasm in definition
        .canisters
        .values()
        .filter_map(|slot| slot.wasm.as_deref())
    {
        check(wasm, false)?;
    }
    for fleet in definition.fleets.values() {
        let policy = &fleet.policy;
        for path in policy.service_install_args.values() {
            check(path, true)?;
        }
        for path in policy
            .shard_pools
            .iter()
            .filter_map(|p| p.install_args.as_deref())
            .chain(
                policy
                    .registry
                    .iter()
                    .filter_map(|p| p.install_args.as_deref()),
            )
            .chain(
                policy
                    .registry
                    .iter()
                    .filter_map(|p| p.singleton.as_ref()?.install_args.as_deref()),
            )
        {
            check(path, true)?;
        }
    }
    Ok(())
}

pub(crate) fn run(path: &Path, app: &str, mut report: impl FnMut(&str)) -> Result<()> {
    let source = read_source_file(path)?;
    let Some(setup) = source
        .apps
        .get(app)
        .and_then(|app| app.local_prepare.as_ref())
    else {
        return Ok(());
    };
    let config = path.canonicalize().map_err(supplier)?;
    let directory = config.parent().expect("absolute config file");
    let _lock = crate::sidecar_lock::acquire(&super::edit::lock_path(path)).map_err(supplier)?;
    setup.validate(app)?;
    let catalog = setup.catalog.as_ref().map(|p| directory.join(p));
    let retained = if let Some(path) = &catalog
        && path.try_exists().map_err(supplier)?
    {
        check_retained_inputs(path, app, directory)?;
        Some(crate::store::read(path, super::MAX_CONFIG_BYTES)?)
    } else {
        None
    };
    for recipe in &setup.artifacts {
        let output = &recipe.outputs[0];
        let incomplete = || -> Result<Option<&PathBuf>> {
            for path in &recipe.outputs {
                if !present(&directory.join(path))? {
                    return Ok(Some(path));
                }
            }
            Ok(None)
        };
        let pending_dir = directory.join("target/canic-preparation").join(app);
        let pending = pending_dir.join(crate::hex(&Sha256::digest(
            output.as_os_str().as_encoded_bytes(),
        )));
        let retry = pending.try_exists().map_err(supplier)?;
        if retry && retained.is_some() && setup.catalog.as_ref() == Some(output) {
            return Err(Error::Blocked(format!(
                "interrupted catalog build for {output:?}; verify or restore its original inputs before clearing {}",
                pending.display()
            )));
        }
        let build = retry || incomplete()?.is_some();
        if build {
            std::fs::create_dir_all(&pending_dir).map_err(supplier)?;
            std::fs::write(&pending, []).map_err(supplier)?;
            report(&format!("Build {output:?}"));
            run_command(directory, &recipe.command, output)?;
            if let Some(missing) = incomplete()? {
                return Err(Error::Blocked(format!(
                    "build did not produce nonempty file {missing:?}"
                )));
            }
        }
        if let Some(verify) = &recipe.verify {
            run_command(directory, verify, output)?;
        }
        if build {
            std::fs::remove_file(pending).map_err(supplier)?;
        }
    }
    if let Some(path) = catalog {
        if let Some(original) = retained
            && crate::store::read(&path, super::MAX_CONFIG_BYTES)? != original
        {
            return Err(Error::Blocked(format!(
                "build changed the retained catalog {path:?}; restore the original"
            )));
        }
        super::load_declarations(&config)?;
        check_retained_inputs(&path, app, directory)?;
    }
    Ok(())
}
