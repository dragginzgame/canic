//! Operator-authorized adoption of existing surplus capacity.
use crate::{Error, Result, SelectedFleet, network, operation::DECODE, signed, store, supplier};
use canic::{
    method::Contract,
    sharding::standby::{Asset, ExportStandby, ImportStandby, TransferPhase},
};
use canic_management_protocol::stored::{AdoptStandby, StandbyImport};
use ic_platform::native::ReadClient;
use ic_platform_protocol::{management as mgmt, management_snapshots as snapshots};
use ic_platform_types::Principal;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

/// Outcome for one requested principal. Other candidates proceed after a refusal.
#[derive(serde::Serialize)]
pub struct AdoptionResult {
    /// Input principal.
    pub principal: String,
    /// Current custody or quarantine progress.
    pub state: Option<Asset>,
    /// Per-candidate failure.
    pub error: Option<String>,
}

struct Operator<'a> {
    identity: String,
    principal: String,
    icp: &'a Path,
}

struct Adoption<'a> {
    root: Principal,
    former: Option<Principal>,
    operator: Operator<'a>,
    source: Option<Operator<'a>>,
    fleet: &'a SelectedFleet,
    journal: &'a Path,
    client: ReadClient,
}

fn canister(value: &str) -> Result<Principal> {
    let id = network::principal(value)?;
    if id.to_text() != value || id.as_slice().last() != Some(&1) {
        return Err(Error::Invalid(format!(
            "expected a canonical canister principal, got {value}"
        )));
    }
    Ok(id)
}

/// Reserve, hand over and observe each exact principal under the selected fleet's Root.
/// # Errors
/// Refuses invalid fleet, signer or source bindings. Individual refusals are returned with their principals.
pub async fn adopt(
    fleet: &SelectedFleet,
    journal: &Path,
    principals: &[String],
    former: Option<&str>,
    identity: Option<&str>,
    source_identity: Option<&str>,
    icp: &Path,
) -> Result<Vec<AdoptionResult>> {
    let slot = fleet
        .config
        .canisters
        .iter()
        .find(|(_, s)| s.canister_type.as_deref() == Some("root") && s.parent.is_none())
        .ok_or_else(|| Error::Invalid("fleet requires one Root".into()))?
        .0;
    let root = canister(&crate::application::target(journal, fleet, slot)?)?;
    let select = |name: &str| -> Result<Operator<'_>> {
        Ok(Operator {
            identity: name.into(),
            principal: crate::signing_principal(name, icp)?,
            icp,
        })
    };
    let operator = if let Some(name) = identity {
        select(name)?
    } else {
        let (identity, principal) = signed::local_operator(icp)?;
        Operator {
            identity,
            principal,
            icp,
        }
    };
    let former = former.map(canister).transpose()?;
    if former == Some(root) {
        return Err(Error::Invalid(
            "previous Root must differ from destination Root".into(),
        ));
    }
    let run = Adoption {
        root,
        former,
        operator,
        source: source_identity.map(select).transpose()?,
        fleet,
        journal,
        client: fleet.config.network.client()?,
    };
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for value in principals {
        if !seen.insert(value) {
            continue;
        }
        let outcome = match canister(value) {
            Ok(id) => run.one(id).await,
            Err(e) => Err(e),
        };
        let (state, error) = match outcome {
            Ok(state) => (Some(state), None),
            Err(e) => (None, Some(e.to_string())),
        };
        rows.push(AdoptionResult {
            principal: value.clone(),
            state,
            error,
        });
    }
    Ok(rows)
}

