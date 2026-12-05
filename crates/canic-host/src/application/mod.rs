//! App-owned command codecs; Canic owns direct ingress custody, never application permission.

#[cfg(test)]
mod tests;

pub mod codec;

use crate::{
    Artifact, Error, Plan, PlanAction, Result, SelectedFleet, artifact, plan, signed, store,
    supplier,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

/// Transport request ceiling, independent of the application's codec budget.
pub const MAX_REQUEST_BYTES: usize = 65_536;

/// A codec's exact update request. Caller identity cannot be supplied here.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Actual IC update method.
    pub method: String,
    /// Complete encoded application payload.
    pub arguments: Vec<u8>,
}

/// Exact direct call authority, with request identity in the plan's artifact field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// Selected application principal; never a Root proxy.
    pub canister: String,
    /// Exact update method.
    pub method: String,
    /// Caller-selected intent for this journal, network, signer and target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// App-owned command and arguments, for review only; never re-encoded on resume.
    pub command: Vec<String>,
}

/// Original replicated reply; app-level errors remain replies, not retry permission.
#[derive(Debug, Serialize)]
pub struct Reply {
    /// Approval digest used by status/apply/reconcile.
    pub operation: String,
    /// Uninterpreted application response, retained before invoking its decoder.
    pub bytes: Vec<u8>,
}

pub(crate) fn validate(plan: &Plan, value: &Approval) -> Result<()> {
    let id = crate::network::principal(&value.canister)?;
    if let Some(key) = &value.idempotency_key
        && (key.trim().is_empty() || key.len() > 128 || key.chars().any(char::is_control))
    {
        return Err(Error::Invalid(
            "idempotency key must be 1 to 128 bytes with visible text and no control characters"
                .into(),
        ));
    }
    if crate::network::principal(&plan.signer)?.to_text() != plan.signer
        || id.to_text() != value.canister
        || id.as_slice().is_empty()
        || id == ic_platform_types::Principal::anonymous()
        || value.method.is_empty()
        || value.method.len() > 128
        || !value
            .method
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || value.command.is_empty()
        || value.command.len() > 32
        || value
            .command
            .iter()
            .any(|s| s.len() > 1024 || s.contains('\0'))
        || plan.artifact.bytes > MAX_REQUEST_BYTES
        || crate::decode_hash(&plan.artifact.sha256).is_err()
        || plan.artifact.sha256 != plan.artifact.sha256.to_ascii_lowercase()
    {
        return Err(Error::Invalid(
            "invalid or unbounded application call".into(),
        ));
    }
    Ok(())
}

/// Resolve a declared slot or completed deployment, without inferring caller authority.
/// # Errors
/// Refuses missing, conflicting or malformed deployment evidence.
pub fn target(root: &Path, fleet: &SelectedFleet, slot: &str) -> Result<String> {
    let definition = fleet
        .config
        .canisters
        .get(slot)
        .ok_or_else(|| Error::Invalid(format!("unknown canister {slot}")))?;
    let inventory = crate::fleet::inventory(root, true, crate::now()?)?;
    if !inventory.issues.is_empty() {
        return Err(Error::Invalid(
            "application target inventory contains invalid evidence".into(),
        ));
    }
    let mut ids: BTreeSet<_> = definition.id.iter().cloned().collect();
    for (record, network) in inventory.records {
        if network == fleet.config.network
            && record.receipt_retained
            && record
                .deployment
                .as_ref()
                .is_some_and(|d| d.app == fleet.app && d.fleet == fleet.fleet && d.canister == slot)
            && let Some(id) = record.canister
        {
            ids.insert(id);
        }
    }
    if ids.len() != 1 {
        return Err(Error::Invalid(
            "application call needs one bound or completed canister identity".into(),
        ));
    }
    ids.pop_first()
        .ok_or_else(|| Error::Invalid("missing application identity".into()))
}

/// Retain one exact request under the existing operation journal.
/// No network effect occurs here. An unresolved call by this caller to this target blocks a new one.
/// # Errors
/// Refuses ambiguous targets, oversized requests or retained uncertainty, including after expiry.
pub fn prepare(
    root: &Path,
    fleet: &SelectedFleet,
    slot: &str,
    caller: String,
    command: Vec<String>,
    request: Request,
) -> Result<(String, Plan)> {
    prepare_with_key(root, fleet, slot, caller, command, request, None)
}

