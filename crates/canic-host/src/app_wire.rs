//! Fleetless application ABI qualification from the selected build recipes.
use crate::{Error, Result, supplier};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// Check each application actor's complete Wire inventory against its shipped Wasm
/// and the app-owned baseline beside canic.toml.
/// # Errors
/// A missing or changed baseline retains a separately generated candidate for review.
pub fn check_wire(path: &Path, selected: Option<&str>) -> Result<PathBuf> {
    let (baseline, candidate) = wire_manifest(path, selected)?;
    if baseline.try_exists().map_err(supplier)?
        && baseline.metadata().map_err(supplier)?.len() == candidate.len() as u64
        && crate::store::read(&baseline, candidate.len())? == candidate
    {
        return Ok(baseline);
    }
    let mut file = tempfile::Builder::new()
        .prefix("canic-wire-")
        .suffix(".json")
        .tempfile()
        .map_err(supplier)?;
    file.write_all(&candidate).map_err(supplier)?;
    let (_, retained) = file.keep().map_err(supplier)?;
    Err(Error::Invalid(format!(
        "Wire baseline missing or changed: {}\nReview generated candidate: {}",
        baseline.display(),
        retained.display()
    )))
}

/// Build the selected application and generate its export-checked canonical JSON.
/// Returns the expected baseline path and candidate bytes for external CI comparison.
/// # Errors
/// Refuses missing recipes, failed builds, missing schemas and mismatched exports.
pub fn wire_manifest(path: &Path, selected: Option<&str>) -> Result<(PathBuf, Vec<u8>)> {
    let path = path.canonicalize().map_err(supplier)?;
    let base = path
        .parent()
        .ok_or_else(|| Error::Invalid("config needs a parent directory".into()))?;
    let config = crate::config::load_build_config(&path, selected)?;
    let (app, declaration) = config.select_app(selected)?;
    let baseline = base.join("wire-baseline").join(app).join("contracts.json");
    let mut inventories = BTreeMap::new();
    for (name, actor) in &declaration.canisters {
        let recipe = actor
            .build
            .as_ref()
            .ok_or_else(|| Error::Invalid(format!("{name} has no build recipe")))?;
        if matches!(
            recipe.package.as_str(),
            "canic-root" | "ic-wasm-store" | "canic-retired"
        ) {
            continue;
        }
        let built = crate::build_app(&path, Some(app), Some(name))?;
        let exports = crate::endpoints(&built[0].wasm)?;
        let manifest = base
            .join(&recipe.manifest)
            .canonicalize()
            .map_err(supplier)?;
        let methods = inspect_actor(
            name,
            recipe,
            actor.canister_type.as_deref(),
            &manifest,
            &exports,
        )?;
        inventories.insert(name, methods);
    }
    if inventories.is_empty() {
        return Err(Error::Invalid(format!(
            "{app} has no application actors to inspect"
        )));
    }
    let mut candidate = serde_json::to_vec_pretty(&inventories).map_err(supplier)?;
    candidate.push(b'\n');
    Ok((baseline, candidate))
}

// Cargo example names are literal. Only underscore-named packages have two spellings.
fn wire_example(package: &str, manifest: &Path, workspace: &Path) -> Result<String> {
    let original = format!("{package}-wire");
    if !package.contains('_') {
        return Ok(original);
    }

    #[derive(Deserialize)]
    struct Metadata {
        packages: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        targets: Vec<Target>,
    }
    #[derive(Deserialize)]
    struct Target {
        name: String,
        kind: Vec<String>,
    }

    let bytes = crate::process::capture(
        Command::new("cargo")
            .current_dir(workspace)
            .args([
                "metadata",
                "--locked",
                "--format-version",
                "1",
                "--manifest-path",
            ])
            .arg(manifest),
        8 * 1024 * 1024,
        1024 * 1024,
        Duration::from_secs(60),
    )
    .map_err(crate::artifact::cargo_failure)?;
    let metadata: Metadata = serde_json::from_slice(&bytes).map_err(supplier)?;
    let selected = metadata
        .packages
        .iter()
        .find(|p| p.name == package)
        .ok_or_else(|| Error::Invalid(format!("Cargo metadata is missing package {package}")))?;
    let canonical = original.replace('_', "-");
    for candidate in [&canonical, &original] {
        if selected
            .targets
            .iter()
            .any(|t| t.name == *candidate && t.kind.iter().any(|k| k == "example"))
        {
            return Ok(candidate.clone());
        }
    }
    Err(Error::Invalid(format!(
        "package {package} needs a Wire example named {canonical} or {original}"
    )))
}

