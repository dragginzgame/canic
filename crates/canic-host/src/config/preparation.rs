//! Prepare declared local artifacts.
use super::read_source_file;
use crate::{Error, Result, supplier};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preparation {
    artifacts: Vec<ArtifactBuild>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ArtifactBuild {
    outputs: Vec<PathBuf>,
    command: Vec<String>,
    #[serde(default)]
    pass_local_operator: bool,
    #[serde(default)]
    frontend: bool,
    #[serde(default)]
    verify: Option<Vec<String>>,
}

impl Preparation {
    pub(super) fn validate(&self, app: &str) -> Result<()> {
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
        }
        Ok(())
    }
}

fn run_command(
    directory: &Path,
    args: &[String],
    output: &Path,
    operator: Option<&str>,
) -> Result<()> {
    let status = Command::new(&args[0])
        .args(&args[1..])
        .args(operator)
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

pub(crate) fn run(
    path: &Path,
    app: &str,
    icp: &Path,
    frontend: bool,
    mut report: impl FnMut(&str),
) -> Result<Option<(String, String)>> {
    let source = read_source_file::<toml::Value>(path)?;
    let Some(setup) = source
        .apps
        .get(app)
        .and_then(|app| app.local_prepare.as_ref())
    else {
        return Ok(None);
    };
    let config = path.canonicalize().map_err(supplier)?;
    let directory = config.parent().expect("absolute config file");
    let _lock = crate::sidecar_lock::acquire(&super::edit::lock_path(path)).map_err(supplier)?;
    setup.validate(app)?;
    let identity = setup
        .artifacts
        .iter()
        .any(|recipe| recipe.frontend == frontend && recipe.pass_local_operator)
        .then(|| crate::signed::local_operator(icp))
        .transpose()?;
    for recipe in setup.artifacts.iter().filter(|r| r.frontend == frontend) {
        let operator = identity
            .as_ref()
            .filter(|_| recipe.pass_local_operator)
            .map(|(_, principal)| principal.as_str());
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
        let build = retry || incomplete()?.is_some();
        if build {
            std::fs::create_dir_all(&pending_dir).map_err(supplier)?;
            std::fs::write(&pending, []).map_err(supplier)?;
            report(&format!("Build {output:?}"));
            run_command(directory, &recipe.command, output, operator)?;
            if let Some(missing) = incomplete()? {
                return Err(Error::Blocked(format!(
                    "build did not produce nonempty file {missing:?}"
                )));
            }
        }
        if let Some(verify) = &recipe.verify {
            run_command(directory, verify, output, operator)?;
        }
        if build {
            std::fs::remove_file(pending).map_err(supplier)?;
        }
    }
    Ok(identity)
}
