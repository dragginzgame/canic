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

fn frame(method: u64, value: &impl serde::Serialize) -> Vec<u8> {
    canic::wire::encode(
        value,
        ic_wire::Encoding::Frame {
            method,
            direction: ic_wire::Direction::Request,
        },
        hook::LIMITS,
    )
    .expect("bounded upgrade hook request")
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

async fn hook_call(a: &Approval, finish: bool, bytes: Vec<u8>) -> Result<Progress, Failure> {
    let (name, method) = if finish {
        ("canic_finish_upgrade", hook::FINISH)
    } else {
        ("canic_prepare_upgrade", hook::PREPARE)
    };
    let reply = call(a, name, bytes).await?;
    canic::wire::decode::<Option<Progress>>(
        &reply,
        ic_wire::Encoding::Frame {
            method,
            direction: ic_wire::Direction::Response,
        },
        hook::LIMITS,
    )
    .map_err(|_| Failure::InvalidReply)?
    .ok_or(Failure::Mismatch)
}

async fn inspect(a: &Approval, finish: bool) -> Result<Progress, Failure> {
    hook_call(
        a,
        finish,
        frame(
            if finish { hook::FINISH } else { hook::PREPARE },
            &Request::Observe,
        ),
    )
    .await
}

fn issue(slot: ChildId, phase: Phase, index: usize, bytes: &[u8]) {
    mutate(slot, |s| {
        assert!(s.requests[index].is_none(), "one maintenance dispatch");
        s.requests[index] = Some(canic_management_protocol::digest(bytes));
        s.phase = phase;
    });
}

async fn command(slot: ChildId, a: &Approval, activate: bool) -> Result<(), Failure> {
    let s = state(slot).expect("maintenance");
    let method = if activate {
        hook::FINISH
    } else {
        hook::PREPARE
    };
    let request = if activate {
        Request::Finish {
            attempt: s.attempt,
            evidence: s.before.ok_or(Failure::Mismatch)?,
        }
    } else {
        Request::Prepare(s.attempt)
    };
    let bytes = frame(method, &request);
    issue(
        slot,
        if activate {
            Phase::ActivateIssued
        } else {
            Phase::DrainIssued
        },
        if activate { 3 } else { 0 },
        &bytes,
    );
    let progress = hook_call(a, activate, bytes).await?;
    super::fault(slot, if activate { 23 } else { 20 });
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
            let view = inspect(a, false).await?;
            if view.admission != Admission::Active || view.attempt.checked_add(1) != Some(s.attempt)
            {
                return Err(Failure::Mismatch);
            }
            if api::time() > a.expires_at_ns {
                return Err(Failure::Mismatch);
            }
            command(slot, a, false).await?;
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
            let view = inspect(a, false).await?;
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
            let view = inspect(a, true).await?;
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
            let view = inspect(a, true).await?;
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
            let view = inspect(a, true).await?;
            if view.attempt != s.attempt
                || view.admission != Admission::Prepared
                || s.after.as_ref() != Some(&view.evidence)
            {
                return Err(Failure::Mismatch);
            }
            if api::time() > a.expires_at_ns {
                return Err(Failure::Mismatch);
            }
            command(slot, a, true).await?;
        }
        Phase::Active => return Ok(true),
        _ => {}
    }
    Ok(false)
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
