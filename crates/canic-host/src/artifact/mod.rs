mod source_layout;
mod supplier_source;
pub(crate) use supplier_source::{BuildSource, manifest as build_manifest};
#[cfg(test)]
mod tests;

use crate::{Error, Result, hex, supplier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

// Leave at least 190 KiB for Candid/envelope overhead below the IC's 2 MiB ingress limit.
// Direct Host installation has its own ingress budget.
pub(crate) const MAX_WASM: usize = 1_900_000;
// Build/inspection can admit the complete Store artifact without granting installation authority.
pub(crate) const MAX_ARTIFACT_BYTES: usize =
    ic_wasm_store_protocol::CHUNK_BYTES * ic_wasm_store_protocol::MAX_CHUNKS;

/// Exact byte identity: Wasm for deployment, request payload for an application call.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// SHA-256 of the complete payload.
    pub sha256: String,
    /// Complete payload length.
    pub bytes: usize,
}

#[derive(Debug, thiserror::Error)]
#[error("Cargo failed: {source}\n{diagnostic}")]
struct CargoFailure {
    source: crate::process::CaptureFailure,
    diagnostic: String,
}

// Only Cargo callers expose captured diagnostics. Signer/provider evidence keeps
// its existing disclosure policy; the process supplier owns capture and cleanup.
pub(crate) fn cargo_failure(source: crate::process::CaptureFailure) -> Error {
    match cargo_diagnostic(
        &source.stdout,
        &source.stderr,
        matches!(
            source.report.failure,
            Some(ic_host_process::Failure::Limit(_))
        ),
    ) {
        Some(diagnostic) => supplier(CargoFailure { source, diagnostic }),
        None => supplier(source),
    }
}

fn cargo_diagnostic(stdout: &[u8], stderr: &[u8], partial: bool) -> Option<String> {
    let compiler = stdout.split(|b| *b == b'\n').find_map(|line| {
        let value: serde_json::Value = serde_json::from_slice(line).ok()?;
        if value["reason"] != "compiler-message" || value["message"]["level"] != "error" {
            return None;
        }
        value["message"]["rendered"]
            .as_str()
            .or_else(|| value["message"]["message"].as_str())
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    });
    let text = compiler.unwrap_or_else(|| String::from_utf8_lossy(stderr).into_owned());
    let mut characters = text.trim().chars();
    let prefix: String = characters.by_ref().take(4096).collect();
    if prefix.is_empty() {
        return None;
    }
    let mut diagnostic = prefix
        .split('\n')
        .map(ic_host_text::escape)
        .collect::<Vec<_>>()
        .join("\n");
    if characters.next().is_some() || partial {
        diagnostic.push_str("\n[Cargo diagnostic truncated]");
    }
    Some(diagnostic)
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub(crate) fn admit(bytes: &[u8]) -> Result<Artifact> {
    admit_bounded(bytes, MAX_WASM)
}

pub(crate) fn admit_bounded(bytes: &[u8], limit: usize) -> Result<Artifact> {
    check_wasm_header_and_size(bytes, limit)?;
    Ok(Artifact {
        sha256: digest(bytes),
        bytes: bytes.len(),
    })
}

pub(crate) fn check_wasm_header_and_size(bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.len() > limit || !bytes.starts_with(b"\0asm\x01\0\0\0") {
        return Err(Error::Invalid(format!(
            "expected uncompressed Wasm v1, at most {limit} bytes"
        )));
    }
    Ok(())
}

pub(crate) fn read_payload(path: &Path, limit: usize) -> Result<(Vec<u8>, Artifact)> {
    let (bytes, identity) = crate::store::read_with_identity(path, limit)?;
    let artifact = Artifact {
        bytes: bytes.len(),
        sha256: hex(&identity.sha256),
    };
    Ok((bytes, artifact))
}

pub(crate) fn read_wasm(path: &Path, limit: usize) -> Result<(Vec<u8>, Artifact)> {
    let (bytes, artifact) = read_payload(path, limit)?;
    check_wasm_header_and_size(&bytes, limit)?;
    Ok((bytes, artifact))
}

/// Inspect bounded Wasm bytes without executing or installing them.
///
/// # Errors
/// Refuses unreadable, oversized or non-Wasm inputs. Full Wasm validation is the IC's responsibility.
pub fn inspect(path: &Path) -> Result<Artifact> {
    // Inspection follows caller-selected aliases; retained-record reads do not.
    let resolved = path.canonicalize().map_err(supplier)?;
    read_wasm(&resolved, MAX_ARTIFACT_BYTES).map(|(_, artifact)| artifact)
}

/// Directional Wire bounds declared by the shipped module.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct WasmLimits {
    /// Maximum encoded frame size.
    pub bytes: u32,
    /// Maximum allocation accounting.
    pub allocation: u32,
    /// Maximum visited nodes.
    pub nodes: u32,
    /// Maximum nesting depth.
    pub depth: u32,
}

