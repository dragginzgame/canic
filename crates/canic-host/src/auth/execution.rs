use super::{AuthReceipt, wire};
use crate::{Error, Plan, Result, operation, signed, store, supplier};
use canic::method::Contract;
use std::path::Path;

fn call(plan: &Plan) -> Result<signed::Call<'static>> {
    let approval = plan
        .auth()
        .ok_or_else(|| Error::Invalid("Auth plan required".into()))?;
    let root = crate::network::principal(&approval.root.canister)?;
    let change = if approval.revoke {
        wire::AccessChange::Revoke(approval.grant.clone())
    } else {
        wire::AccessChange::Grant(approval.grant.clone())
    };
    Ok(signed::Call {
        canister: root,
        effective: root,
        method: wire::ChangeAuthAccess::NAME,
        args: wire::ChangeAuthAccess::encode_request(&change).map_err(supplier)?,
    })
}

pub(super) fn receipt(dir: &Path, plan: &Plan) -> Result<Option<AuthReceipt>> {
    let path = dir.join("auth");
    if !path.join("reply.bin").try_exists().map_err(supplier)? {
        return Ok(None);
    }
    signed::validate_retained(&path, plan, &call(plan)?)?;
    let approval = plan.auth().expect("Auth caller");
    let reply = wire::ChangeAuthAccess::decode_reply(&store::read(
        &path.join("reply.bin"),
        wire::ChangeAuthAccess::REPLY.bytes,
    )?)
    .map_err(supplier)?;
    reply
        .map_err(|e| Error::Blocked(format!("Auth returned {e:?}; original response retained")))?;
    Ok(Some(AuthReceipt {
        operation: plan.digest()?,
        revoked: approval.revoke,
    }))
}

pub(crate) async fn apply(
    dir: &Path,
    plan: &Plan,
    identity: &str,
    icp: &Path,
    reconcile: bool,
) -> Result<crate::ApplyOutcome> {
    let path = dir.join("auth");
    let auth = signed::RetainedAttempt {
        plan,
        identity,
        icp,
        reconcile,
    }
    .execute(
        &path,
        "Auth reconciliation needs the original signed attempt; use apply first",
        "Auth has no retained response",
        || receipt(dir, plan),
        async |client| {
            let approval = plan.auth().expect("Auth caller");
            for (target, controller) in [
                (&approval.root, plan.controller.as_str()),
                (
                    &approval.receiver,
                    approval.expected_receiver_controller(&plan.controller),
                ),
            ] {
                let id = crate::network::principal(&target.canister)?;
                operation::controllers(client, id, controller).await?;
                if operation::module(client, id).await? != target.module {
                    return Err(Error::Blocked(
                        "Auth installed code differs from approval".into(),
                    ));
                }
            }
            call(plan)
        },
    )
    .await?;
    Ok(crate::ApplyOutcome::Auth { auth })
}

pub(crate) fn status(dir: &Path, plan: &Plan) -> Result<crate::CanisterStatus> {
    Ok(crate::CanisterStatus {
        operation: plan.digest()?,
        plan: plan.clone(),
        effects: std::collections::BTreeMap::from([(
            "auth".into(),
            operation::attempt_state(&dir.join("auth"))?.into(),
        )]),
        receipt: None,
        management: None,
        detail: crate::StatusDetail::Auth {
            auth: receipt(dir, plan)?,
        },
    })
}