fn inspect_actor(
    name: &str,
    recipe: &crate::BuildInput,
    canister_type: Option<&str>,
    manifest: &Path,
    exports: &[crate::WasmEndpoint],
) -> Result<BTreeMap<String, Value>> {
    let mut features = recipe.features.clone();
    features.push("inspection".into());
    let workspace = manifest
        .parent()
        .ok_or_else(|| Error::Invalid("workspace manifest needs a directory".into()))?;
    let example = wire_example(&recipe.package, manifest, workspace)?;
    let mut command = Command::new("cargo");
    let type_input = format!("CANIC_APP_TYPE_{}", recipe.package);
    if let Some(canister_type) = canister_type {
        command.env(type_input, canister_type);
    } else {
        command.env_remove(type_input);
    }
    let bytes = crate::process::capture(
        command
            .current_dir(workspace)
            .args(["run", "--release", "--quiet", "--locked", "--manifest-path"])
            .arg(manifest)
            .args([
                "--package",
                &recipe.package,
                "--example",
                &example,
                "--features",
                &features.join(","),
            ]),
        8 * 1024 * 1024,
        1024 * 1024,
        Duration::from_secs(600),
    )
    .map_err(crate::artifact::cargo_failure)?;
    let methods: BTreeMap<String, Value> = serde_json::from_slice(&bytes).map_err(supplier)?;
    verify_exports(name, &methods, &recipe.candid_exports, exports)?;
    Ok(methods)
}

pub(super) fn verify_exports(
    name: &str,
    methods: &BTreeMap<String, Value>,
    candid: &BTreeMap<String, String>,
    exports: &[crate::WasmEndpoint],
) -> Result<()> {
    // IC Timers reserves this update for its raw, self-only Once dispatch.
    const TIMER_EXECUTOR: &str = "__ic_scheduling_once";
    if methods.contains_key(TIMER_EXECUTOR) {
        return Err(Error::Invalid(format!(
            "{name} declares the reserved IC Timers executor {TIMER_EXECUTOR} as a Wire method"
        )));
    }
    for method in candid.keys() {
        if methods.contains_key(method) || method == TIMER_EXECUTOR {
            return Err(Error::Invalid(format!(
                "{name} declares conflicting ownership for Candid export {method}"
            )));
        }
    }
    if let Some(export) = exports.iter().find(|e| {
        candid.contains_key(&e.name) && (e.argument.is_some() || e.request_limits.is_some())
    }) {
        return Err(Error::Invalid(format!(
            "{name} Candid export {} carries Wire metadata",
            export.name
        )));
    }
    let actual: Vec<_> = exports
        .iter()
        .filter(|e| !(e.name == TIMER_EXECUTOR && e.mode == "update"))
        .map(|e| (e.name.as_str(), Some(e.mode)))
        .collect();
    let mut inspected: Vec<_> = methods
        .iter()
        .map(|(name, m)| (name.as_str(), m["mode"].as_str()))
        .chain(
            candid
                .iter()
                .map(|(name, mode)| (name.as_str(), Some(mode.as_str()))),
        )
        .collect();
    inspected.sort_unstable();
    if methods.is_empty() || inspected != actual {
        return Err(Error::Invalid(format!(
            "{name} declared endpoints {inspected:?} disagree with Wasm exports {actual:?}"
        )));
    }
    Ok(())
}