/// A callable method name and its IC export mode.
#[derive(Debug, Serialize)]
pub struct WasmEndpoint {
    /// Public IC method name.
    pub name: String,
    /// One of query, composite_query or update.
    pub mode: &'static str,
    /// Declared Wire request type when included by the build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    /// Declared Wire response type when included by the build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// Request bounds when embedded in this Wasm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_limits: Option<WasmLimits>,
    /// Reply bounds when embedded in this Wasm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_limits: Option<WasmLimits>,
}

/// Read callable function exports in name order without executing the module.
/// # Errors
/// Refuses unreadable, oversized or malformed export sections.
pub fn endpoints(path: &Path) -> Result<Vec<WasmEndpoint>> {
    let bytes = crate::store::read(&path.canonicalize().map_err(supplier)?, MAX_ARTIFACT_BYTES)?;
    inspected_methods(&bytes)
}

/// Inspect only the exact module observed at the selected canister.
///
/// # Errors
/// Refuses a missing or mismatched local artifact before interpreting its exports.
pub fn installed_endpoints(path: &Path, module_hash: &str) -> Result<Vec<WasmEndpoint>> {
    let (bytes, artifact) =
        read_payload(&path.canonicalize().map_err(supplier)?, MAX_ARTIFACT_BYTES)?;
    let hash = artifact.sha256;
    if hash != module_hash {
        return Err(Error::Invalid(format!(
            "local Wasm {hash} differs from installed {module_hash}"
        )));
    }
    inspected_methods(&bytes)
}

// Inspection promises the embedded details. Fleet planning only needs callable exports.
fn inspected_methods(bytes: &[u8]) -> Result<Vec<WasmEndpoint>> {
    check_wasm_header_and_size(bytes, MAX_ARTIFACT_BYTES)?;
    Ok(read_metadata(bytes, true, &mut |_| Ok(()))?.0)
}

fn callable_export(export: wasmparser::Export<'_>) -> Option<(&'static str, &str)> {
    if export.kind != wasmparser::ExternalKind::Func {
        return None;
    }
    let (prefix, name) = export.name.split_once(' ')?;
    let mode = match prefix {
        "canister_query" => "query",
        "canister_update" => "update",
        "canister_composite_query" => "composite_query",
        _ => return None,
    };
    (!name.is_empty()).then_some((mode, name))
}

pub(crate) fn upgrade_hooks(bytes: &[u8]) -> Result<bool> {
    hooks_from_exports(&exported_methods(bytes)?)
}

pub(crate) fn hooks_from_exports(methods: &[WasmEndpoint]) -> Result<bool> {
    let mode = |name| methods.iter().find(|m| m.name == name).map(|m| m.mode);
    match (mode("canic_prepare_upgrade"), mode("canic_finish_upgrade")) {
        (None,None) => Ok(false),
        (Some("update"),Some("update")) => Ok(true),
        _ => Err(Error::Invalid("managed upgrade hooks require both canic_prepare_upgrade and canic_finish_upgrade as updates".into())),
    }
}

pub(crate) fn exported_methods(bytes: &[u8]) -> Result<Vec<WasmEndpoint>> {
    check_wasm_header_and_size(bytes, MAX_ARTIFACT_BYTES)?;
    Ok(read_metadata(bytes, false, &mut |_| Ok(()))?.0)
}

// Macro-expanded Rust paths may carry spaces, line breaks and the mount's internal prefix.
fn display_type(ty: &str) -> String {
    ty.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" ::", "::")
        .replace(":: ", "::")
        .replace("$crate::endpoint::protocol::", "")
        .replace(" <", "<")
        .replace("< ", "<")
        .replace(" >", ">")
        .replace(" ,", ",")
}

/// Build one explicit Cargo package and select its Wasm from artifact records.
/// The published Root and Store use the selected registry archives and their packaged lockfiles.
/// An output path atomically receives a copy, replacing a prior build input.
///
/// # Errors
/// Refuses build failure, output overflow, timeout or ambiguous artifacts. Installs no tools.
pub fn build(
    manifest: &Path,
    package: &str,
    features: &[String],
    destination: Option<&Path>,
) -> Result<PathBuf> {
    Ok(build_report(manifest, package, features, destination)?.wasm)
}

