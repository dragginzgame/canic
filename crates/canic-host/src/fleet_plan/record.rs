//! Retained fleet format and journal locations; callers use identified collections.
use super::{ChildId, FleetPlan, invalid};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ServiceRecord<Name, Root, Children, Store> {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shard_verifier: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subnet_instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fleet_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    coordinator: Option<Box<crate::Plan>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issuer_service: Option<String>,
    contract: Name,
    version: u32,
    root: Root,
    children: Children,
    store: Store,
}

impl Serialize for FleetPlan {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.validate().map_err(serde::ser::Error::custom)?;
        let record = ServiceRecord {
            subnet_instance: self.subnet_instance.clone(),
            fleet_origin: self.fleet_origin.clone(),
            shard_verifier: self.shard_verifier,
            coordinator: self.coordinator.clone(),
            issuer_service: self.issuer_service.clone(),
            contract: self.contract(),
            version: self.version,
            root: &self.root,
            children: &self.children,
            store: &self.store,
        };
        record.serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for FleetPlan {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let r = ServiceRecord::<String, _, _, _>::deserialize(deserializer)?;
        let value = Self {
            subnet_instance: r.subnet_instance,
            fleet_origin: r.fleet_origin,
            shard_verifier: r.shard_verifier,
            coordinator: r.coordinator,
            issuer_service: r.issuer_service,
            version: r.version,
            root: r.root,
            children: r.children,
            store: r.store,
        };
        if r.contract != value.contract() {
            return Err(serde::de::Error::custom(invalid()));
        }
        value.validate().map_err(serde::de::Error::custom)?;
        Ok(value)
    }
}

pub(super) fn child_leaf(slot: ChildId) -> String {
    format!(
        "child-{}",
        slot.service_index().expect("permanent child record") + 1
    )
}
