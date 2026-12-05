//! App recipes reuse the artifact builder; Cargo owns dependency resolution and locking.
use crate::{Artifact, Error, Result, supplier};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// A replaceable build output, not retained deployment evidence.
#[derive(Debug, Serialize)]
pub struct BuiltCanister {
    /// Version of the Cargo package that produced this Wasm.
    pub version: String,
    /// Shared app definition name.
    pub canister: String,
    /// Canister type declared by the application for this slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canister_type: Option<String>,
    /// Output path relative to the invoking directory.
    pub wasm: PathBuf,
    /// Exact built bytes.
    pub artifact: Artifact,
    /// App-declared parent slot, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Number of callable query, composite query and update exports.
    pub endpoint_count: usize,
    /// Callable exports explicitly marked by Canic mounts.
    pub canic_endpoint_count: usize,
    /// Mounts declared by the built Wasm.
    pub modules: Vec<&'static str>,
    /// Elapsed time for the canister recipe, including any native codec.
    pub build_ms: u128,
    /// Optional app-owned native codec executable, not a deployment artifact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<PathBuf>,
}

/// Build all declared app recipes or one selected canister, initializing absent workspace locks once.
/// All recipes are validated before building; selection does not hide invalid app declarations.
/// Existing locks are preserved and compilation always uses `--locked`.
/// # Errors
/// Refuses invalid recipes, duplicate outputs, outputs replacing configuration/Cargo inputs or failed builds.
pub fn build_app(
    path: &Path,
    app: Option<&str>,
    canister: Option<&str>,
) -> Result<Vec<BuiltCanister>> {
    let config = crate::config::load_build_config(path, app)?;
    let (app_name, app) = config.select_app(app)?;
    build_definition(
        path,
        app_name,
        app,
        canister.map_or(BuildSelection::All, BuildSelection::Canister),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum BuildSelection<'a> {
    All,
    Canister(&'a str),
    Wire,
}

pub(crate) fn build_definition(
    path: &Path,
    app_name: &str,
    app: &crate::AppConfig,
    selection: BuildSelection,
) -> Result<Vec<BuiltCanister>> {
    let mut app = app.clone();
    if app.fleets.values().any(|f| f.policy.coordinator.is_some()) {
        let mut coordinator = app
            .canisters
            .values()
            .find(|s| s.canister_type.as_deref() == Some("root"))
            .cloned()
            .ok_or_else(|| Error::Invalid("missing supplied Root build".into()))?;
        coordinator.canister_type = Some("coordinator".into());
        coordinator.wasm = Some("artifacts/coordinator.wasm".into());
        let recipe = coordinator
            .build
            .as_mut()
            .ok_or_else(|| Error::Invalid("missing Root build recipe".into()))?;
        recipe.package = "canic-coordinator".into();
        recipe.client = None;
        app.canisters.insert("coordinator".into(), coordinator);
    }
    if app.canisters.is_empty() {
        return Err(Error::Invalid("app has no canister build recipes".into()));
    }
    if let BuildSelection::Canister(name) = selection
        && !app.canisters.contains_key(name)
    {
        return Err(Error::Invalid(format!("app has no canister named {name}")));
    }
    let base = path.parent().unwrap_or(Path::new("."));
    let working_directory = std::env::current_dir().map_err(supplier)?;
    let mut recipes = Vec::new();
    let mut manifests = std::collections::BTreeSet::new();
    let mut outputs = std::collections::BTreeSet::new();
    let mut inputs =
        std::collections::BTreeSet::from([
            crate::output_path::resolve(path, &working_directory).map_err(supplier)?
        ]);
    inputs.insert(
        crate::output_path::resolve(
            &base
                .join("wire-baseline")
                .join(app_name)
                .join("contracts.json"),
            &working_directory,
        )
        .map_err(supplier)?,
    );
    let mut children_by_parent = std::collections::BTreeMap::<_, Vec<&str>>::new();
    for (name, canister) in &app.canisters {
        if let Some(parent) = &canister.parent {
            children_by_parent.entry(parent).or_default().push(name);
        }
        let recipe = canister.build.as_ref().ok_or_else(|| Error::Invalid(format!("canister {name} has no build recipe; add build.manifest and build.package to its app definition")))?;
        let manifest = base
            .join(&recipe.manifest)
            .canonicalize()
            .map_err(supplier)?;
        if manifests.insert(manifest.clone()) {
            let bytes = crate::store::read(&manifest, 65_536)?;
            let value: toml::Value =
                toml::from_str(std::str::from_utf8(&bytes).map_err(supplier)?).map_err(supplier)?;
            if value.get("workspace").is_none() {
                return Err(Error::Invalid(
                    "build.manifest must name the workspace manifest".into(),
                ));
            }
            inputs.insert(manifest.clone());
            inputs.insert(
                crate::output_path::resolve(
                    &manifest.with_file_name("Cargo.lock"),
                    &working_directory,
                )
                .map_err(supplier)?,
            );
        }
        let output = base.join(
            canister
                .wasm
                .as_ref()
                .ok_or_else(|| Error::Invalid("build recipe needs a Wasm output".into()))?,
        );
        // Compare physical destinations, including missing outputs. Keep the
        // original path for the artifact writer's independent safety checks.
        let destination =
            crate::output_path::resolve(&output, &working_directory).map_err(supplier)?;
        if !outputs.insert(destination) {
            return Err(Error::Invalid("app build outputs must be distinct".into()));
        }
        if recipe.client.is_some()
            && !outputs.insert(
                crate::output_path::resolve(
                    &crate::application::codec::output(&output),
                    &working_directory,
                )
                .map_err(supplier)?,
            )
        {
            return Err(Error::Invalid("app build outputs must be distinct".into()));
        }
        recipes.push((name, canister, recipe, manifest, output));
    }
    // Check the complete app, including recipes not selected for this build.
    // Missing lockfiles are inputs too: Cargo may create them below.
    if outputs.iter().any(|output| inputs.contains(output)) {
        return Err(Error::Invalid(
            "app build output would replace its config, workspace manifest, Cargo.lock or reviewed Wire baseline".into(),
        ));
    }
    let mut workspaces = std::collections::BTreeMap::new();
    let mut built = Vec::new();
    for (name, definition, recipe, manifest, output) in recipes {
        match selection {
            BuildSelection::Canister(selected) if selected != name => continue,
            BuildSelection::Wire
                if matches!(
                    recipe.package.as_str(),
                    "canic-root" | "canic-coordinator" | "ic-wasm-store" | "canic-retired"
                ) =>
            {
                continue;
            }
            _ => {}
        }
        let started = Instant::now();
        let workspace = manifest
            .parent()
            .ok_or_else(|| Error::Invalid("manifest has no parent".into()))?;
        if !workspace
            .join("Cargo.lock")
            .try_exists()
            .map_err(supplier)?
        {
            crate::process::capture(
                Command::new("cargo")
                    .current_dir(workspace)
                    .args(["generate-lockfile", "--manifest-path"])
                    .arg(&manifest),
                1024 * 1024,
                1024 * 1024,
                Duration::from_secs(120),
            )
            .map_err(crate::artifact::cargo_failure)?;
        }
        let build = match workspaces.entry(manifest.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(crate::artifact::WorkspaceBuild::load(&manifest)?)
            }
        };
        let children = children_by_parent
            .get(name)
            .map_or_else(String::new, |names| names.join(" "));
        let features = &recipe.features;
        let source = crate::artifact::build_manifest(&manifest, &recipe.package)?;
        let crate::artifact::BuildReport {
            version,
            wasm,
            artifact,
            endpoint_count,
            canic_endpoint_count,
            modules,
        } = crate::artifact::build_for_type(
            build,
            &source,
            &recipe.package,
            features,
            Some(&output),
            definition.canister_type.as_deref(),
            Some(&children),
        )?;
        let client = recipe
            .client
            .as_ref()
            .map(|client| {
                build_client(
                    workspace,
                    &source,
                    &recipe.package,
                    client,
                    features,
                    &children,
                    &crate::application::codec::output(&wasm),
                )
            })
            .transpose()?;
        built.push(BuiltCanister {
            version,
            canister: name.clone(),
            parent: definition.parent.clone(),
            canister_type: definition.canister_type.clone(),
            endpoint_count,
            canic_endpoint_count,
            modules,
            build_ms: started.elapsed().as_millis(),
            artifact,
            wasm,
            client,
        });
    }
    Ok(built)
}

fn build_client(
    workspace: &Path,
    source: &crate::artifact::BuildSource,
    package: &str,
    client: &str,
    features: &[String],
    children: &str,
    destination: &Path,
) -> Result<PathBuf> {
    let manifest = &source.manifest;
    let mut command = source.cargo();
    command
        .env(format!("CANIC_APP_CHILDREN_{package}"), children)
        .args([
            "build",
            "--locked",
            "--release",
            "--message-format=json-render-diagnostics",
            "--manifest-path",
        ])
        .arg(manifest)
        .args(["--package", package, "--bin", client]);
    if package == "canic-root" && !manifest.starts_with(workspace) {
        command
            .arg("--target-dir")
            .arg(workspace.join("target/root-client"));
    }
    if !features.is_empty() {
        command.arg("--features").arg(features.join(","));
    }
    let output = crate::artifact::build_output(&mut command)?;
    let mut executable = None;
    for record in crate::artifact::compiler_artifacts(&output) {
        let value = record?;
        if value["target"]["name"] == client
            && value["target"]["kind"] == serde_json::json!(["bin"])
            && let Some(path) = value["executable"].as_str()
            && executable.replace(PathBuf::from(path)).is_some()
        {
            return Err(Error::Invalid("ambiguous app command executable".into()));
        }
    }
    let executable = executable
        .ok_or_else(|| Error::Invalid("Cargo produced no app command executable".into()))?;
    let bytes = crate::store::read(&executable, 64 * 1024 * 1024)?;
    crate::output_publication::publish(
        destination,
        &bytes,
        ic_host_fs::Destination::Replace,
        0o700,
        0o700,
    )?;
    Ok(destination.into())
}