impl Adoption<'_> {
    // New observations are permitted after a definite reply. Uncertainty always selects the
    // original signed bytes. Controller handover has a single, permanent attempt directory.
    async fn call(
        &self,
        dir: &Path,
        operator: &Operator<'_>,
        call: signed::Call<'_>,
        repeat: bool,
    ) -> Result<Vec<u8>> {
        let base = dir.join(call.method);
        let mut path = base.clone();
        if repeat {
            for ordinal in 0_u64.. {
                path = base.join(ordinal.to_string());
                if !path.join("reply.bin").try_exists().map_err(supplier)?
                    && !path.join("rejected.json").try_exists().map_err(supplier)?
                {
                    break;
                }
            }
        }
        signed::adoption_call(
            &path,
            &self.fleet.config.network,
            &operator.principal,
            &operator.identity,
            operator.icp,
            &call,
            &self.client,
        )
        .await
    }

    async fn root_call<M: Contract>(
        &self,
        dir: &Path,
        target: Principal,
        operator: &Operator<'_>,
        input: &M::Input,
    ) -> Result<M::Output> {
        let call = signed::Call {
            canister: target,
            effective: target,
            method: M::NAME,
            args: M::encode_request(input).map_err(supplier)?,
        };
        let bytes = self.call(dir, operator, call, true).await?;
        M::decode_reply(&bytes).map_err(supplier)
    }

    async fn managed(&self, dir: &Path, source: Principal, id: Principal) -> Result<TransferPhase> {
        let path = dir.join("export-deadline.json");
        let deadline = if path.try_exists().map_err(supplier)? {
            store::json(&path)?
        } else {
            let deadline = crate::now()? + 300_000_000_000;
            store::put_json(&path, &deadline)?;
            deadline
        };
        self.root_call::<ExportStandby>(
            dir,
            source,
            self.source.as_ref().unwrap_or(&self.operator),
            &(id, self.root, deadline),
        )
        .await?
        .map_err(supplier)
    }

    async fn management(
        &self,
        dir: &Path,
        id: Principal,
        method: &str,
        args: Vec<u8>,
        repeat: bool,
    ) -> Result<Vec<u8>> {
        self.call(
            dir,
            &self.operator,
            signed::Call {
                canister: Principal::management_canister(),
                effective: id,
                method,
                args,
            },
            repeat,
        )
        .await
    }

    fn floor(&self) -> std::num::NonZeroU64 {
        self.fleet
            .config
            .standby_pool
            .as_ref()
            .map_or(std::num::NonZeroU64::MIN, |p| p.minimum_import_cycles)
    }

    async fn check_empty(&self, dir: &Path, id: Principal) -> Result<()> {
        let args = mgmt::CanisterArgs { canister_id: id }
            .encode(256)
            .map_err(Error::Encode)?;
        let bytes = self
            .management(dir, id, "canister_status", args.clone(), true)
            .await?;
        let status = mgmt::decode_canister_status(&bytes, DECODE).map_err(Error::Decode)?;
        let resources = mgmt::decode_canister_resources(&bytes, DECODE).map_err(Error::Decode)?;
        check_candidate_resources(id, &resources, self.floor().get())?;
        if status.status != snapshots::Status::Running
            || status.module_hash.is_some()
            || status.settings.controllers != [network::principal(&self.operator.principal)?]
        {
            return Err(Error::Blocked(format!(
                "{id} must be empty, running, solely controlled by the operator"
            )));
        }
        let bytes = self
            .management(dir, id, "list_canister_snapshots", args, true)
            .await?;
        if !snapshots::decode_list_snapshots(&bytes, DECODE)
            .map_err(Error::Decode)?
            .is_empty()
        {
            return Err(Error::Blocked(format!("{id} holds snapshots")));
        }
        Ok(())
    }

    async fn one(&self, id: Principal) -> Result<Asset> {
        if id == self.root
            || Some(id) == self.former
            || self
                .fleet
                .config
                .canisters
                .values()
                .any(|s| s.id.as_deref() == Some(&id.to_text()))
        {
            return Err(Error::Invalid(
                "candidate conflicts with a fleet canister or former Root".into(),
            ));
        }
        let _lock = store::Store::open(self.journal)?;
        let dir: PathBuf = self
            .journal
            .join("adoptions")
            .join(self.fleet.config.network.binding_id()?)
            .join(self.root.to_text())
            .join(id.to_text());
        crate::output_publication::prepare(&dir, 0o700)?;
        let (expiry, time) = network::context()?;
        let info = network::bounded(self.client.read_canister(id, expiry, time, 10)).await?;
        if info.subnet() != network::subnet(&self.client, &self.root.to_text()).await? {
            return Err(Error::Blocked(format!("{id} is on another subnet")));
        }
        if let Some(source) = self.former
            && info.controllers() != [source]
            && info.controllers() != [self.root]
        {
            return Err(Error::Blocked(format!(
                "{id} must be controlled by the named source or destination Root"
            )));
        }
        let operator_handoff = self.former.is_none() && info.controllers() != [self.root];
        if operator_handoff {
            if info.controllers() != [network::principal(&self.operator.principal)?] {
                return Err(Error::Blocked(format!(
                    "{id} requires its sole controller or --previous-root"
                )));
            }
            self.check_empty(&dir, id).await?;
        }
        let request = StandbyImport {
            already_held: info.controllers() == [self.root],
            max_children: self
                .fleet
                .config
                .policy
                .subnet_child_limit
                .unwrap_or(canic_management_protocol::stored::DEFAULT_SUBNET_CHILD_LIMIT),
            minimum_cycles: self.floor(),
            principal: id.to_text(),
            previous_root: self.former.map(|p| p.to_text()),
        };
        let state = self
            .root_call::<AdoptStandby>(&dir, self.root, &self.operator, &request)
            .await?
            .map_err(supplier)?;
        if let Some(source) = self.former {
            self.managed(&dir, source, id).await?;
        } else if operator_handoff {
            if state != Asset::AwaitingHandoff(id) {
                return Err(Error::Blocked(
                    "candidate already has retained custody; controller handover refused".into(),
                ));
            }
            let args = mgmt::UpdateSettingsArgs {
                canister_id: id,
                settings: mgmt::CanisterSettings {
                    controllers: Some(vec![self.root]),
                    ..Default::default()
                },
                sender_canister_version: None,
            }
            .encode(4096)
            .map_err(Error::Encode)?;
            let reply = self
                .management(&dir, id, "update_settings", args, false)
                .await?;
            mgmt::decode_empty_response(&reply, DECODE).map_err(Error::Decode)?;
        }
        let state = self
            .root_call::<ImportStandby>(&dir, self.root, &self.operator, &id)
            .await?
            .map_err(supplier)?;
        if let Some(source) = self.former {
            self.managed(&dir, source, id).await?;
        }
        Ok(state)
    }
}

fn check_candidate_resources(
    id: Principal,
    resources: &mgmt::CanisterResources,
    floor: u64,
) -> Result<()> {
    if resources.memory_metrics.snapshots_size != 0_u64.into() {
        return Err(Error::Blocked(format!("{id} holds snapshot memory")));
    }
    if resources.cycles < floor.into() {
        return Err(Error::Blocked(format!(
            "{id} must be funded with at least {floor} cycles"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn funded_candidate_must_also_have_empty_snapshot_memory() {
        let id = Principal::from_slice(&[1, 1]);
        let mut resources = mgmt::CanisterResources {
            memory_metrics: mgmt::SnapshotMemory {
                snapshots_size: 0_u64.into(),
            },
            cycles: 100_u64.into(),
        };
        check_candidate_resources(id, &resources, 100).unwrap();
        resources.memory_metrics.snapshots_size = 1_u64.into();
        assert!(
            check_candidate_resources(id, &resources, 100)
                .unwrap_err()
                .to_string()
                .contains("snapshot memory")
        );
    }
}