/// Prepare a direct call, optionally binding a caller-selected key to its exact method and bytes.
/// A matching retry returns the original approval for the same network, signer and canister.
/// # Errors
/// Refuses an invalid key, a conflicting request, or any error from ordinary call preparation.
pub fn prepare_with_key(
    root: &Path,
    fleet: &SelectedFleet,
    slot: &str,
    caller: String,
    command: Vec<String>,
    request: Request,
    idempotency_key: Option<String>,
) -> Result<(String, Plan)> {
    let canister = target(root, fleet, slot)?;
    let (plan, arguments) = call_plan(
        fleet,
        slot,
        canister,
        caller,
        command,
        request,
        idempotency_key,
    )?;
    retain_call(root, plan, &arguments, false)
}

#[cfg(test)]
fn prepare_startup(
    root: &Path,
    fleet: &SelectedFleet,
    slot: &str,
    controller: &str,
    component: &str,
    request: Request,
) -> Result<String> {
    let canister = fleet
        .config
        .canisters
        .get(slot)
        .and_then(|s| s.id.clone())
        .ok_or_else(|| Error::Invalid(format!("missing installed identity for {slot}")))?;
    let command = vec![
        "fleet-start".into(),
        request.method.clone(),
        component.into(),
    ];
    let (plan, arguments) = call_plan(
        fleet,
        slot,
        canister,
        controller.to_owned(),
        command,
        request,
        None,
    )?;
    retain_call(root, plan, &arguments, true).map(|(id, _)| id)
}

pub(crate) fn call_plan(
    fleet: &SelectedFleet,
    slot: &str,
    canister: String,
    caller: String,
    command: Vec<String>,
    request: Request,
    idempotency_key: Option<String>,
) -> Result<(Plan, Vec<u8>)> {
    let now = crate::now()?;
    let plan = Plan {
        version: crate::plan::APPROVAL_VERSION,
        network: fleet.config.network.clone(),
        signer: caller,
        artifact: Artifact {
            sha256: artifact::digest(&request.arguments),
            bytes: request.arguments.len(),
        },
        action: PlanAction::Call(Approval {
            idempotency_key,
            canister,
            method: request.method,
            command,
        }),
        created_at_ns: now,
        expires_at_ns: now + 600_000_000_000,
        deployment: Some(crate::DeploymentName {
            app: fleet.app.clone(),
            fleet: fleet.fleet.clone(),
            canister: slot.into(),
        }),
    };
    plan.validate()?;
    Ok((plan, request.arguments))
}

fn retain_call(root: &Path, plan: Plan, arguments: &[u8], startup: bool) -> Result<(String, Plan)> {
    retain_call_locked(&store::Store::open(root)?, plan, arguments, startup)
}

pub(crate) fn retain_call_locked(
    held: &store::Store,
    plan: Plan,
    arguments: &[u8],
    startup: bool,
) -> Result<(String, Plan)> {
    let root = &held.path;
    let (ids, issues) = crate::fleet::operation_ids(root, false)?;
    if !issues.is_empty() {
        return Err(Error::Invalid("invalid call journal inventory".into()));
    }
    let proposed = plan.application_call().expect("validated call plan");
    let mut original = None;
    let mut unresolved = None;
    for id in ids {
        let dir = held.operation(&id)?;
        if crate::fleet_plan::exists(&dir)? {
            continue;
        }
        let (old, bytes) = plan::load(&dir, &id)?;
        let Some(call) = old.application_call() else {
            continue;
        };
        if old.network != plan.network {
            continue;
        }
        let same_target = old.signer == plan.signer && call.canister == proposed.canister;
        let keyed_retry = same_target
            && proposed.idempotency_key.is_some()
            && call.idempotency_key == proposed.idempotency_key;
        let startup_retry = startup
            && call.idempotency_key.is_none()
            && old.deployment == plan.deployment
            && call.command == proposed.command;
        if keyed_retry || startup_retry {
            if original.is_some()
                || !same_target
                || call.method != proposed.method
                || bytes != arguments
            {
                return Err(Error::Blocked(format!(
                    "conflicting {} {id}; inspect fleet status",
                    if keyed_retry {
                        "idempotency key for application call"
                    } else {
                        "startup approval"
                    }
                )));
            }
            let completed = receipt(&dir, &old, &bytes)?.is_some();
            original = Some((id, old, completed));
        } else if same_target && receipt(&dir, &old, &bytes)?.is_none() {
            unresolved = Some(id);
        }
    }
    // A completed call is read-only even when a later call is pending.
    // Revisit it so startup can reach and observe the original pending operation.
    if let Some((id, old, completed)) = original
        && (completed || unresolved.is_none())
    {
        return Ok((id, old));
    }
    if let Some(id) = unresolved {
        return Err(Error::Blocked(format!(
            "application call {id} has no retained reply; observe that operation, never issue a replacement"
        )));
    }
    plan::publish_locked(held, plan, arguments)
}

