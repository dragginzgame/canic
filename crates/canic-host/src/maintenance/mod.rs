//! Root maintenance checks around the existing direct installation owner.

#[cfg(test)]
pub(crate) mod tests;

mod stored;

use crate::{Error, Plan, Result, network::principal, operation, signed, store, supplier};
use canic_management_protocol::{Phase, application, upgrade};
use ic_platform::native::ReadClient;
use std::path::Path;

/// Stop/drain or restart the approved upgrade target through the existing signer.
/// Successful stop plus retained management status precedes installation. Lost
/// responses retain the original signed attempt; expiry never creates a new one.
pub(crate) async fn runtime(
    dir: &Path,
    plan: &Plan,
    start: bool,
    identity: &str,
    icp: &Path,
    client: &ReadClient,
) -> Result<()> {
    use ic_platform_protocol::{candid::Limits, management as mgmt, management_snapshots::Status};
    let target = principal(plan.target().map(String::as_str).ok_or_else(invalid)?)?;
    let args = mgmt::CanisterArgs {
        canister_id: ic_platform_types::Principal::from_slice(target.as_slice()),
    }
    .encode(1024)
    .map_err(Error::Encode)?;
    let (step, method) = if start {
        ("start", "start_canister")
    } else {
        ("stop", "stop_canister")
    };
    let call = signed::Call {
        canister: ic_platform_types::Principal::management_canister(),
        effective: target,
        method,
        args,
    };
    let reply = signed::execute(&dir.join(step), plan, &call, identity, icp, client).await?;
    let limits = Limits {
        bytes: 65_536,
        header: 4096,
        types: 256,
        work: 100_000,
        allocation: 262_144,
        vector: 65_536,
        skipping: 100_000,
    };
    mgmt::decode_empty_response(&reply, limits).map_err(Error::Decode)?;
    if !start {
        let status_call = signed::Call {
            method: "canister_status",
            ..call
        };
        let reply = signed::execute(
            &dir.join("stopped"),
            plan,
            &status_call,
            identity,
            icp,
            client,
        )
        .await?;
        let status = mgmt::decode_canister_status(&reply, limits).map_err(Error::Decode)?;
        if status.status != Status::Stopped
            || status.settings.controllers != [plan.signer.parse().map_err(supplier)?]
        {
            return Err(Error::Blocked(
                "upgrade target is not stopped under the approved controller".into(),
            ));
        }
    }
    Ok(())
}

// The retained pre-0.204 Root has exactly one non-resettable upgrade slot and
// controller-only replicated unit observations. See the pinned qualification fixture.
pub(crate) const SINGLE_UPGRADE_ROOT: &str =
    "e4a4127abd525f59378503dcdb98fcb13f8eb9895673d4d8a4dea41d85e24296";

/// Frozen one-child Roots that predate the explicit slot protocol.
pub(crate) fn implicit_child_root(module: &str) -> bool {
    matches!(
        module,
        SINGLE_UPGRADE_ROOT | "3de14eb8422bb99c57f9c63870523460fb9d7b3d4c5f0ef5f7a75cc0c1333c3a"
    )
}

pub(crate) const BEFORE: &str = "custody-before";
pub(crate) const AFTER: &str = "custody-after";

#[cfg(test)]
fn observation_args(plan: &Plan, method: &str) -> Result<Vec<u8>> {
    validate(plan)?;
    if method != "observe_root_custody" {
        return Err(invalid());
    }
    canic::method::encode_frame(
        &(),
        canic::method::Frame {
            method: application::CUSTODY,
            direction: ic_wire::Direction::Request,
        },
        application::LIMITS,
    )
    .map_err(supplier)
}

pub(crate) fn validate(plan: &Plan) -> Result<()> {
    let crate::PlanAction::MaintainRoot {
        target,
        children: expected,
        ..
    } = &plan.action
    else {
        return Err(invalid());
    };
    if expected.is_empty()
        || plan
            .previous_module()
            .is_some_and(|module| implicit_child_root(module))
        || expected
            .iter()
            .map(|c| &c.creation.worker)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != expected.len()
    {
        return Err(invalid());
    }
    for expected in expected {
        let creation = expected.creation.approval.as_ref().ok_or_else(invalid)?;
        if target.canister != creation.manager
            || target.module == plan.artifact.sha256
            || expected.creation.phase != Phase::Ready
            || expected.creation.failure.is_some()
            || expected.creation.worker.is_none()
            || expected.creation.stable_pages != 0
            || expected.upgrades.iter().any(|s| {
                s.phase != upgrade::Phase::Ready
                    || s.failure.is_some()
                    || s.approval.as_ref().is_none_or(|a| {
                        a.manager != creation.manager
                            || Some(&a.child) != expected.creation.worker.as_ref()
                    })
            })
        {
            return Err(invalid());
        }
    }
    stored::validate(plan)?;
    Ok(())
}

fn invalid() -> Error {
    Error::Invalid(
        "Root maintenance requires a complete child journal and exact Root target".into(),
    )
}

pub(crate) fn retained(dir: &Path, plan: &Plan) -> Result<bool> {
    if plan.maintenance().is_none() {
        return Ok(true);
    }
    Ok(retained_at(dir, plan, false)? && retained_at(dir, plan, true)?)
}

