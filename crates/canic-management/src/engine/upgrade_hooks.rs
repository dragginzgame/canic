//! Managed child upgrade hooks around the existing upgrade journal.
use super::{Artifact, STATE, application, upgrade};
use canic::lifecycle::upgrade::{self as hook, Admission, Progress, Request};
use canic_management_protocol::{
    Failure,
    application::{Maintenance, MaintenancePhase as Phase},
    children::ChildId,
    upgrade::Approval,
};
use ic_platform_protocol::management_snapshots::Status as RuntimeStatus;
use ic_platform_runtime::{
    call::{Call, Wait},
    system as api,
};
use ic_platform_types::Principal;

fn state(slot: ChildId) -> Option<Maintenance> {
    application::with_lifecycle(slot, |l| l.upgrades.last().cloned()).flatten()
}

fn mutate(slot: ChildId, f: impl FnOnce(&mut Maintenance)) {
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("open engine");
        let mut artifact = state.artifact.rows()[&slot].clone();
        let Artifact::Application(_, lifecycle) = &mut artifact else {
            panic!("application custody")
        };
        f(lifecycle.upgrades.last_mut().expect("admitted maintenance"));
        state.artifact.set(slot, artifact).expect("child artifact");
    });
}

pub(super) fn stopped(slot: ChildId) -> bool {
    state(slot).is_some_and(|s| s.phase == Phase::Stopped)
}

pub(super) fn draining(slot: ChildId) -> bool {
    state(slot).is_some_and(|s| s.phase == Phase::Draining)
}

pub(super) fn waiting(slot: ChildId) -> bool {
    state(slot).is_some_and(|s| {
        matches!(
            s.phase,
            Phase::DrainIssued | Phase::StopIssued | Phase::StartIssued | Phase::ActivateIssued
        )
    })
}

async fn call(a: &Approval, method: &str, args: Vec<u8>) -> Result<Vec<u8>, Failure> {
    Call::new(
        Principal::from_text(&a.child).expect("retained child"),
        method,
        Wait::Bounded { seconds: 5 },
    )
    .owned_args(args)
    .execute()
    .await
    .map_err(super::failure)
    .and_then(super::response)
}

#[derive(Clone, Copy)]
enum Hook {
    Prepare,
    Finish,
}

impl Hook {
    fn endpoint(self) -> (&'static str, u64) {
        match self {
            Self::Prepare => ("canic_prepare_upgrade", hook::PREPARE),
            Self::Finish => ("canic_finish_upgrade", hook::FINISH),
        }
    }

    fn frame(self, request: &Request) -> Vec<u8> {
        canic::method::encode_frame(
            request,
            canic::method::Frame {
                method: self.endpoint().1,
                direction: ic_wire::Direction::Request,
            },
            hook::LIMITS,
        )
        .expect("bounded upgrade hook request")
    }
}

async fn hook_call(a: &Approval, hook: Hook, bytes: Vec<u8>) -> Result<Progress, Failure> {
    let (name, method) = hook.endpoint();
    let reply = call(a, name, bytes).await?;
    canic::method::decode_frame::<Option<Progress>>(
        &reply,
        canic::method::Frame {
            method,
            direction: ic_wire::Direction::Response,
        },
        hook::LIMITS,
    )
    .map_err(|_| Failure::InvalidReply)?
    .ok_or(Failure::Mismatch)
}

async fn inspect(a: &Approval, hook: Hook) -> Result<Progress, Failure> {
    hook_call(a, hook, hook.frame(&Request::Observe)).await
}

fn issue(slot: ChildId, phase: Phase, index: usize, bytes: &[u8]) {
    mutate(slot, |s| {
        assert!(s.requests[index].is_none(), "one maintenance dispatch");
        s.requests[index] = Some(canic_management_protocol::digest(bytes));
        s.phase = phase;
    });
}

async fn command(slot: ChildId, a: &Approval, hook: Hook) -> Result<(), Failure> {
    let s = state(slot).expect("maintenance");
    let (request, phase, index, fault) = match hook {
        Hook::Prepare => (Request::Prepare(s.attempt), Phase::DrainIssued, 0, 20),
        Hook::Finish => (
            Request::Finish {
                attempt: s.attempt,
                evidence: s.before.ok_or(Failure::Mismatch)?,
            },
            Phase::ActivateIssued,
            3,
            23,
        ),
    };
    let bytes = hook.frame(&request);
    issue(slot, phase, index, &bytes);
    let progress = hook_call(a, hook, bytes).await?;
    super::fault(slot, fault);
    if progress.attempt != s.attempt {
        return Err(Failure::Mismatch);
    }
    observe(slot, a).await
}