fn call<'a>(plan: &'a Plan, bytes: &[u8]) -> Result<signed::Call<'a>> {
    let approval = plan
        .application_call()
        .ok_or_else(|| Error::Invalid("application call required".into()))?;
    let id = crate::network::principal(&approval.canister)?;
    Ok(signed::Call {
        canister: id,
        effective: id,
        method: &approval.method,
        args: bytes.to_vec(),
    })
}

pub(crate) fn receipt(dir: &Path, plan: &Plan, bytes: &[u8]) -> Result<Option<Reply>> {
    let path = dir.join("call");
    if !path.join("reply.bin").try_exists().map_err(supplier)? {
        return Ok(None);
    }
    signed::validate_retained(&path, plan, &call(plan, bytes)?)?;
    Ok(Some(Reply {
        operation: plan.digest()?,
        bytes: store::read(&path.join("reply.bin"), 2 * 1024 * 1024)?,
    }))
}

/// Recover the pinned key from the controller's completed call to this exact Root.
pub(crate) fn issuer_pin(
    journal: &Path,
    fleet: &SelectedFleet,
    slot: &str,
    root: &str,
    controller: &str,
) -> Result<[u8; 32]> {
    use crate::fleet_plan::role_key;
    let request = role_key::request()?;
    let (ids, issues) = crate::fleet::operation_ids(journal, true)?;
    if !issues.is_empty() {
        return Err(Error::Invalid("invalid role key journal".into()));
    }
    let mut keys = BTreeSet::new();
    for id in ids {
        let dir = journal.join(&id);
        if !dir.join("call/reply.bin").try_exists().map_err(supplier)? {
            continue;
        }
        let (plan, bytes) = plan::load(&dir, &id)?;
        if plan.network == fleet.config.network
            && plan.signer == controller
            && plan
                .deployment
                .as_ref()
                .is_some_and(|d| d.app == fleet.app && d.fleet == fleet.fleet && d.canister == slot)
            && plan
                .application_call()
                .is_some_and(|a| a.canister == root && a.method == role_key::METHOD)
            && bytes == request
            && let Some(reply) = receipt(&dir, &plan, &bytes)?
        {
            keys.insert(role_key::decode(&reply.bytes)?);
        }
    }
    if keys.len() != 1 {
        return Err(Error::Blocked(format!(
            "need one retained issuer key from {slot}; use fleet call --canister {slot} prepare-role-key"
        )));
    }
    Ok(keys.pop_first().expect("one key"))
}

pub(crate) async fn apply(
    dir: &Path,
    plan: &Plan,
    bytes: &[u8],
    identity: &str,
    icp: &Path,
    reconcile: bool,
) -> Result<crate::ApplyOutcome> {
    let path = dir.join("call");
    let call = signed::RetainedAttempt {
        plan,
        identity,
        icp,
        reconcile,
    }
    .execute(
        &path,
        "call has not been signed; apply its original approval first",
        "application has no retained reply",
        || receipt(dir, plan, bytes),
        async |_| call(plan, bytes),
    )
    .await?;
    Ok(crate::ApplyOutcome::Call { call })
}

pub(crate) fn status(dir: &Path, plan: &Plan, bytes: &[u8]) -> Result<crate::CanisterStatus> {
    Ok(crate::CanisterStatus::from_effects(
        plan.digest()?,
        plan,
        std::collections::BTreeMap::from([(
            "call".into(),
            crate::operation::attempt_state(&dir.join("call"))?,
        )]),
        crate::StatusDetail::Call {
            call: receipt(dir, plan, bytes)?,
        },
    ))
}