fn retained_at(dir: &Path, plan: &Plan, after: bool) -> Result<bool> {
    let step = if after { AFTER } else { BEFORE };
    let base = dir.join(step);
    let expected = stored::expected(plan)?;
    let mut revision = None;
    for (i, key) in expected.keys().enumerate() {
        let path = page_path(&base, i).join("reply.bin");
        if !path.try_exists().map_err(supplier)? {
            return Ok(false);
        }
        let bytes = store::read(&path, application::LIMITS.bytes)?;
        check_page(&expected, key, &bytes, &mut revision)?;
        if after && i == 0 {
            verify_enrollment(dir, &bytes)?;
        }
    }
    Ok(true)
}

fn page_path(base: &Path, i: usize) -> std::path::PathBuf {
    if i == 0 {
        base.to_owned()
    } else {
        base.join(format!("page-{i}"))
    }
}

fn decode_page(bytes: &[u8]) -> Result<application::CustodyPage> {
    canic::method::decode_frame(
        bytes,
        canic::method::Frame {
            method: application::CUSTODY_PAGE,
            direction: ic_wire::Direction::Response,
        },
        application::LIMITS,
    )
    .map_err(supplier)
}

fn verify_enrollment(dir: &Path, after: &[u8]) -> Result<()> {
    let before = store::read(
        &dir.join(BEFORE).join("reply.bin"),
        application::LIMITS.bytes,
    )?;
    let before = decode_page(&before)?;
    let after = decode_page(after)?;
    if before.item != after.item {
        return Err(Error::Blocked(
            "Root inventory or permanent Coordinator binding changed during maintenance".into(),
        ));
    }
    if before.enrollment != after.enrollment {
        return Err(Error::Blocked(
            "Root enrollment history changed during maintenance".into(),
        ));
    }
    Ok(())
}

fn check_page(
    expected: &application::Custody,
    key: application::CustodyKey,
    bytes: &[u8],
    revision: &mut Option<(u64, u64)>,
) -> Result<()> {
    let page = decode_page(bytes)?;
    let item = match page.item {
        Some(application::CustodyItem::CoordinatedInventory {
            children,
            store_attempts,
            binding,
        }) if binding.valid() => Some(application::CustodyItem::Inventory {
            children,
            store_attempts,
        }),
        other => other,
    };
    if page.key != key || revision.is_some_and(|r| r != page.revision) || item != expected.item(key)
    {
        return Err(Error::Blocked(
            "Root custody page changed or differs from the approved history".into(),
        ));
    }
    *revision = Some(page.revision);
    Ok(())
}
#[cfg(test)]
fn matches_plan(plan: &Plan, method: &str, bytes: &[u8]) -> Result<bool> {
    if method != "observe_root_custody" {
        return Err(invalid());
    }
    let actual = crate::root_custody::decode(application::CUSTODY, bytes)?;
    Ok(actual == stored::expected(plan)?)
}

pub(crate) fn require_before(dir: &Path, plan: &Plan) -> Result<()> {
    if plan.maintenance().is_some() && !retained_at(dir, plan, false)? {
        return Err(Error::Blocked(
            "maintenance install lacks its retained preflight custody; preserve this operation"
                .into(),
        ));
    }
    if plan.maintenance().is_some() {
        let before = store::read(
            &dir.join(BEFORE).join("reply.bin"),
            application::LIMITS.bytes,
        )?;
        if decode_page(&before)?.enrollment.is_none()
            && crate::auth::has_grants(dir.parent().ok_or_else(invalid)?, plan)?
        {
            return Err(Error::Blocked(
                "Root custody omits approved enrollment history".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) async fn observe(
    dir: &Path,
    plan: &Plan,
    after: bool,
    identity: &str,
    icp: &Path,
    client: &ReadClient,
) -> Result<()> {
    let Some(expected) = plan.maintenance() else {
        return Ok(());
    };
    let target = principal(plan.target().map(String::as_str).ok_or_else(invalid)?)?;
    operation::controllers(client, target, &plan.signer).await?;
    let hash = if after {
        &plan.artifact.sha256
    } else {
        plan.previous_module().ok_or_else(invalid)?
    };
    if operation::module(client, target).await? != *hash {
        return Err(Error::Blocked(
            "Root maintenance code binding changed".into(),
        ));
    }
    let store = plan.maintenance_store().ok_or_else(invalid)?;
    crate::managed::stored::verify_store(client, &target.to_text(), &store.store).await?;
    let step = if after { AFTER } else { BEFORE };
    let full = stored::expected(plan)?;
    let mut revision = None;
    for (i, key) in full.keys().enumerate() {
        let bytes = signed::custody_page(
            &page_path(&dir.join(step), i),
            plan,
            key,
            identity,
            icp,
            client,
        )
        .await?;
        check_page(&full, key, &bytes, &mut revision)?;
        if after && i == 0 {
            verify_enrollment(dir, &bytes)?;
        }
    }
    for expected in expected {
        // The child's live identity, code and controller also remain fixed by this window.
        let child = principal(expected.creation.worker.as_deref().ok_or_else(invalid)?)?;
        operation::controllers(client, child, &target.to_text()).await?;
        let module = expected
            .upgrades
            .last()
            .and_then(|s| s.approval.as_ref())
            .map(|a| a.module_hash)
            .unwrap_or(
                expected
                    .creation
                    .approval
                    .as_ref()
                    .ok_or_else(invalid)?
                    .module_hash,
            );
        if operation::module(client, child).await? != crate::hex(&module) {
            return Err(Error::Blocked(
                "child code changed during Root maintenance".into(),
            ));
        }
    }
    Ok(())
}
