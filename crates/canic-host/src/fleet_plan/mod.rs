//! One immutable Root-and-children approval composed from the existing effect owners.

#[cfg(test)]
mod tests;

mod cancellation;
mod convergence;
mod history;
pub(crate) use history::installed_services;
mod installation;
mod issuer_service;
mod record;
mod releases;
pub(crate) mod role_key;

use crate::{
    ApplyOutcome, Artifact, DeploymentName, Error, ManagedOwner, Plan, Receipt, Result,
    SelectedFleet, artifact, operation, plan,
    store::{self, Store},
    supplier,
};
pub use cancellation::{Cancellation, cancel_fleet_plan};
use canic_management_protocol::children::ChildId;
pub use convergence::{FleetPlanning, PlacementPlan};
pub(crate) use history::{completed, permits_upgrade};
use serde::{Deserialize, Serialize};
use std::path::Path;

// Existing replies are checked by the operation-specific retained decoder.
async fn prepare_root_call(
    path: &Path,
    fleet: &FleetPlan,
    identity: &str,
    icp: &Path,
    request: impl FnOnce() -> Result<crate::signed::Call<'static>>,
) -> Result<()> {
    if path.join("reply.bin").try_exists().map_err(supplier)? {
        return Ok(());
    }
    let call = request()?;
    let client = fleet.root.network.client()?;
    operation::controllers(&client, call.canister, &fleet.root.signer).await?;
    if operation::module(&client, call.canister).await? != fleet.root.artifact.sha256 {
        return Err(invalid());
    }
    crate::signed::execute(path, &fleet.root, &call, identity, icp, &client).await?;
    Ok(())
}

/// A typed result reference, never a guessed principal or a mutable config lookup.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CreatedCanister {
    /// Digest of the approved creation whose retained result resolves this reference.
    pub operation: String,
}

/// Resolved issuer policy and application input approved before Root creation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FleetReceiver {
    /// Enrollment configuration retained in the fleet approval.
    pub policy: crate::ReceiverPolicy,
    /// Raw application input; an attested DB service requires its 16-byte nonce.
    pub application: Vec<u8>,
}

/// Child installation authorized before its Root principal is known.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FleetChild {
    /// Both upgrade hooks are exported by this exact canister Wasm.
    pub upgrade_hooks: bool,
    /// Permanent runtime child identity, independent of config ordering.
    pub slot: ChildId,
    /// App/fleet/slot identity.
    pub deployment: DeploymentName,
    /// Sole controller and effect owner, resolved from the Root's creation result.
    pub parent: CreatedCanister,
    /// Exact retained application executable.
    pub artifact: Artifact,
    /// Immutable release in this fleet's approved Store.
    pub release: ic_wasm_store_protocol::Manifest,
    /// Resolve this service type and Root public key into the approved install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "receiver_role")]
    pub receiver_type: Option<String>,
    /// Exact installation payload for a permanent service without a receiver envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_input: Option<Vec<u8>>,
    /// Fresh receiver installation bound to this exact approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<FleetReceiver>,
    /// Include a route administration grant for the fleet operator in the hub installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "route_operator_role")]
    pub route_operator_type: Option<String>,
    /// Bind the operator for payment administration on this service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "funding_operator_role")]
    pub funding_operator_type: Option<String>,
    /// Child attachment drawn from Root's funded budget, not another host debit.
    pub creation_cycles: u64,
    /// Earliest autonomous dispatch; admission must precede this time.
    pub execute_at_ns: u64,
}

impl FleetChild {
    fn service_install(&self, controller: &str, application: Vec<u8>) -> Result<Option<Vec<u8>>> {
        let mut types = [
            &self.receiver_type,
            &self.route_operator_type,
            &self.funding_operator_type,
        ]
        .into_iter()
        .flatten();
        let Some(canister_type) = types.next() else {
            return Ok(self.install_input.as_ref().map(|_| application));
        };
        if types.any(|other| other != canister_type) {
            return Err(invalid());
        }
        let controller = crate::network::principal(controller)?;
        canic::topology::directory::ServiceInstall {
            funding_operator: self.funding_operator_type.as_ref().map(|_| controller),
            hub_operator: self.route_operator_type.as_ref().map(|_| controller),
            name: self.deployment.canister.clone(),
            canister_type: canister_type.clone(),
            application,
        }
        .encode()
        .map(Some)
        .map_err(|e| Error::Invalid(e.into()))
    }
}

/// Infrastructure installation bound to the approved Root creation output.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FleetStore {
    /// App/fleet/canister identity, outside the application slot allocation.
    pub deployment: DeploymentName,
    /// Root's exact approved creation output.
    pub parent: CreatedCanister,
    /// Retained Store executable, installed by the host before handover.
    pub artifact: Artifact,
    /// Separate operator debit, including the ledger fee.
    pub creation_cycles: u64,
}

/// One fleet Root, its Wasm Store and permanent application children under the approved subnet limit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FleetPlan {
    /// Fleet-local instance name bound to the approved subnet.
    pub subnet_instance: Option<String>,
    /// Original fleet bootstrap digest for a subnet infrastructure addition.
    pub fleet_origin: Option<String>,
    /// One operator-controlled Coordinator installation for this coordinated fleet.
    pub coordinator: Option<Box<Plan>>,
    /// Prepare the role key for subsequent shard placement.
    pub shard_verifier: bool,
    /// Permanent service whose reserved principal binds receiver installations.
    pub issuer_service: Option<String>,
    /// Fleet envelope format, independent of existing single-canister plan formats.
    pub version: u32,
    /// Exact Root creation/install approval; its budget also funds the child's grant.
    pub root: Plan,
    /// Approved children in permanent slot order.
    pub children: Vec<FleetChild>,
    /// Per-fleet infrastructure, completed before application admission.
    pub store: FleetStore,
}

const CONTRACT: &str = "canic:managed-install/service-fleet-plan.v1";
const CHILD_WINDOW_NS: u64 = 600_000_000_000;

impl FleetPlan {
    /// Earliest child dispatch under the shared fleet approval.
    #[must_use]
    pub fn dispatch_at_ns(&self) -> u64 {
        self.root.expires_at_ns.saturating_sub(CHILD_WINDOW_NS)
    }