/// Published path and identity of the exact bytes from this Cargo invocation.
#[derive(Debug, Serialize)]
pub struct BuildReport {
    /// Resolved Cargo package version of the built Wasm.
    pub version: String,
    /// Content-addressed default path or the caller's replaceable destination.
    pub wasm: PathBuf,
    /// Digest and size measured before atomic publication.
    pub artifact: Artifact,
    #[serde(skip)]
    pub(crate) endpoint_count: usize,
    #[serde(skip)]
    pub(crate) canic_endpoint_count: usize,
    #[serde(skip)]
    pub(crate) modules: Vec<&'static str>,
}

/// Build and report the original artifact even if another caller replaces its destination.
/// # Errors
/// Returns the same build and publication errors as [`build`].
pub fn build_report(
    manifest: &Path,
    package: &str,
    features: &[String],
    destination: Option<&Path>,
) -> Result<BuildReport> {
    let source = build_manifest(manifest, package)?;
    build_for_type(
        &WorkspaceBuild::load(manifest)?,
        &source,
        package,
        features,
        destination,
        None,
        None,
    )
}

#[derive(Deserialize)]
struct CargoLayout {
    target_directory: PathBuf,
    build_directory: PathBuf,
    packages: Vec<source_layout::Package>,
}

pub(crate) struct WorkspaceBuild {
    directory: PathBuf,
    layout: CargoLayout,
}

impl WorkspaceBuild {
    pub(crate) fn load(manifest: &Path) -> Result<Self> {
        let manifest = manifest.canonicalize().map_err(supplier)?;
        let workspace = manifest
            .parent()
            .ok_or_else(|| Error::Invalid("manifest has no parent".into()))?;
        let layout: CargoLayout = serde_json::from_slice(
            &crate::process::capture(
                Command::new("cargo")
                    .current_dir(workspace)
                    .args([
                        "metadata",
                        "--locked",
                        "--no-deps",
                        "--format-version",
                        "1",
                        "--manifest-path",
                    ])
                    .arg(&manifest),
                8 * 1024 * 1024,
                1024 * 1024,
                Duration::from_secs(60),
            )
            .map_err(cargo_failure)?,
        )
        .map_err(supplier)?;
        Ok(Self {
            directory: workspace.into(),
            layout,
        })
    }
}

pub(crate) fn build_for_type(
    build: &WorkspaceBuild,
    source: &BuildSource,
    package: &str,
    features: &[String],
    destination: Option<&Path>,
    canister_type: Option<&str>,
    children: Option<&str>,
) -> Result<BuildReport> {
    let layout = &build.layout;
    let manifest = &source.manifest;
    // Dependencies can also emit cdylib artifacts. Resolve Cargo's exact selected
    // package identity instead of treating every Wasm in the build as ours.
    let mut identity = source.cargo();
    identity
        .args(["pkgid", "--locked", "--manifest-path"])
        .arg(manifest)
        .args(["-p", package]);
    let package_id =
        crate::process::capture(&mut identity, 65536, 1024 * 1024, Duration::from_secs(60))
            .map_err(cargo_failure)?;
    let package_id = std::str::from_utf8(&package_id).map_err(supplier)?.trim();
    if package_id.is_empty() || package_id.lines().count() != 1 {
        return Err(Error::Invalid(
            "Cargo package identity is not one line".into(),
        ));
    }
    // Cargo's resolved ID ends in either #version or #package@version.
    let (_, fragment) = package_id.rsplit_once('#').ok_or_else(|| {
        Error::Invalid(format!(
            "missing version in resolved Cargo package ID {package_id}"
        ))
    })?;
    let version = fragment.rsplit('@').next().unwrap_or(fragment).to_owned();
    if let Some(selected) = layout.packages.iter().find(|p| p.id == package_id) {
        selected.validate()?;
    }
    let cache = if package == "ic-wasm-store" {
        build.directory.join("target/store-build")
    } else {
        layout.build_directory.clone()
    };
    let outputs = layout.target_directory.join("canic-artifacts");
    crate::output_publication::prepare(&outputs, 0o700)?;
    let private = tempfile::Builder::new()
        .prefix(".cargo-")
        .tempdir_in(&outputs)
        .map_err(supplier)?;
    let mut command = source.cargo();
    command
        .args([
            "build",
            "--lib",
            "--locked",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--message-format=json-render-diagnostics",
            "--manifest-path",
        ])
        .arg(manifest)
        .args(["-p", package]);
    command
        .arg("--target-dir")
        .arg(private.path())
        .env("CARGO_BUILD_BUILD_DIR", cache);
    // Optimize the common Root and its management engine for deployment size.
    if package == "canic-root" {
        command.args([
            "--config",
            "profile.release.package.canic-root.strip='symbols'",
            "--config",
            "profile.release.package.canic-root.opt-level='s'",
            "--config",
            "profile.release.package.canic-management.opt-level='s'",
        ]);
    }
    let child_input = format!("CANIC_APP_CHILDREN_{package}");
    if let Some(names) = children {
        command.env(child_input, names);
    } else {
        command.env_remove(child_input);
    }
    let type_input = format!("CANIC_APP_TYPE_{package}");
    if let Some(name) = canister_type {
        command.env(type_input, name);
    } else {
        command.env_remove(type_input);
    }
    if !features.is_empty() {
        command.arg("--features").arg(features.join(","));
    }
    let output = build_output(&mut command)?;
    let path = selected_wasm(&output, package_id)?;
    let (bytes, artifact) = read_wasm(&path, MAX_ARTIFACT_BYTES)?;
    let CompiledMetadata {
        modules,
        endpoint_count,
        canic_endpoint_count,
    } = compiled_metadata(&bytes)?;
    let wasm = match destination {
        Some(path) => path.to_owned(),
        None => outputs.join(&artifact.sha256).join(
            path.file_name()
                .ok_or_else(|| Error::Invalid("Cargo artifact has no filename".into()))?,
        ),
    };
    crate::output_publication::publish(
        &wasm,
        &bytes,
        ic_host_fs::Destination::Replace,
        0o700,
        0o600,
    )?;
    Ok(BuildReport {
        version,
        wasm,
        artifact,
        modules,
        endpoint_count,
        canic_endpoint_count,
    })
}