async fn runtime(slot: ChildId, a: &Approval, start: bool) -> Result<(), Failure> {
    upgrade::dispatch_runtime_transition(slot, a, start, if start { 22 } else { 21 }, |bytes| {
        issue(
            slot,
            if start {
                Phase::StartIssued
            } else {
                Phase::StopIssued
            },
            if start { 2 } else { 1 },
            bytes,
        );
    })
    .await?;
    observe(slot, a).await
}

/// Advance only unissued preparation. Each successful boundary commits before the next timer.
pub(super) async fn prepare(slot: ChildId, a: &Approval) -> Result<bool, Failure> {
    let s = state(slot).expect("maintenance");
    match s.phase {
        Phase::Scheduled => {
            let runtime = upgrade::inspect(a).await?;
            if runtime.module_hash.as_deref() != Some(&a.previous_module)
                || runtime.status != RuntimeStatus::Running
            {
                return Err(Failure::Mismatch);
            }
            let view = inspect(a, Hook::Prepare).await?;
            if view.admission != Admission::Active || view.attempt.checked_add(1) != Some(s.attempt)
            {
                return Err(Failure::Mismatch);
            }
            if api::time() > a.expires_at_ns {
                return Err(Failure::Mismatch);
            }
            command(slot, a, Hook::Prepare).await?;
        }
        Phase::Draining => observe(slot, a).await?,
        Phase::Drained => {
            if api::time() > a.expires_at_ns {
                return Err(Failure::Mismatch);
            }
            runtime(slot, a, false).await?;
        }
        Phase::Stopped => return Ok(true),
        _ => return Err(Failure::Uncertain),
    }
    Ok(false)
}

// Pending acknowledges this attempt, but only prepared custody authorizes stop.
fn prepared(
    attempt: u64,
    view: Progress,
) -> Result<Option<canic_management_protocol::application::Arguments>, Failure> {
    if view.attempt != attempt {
        return Err(Failure::Mismatch);
    }
    match view.admission {
        Admission::Pending => Ok(None),
        Admission::Prepared => Ok(Some(view.evidence)),
        Admission::Active => Err(Failure::Mismatch),
    }
}

/// Reconstruct evidence only. No effect is authorized by missing/failed observations.
pub(super) async fn observe(slot: ChildId, a: &Approval) -> Result<(), Failure> {
    let s = state(slot).expect("maintenance");
    match s.phase {
        Phase::DrainIssued | Phase::Draining => {
            let view = inspect(a, Hook::Prepare).await?;
            match prepared(s.attempt, view)? {
                None if s.phase != Phase::Draining => mutate(slot, |s| s.phase = Phase::Draining),
                None => (),
                Some(evidence) => mutate(slot, |s| {
                    s.before = Some(evidence);
                    s.phase = Phase::Drained;
                }),
            }
        }
        Phase::StopIssued | Phase::StartIssued => {
            let value = upgrade::inspect(a).await?;
            let start = s.phase == Phase::StartIssued;
            let hash = if start {
                &a.module_hash
            } else {
                &a.previous_module
            };
            if value.module_hash.as_deref() != Some(hash.as_slice())
                || value.status
                    != if start {
                        RuntimeStatus::Running
                    } else {
                        RuntimeStatus::Stopped
                    }
            {
                return Err(Failure::Mismatch);
            }
            mutate(slot, |s| {
                s.phase = if start {
                    Phase::Started
                } else {
                    Phase::Stopped
                }
            });
        }
        Phase::ActivateIssued => {
            let view = inspect(a, Hook::Finish).await?;
            if view.attempt != s.attempt || view.admission != Admission::Active {
                return Err(Failure::Mismatch);
            }
            if s.before.as_ref() != Some(&view.evidence) {
                return Err(Failure::Mismatch);
            }
            mutate(slot, |s| s.phase = Phase::Active);
        }
        _ => {}
    }
    Ok(())
}

/// Start and inspect after the existing owner has verified the installed code/version.
pub(super) async fn resume(slot: ChildId, a: &Approval) -> Result<bool, Failure> {
    match state(slot).expect("maintenance").phase {
        Phase::Stopped => runtime(slot, a, true).await?,
        Phase::Started => {
            let view = inspect(a, Hook::Finish).await?;
            let s = state(slot).expect("maintenance");
            if view.admission != Admission::Prepared
                || view.attempt != s.attempt
                || s.before.as_ref() != Some(&view.evidence)
            {
                return Err(Failure::Mismatch);
            }
            mutate(slot, |s| {
                s.after = Some(view.evidence);
                s.phase = Phase::Inspected;
            });
        }
        Phase::Inspected => {
            let s = state(slot).expect("maintenance");
            if crate::backup::target_occupied(&a.child) {
                return Err(Failure::Uncertain);
            }
            if api::time() > a.expires_at_ns
                || upgrade::status(slot).phase
                    != canic_management_protocol::upgrade::Phase::Verified
            {
                return Err(Failure::Mismatch);
            }
            let view = inspect(a, Hook::Finish).await?;
            if view.attempt != s.attempt
                || view.admission != Admission::Prepared
                || s.after.as_ref() != Some(&view.evidence)
            {
                return Err(Failure::Mismatch);
            }
            if api::time() > a.expires_at_ns {
                return Err(Failure::Mismatch);
            }
            command(slot, a, Hook::Finish).await?;
        }
        Phase::Active => return Ok(true),
        _ => {}
    }
    Ok(false)
}

