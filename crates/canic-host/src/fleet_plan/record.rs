//! Retained fleet format and journal locations; callers use identified collections.
use super::{ChildId, FleetPlan, invalid};
use serde::{Deserialize, Serialize};

// Fleet approval digests use the historical field names and declaration order.
#[derive(Deserialize, Serialize)]
#[serde(remote = "crate::ReceiverPolicy", deny_unknown_fields)]
pub(super) struct RetainedReceiverPolicy {
    root: String,
    #[serde(rename = "roles")]
    canister_types: Vec<String>,
    issuer: crate::IssuerSelection,
    role: String,
    network_id: String,
    application_id: String,
    limits: canic::auth::install::LimitsPolicy,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ServiceRecord<Name, Root, Children, Store> {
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