#[derive(Debug, Eq, PartialEq)]
struct CompiledMetadata {
    modules: Vec<&'static str>,
    endpoint_count: usize,
    canic_endpoint_count: usize,
}

// Read module and endpoint ownership markers from the exact Wasm selected for publication.
fn compiled_metadata(bytes: &[u8]) -> Result<CompiledMetadata> {
    Ok(read_metadata(bytes, false, &mut |_| Ok(()))?.1)
}

struct EndpointRecord<'a> {
    mounted: bool,
    request: WasmLimits,
    reply: WasmLimits,
    types: (&'a str, &'a str),
}

impl<'a> EndpointRecord<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        fn limits(data: &mut &[u8]) -> Option<WasmLimits> {
            let words = data.split_off(..16)?.as_chunks::<4>().0;
            Some(WasmLimits {
                bytes: u32::from_le_bytes(words[0]),
                allocation: u32::from_le_bytes(words[1]),
                nodes: u32::from_le_bytes(words[2]),
                depth: u32::from_le_bytes(words[3]),
            })
        }
        let (&flags, mut data) = data.split_first()?;
        if flags > 3 {
            return None;
        }
        let request = limits(&mut data)?;
        let reply = if flags & 2 == 0 {
            request
        } else {
            limits(&mut data)?
        };
        let (input, output) = std::str::from_utf8(data).ok()?.split_once('\0')?;
        if input.is_empty() || output.is_empty() || output.contains('\0') {
            return None;
        }
        Some(Self {
            mounted: flags & 1 != 0,
            request,
            reply,
            types: (input, output),
        })
    }
}

pub(crate) fn placement_exports(
    bytes: &[u8],
    mut check_pool: impl FnMut(&str) -> Result<()>,
) -> Result<Vec<WasmEndpoint>> {
    check_wasm_header_and_size(bytes, MAX_ARTIFACT_BYTES)?;
    Ok(read_metadata(bytes, false, &mut check_pool)?.0)
}