    /// Total operator debit ceiling; child grants are already included in Root funding.
    #[must_use]
    pub fn creation_cycles(&self) -> u64 {
        self.root.creation_cycles()
            + self.store.creation_cycles
            + self.coordinator.as_deref().map_or(0, Plan::creation_cycles)
    }

    /// Digest of bounded Wire-encoded authority, independent of JSON formatting.
    /// # Errors
    /// Rejects invalid authority, output references or unbounded inputs.
    pub fn digest(&self) -> Result<String> {
        self.validate()?;
        let bytes = ic_wire::evolution::encode_closed_core(
            self,
            ic_wire::Encoding::Payload,
            ic_wire::Limits {
                bytes: 65_536,
                allocation: 1_048_576,
                // Bound one approval independently of its service count.
                nodes: 65_536,
                depth: 16,
            },
        )
        .map_err(supplier)?;
        let mut domain = self.contract().as_bytes().to_vec();
        domain.push(0);
        domain.extend(bytes);
        Ok(artifact::digest(&domain))
    }

    fn prepares_role_key(&self) -> bool {
        self.shard_verifier
            || self
                .children
                .iter()
                .any(|child| child.receiver_type.is_some())
    }

    fn contract(&self) -> &'static str {
        if self
            .children
            .iter()
            .any(|child| child.creation_cycles != canic_management_protocol::CREATION_CYCLES)
        {
            return "canic:managed-install/funded-service-fleet.v1";
        }
        if self.subnet_instance.is_some() {
            return "canic:managed-install/subnet-instance.v1";
        }
        if self.fleet_origin.is_some() {
            return "canic:managed-install/add-subnet.v1";
        }
        if self.coordinator.is_some() {
            return "canic:managed-install/coordinated-fleet.v1";
        }
        if self.shard_verifier {
            return "canic:managed-install/shard-verifier-fleet-plan.v1";
        }
        let receiver = self.children.iter().any(|child| child.receiver.is_some());
        let inputs = self
            .children
            .iter()
            .any(|child| child.install_input.is_some());
        match (self.issuer_service.is_some(), inputs, receiver) {
            (true, _, _) => "canic:managed-install/named-issuer-fleet-plan.v1",
            (false, true, _) => "canic:managed-install/service-input-fleet-plan.v1",
            (false, false, true) => "canic:managed-install/receiver-service-fleet-plan.v1",
            (false, false, false) => CONTRACT,
        }
    }

    pub(crate) fn children(&self) -> impl Iterator<Item = (ChildId, &FleetChild)> {
        self.children.iter().map(|child| (child.slot, child))
    }

    fn child(&self, slot: ChildId) -> Result<&FleetChild> {
        self.children
            .iter()
            .find(|child| child.slot == slot)
            .ok_or_else(invalid)
    }

    fn validate(&self) -> Result<()> {
        if let Some(instance) = &self.subnet_instance {
            crate::config::name(instance)?;
            if self.root.action.root_subnet().is_none() {
                return Err(invalid());
            }
        }
        let root_operation = self.root.digest()?;
        let root = self.root.deployment.as_ref().ok_or_else(invalid)?;
        if let Some(c) = &self.coordinator {
            c.validate()?;
            crate::CoordinatorConfig::validate_cycles(c.creation_cycles())
                .map_err(Error::Invalid)?;
            if c.network != self.root.network
                || c.signer != self.root.signer
                || c.created_at_ns != self.root.created_at_ns.checked_add(1).ok_or_else(invalid)?
                || c.expires_at_ns != self.root.expires_at_ns
                || !matches!(
                    c.action,
                    crate::PlanAction::Create {
                        bootstrap: None,
                        ..
                    }
                )
                || c.deployment.as_ref().is_none_or(|n| {
                    n.app != root.app || n.fleet != root.fleet || n.canister != "coordinator"
                })
            {
                return Err(invalid());
            }
        }
        // Widen before summing untrusted amounts from the retained approval.
        let total = u128::from(self.root.creation_cycles())
            + u128::from(self.store.creation_cycles)
            + u128::from(self.coordinator.as_deref().map_or(0, Plan::creation_cycles));
        if total > u128::from(canic_management_protocol::MAX_CREATION_BUDGET) {
            return Err(Error::Invalid(format!(
                "fleet creation debit {total} cycles exceeds 100T across Root, Store and Coordinator"
            )));
        }
        if (self.fleet_origin.is_none() && self.children.is_empty())
            || self.fleet_origin.as_ref().is_some_and(|id| {
                crate::decode_hash(id).is_err()
                    || self.coordinator.is_some()
                    || (self.subnet_instance.is_none()
                        && (!self.children.is_empty() || self.shard_verifier))
                    || !matches!(
                        self.root.action,
                        crate::PlanAction::CreateRootOnSubnet {
                            bootstrap: Some(_),
                            ..
                        }
                    )
            })
            || self.version != plan::APPROVAL_VERSION
            || !self
                .children
                .iter()
                .map(|child| child.slot)
                .eq((0..self.children.len()).filter_map(ChildId::service))
            || !matches!(
                self.root.action,
                crate::PlanAction::Create { .. } | crate::PlanAction::CreateRootOnSubnet { .. }
            )
            || matches!(self.root.action, crate::PlanAction::Create {bootstrap: Some(policy), ..} | crate::PlanAction::CreateRootOnSubnet {bootstrap: Some(policy), ..} if policy.services as usize != self.children.len())
            || u128::from(self.root.creation_cycles())
                < self
                    .children
                    .iter()
                    .map(|c| u128::from(c.creation_cycles))
                    .sum::<u128>()
                    + u128::from(canic_management_protocol::CREATION_CYCLES)
            || self
                .children
                .iter()
                .map(|c| &c.deployment.canister)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != self.children.len()
        {
            return Err(invalid());
        }
        if let Some(service) = &self.issuer_service
            && (!self
                .children
                .iter()
                .any(|c| c.deployment.canister == *service)
                || !matches!(
                    self.root.action,
                    crate::PlanAction::Create {
                        bootstrap: Some(_),
                        ..
                    } | crate::PlanAction::CreateRootOnSubnet {
                        bootstrap: Some(_),
                        ..
                    }
                ))
        {
            return Err(invalid());
        }
        for (_, child) in self.children() {
            child.deployment.validate()?;
            if child.deployment.app != root.app
                || child.deployment.fleet != root.fleet
                || child.deployment.canister == root.canister
                || child.parent.operation != root_operation
                || child.artifact.bytes > artifact::MAX_ARTIFACT_BYTES
                || !(canic_management_protocol::CREATION_CYCLES
                    ..=canic_management_protocol::MAX_CREATION_BUDGET)
                    .contains(&child.creation_cycles)
                || (child.creation_cycles != canic_management_protocol::CREATION_CYCLES
                    && !matches!(self.root.network, crate::Network::Local { .. }))
                || crate::decode_hash(&child.artifact.sha256).is_err()
                || child.execute_at_ns < self.root.created_at_ns
                || child.execute_at_ns.checked_add(CHILD_WINDOW_NS) != Some(self.root.expires_at_ns)
                || child.execute_at_ns - self.root.created_at_ns > 3_000_000_000_000
            {
                return Err(invalid());
            }
            if child.install_input.as_ref().is_some_and(|bytes| {
                child.receiver.is_some()
                    || child.receiver_type.is_some()
                    || bytes.len() > canic_management_protocol::application::MAX_ARGUMENT_BYTES
            }) {
                return Err(invalid());
            }
            if let Some(receiver) = &child.receiver {
                receiver.policy.validate_terms(false)?;
                if receiver.policy.issuer.service() != self.issuer_service.as_deref()
                    || receiver.policy.root != root.canister
                    || receiver.application.len()
                        > canic_management_protocol::application::MAX_ARGUMENT_BYTES
                    || child.receiver_type.as_ref().is_some_and(|canister_type| {
                        !receiver.policy.canister_types.contains(canister_type)
                            || receiver.application.len() != 16
                            || receiver.application == [0; 16]
                    })
                {
                    return Err(invalid());
                }
            }
            let release = &child.release;
            if !release.valid()
                || release.release.name != child.deployment.canister
                || release.release.version != child.artifact.sha256
                || crate::hex(&release.hash) != child.artifact.sha256
                || release.bytes != child.artifact.bytes as u64
            {
                return Err(invalid());
            }
        }
        {
            let store = &self.store;
            store.deployment.validate()?;
            if store.deployment.app != root.app
                || store.deployment.fleet != root.fleet
                || store.deployment.canister == root.canister
                || self
                    .children
                    .iter()
                    .any(|c| c.deployment == store.deployment)
                || store.parent.operation != root_operation
                || store.creation_cycles != STORE_CYCLES
                || store.artifact.bytes > artifact::MAX_WASM
                || crate::decode_hash(&store.artifact.sha256).is_err()
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(crate) fn bind_retained_modules(
        &self,
        dir: &Path,
        fleet: &mut SelectedFleet,
    ) -> Result<()> {
        let dir = dir.canonicalize().map_err(supplier)?;
        let mut bind = |slot: &DeploymentName, leaf: &str| -> Result<()> {
            let target = fleet
                .config
                .canisters
                .get_mut(&slot.canister)
                .ok_or_else(|| {
                    Error::Blocked(format!("missing installed slot {}", slot.canister))
                })?;
            target.wasm = Some(dir.join(leaf).join("module.wasm"));
            Ok(())
        };
        bind(self.root.deployment.as_ref().ok_or_else(invalid)?, "root")?;
        bind(&self.store.deployment, "store")?;
        for (index, child) in self.children() {
            bind(&child.deployment, &record::child_leaf(index))?;
        }
        Ok(())
    }

    pub(crate) fn belongs(&self, selection: &SelectedFleet) -> bool {
        self.root.deployment.as_ref().is_some_and(|name| {
            name.app == selection.app
                && name.fleet == selection.fleet
                && self.root.network == selection.config.network
                && (self.subnet_instance == selection.config.policy.subnet_instance
                    || (self.subnet_instance.is_none() && self.fleet_origin.is_none()))
                && (selection.config.policy.subnet_instance.is_none()
                    || (selection
                        .config
                        .canisters
                        .get(&name.canister)
                        .and_then(|c| c.subnet.as_deref())
                        == self.root.action.root_subnet()
                        && selection
                            .config
                            .canisters
                            .iter()
                            .filter(|(_, c)| {
                                c.parent.as_ref() == Some(&name.canister)
                                    && c.canister_type.as_deref() != Some("wasm-store")
                            })
                            .map(|(slot, _)| slot)
                            .eq(self.children.iter().map(|c| &c.deployment.canister))))
        })
    }

    pub(crate) fn reserves(&self, name: &DeploymentName) -> bool {
        self.root
            .deployment
            .as_ref()
            .is_some_and(|root| root.app == name.app && root.fleet == name.fleet)
    }

    fn child_plan(
        &self,
        receipt: &Receipt,
        store: &Receipt,
        slot: ChildId,
        installation: Option<&Path>,
    ) -> Result<Plan> {
        let child = self.child(slot)?;
        self.verify_root_receipt(receipt)?;
        let mut owner = ManagedOwner {
            service_cycles: (child.creation_cycles != canic_management_protocol::CREATION_CYCLES)
                .then_some(child.creation_cycles),
            child_evidence_only: false,
            arguments: Vec::new(),
            upgrade_hooks: child.upgrade_hooks,
            reserved_child: None,
            upgrade_attempt: None,
            source: self.source(receipt, store, slot)?,
            slot,
            root: receipt.canister.clone(),
            root_module: self.root.artifact.sha256.clone(),
            execute_at_ns: child.execute_at_ns,
        };
        if let Some(dir) = installation {
            self.resolve_child_install(dir, receipt, child, &mut owner)?;
        }
        let plan = Plan {
            version: plan::APPROVAL_VERSION,
            network: self.root.network.clone(),
            signer: self.root.signer.clone(),
            artifact: child.artifact.clone(),
            action: crate::PlanAction::CreateChild(owner),
            created_at_ns: self.root.created_at_ns,
            expires_at_ns: self.root.expires_at_ns,
            deployment: Some(child.deployment.clone()),
        };
        plan.validate()?;
        Ok(plan)
    }

    fn resolve_child_install(
        &self,
        dir: &Path,
        receipt: &Receipt,
        definition: &FleetChild,
        owner: &mut ManagedOwner,
    ) -> Result<()> {
        // A subnet instance can already hold placement capacity during service installation.
        owner.child_evidence_only = self.subnet_instance.is_some() || self.prepares_role_key();
        let application = definition.receiver.as_ref().map_or_else(
            || definition.install_input.clone().unwrap_or_default(),
            |input| input.application.clone(),
        );
        let application = if definition.receiver_type.is_some() {
            let key = role_key::retained(dir, self, receipt)?;
            if definition.receiver.is_some() {
                canic::topology::directory::DbService {
                    nonce: application.try_into().map_err(|_| invalid())?,
                    issuer_key: key,
                }
                .encode()
                .map_err(|e| Error::Invalid(e.into()))?
            } else {
                key.to_vec()
            }
        } else {
            application
        };
        let reserved = if self.issuer_service.is_some() {
            Some(issuer_service::retained(dir, self, receipt)?)
        } else {
            None
        };
        if self.issuer_service.as_ref() == Some(&definition.deployment.canister) {
            owner.reserved_child.clone_from(&reserved);
            owner.child_evidence_only = true;
        }
        let arguments = if let Some(input) = &definition.receiver {
            let inner = if definition.receiver_type.is_some()
                || definition.route_operator_type.is_some()
                || definition.funding_operator_type.is_some()
            {
                definition
                    .service_install(&self.root.signer, application)?
                    .ok_or_else(invalid)?
            } else {
                application
            };
            let issuer = match &input.policy.issuer {
                crate::IssuerSelection::Principal(id) => id,
                crate::IssuerSelection::Service { .. } => reserved.as_ref().ok_or_else(invalid)?,
            };
            Some(
                input
                    .policy
                    .encode_install(&receipt.canister, issuer, inner)?,
            )
        } else {
            definition.service_install(&self.root.signer, application)?
        };
        if let Some(arguments) = arguments {
            owner.child_evidence_only = true;
            owner.arguments = arguments;
        }
        Ok(())
    }

    pub(crate) fn store_plan(&self, receipt: &Receipt) -> Result<Plan> {
        let store = &self.store;
        // The same Root receipt checks bind both kinds of dependent operation.
        self.verify_root_receipt(receipt)?;
        let plan = Plan {
            version: plan::APPROVAL_VERSION,
            artifact: store.artifact.clone(),
            action: crate::PlanAction::CreateStore {
                cycles: store.creation_cycles,
                root: crate::UpgradeTarget {
                    canister: receipt.canister.clone(),
                    module: self.root.artifact.sha256.clone(),
                },
            },
            created_at_ns: self
                .root
                .created_at_ns
                .checked_add(if self.root.action.root_subnet().is_some() {
                    2
                } else {
                    0
                })
                .ok_or_else(invalid)?,
            deployment: Some(store.deployment.clone()),
            ..self.root.clone()
        };
        plan.validate()?;
        Ok(plan)
    }

    fn verify_root_receipt(&self, receipt: &Receipt) -> Result<()> {
        if receipt.operation != self.root.digest()?
            || receipt.module_hash != self.root.artifact.sha256
            || receipt.controller != self.root.signer
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn invalid() -> Error {
    Error::Invalid("invalid Root-and-children fleet approval or retained output binding".into())
}

pub(crate) fn exists(dir: &Path) -> Result<bool> {
    dir.join("fleet.json").try_exists().map_err(supplier)
}

pub(crate) fn load_header(dir: &Path, id: &str) -> Result<FleetPlan> {
    let plan: FleetPlan = store::json(&dir.join("fleet.json"))?;
    if plan.digest()? != id {
        return Err(invalid());
    }
    Ok(plan)
}

/// Load and admit the whole envelope and every artifact before any effect.
pub(crate) fn load(dir: &Path, id: &str) -> Result<FleetPlan> {
    let plan = load_header(dir, id)?;
    verify_artifacts(dir, id, &plan)?;
    Ok(plan)
}

pub(crate) fn verify_artifacts(dir: &Path, id: &str, value: &FleetPlan) -> Result<()> {
    if let Some(c) = &value.coordinator
        && plan::load(&dir.join("coordinator"), &c.digest()?)?.0 != **c
    {
        return Err(invalid());
    }
    let (root, _) = plan::load(&dir.join("root"), &value.root.digest()?)?;
    if root != value.root {
        return Err(invalid());
    }
    let mut parents = None;
    for (index, child) in value.children() {
        let path = dir.join(record::child_leaf(index));
        let bytes = store::read(&path.join("module.wasm"), artifact::MAX_ARTIFACT_BYTES)?;
        artifact::check_wasm_header_and_size(&bytes, artifact::MAX_ARTIFACT_BYTES)?;
        // The validated fleet header binds the artifact hash and length to this manifest.
        if crate::publication::release_manifest(child.release.release.clone(), &bytes)
            != child.release
        {
            return Err(invalid());
        }
        let planned = path.join("plan.json").try_exists().map_err(supplier)?;
        let publication = path.join("publication");
        if !publication
            .join("plan.json")
            .try_exists()
            .map_err(supplier)?
        {
            if planned {
                return Err(invalid());
            }
            continue;
        }
        let (root, store) = match &parents {
            Some(receipts) => receipts,
            None => parents.insert((
                root_receipt(dir, value)?.ok_or_else(invalid)?,
                store_receipt(dir, value)?.ok_or_else(invalid)?,
            )),
        };
        if planned {
            let expected = value.child_plan(root, store, index, Some(dir))?;
            if plan::load_header(&path, &expected.digest()?)? != expected {
                return Err(invalid());
            }
        }
        releases::validate(
            &publication,
            &value.publication(root, store, index)?,
            &child.release,
            planned,
        )?;
    }
    {
        let definition = &value.store;
        let path = dir.join("store");
        if artifact::admit(&store::read(&path.join("module.wasm"), artifact::MAX_WASM)?)?
            != definition.artifact
        {
            return Err(invalid());
        }
        if let Some(plan) = retained_store_plan(dir, value)?
            && plan::load_header(&path, &plan.digest()?)? != plan
        {
            return Err(invalid());
        }
    }
    cancellation::read(dir, id)?;
    Ok(())
}

pub(crate) fn coordinator_receipt(dir: &Path, plan: &Plan) -> Result<Option<Receipt>> {
    let dir = dir.join("coordinator");
    if !dir.join("receipt.json").try_exists().map_err(supplier)? {
        return Ok(None);
    }
    let receipt: Receipt = store::json(&dir.join("receipt.json"))?;
    let id = operation::created(
        plan,
        &store::read(&dir.join("create/reply.bin"), 2 * 1024 * 1024)?,
    )?;
    if receipt.operation != plan.digest()?
        || receipt.controller != plan.signer
        || receipt.module_hash != plan.artifact.sha256
        || receipt.canister != id.to_text()
    {
        return Err(invalid());
    }
    Ok(Some(receipt))
}

pub(crate) fn root_receipt(dir: &Path, value: &FleetPlan) -> Result<Option<Receipt>> {
    if !dir
        .join("root/receipt.json")
        .try_exists()
        .map_err(supplier)?
    {
        return Ok(None);
    }
    let receipt: Receipt = store::json(&dir.join("root/receipt.json"))?;
    let created = operation::created(
        &value.root,
        &store::read(&dir.join("root/create/reply.bin"), 2 * 1024 * 1024)?,
    )?;
    if created.to_text() != receipt.canister {
        return Err(invalid());
    }
    value.verify_root_receipt(&receipt)?;
    Ok(Some(receipt))
}

/// Compare declarations with retained completion and approve creation, a child addition, upgrade or maintenance.
/// Unfinished identical work retains its original schedule, even after expiry. No network calls.
/// # Errors
/// Pool fleets require the deployment stages. Fixed-child plans refuse occupied fleet authority,
/// unavailable artifacts, invalid budgets, journal corruption or concurrent writers.
pub fn plan_fleet(
    journal: &Path,
    config_path: &Path,
    selected: &SelectedFleet,
    controller: &str,
    cycles: Option<u64>,
    execute_at_ns: Option<u64>,
) -> Result<FleetPlanning> {
    selected.validate()?;
    if !selected.config.policy.shard_pools.is_empty()
        || selected.config.policy.registry.is_some()
        || !selected.config.policy.worker_pools.is_empty()
        || selected.config.standby_pool.is_some()
    {
        return Err(Error::Invalid("for a fleet with placement pools, use fleet deploy or fleet placement review after bootstrap".into()));
    }
    if selected
        .config
        .policy
        .receiver_policy
        .as_ref()
        .is_some_and(|p| p.issuer.service().is_none())
    {
        return Err(Error::Invalid("receiver install requires a resolved Root; bootstrap infrastructure and plan named Store-backed children".into()));
    }
    plan_permanent(
        journal,
        config_path,
        selected,
        controller,
        PermanentRequest::Converge {
            cycles,
            execute_at_ns,
        },
    )
}

pub(crate) fn plan_bootstrap(
    journal: &Path,
    config_path: &Path,
    selected: &SelectedFleet,
    controller: &str,
) -> Result<FleetPlanning> {
    selected.validate()?;
    plan_permanent(
        journal,
        config_path,
        selected,
        controller,
        PermanentRequest::Bootstrap,
    )
}

pub(crate) fn plan_subnet(
    journal: &Path,
    config: &Path,
    fleet: &SelectedFleet,
    controller: &str,
    origin: &str,
) -> Result<FleetPlanning> {
    plan_permanent(
        journal,
        config,
        fleet,
        controller,
        PermanentRequest::AddSubnet(origin),
    )
}

#[derive(Clone, Copy)]
enum PermanentRequest<'a> {
    AddSubnet(&'a str),
    Bootstrap,
    Converge {
        cycles: Option<u64>,
        execute_at_ns: Option<u64>,
    },
}

fn plan_permanent(
    journal: &Path,
    config_path: &Path,
    selected: &SelectedFleet,
    controller: &str,
    request: PermanentRequest<'_>,
) -> Result<FleetPlanning> {
    let (cycles, execute_at_ns) = match request {
        PermanentRequest::Bootstrap | PermanentRequest::AddSubnet(_) => (None, None),
        PermanentRequest::Converge {
            cycles,
            execute_at_ns,
        } => (cycles, execute_at_ns),
    };
    let installation::Installation {
        coordinator_bytes,
        plan: mut value,
        root_bytes,
        mut child_bytes,
        store_bytes,
    } = installation::prepare(
        config_path,
        selected,
        controller,
        cycles,
        execute_at_ns,
        match request {
            PermanentRequest::AddSubnet(origin) => Some(origin),
            _ => None,
        },
    )?;
    let now = value.root.created_at_ns;
    let root_slot = value.root.deployment.as_ref().ok_or_else(invalid)?;
    let store = Store::open(journal)?;
    // One fleet reservation covers Root and its children before any ID is known.
    let (ids, issues) = crate::fleet::operation_ids(journal, true)?;
    if !issues.is_empty() {
        return Err(Error::Invalid(
            "repair unreadable journal evidence before planning a fleet".into(),
        ));
    }
    let mut retained = None;
    let mut individual = Vec::new();
    let mut publications = Vec::new();
    for id in ids {
        let dir = store.operation(&id)?;
        if exists(&dir)? {
            let old = load(&dir, &id)?;
            if cancelled(&dir, &id)? {
                continue;
            }
            if old.reserves(root_slot) {
                if old.belongs(selected)
                    && old.fleet_origin == value.fleet_origin
                    && old
                        .coordinator
                        .as_ref()
                        .map(|c| (&c.artifact, c.creation_cycles()))
                        == value
                            .coordinator
                            .as_ref()
                            .map(|c| (&c.artifact, c.creation_cycles()))
                    && old.root.signer == controller
                    && old.root.action.root_subnet() == value.root.action.root_subnet()
                    && cycles.is_none_or(|budget| old.creation_cycles() == budget)
                    && old.store.deployment == value.store.deployment
                    && old.root.deployment == value.root.deployment
                    && old.children.iter().all(|old| {
                        value.children.iter().any(|new| {
                            new.deployment == old.deployment
                                && new.creation_cycles == old.creation_cycles
                        })
                    })
                {
                    if retained.is_some() {
                        return Err(Error::Blocked(
                            "multiple approvals reserve this fleet; inspect the original journal"
                                .into(),
                        ));
                    }
                    retained = Some((id, old));
                    continue;
                }
                return Err(Error::Blocked(format!(
                    "fleet already belongs to operation {id}; original approval is unchanged"
                )));
            }
        } else {
            let (old, _) = plan::load(&dir, &id)?;
            if old.application_call().is_some() || old.auth().is_some() || old.removal().is_some() {
                continue;
            }
            if old.publication().is_some() {
                publications.push((id, old));
                continue;
            }
            if old
                .deployment
                .as_ref()
                .is_some_and(|n| n.app == selected.app && n.fleet == selected.fleet)
            {
                individual.push((id, old));
            }
        }
    }
    if let Some((id, old)) = retained {
        // Names introduced later cannot move an already approved physical child.
        let mut names: Vec<_> = old.children.iter().map(|c| c.deployment.clone()).collect();
        let mut additions: Vec<_> = individual
            .iter()
            .filter_map(|(_, plan)| {
                matches!(plan.action, crate::PlanAction::CreateChild(_)).then_some(plan)
            })
            .collect();
        additions.sort_by_key(|plan| plan.created_at_ns);
        for plan in additions {
            let name = plan.deployment.as_ref().ok_or_else(invalid)?;
            let child = value
                .children
                .iter()
                .find(|c| &c.deployment == name && !names.contains(name));
            let Some(child) = child else {
                return Err(Error::Blocked(
                    "retained child allocations cannot be removed or renamed".into(),
                ));
            };
            let arguments = child.service_install(
                &value.root.signer,
                child.install_input.clone().unwrap_or_default(),
            )?;
            if plan.management().ok_or_else(invalid)?.arguments != arguments.unwrap_or_default() {
                return Err(Error::Blocked(format!(
                    "service install input for {} differs from its retained approval",
                    name.canister
                )));
            }
            names.push(name.clone());
        }
        let mut definitions: Vec<_> = value.children.into_iter().zip(child_bytes).collect();
        definitions.sort_by_key(|(c, _)| {
            names
                .iter()
                .position(|name| name == &c.deployment)
                .unwrap_or(names.len())
        });
        (value.children, child_bytes) = definitions.into_iter().unzip();
        for (index, child) in value.children.iter_mut().enumerate() {
            child.slot = ChildId::service(index).ok_or_else(invalid)?;
        }
        if old.shard_verifier != value.shard_verifier {
            return Err(Error::Blocked(
                "changing shard verifier bootstrap requires a fresh fleet".into(),
            ));
        }
        if old.issuer_service != value.issuer_service {
            return Err(Error::Blocked(
                "changing the approved issuer service requires a fresh fleet".into(),
            ));
        }
        // Replanning cannot change receiver or operator authority.
        for (child, retained) in value.children.iter().zip(&old.children) {
            if child.install_input != retained.install_input
                || child.receiver != retained.receiver
                || child.receiver_type != retained.receiver_type
                || child.route_operator_type != retained.route_operator_type
                || child.funding_operator_type != retained.funding_operator_type
            {
                return Err(Error::Blocked(
                    "changing installed service input or receiver trust requires a separate approval".into(),
                ));
            }
        }
        if old.children.len() < value.children.len()
            && value.children[old.children.len()..]
                .iter()
                .any(|c| c.receiver_type.is_some() || c.receiver.is_some())
        {
            return Err(Error::Blocked(
                "adding receiver trust after bootstrap needs a separately approved installation"
                    .into(),
            ));
        }
        let Some(history) = history::load(&store, &id, &old, &individual)? else {
            if !individual.is_empty()
                || value.store.artifact != old.store.artifact
                || value.root.artifact != old.root.artifact
                || !value
                    .children
                    .iter()
                    .map(|c| &c.artifact)
                    .eq(old.children.iter().map(|c| &c.artifact))
            {
                return Err(Error::Blocked(format!(
                    "fleet creation {id} is unfinished; resume its original artifacts"
                )));
            }
            return Ok(FleetPlanning::Create {
                operation: id,
                fleet_plan: Box::new(old),
            });
        };
        if !matches!(request, PermanentRequest::Converge { .. }) {
            if let Some((pending, _)) = history.pending {
                return Err(Error::Blocked(format!(
                    "deployment {pending} is pending; inspect fleet status"
                )));
            }
            let changed = value
                .children
                .iter()
                .filter(|desired| {
                    !history.children.iter().any(|installed| {
                        installed.plan.deployment.as_ref() == Some(&desired.deployment)
                            && installed.module == desired.artifact.sha256
                    })
                })
                .map(|child| child.deployment.canister.as_str())
                .chain(
                    (history.root_module != value.root.artifact.sha256)
                        .then_some(root_slot.canister.as_str()),
                )
                .chain(
                    (history.store_binding.module != value.store.artifact.sha256)
                        .then_some(value.store.deployment.canister.as_str()),
                )
                .collect::<Vec<_>>();
            if !changed.is_empty() {
                return Err(Error::Blocked(format!(
                    "deployment changed for {}; review canic fleet plan",
                    changed.join(", ")
                )));
            }
            return Ok(FleetPlanning::Unchanged {
                operation: history.latest_id,
            });
        }
        return convergence::plan(
            &store,
            history,
            value,
            (&root_bytes, &child_bytes, store_bytes.as_slice()),
            &publications,
        );
    }
    if !individual.is_empty() {
        return Err(Error::Blocked("fleet contains single-canister operations; whole-fleet planning requires its retained creation approval".into()));
    }
    if !matches!(request, PermanentRequest::Converge { .. }) {
        let mut policy = selected.config.policy.clone();
        let review_time = crate::now()?;
        policy.begin_review_window(review_time)?;
        crate::config::sharding::placement_deadlines(&policy, review_time)?;
        if let Some(policy) = &selected.config.standby_pool {
            crate::config::sharding::check_deadline(
                "standby_pool",
                Some(policy.expires_at_ns),
                now,
            )?;
        }
    }
    let root_operation = value.root.digest()?;
    for child in &mut value.children {
        child.parent.operation.clone_from(&root_operation);
    }
    value.store.parent.operation = root_operation;
    let id = value.digest()?;
    let dir = store.operation(&id)?;
    let held_parent = ic_host_fs::Directory::open(journal, 0)
        .map_err(supplier)?
        .ok_or_else(|| Error::Invalid("fleet journal disappeared".into()))?;
    let (staging_name, held) = crate::staging_directory::allocate(&held_parent, ".fleet-plan")?;
    let staging = journal.join(&staging_name);
    if let (Some(c), Some(bytes)) = (&value.coordinator, coordinator_bytes) {
        let directory = held
            .prepare_directories(&[std::ffi::OsStr::new("coordinator")], 0o700, 0)
            .map_err(supplier)?;
        store::put_in(&directory, std::ffi::OsStr::new("module.wasm"), &bytes)?;
        store::put_in(
            &directory,
            std::ffi::OsStr::new("plan.json"),
            &serde_json::to_vec_pretty(c).map_err(supplier)?,
        )?;
    }
    let root_directory = held
        .prepare_directories(&[std::ffi::OsStr::new("root")], 0o700, 0)
        .map_err(supplier)?;
    let child_directories = value
        .children()
        .map(|(slot, _)| {
            held.prepare_directories(&[std::ffi::OsStr::new(&record::child_leaf(slot))], 0o700, 0)
                .map_err(supplier)
        })
        .collect::<Result<Vec<_>>>()?;
    store::put_in(
        &root_directory,
        std::ffi::OsStr::new("module.wasm"),
        &root_bytes,
    )?;
    let root_plan = serde_json::to_vec_pretty(&value.root).map_err(supplier)?;
    store::put_in(
        &root_directory,
        std::ffi::OsStr::new("plan.json"),
        &root_plan,
    )?;
    {
        let bytes = store_bytes;
        let directory = held
            .prepare_directories(&[std::ffi::OsStr::new("store")], 0o700, 0)
            .map_err(supplier)?;
        store::put_in(&directory, std::ffi::OsStr::new("module.wasm"), &bytes)?;
    }
    for (index, bytes) in child_bytes.iter().enumerate() {
        let directory = child_directories
            .get(index)
            .ok_or_else(|| Error::Invalid("fleet member directory missing".into()))?;
        store::put_in(directory, std::ffi::OsStr::new("module.wasm"), bytes)?;
    }
    let fleet_bytes = serde_json::to_vec_pretty(&value).map_err(supplier)?;
    store::put_in(&held, std::ffi::OsStr::new("fleet.json"), &fleet_bytes)?;
    load(&staging, &id)?;
    held_parent
        .publish_directory(
            &staging_name,
            &held,
            dir.file_name()
                .ok_or_else(|| Error::Invalid("fleet destination needs a name".into()))?,
        )
        .map_err(supplier)?;
    Ok(FleetPlanning::Create {
        operation: id,
        fleet_plan: Box::new(value),
    })
}

// The caller loads the plan and its artifacts under the journal lock for this attempt.
pub(crate) async fn execute(
    dir: &Path,
    id: &str,
    value: &FleetPlan,
    identity: &str,
    icp: &Path,
    reconcile: bool,
) -> Result<ApplyOutcome> {
    if cancelled(dir, id)? {
        return Err(Error::Blocked(
            "this fleet approval was cancelled; plan and review a new operation".into(),
        ));
    }
    if let Some(origin) = &value.fleet_origin {
        crate::deployment::subnet::before_create(dir, id, value, origin).await?;
    }
    let journal = dir.parent().ok_or_else(invalid)?;
    let root = if reconcile {
        root_receipt(dir, value)?.ok_or_else(|| {
            Error::Blocked("Root bootstrap has no retained receipt; resume fleet apply".into())
        })?
    } else {
        if crate::now()?
            >= plan::admission_deadline(
                value.root.created_at_ns,
                value.dispatch_at_ns(),
                value.root.expires_at_ns,
            )
            && !dir
                .join("root/create/signed.json")
                .try_exists()
                .map_err(supplier)?
        {
            return Err(Error::Blocked(
                "fleet child admission time passed; no Root creation was signed".into(),
            ));
        }
        let root = operation::apply_at(
            journal,
            &dir.join("root"),
            &value.root.digest()?,
            identity,
            icp,
        )
        .await?;
        let ApplyOutcome::Complete(root) = root else {
            return Err(invalid());
        };
        root
    };
    let coordinator = if let Some(c) = &value.coordinator {
        let path = dir.join("coordinator");
        if !reconcile {
            let result = operation::apply_at(journal, &path, &c.digest()?, identity, icp).await?;
            if !matches!(result, ApplyOutcome::Complete(_)) {
                return Err(invalid());
            }
        }
        Some(coordinator_receipt(dir, c)?.ok_or_else(|| {
            Error::Blocked("Coordinator receipt missing; resume bootstrap apply".into())
        })?)
    } else {
        None
    };
    let run = async |path: &Path, plan: &Plan, missing: &str| {
        let record = path.join("plan.json");
        if !record.try_exists().map_err(supplier)? {
            if reconcile {
                return Err(Error::Blocked(missing.into()));
            }
            store::put_json(&record, plan)?;
        }
        if reconcile {
            operation::reconcile_at(journal, path, &plan.digest()?, identity, icp).await
        } else {
            operation::apply_at(journal, path, &plan.digest()?, identity, icp).await
        }
    };
    if root_receipt(dir, value)?.as_ref() != Some(&root) {
        return Err(invalid());
    }
    let outcome = run(
        &dir.join("store"),
        &value.store_plan(&root)?,
        "Store bootstrap has not begun; resume fleet apply",
    )
    .await?;
    let ApplyOutcome::Complete(store) = outcome else {
        return Err(invalid());
    };
    const MISSING_CHILD: &str = "reconciliation requires retained child admission for every approved slot; resume the original apply first";
    if reconcile {
        releases::reconcile(dir, value, identity, icp).await?;
        for (index, _) in value.children() {
            if !dir
                .join(record::child_leaf(index))
                .join("plan.json")
                .try_exists()
                .map_err(supplier)?
            {
                return Err(Error::Blocked(MISSING_CHILD.into()));
            }
        }
    } else {
        releases::apply(dir, value, &root, &store, identity, icp).await?;
        if value.issuer_service.is_some() {
            issuer_service::prepare(dir, value, &root, identity, icp).await?;
        }
        if value.prepares_role_key() {
            role_key::prepare(dir, value, &root, identity, icp).await?;
        }
    }
    let mut outcomes = Vec::new();
    for (index, definition) in value.children() {
        releases::validate(
            &dir.join(record::child_leaf(index)).join("publication"),
            &value.publication(&root, &store, index)?,
            &definition.release,
            true,
        )?;
        let child = value.child_plan(&root, &store, index, Some(dir))?;
        let outcome = run(&dir.join(record::child_leaf(index)), &child, MISSING_CHILD).await?;
        outcomes.push(crate::operation::ChildOutcome {
            name: definition.deployment.canister.clone(),
            outcome,
        });
    }
    Ok(ApplyOutcome::Fleet {
        coordinator,
        operation: id.into(),
        root,
        store: Some(store),
        children: outcomes,
    })
}

pub(crate) fn bootstrap_receipts(
    dir: &Path,
    value: &FleetPlan,
) -> Result<std::collections::BTreeMap<String, Option<Receipt>>> {
    let root = value.root.deployment.as_ref().ok_or_else(invalid)?;
    let root_receipt = root_receipt(dir, value)?;
    let store_receipt = store_receipt(dir, value)?;
    let mut slots = std::collections::BTreeMap::new();
    for (index, child) in value.children() {
        let completion = history::child_completion(
            dir,
            value,
            index,
            root_receipt.as_ref(),
            store_receipt.as_ref(),
        )?;
        slots.insert(
            child.deployment.canister.clone(),
            completion.map(|(_, receipt)| receipt),
        );
    }
    slots.insert(root.canister.clone(), root_receipt);
    slots.insert(value.store.deployment.canister.clone(), store_receipt);
    Ok(slots)
}

pub(crate) fn status(dir: &Path, id: &str) -> Result<crate::FleetStatus> {
    let value = load(dir, id)?;
    let root = operation::status_at(&dir.join("root"), &value.root.digest()?)?;
    let store = crate::FleetStepStatus {
        name: value.store.deployment.canister.clone(),
        state: retained_store_plan(dir, &value)?
            .map(|plan| operation::status_at(&dir.join("store"), &plan.digest()?))
            .transpose()?,
    };
    let mut children = Vec::new();
    for (index, definition) in value.children() {
        let path = dir.join(record::child_leaf(index));
        let state = retained_child_plan(dir, &value, index)?
            .map(|plan| operation::status_at(&path, &plan.digest()?))
            .transpose()?;
        children.push(crate::FleetChildStatus {
            name: definition.deployment.canister.clone(),
            state,
            publication: releases::status(dir, &value, index)?,
        });
    }
    let coordinator = value
        .coordinator
        .as_ref()
        .map(|plan| operation::status_at(&dir.join("coordinator"), &plan.digest()?))
        .transpose()?;
    Ok(crate::FleetStatus {
        coordinator,
        operation: id.into(),
        fleet_plan: value,
        root,
        store,
        children,
        cancellation: cancellation::read(dir, id)?,
    })
}

pub(crate) fn inventory(
    dir: &Path,
    id: &str,
    now: u64,
) -> Result<Vec<(crate::FleetOperation, crate::Network)>> {
    let value = load(dir, id)?;
    if cancelled(dir, id)? {
        return Ok(Vec::new());
    }
    let mut records = vec![crate::fleet::local_operation_at(
        &dir.join("root"),
        &value.root.digest()?,
        now,
    )?];
    if let Some(c) = &value.coordinator {
        records.push(crate::fleet::local_operation_at(
            &dir.join("coordinator"),
            &c.digest()?,
            now,
        )?);
    }
    if let Some(plan) = retained_store_plan(dir, &value)? {
        records.push(crate::fleet::local_operation_at(
            &dir.join("store"),
            &plan.digest()?,
            now,
        )?);
    }
    for (index, _) in value.children() {
        if let Some(plan) = retained_child_plan(dir, &value, index)? {
            let path = dir.join(record::child_leaf(index));
            records.push(crate::fleet::local_operation_at(
                &path,
                &plan.digest()?,
                now,
            )?);
        }
    }
    for (record, _) in &mut records {
        record.operation = id.into();
    }
    Ok(records)
}

pub(crate) fn cancelled(dir: &Path, id: &str) -> Result<bool> {
    cancellation::read(dir, id).map(|record| record.is_some())
}

pub(crate) fn artifact_inventory(
    dir: &Path,
    id: &str,
    selection: &SelectedFleet,
) -> Result<Vec<crate::FleetArtifact>> {
    let value = load_header(dir, id)?;
    if !crate::publication::list::selected(&value.root, selection) || cancelled(dir, id)? {
        return Ok(Vec::new());
    }
    verify_artifacts(dir, id, &value)?;
    releases::inventory(dir, id, &value)
}

pub(crate) fn quiesce_publications(dir: &Path, id: &str, selected: &Plan) -> Result<()> {
    let fleet = load_header(dir, id)?;
    let binding = selected.publication().ok_or_else(invalid)?;
    if fleet.root.network != selected.network
        || !fleet
            .children()
            .any(|(_, child)| child.release.release == binding.release)
    {
        return Ok(());
    }
    verify_artifacts(dir, id, &fleet)?;
    releases::quiesce(dir, &fleet, selected)
}

const STORE_CYCLES: u64 = 1_000_000_000_000;

// Reconstruct materialized steps from the approved fleet and its verified receipts.
fn retained_child_plan(dir: &Path, value: &FleetPlan, index: ChildId) -> Result<Option<Plan>> {
    if !dir
        .join(record::child_leaf(index))
        .join("plan.json")
        .try_exists()
        .map_err(supplier)?
    {
        return Ok(None);
    }
    let root = root_receipt(dir, value)?.ok_or_else(invalid)?;
    let store = store_receipt(dir, value)?.ok_or_else(invalid)?;
    value.child_plan(&root, &store, index, Some(dir)).map(Some)
}

fn retained_store_plan(dir: &Path, value: &FleetPlan) -> Result<Option<Plan>> {
    if !dir.join("store/plan.json").try_exists().map_err(supplier)? {
        return Ok(None);
    }
    value
        .store_plan(&root_receipt(dir, value)?.ok_or_else(invalid)?)
        .map(Some)
}

pub(crate) fn store_receipt(dir: &Path, value: &FleetPlan) -> Result<Option<Receipt>> {
    let Some(expected) = retained_store_plan(dir, value)? else {
        return Ok(None);
    };
    let path = dir.join("store");
    let (plan, bytes) = plan::load(&path, &expected.digest()?)?;
    operation::retained_receipt(&path, &plan, &bytes)
}
