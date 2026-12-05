//! Resolve supplied infrastructure once into the ordinary slot used by every consumer.
use super::{AppConfig, BuildInput, CanisterDefinition, Config, FleetDeclaration};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "F: Deserialize<'de>"))]
pub(crate) struct SourceConfig<F = FleetDeclaration> {
    pub apps: BTreeMap<String, SourceApp<F>>,
}

#[derive(Clone, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "F: Deserialize<'de>"))]
pub(crate) struct SourceApp<F = FleetDeclaration> {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subnet_templates: BTreeMap<String, super::SubnetTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_prepare: Option<super::preparation::Preparation>,
    #[serde(default)]
    pub canisters: BTreeMap<String, CanisterDefinition>,
    #[serde(default)]
    pub fleets: BTreeMap<String, F>,
}

/// Resolve the mandatory Root in the application build workspace.
fn supply_root(app: &mut AppConfig) {
    let slots = &mut app.canisters;
    if slots.contains_key("root")
        || slots
            .values()
            .any(|slot| slot.canister_type.as_deref() == Some("root"))
    {
        return;
    }
    let mut manifests = slots
        .values()
        .filter_map(|slot| slot.build.as_ref().map(|r| &r.manifest));
    let manifest = manifests
        .next()
        .filter(|first| manifests.all(|other| other == *first))
        .cloned()
        .unwrap_or_else(|| PathBuf::from("Cargo.toml"));
    slots.insert(
        "root".into(),
        CanisterDefinition {
            canister_type: Some("root".into()),
            parent: None,
            wasm: Some("artifacts/root.wasm".into()),
            build: Some(BuildInput {
                candid_exports: Default::default(),
                manifest,
                package: "canic-root".into(),
                features: Vec::new(),
                client: Some("canic-root-client".into()),
            }),
        },
    );
}

impl TryFrom<SourceConfig> for Config {
    type Error = Error;

    fn try_from(source: SourceConfig) -> Result<Self> {
        let mut apps = BTreeMap::new();
        for (name, source) in source.apps {
            let mut app = AppConfig {
                subnet_templates: source.subnet_templates,
                canisters: source.canisters,
                fleets: source.fleets,
            };
            app.validate_coordination(&name)?;
            supply_root(&mut app);
            let slots = &mut app.canisters;
            let invalid = |reason: &str| Error::Invalid(format!("apps.{name}.canisters: {reason}"));
            let mut roots = slots.iter().filter(|(_, slot)| {
                slot.canister_type.as_deref() == Some("root") && slot.parent.is_none()
            });
            let Some((root_name, root)) = roots.next() else {
                return Err(invalid("expected one top-level canister with type root"));
            };
            if roots.next().is_some() {
                return Err(invalid(
                    "multiple top-level canisters have type root; expected one",
                ));
            }
            let manifest = root.build.as_ref().map_or_else(
                || PathBuf::from("Cargo.toml"),
                |recipe| recipe.manifest.clone(),
            );
            let parent = root_name.clone();
            let store = CanisterDefinition {
                canister_type: Some("wasm-store".into()),
                parent: Some(parent),
                wasm: Some("artifacts/wasm_store.wasm".into()),
                build: Some(BuildInput {
                    candid_exports: Default::default(),
                    manifest,
                    package: "ic-wasm-store".into(),
                    features: Vec::new(),
                    client: None,
                }),
            };
            if slots.get(super::WASM_STORE_SLOT).is_some_and(|declared| {
                declared.canister_type != store.canister_type || declared.parent != store.parent
            }) || slots.iter().any(|(name, slot)| {
                name != super::WASM_STORE_SLOT
                    && slot.canister_type.as_deref() == Some("wasm-store")
            }) {
                return Err(invalid(
                    "conflicts with the mandatory supplied wasm_store slot",
                ));
            }
            slots.entry(super::WASM_STORE_SLOT.into()).or_insert(store);
            apps.insert(name, app);
        }
        Ok(Self { apps })
    }
}