fn read_metadata(
    bytes: &[u8],
    inspect_endpoints: bool,
    check_pool: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<(Vec<WasmEndpoint>, CompiledMetadata)> {
    use std::collections::{BTreeMap, BTreeSet};
    use wasmparser::{Parser, Payload};

    let mut modules = BTreeSet::new();
    let mut recorder = false;
    let mut callable = BTreeSet::new();
    let mut records = BTreeMap::new();
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(supplier)? {
            Payload::CustomSection(section) => {
                if let Some(requirement) = section.name().strip_prefix("canic:pool:") {
                    check_pool(requirement)?;
                    continue;
                }
                if let Some(key) = section.name().strip_prefix("canic:endpoint:v1:") {
                    let (mode, name) = key
                        .split_once(':')
                        .ok_or_else(|| Error::Invalid(format!("invalid endpoint key {key}")))?;
                    let record = EndpointRecord::parse(section.data()).ok_or_else(|| {
                        Error::Invalid(format!("invalid endpoint metadata for {key}"))
                    })?;
                    if record.mounted && !name.starts_with("canic_") {
                        return Err(Error::Invalid(format!(
                            "Canic mount {name} needs a canic_ endpoint name"
                        )));
                    }
                    if records.insert((mode, name), record).is_some() {
                        return Err(Error::Invalid(format!(
                            "duplicate endpoint metadata for {key}"
                        )));
                    }
                    continue;
                }
                let name = match section.name() {
                    "canic:module:auth" => "auth",
                    "canic:module:blob" => "blob",
                    "canic:module:db" => "db",
                    "canic:module:endpoint-metrics" => {
                        recorder = true;
                        continue;
                    }
                    name if name.starts_with("canic:module:") => {
                        continue;
                    }
                    name if inspect_endpoints && name.starts_with("canic:") => {
                        return Err(Error::Invalid(format!(
                            "unsupported Canic metadata section {name}. Rebuild this Wasm with the matching Canic runtime to inspect endpoint metadata."
                        )));
                    }
                    _ => continue,
                };
                modules.insert(name);
            }
            Payload::ExportSection(exports) => {
                for export in exports {
                    if let Some(method) = callable_export(export.map_err(supplier)?) {
                        callable.insert(method);
                    }
                }
            }
            _ => {}
        }
    }
    if recorder && !callable.contains(&("query", "canic_metrics")) {
        return Err(Error::Invalid(
            "endpoint instrumentation requires the shared metrics query".into(),
        ));
    }
    let report = CompiledMetadata {
        modules: modules.into_iter().collect(),
        endpoint_count: callable.len(),
        canic_endpoint_count: records.values().filter(|record| record.mounted).count(),
    };
    let mut methods = Vec::with_capacity(callable.len());
    for (mode, name) in callable {
        let record = records.remove(&(mode, name));
        methods.push(WasmEndpoint {
            name: name.to_owned(),
            mode,
            argument: record.as_ref().map(|r| display_type(r.types.0)),
            reply: record.as_ref().map(|r| display_type(r.types.1)),
            request_limits: record.as_ref().map(|r| r.request),
            reply_limits: record.map(|r| r.reply),
        });
    }
    if let Some(((mode, name), _)) = records.first_key_value() {
        return Err(Error::Invalid(format!(
            "endpoint metadata has no matching {mode} export {name}"
        )));
    }
    methods.sort_by(|a, b| (&a.name, a.mode).cmp(&(&b.name, b.mode)));
    Ok((methods, report))
}

pub(crate) fn build_output(command: &mut Command) -> Result<Vec<u8>> {
    crate::process::capture(
        command,
        8 * 1024 * 1024,
        1024 * 1024,
        Duration::from_secs(600),
    )
    .map_err(cargo_failure)
}

pub(crate) fn compiler_artifacts(output: &[u8]) -> impl Iterator<Item = Result<serde_json::Value>> {
    output
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(
            |line| match serde_json::from_slice::<serde_json::Value>(line) {
                Ok(record) if record["reason"] == "compiler-artifact" => Some(Ok(record)),
                Ok(_) => None,
                Err(error) => Some(Err(supplier(error))),
            },
        )
}

fn selected_wasm(output: &[u8], package_id: &str) -> Result<PathBuf> {
    let mut paths = Vec::new();
    for record in compiler_artifacts(output) {
        let value = record?;
        if value["package_id"] == package_id {
            let files = value["filenames"]
                .as_array()
                .ok_or_else(|| Error::Invalid("Cargo artifact missing filenames".into()))?;
            for file in files {
                let file = file
                    .as_str()
                    .ok_or_else(|| Error::Invalid("Cargo filename is not text".into()))?;
                if file.ends_with(".wasm") {
                    paths.push(PathBuf::from(file));
                }
            }
        }
    }
    paths.sort();
    paths.dedup();
    if paths.len() != 1 {
        return Err(Error::Invalid(
            "build must produce exactly one Wasm artifact".into(),
        ));
    }
    Ok(paths.remove(0))
}