/// Reopen the restarted previous module under separately approved hook authority.
/// # Errors
/// Refuses a different restart, child state, attempt or expired dispatch deadline.
/// # Panics
/// Requires open management state and consistent child custody.
pub async fn reopen_restarted_child(
    slot: ChildId,
    input: &canic_management_protocol::upgrade::Reopen,
) -> Result<canic_management_protocol::upgrade::Status, canic_management_protocol::Refusal> {
    use canic_management_protocol::{
        Refusal,
        upgrade::{
            Phase::{ReopenIssued, Reopened, Restarted},
            REOPEN,
        },
    };
    let controller = api::caller();
    let _guard = super::observing(slot).ok_or(Refusal::Occupied)?;
    let original = upgrade::status(slot);
    let a = original.approval.as_ref().ok_or(Refusal::Binding)?;
    let authorize = || {
        if !api::is_controller(&controller) {
            return Err(Refusal::Binding);
        }
        if super::store_maintenance::active() || crate::backup::target_occupied(&a.child) {
            return Err(Refusal::Occupied);
        }
        Ok(())
    };
    authorize()?;
    let receipt = canic_management_protocol::digest(
        &ic_wire::evolution::encode_closed_core(
            &(REOPEN, slot, controller, input),
            ic_wire::Encoding::Payload,
            canic_management_protocol::LIMITS,
        )
        .map_err(|_| Refusal::Binding)?,
    );
    let issued = ReopenIssued(input.restart, receipt);
    let complete = Reopened(input.restart, receipt);
    if original.phase == complete {
        return Ok(original);
    }
    if original.phase != Restarted(input.restart) && original.phase != issued {
        return Err(Refusal::Binding);
    }
    let maintenance = state(slot).ok_or(Refusal::Binding)?;
    let evidence = maintenance.before.ok_or(Refusal::Binding)?;
    if maintenance.attempt != input.attempt || maintenance.phase != Phase::Stopped {
        return Err(Refusal::Binding);
    }
    let runtime = upgrade::inspect(a).await.map_err(|_| Refusal::Binding)?;
    if runtime.module_hash.as_deref() != Some(a.previous_module.as_slice())
        || runtime.status != RuntimeStatus::Running
    {
        return Err(Refusal::Binding);
    }
    let matches = |view: &Progress, admission| {
        view.attempt == input.attempt && view.admission == admission && view.evidence == evidence
    };
    if original.phase != issued {
        let view = inspect(a, Hook::Finish)
            .await
            .map_err(|_| Refusal::Binding)?;
        if !matches(&view, Admission::Prepared) {
            return Err(Refusal::Binding);
        }
        authorize()?;
        if upgrade::status(slot) != original {
            return Err(Refusal::Occupied);
        }
        let now = api::time();
        if input.expires_at_ns <= now || input.expires_at_ns - now > 3_600_000_000_000 {
            return Err(Refusal::Time);
        }
        let bytes = Hook::Finish.frame(&Request::Finish {
            attempt: input.attempt,
            evidence: evidence.clone(),
        });
        upgrade::mutate(slot, |s| s.phase = issued);
        if hook_call(a, Hook::Finish, bytes).await.is_err() {
            return Ok(upgrade::status(slot));
        }
    }
    if let Ok(view) = inspect(a, Hook::Finish).await
        && matches(&view, Admission::Active)
        && upgrade::status(slot).phase == issued
    {
        upgrade::mutate(slot, |s| s.phase = complete);
    }
    Ok(upgrade::status(slot))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_or_stale_preparation_never_supplies_stop_evidence() {
        let progress = |attempt, admission| Progress {
            attempt,
            admission,
            evidence: ic_wire::Bytes::new(vec![7]).unwrap(),
        };
        assert_eq!(prepared(2, progress(2, Admission::Pending)), Ok(None));
        assert_eq!(
            prepared(2, progress(1, Admission::Prepared)),
            Err(Failure::Mismatch)
        );
        assert_eq!(
            prepared(2, progress(2, Admission::Active)),
            Err(Failure::Mismatch)
        );
        assert_eq!(
            prepared(2, progress(2, Admission::Prepared))
                .unwrap()
                .unwrap()
                .as_slice(),
            &[7]
        );
    }
}
