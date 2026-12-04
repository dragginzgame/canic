//! Serial child upgrades with bounded immutable history and one active effect owner.
use super::{
    Artifact, ChildEvidence, ChildObservation, MANAGEMENT_LIMITS, OBSERVING, STATE, State,
    delivery, fault, management, observing, reserved_cycles, schedule, snapshot,
};
use canic_management_protocol::{
    Failure, Phase, Refusal,
    children::ChildId,
    digest, stored,
    upgrade::{Approval, Phase as UpgradePhase, Status as UpgradeStatus},
};
use ic_platform_protocol::{
    management::{self as mgmt, CanisterArgs, CanisterStatus, InstallMode},
    management_snapshots::Status as RuntimeStatus,
};
use ic_platform_runtime::system as api;
use ic_platform_types::Principal;

/// Read committed upgrade evidence without dispatching work.
/// # Panics
/// Traps if lifecycle initialization has not completed.
#[must_use]
pub fn status(slot: ChildId) -> UpgradeStatus {
    STATE.with_borrow(|state| {
        state
            .as_ref()
            .expect("initialized manager")
            .journal
            .rows()
            .get(&slot)
            .map(|j| j.1.clone())
            .unwrap_or_default()
    })
}

pub(super) fn mutate(slot: ChildId, f: impl FnOnce(&mut UpgradeStatus)) {
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("initialized manager");
        state.journal.update_upgrade(slot, f);
    });
}

/// Lookup never dispatches, replaces or reopens a historical operation.
/// # Panics
/// Traps if lifecycle initialization has not completed.
#[must_use]
pub fn observe(slot: ChildId, expected: &Approval) -> UpgradeStatus {
    STATE.with_borrow(|state| {
        let Some(journal) = state
            .as_ref()
            .expect("initialized manager")
            .journal
            .rows()
            .get(&slot)
        else {
            return UpgradeStatus::default();
        };
        journal
            .2
            .iter()
            .chain(std::iter::once(&journal.1))
            .find(|record| record.approval.as_ref() == Some(expected))
            .cloned()
            .unwrap_or_default()
    })
}

pub(super) fn validate(state: &State, slot: ChildId) {
    let journal = &state.journal.rows()[&slot];
    let mut previous = journal
        .0
        .approval
        .as_ref()
        .map_or([0; 32], |a| a.module_hash);
    let mut prior: Option<&UpgradeStatus> = None;
    for (index, record) in journal
        .2
        .iter()
        .chain(std::iter::once(&journal.1))
        .enumerate()
    {
        validate_record(record, &journal.0, &previous);
        if record.phase == UpgradePhase::Ready
            && let Artifact::Application(_, lifecycle) = &state.artifact.rows()[&slot]
            && lifecycle.upgrade_hooks
        {
            assert_eq!(
                lifecycle.upgrades[index].phase,
                canic_management_protocol::application::MaintenancePhase::Active,
                "application readiness requires explicit activation"
            );
        }
        if let Some(old) = prior {
            assert_eq!(
                old.phase,
                UpgradePhase::Ready,
                "only verified completion admits a successor"
            );
            assert!(old.failure.is_none());
            assert!(
                record.approval.as_ref().expect("successor").execute_at_ns
                    > old.approval.as_ref().expect("predecessor").execute_at_ns,
                "ordered approvals"
            );
            if let Some(version) = record.previous_version {
                assert!(
                    version >= old.observed_version.expect("completed predecessor"),
                    "version regression"
                );
            }
        }
        if let Some(a) = &record.approval {
            previous = a.module_hash;
        }
        prior = Some(record);
    }
    if let Some(a) = &journal.1.approval {
        assert_eq!(
            state.artifact.rows()[&slot].hash(true),
            Some(a.module_hash),
            "current artifact custody"
        );
    } else {
        assert!(state.artifact.rows()[&slot].hash(true).is_none());
    }
}

fn validate_record(
    s: &UpgradeStatus,
    creation: &canic_management_protocol::Status,
    previous: &[u8; 32],
) {
    assert!(
        s.attempts.iter().all(|n| *n <= 1),
        "single-use upgrade counts"
    );
    for i in 0..2 {
        assert_eq!(
            s.attempts[i] == 1,
            s.requests[i].is_some(),
            "upgrade request custody"
        );
    }
    if let Some(a) = &s.approval {
        assert_eq!(creation.phase, Phase::Ready, "creation must be complete");
        assert_eq!(
            creation.worker.as_ref(),
            Some(&a.child),
            "upgrade child binding"
        );
        assert_eq!(a.manager, api::canister_self().to_text(), "upgrade owner");
        assert_eq!(&a.previous_module, previous, "old code");
        assert_ne!(a.previous_module, a.module_hash, "different executable");
        assert!(a.execute_at_ns < a.expires_at_ns, "upgrade interval");
        assert_ne!(s.phase, UpgradePhase::Empty, "admitted upgrade");
        assert!(s.recovery_evidence_valid(), "invalid recovery custody");
        if matches!(s.phase, UpgradePhase::StopIssued | UpgradePhase::Stopped) {
            assert_eq!(s.attempts, [0; 2], "stop precedes upload and installation");
            assert!(s.previous_version.is_none() && s.observed_version.is_none());
        }
        if s.attempts[0] == 1 {
            assert!(s.previous_version.is_some(), "old version custody");
        }
        if s.attempts[1] == 1 {
            assert_eq!(s.attempts[0], 1, "upload precedes upgrade");
        }
        if matches!(
            s.phase,
            UpgradePhase::Verified
                | UpgradePhase::Ready
                | UpgradePhase::StartIssued
                | UpgradePhase::Started
        ) {
            assert_eq!(s.attempts, [1; 2]);
            assert_eq!(
                s.observed_version,
                s.previous_version.and_then(|v| v.checked_add(1))
            );
            assert!(s.observed_version.is_some());
        }
    } else {
        assert_eq!(s, &UpgradeStatus::default(), "unadmitted upgrade evidence");
    }
}

pub(super) enum Input {
    Stored(stored::Stage<Approval>),
    Application(canic_management_protocol::application::Upgrade),
}
impl Input {
    fn approval(&self) -> &Approval {
        match self {
            Self::Stored(s) => &s.approval,
            Self::Application(s) => &s.source.source.approval,
        }
    }

    fn validate(
        &self,
        manager: &str,
        child: &str,
        previous: &[u8; 32],
        now: u64,
    ) -> Result<(), Refusal> {
        match self {
            Self::Application(input) => {
                if input.attempt == 0 || !input.source.source.reference.upgrade_hooks {
                    return Err(Refusal::Binding);
                }
                input
                    .source
                    .source
                    .approval
                    .validate(manager, child, previous, now)?;
                delivery::admit(
                    &input.source.source.reference,
                    &input.source.source.approval.module_hash,
                )
            }
            Self::Stored(input) => {
                if input.reference.upgrade_hooks {
                    return Err(Refusal::Binding);
                }
                input.approval.validate(manager, child, previous, now)?;
                delivery::admit(&input.reference, &input.approval.module_hash)
            }
        }
    }
}

pub(super) fn stage_input(slot: ChildId, input: Input) -> Result<UpgradeStatus, Refusal> {
    assert!(api::is_controller(&api::caller()), "controller required");
    if super::store_maintenance::active() {
        return Err(Refusal::Occupied);
    }
    if snapshot(slot)
        .worker
        .as_deref()
        .is_some_and(crate::backup::target_occupied)
    {
        return Err(Refusal::Occupied);
    }
    let approval = input.approval().clone();
    let application = matches!(&input, Input::Application(_));

    if !delivery::is_stored(slot) || super::application::uses_upgrade_hooks(slot) != application {
        return Err(Refusal::Binding);
    }
    let retained = observe(slot, &approval);
    if retained.approval.is_some() {
        let matches = match &input {
            Input::Application(input) => super::application::upgrade_matches(slot, input),
            Input::Stored(input) => super::stored_api::upgrade_source(slot, &approval)
                .is_some_and(|source| source.reference == input.reference),
        };
        return if matches {
            Ok(retained)
        } else {
            Err(Refusal::Artifact)
        };
    }
    #[cfg(feature = "sharding")]
    if STATE.with_borrow(|s| s.as_ref().unwrap().pools.withdrawn(slot)) {
        return Err(Refusal::Occupied);
    }
    let current = status(slot);
    if OBSERVING.with_borrow(|active| active.contains(&slot))
        || (current.approval.is_some()
            && (current.phase != UpgradePhase::Ready || current.failure.is_some()))
    {
        return Err(Refusal::Occupied);
    }
    let creation = snapshot(slot);
    if creation.phase != Phase::Ready {
        return Err(Refusal::Binding);
    }
    let previous = current.approval.as_ref().map_or_else(
        || {
            creation
                .approval
                .as_ref()
                .expect("creation approval")
                .module_hash
        },
        |a| a.module_hash,
    );
    if current
        .approval
        .as_ref()
        .is_some_and(|old| approval.execute_at_ns <= old.execute_at_ns)
    {
        return Err(Refusal::Occupied);
    }
    input.validate(
        &api::canister_self().to_text(),
        creation.worker.as_deref().expect("created child"),
        &previous,
        api::time(),
    )?;
    if ic_platform_runtime::raw::liquid_cycle_balance() < reserved_cycles() {
        return Err(Refusal::Reserve);
    }
    let artifact = STATE.with_borrow(|state| {
        let mut artifact =
            state.as_ref().expect("initialized manager").artifact.rows()[&slot].clone();
        match (&mut artifact, input) {
            (Artifact::Application(sources, lifecycle), Input::Application(input)) => {
                use canic_management_protocol::application::{Maintenance, MaintenancePhase};
                sources.upgrades.push(stored::Delivery {
                    reference: input.source.source.reference.clone(),
                    operation: input.pin(slot).operation,
                    state: stored::PinState::Pending,
                    cache_deadline: None,
                });
                lifecycle.upgrades.push(Maintenance {
                    operator: api::caller().to_text(),
                    arguments: input.source.arguments,
                    attempt: input.attempt,
                    phase: MaintenancePhase::Scheduled,
                    requests: [None; 4],
                    before: None,
                    after: None,
                });
            }
            (
                Artifact::Stored(sources) | Artifact::Application(sources, _),
                Input::Stored(input),
            ) => sources
                .upgrades
                .push(delivery::retained(slot, stored::STAGE_UPGRADE, &input)),
            _ => unreachable!("source mode admitted"),
        }
        artifact
    });
    STATE
        .with_borrow_mut(|state| {
            state
                .as_mut()
                .expect("initialized manager")
                .artifact
                .set(slot, artifact)
        })
        .map_err(|_| Refusal::Artifact)?;
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("initialized manager");
        let mut journal = state.journal.rows()[&slot].clone();
        if journal.1.approval.is_some() {
            journal.2.push(journal.1.clone());
        }
        journal.1 = UpgradeStatus {
            approval: Some(approval),
            phase: UpgradePhase::Scheduled,
            ..Default::default()
        };
        state.set_journal(slot, journal);
    });
    schedule(slot);
    Ok(status(slot))
}

pub(super) fn next(slot: ChildId) -> Option<u64> {
    let s = status(slot);
    if super::upgrade_hooks::waiting(slot) {
        return None;
    }
    if s.failure == Some(Failure::NotSubmitted)
        && matches!(
            s.phase,
            UpgradePhase::Scheduled
                | UpgradePhase::Checked
                | UpgradePhase::Uploaded
                | UpgradePhase::Verified
        )
    {
        let expiry = s.approval.expect("admitted upgrade").expires_at_ns;
        return Some(
            api::time()
                .saturating_add(1_000_000_000)
                .min(expiry.saturating_add(1)),
        );
    }
    if s.failure.is_some() {
        return None;
    }
    if s.phase == UpgradePhase::Scheduled && super::upgrade_hooks::draining(slot) {
        let expiry = s.approval.expect("admitted upgrade").expires_at_ns;
        return Some(
            api::time()
                .saturating_add(1_000_000_000)
                .min(expiry.saturating_add(1)),
        );
    }
    match s.phase {
        UpgradePhase::Scheduled => Some(s.approval.expect("approval").execute_at_ns),
        UpgradePhase::Checked
        | UpgradePhase::Stopped
        | UpgradePhase::Started
        | UpgradePhase::Uploaded
        | UpgradePhase::Installed
        | UpgradePhase::Verified => Some(api::time()),
        _ => None,
    }
}

pub(super) async fn inspect(a: &Approval) -> Result<CanisterStatus, Failure> {
    super::inspect_child(Principal::from_text(&a.child).map_err(|_| Failure::Mismatch)?).await
}

fn issue(slot: ChildId, index: usize, phase: UpgradePhase, bytes: &[u8]) {
    mutate(slot, |s| {
        assert_eq!(s.attempts[index], 0, "no effect replay");
        s.attempts[index] = 1;
        s.requests[index] = Some(digest(bytes));
        s.phase = phase;
        s.failure = None;
    });
}

pub(super) async fn step(slot: ChildId) {
    let s = status(slot);
    let Some(a) = &s.approval else {
        return;
    };
    if matches!(
        s.phase,
        UpgradePhase::Scheduled
            | UpgradePhase::Stopped
            | UpgradePhase::Checked
            | UpgradePhase::Uploaded
    ) {
        let stopped = s.phase != UpgradePhase::Scheduled || super::upgrade_hooks::stopped(slot);
        if api::time() < a.execute_at_ns || predispatch_blocked(slot, a, stopped) {
            return;
        }
    }
    if s.phase == UpgradePhase::Scheduled && delivery::needs_pin(slot, true) {
        mutate(slot, |s| s.failure = Some(Failure::Uncertain));
        let result = delivery::pin(slot, true).await;
        mutate(slot, |s| s.failure = result.err());
        return; // Retention commits before subsequent inspection or installation.
    }
    if s.phase == UpgradePhase::Scheduled && super::application::uses_upgrade_hooks(slot) {
        match super::upgrade_hooks::prepare(slot, a).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                mutate(slot, |s| s.failure = Some(error));
                return;
            }
        }
    }
    let result = match s.phase {
        UpgradePhase::Scheduled if !super::application::uses_upgrade_hooks(slot) => {
            let result = inspect(a).await;
            match result {
                Ok(value) if value.module_hash.as_deref() == Some(a.previous_module.as_slice()) => {
                    runtime_transition(slot, a, false).await
                }
                Ok(_) => Err(Failure::Mismatch),
                Err(error) => Err(error),
            }
        }
        UpgradePhase::Scheduled | UpgradePhase::Stopped => inspect(a).await.and_then(|value| {
            if value.module_hash.as_deref() != Some(a.previous_module.as_slice())
                || value.status != RuntimeStatus::Stopped
                || value.version == u64::MAX
                || STATE.with_borrow(|state| {
                    state.as_ref().expect("initialized manager").journal.rows()[&slot]
                        .2
                        .last()
                        .is_some_and(|old| {
                            old.observed_version
                                .is_none_or(|version| value.version < version)
                        })
                })
            {
                return Err(Failure::Mismatch);
            }
            mutate(slot, |s| {
                s.previous_version = Some(value.version);
                s.phase = UpgradePhase::Checked;
            });
            Ok(())
        }),
        UpgradePhase::Checked => {
            let result =
                delivery::dispatch_upload(slot, true, a.module_hash, a.expires_at_ns, |bytes| {
                    issue(slot, 0, UpgradePhase::UploadIssued, bytes)
                })
                .await
                .map(|()| mutate(slot, |s| s.phase = UpgradePhase::Uploaded));
            fault(slot, 6); // Lost upload callback is recoverable from the chunk store.
            result
        }
        UpgradePhase::Uploaded => {
            match inspect(a).await {
                Err(error) => Err(error),
                Ok(value)
                    if value.module_hash.as_deref() != Some(a.previous_module.as_slice())
                        || Some(value.version) != s.previous_version
                        || value.status != RuntimeStatus::Stopped =>
                {
                    Err(Failure::Mismatch)
                }
                Ok(_) => {
                    // Inspection awaits: check the original deadline/reserve again at dispatch.
                    if predispatch_blocked(slot, a, true) {
                        return;
                    }
                    let result = delivery::install(
                        slot,
                        InstallMode::Upgrade(None),
                        Principal::from_text(&a.child).expect("retained child"),
                        a.module_hash,
                        |bytes| {
                            issue(slot, 1, UpgradePhase::InstallIssued, bytes);
                            fault(slot, 7);
                        },
                    )
                    .await
                    .map(|()| mutate(slot, |s| s.phase = UpgradePhase::Installed));
                    fault(slot, 8); // The upgrade may commit while its callback evidence rolls back.
                    if let Err(Failure::Rejected(_)) = &result {
                        mutate(slot, |s| s.phase = UpgradePhase::InstallRejected);
                    }
                    result
                }
            }
        }
        UpgradePhase::Verified if !super::application::uses_upgrade_hooks(slot) => {
            runtime_transition(slot, a, true).await
        }
        UpgradePhase::Installed | UpgradePhase::Verified | UpgradePhase::Started => {
            observation(slot).await
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        mutate(slot, |s| record_step_failure(s, error));
    }
}

fn record_step_failure(s: &mut UpgradeStatus, error: Failure) {
    if error == Failure::NotSubmitted {
        let retry = match s.phase {
            UpgradePhase::UploadIssued => Some((0, UpgradePhase::Checked)),
            UpgradePhase::InstallIssued => Some((1, UpgradePhase::Uploaded)),
            _ => None,
        };
        if let Some((index, phase)) = retry {
            s.phase = phase;
            s.attempts[index] = 0;
            s.requests[index] = None;
        }
    }
    s.failure = Some(error);
}

// Stop/start have no caller-supplied payload beyond the immutable approved child.
// Their issued phases are durable fences. No observation path can reissue them.
async fn runtime_transition(slot: ChildId, a: &Approval, start: bool) -> Result<(), Failure> {
    let result = dispatch_runtime_transition(slot, a, start, if start { 25 } else { 24 }, |_| {
        mutate(slot, |s| {
            s.phase = if start {
                UpgradePhase::StartIssued
            } else {
                UpgradePhase::StopIssued
            };
            s.failure = Some(Failure::Uncertain);
        });
    })
    .await;
    if result == Err(Failure::NotSubmitted) {
        mutate(slot, |s| {
            s.phase = if start {
                UpgradePhase::Verified
            } else {
                UpgradePhase::Scheduled
            }
        });
    }
    if result? {
        observe_runtime(slot, a, start).await?;
    }
    Ok(())
}

pub(super) fn predispatch_blocked(slot: ChildId, a: &Approval, stopped: bool) -> bool {
    let blocked = if api::time() > a.expires_at_ns {
        Some(if stopped {
            UpgradePhase::ExpiredStopped
        } else {
            UpgradePhase::Expired
        })
    } else if ic_platform_runtime::raw::liquid_cycle_balance() < reserved_cycles() {
        Some(UpgradePhase::ReserveBlocked)
    } else {
        None
    };
    if let Some(phase) = blocked {
        mutate(slot, |s| {
            s.phase = phase;
            s.failure = None;
        });
        return true;
    }
    false
}

pub(super) async fn dispatch_runtime_transition(
    slot: ChildId,
    a: &Approval,
    start: bool,
    fault_point: u8,
    issue: impl FnOnce(&[u8]),
) -> Result<bool, Failure> {
    if predispatch_blocked(slot, a, start) {
        return Ok(false);
    }
    let args = CanisterArgs {
        canister_id: Principal::from_text(&a.child).expect("approved child"),
    }
    .encode(1024)
    .expect("bounded management target");
    issue(&args);
    let reply = management(
        if start {
            "start_canister"
        } else {
            "stop_canister"
        },
        args,
        0,
    )
    .await?;
    fault(slot, fault_point);
    mgmt::decode_empty_response(&reply, MANAGEMENT_LIMITS)
        .map(|()| true)
        .map_err(|_| Failure::InvalidReply)
}

pub(super) async fn inspect_runtime(a: &Approval, start: bool) -> Result<CanisterStatus, Failure> {
    let value = inspect(a).await?;
    let (hash, state) = if start {
        (a.module_hash, RuntimeStatus::Running)
    } else {
        (a.previous_module, RuntimeStatus::Stopped)
    };
    if value.module_hash.as_deref() != Some(hash.as_slice()) || value.status != state {
        return Err(Failure::Mismatch);
    }
    Ok(value)
}

async fn observe_runtime(slot: ChildId, a: &Approval, start: bool) -> Result<(), Failure> {
    let value = inspect_runtime(a, start).await?;
    // Starting increments the version, and subsequent application execution can
    // increment it further. Keep the earlier installation observation unchanged.
    if start
        && status(slot)
            .observed_version
            .is_none_or(|installed| value.version <= installed)
    {
        return Err(Failure::Mismatch);
    }
    mutate(slot, |s| {
        s.phase = if start {
            UpgradePhase::Started
        } else {
            UpgradePhase::Stopped
        };
        s.failure = None;
    });
    Ok(())
}

async fn observation(slot: ChildId) -> Result<(), Failure> {
    let s = status(slot);
    let Some(a) = &s.approval else {
        return Ok(());
    };
    if let Some(error @ Failure::CacheRefused(_)) = s.failure {
        return Err(error);
    }
    if super::application::uses_upgrade_hooks(slot) {
        super::upgrade_hooks::observe(slot, a).await?;
        mutate(slot, |s| s.failure = None);
    }
    let child = || Principal::from_text(&a.child).expect("retained child");
    let step = match s.phase {
        UpgradePhase::StopIssued => return observe_runtime(slot, a, false).await,
        UpgradePhase::StartIssued => return observe_runtime(slot, a, true).await,
        UpgradePhase::Scheduled => ChildObservation::Pin,
        UpgradePhase::UploadIssued => ChildObservation::Upload,
        UpgradePhase::InstallIssued | UpgradePhase::Installed => ChildObservation::Install(child()),
        UpgradePhase::Verified if !super::application::uses_upgrade_hooks(slot) => {
            return Ok(());
        }
        UpgradePhase::Verified | UpgradePhase::Started | UpgradePhase::Ready => {
            if super::application::uses_upgrade_hooks(slot)
                && !super::upgrade_hooks::resume(slot, a).await?
            {
                return Ok(());
            }
            ChildObservation::Readiness(child())
        }
        _ => return Ok(()),
    };
    match super::observe_child(slot, true, a.module_hash, step).await? {
        ChildEvidence::Unchanged => (),
        ChildEvidence::Pinned => mutate(slot, |s| s.failure = None),
        ChildEvidence::Uploaded => mutate(slot, |s| {
            s.phase = UpgradePhase::Uploaded;
            s.failure = None;
        }),
        ChildEvidence::Installed { version, .. } => {
            if Some(version) != s.previous_version.and_then(|v| v.checked_add(1)) {
                return Err(Failure::Mismatch);
            }
            mutate(slot, |s| {
                s.phase = UpgradePhase::Verified;
                s.observed_version = Some(version);
                s.failure = None;
            });
        }
        ChildEvidence::Ready => mutate(slot, |s| {
            s.phase = UpgradePhase::Ready;
            s.failure = None;
        }),
    }
    Ok(())
}

pub(super) async fn reconcile_bound(slot: ChildId, expected: Approval) -> UpgradeStatus {
    assert!(
        !super::store_maintenance::active(),
        "Store maintenance active"
    );
    let retained = observe(slot, &expected);
    assert_eq!(
        retained.approval.as_ref(),
        Some(&expected),
        "reconciliation approval mismatch"
    );
    if matches!(
        retained.phase,
        UpgradePhase::InstallRejected
            | UpgradePhase::ExpiredStopped
            | UpgradePhase::RestartIssued(_)
            | UpgradePhase::Restarted(_)
            | UpgradePhase::ReopenIssued(..)
            | UpgradePhase::Reopened(..)
    ) || status(slot).approval.as_ref() != Some(&expected)
    {
        return retained;
    }
    let Some(guard) = observing(slot) else {
        return status(slot);
    };
    if let Err(error) = observation(slot).await {
        mutate(slot, |s| s.failure = Some(error));
    }
    drop(guard);
    super::resume_after_reconciliation(slot);
    status(slot)
}

/// Start the previous module after the controller approves one observed failure.
/// Replays of an issued approval only observe the child, including after expiry.
/// # Errors
/// Refuses mismatched authority, expiry, competing work or unverified custody.
/// # Panics
/// Requires open, consistent Root state.
pub async fn restart_failed_child(
    slot: ChildId,
    approval: canic_management_protocol::upgrade::Restart,
) -> Result<UpgradeStatus, Refusal> {
    use UpgradePhase::{ExpiredStopped, InstallRejected, RestartIssued, Restarted};
    use canic_management_protocol::upgrade::{RESTART, RestartCause};
    let operator = api::caller();
    let child = Principal::from_text(&approval.upgrade.child).map_err(|_| Refusal::Binding)?;
    let available = || {
        if !api::is_controller(&operator) {
            return Err(Refusal::Binding);
        }
        if super::store_maintenance::active()
            || crate::backup::target_occupied(&approval.upgrade.child)
        {
            return Err(Refusal::Occupied);
        }
        Ok(())
    };
    available()?;
    let _guard = observing(slot).ok_or(Refusal::Occupied)?;
    let original = status(slot);
    if original.approval.as_ref() != Some(&approval.upgrade) {
        return Err(Refusal::Binding);
    }
    let id = digest(
        &ic_wire::evolution::encode_closed_core(
            &(RESTART, slot, operator, &approval),
            ic_wire::Encoding::Payload,
            canic_management_protocol::LIMITS,
        )
        .map_err(|_| Refusal::Binding)?,
    );
    if matches!(original.phase, Restarted(r) | UpgradePhase::ReopenIssued(r, _) | UpgradePhase::Reopened(r, _) if r == id)
    {
        return Ok(original);
    }
    let issued = original.phase == RestartIssued(id);
    if !issued {
        match (original.phase, &original.failure, approval.cause) {
            (InstallRejected, Some(Failure::Rejected(actual)), RestartCause::Rejected(code))
                if *actual == code => {}
            (ExpiredStopped, _, RestartCause::ExpiredStopped) if original.requests[1].is_none() => {
            }
            _ => return Err(Refusal::Binding),
        }
        let check_time = || {
            let now = api::time();
            if approval.expires_at_ns <= now || approval.expires_at_ns - now > 3_600_000_000_000 {
                return Err(Refusal::Time);
            }
            if ic_platform_runtime::raw::liquid_cycle_balance() < reserved_cycles() {
                return Err(Refusal::Reserve);
            }
            Ok(())
        };
        check_time()?;
        let value = inspect(&approval.upgrade)
            .await
            .map_err(|_| Refusal::Binding)?;
        if value.status != RuntimeStatus::Stopped
            || value.module_hash.as_deref() != Some(approval.upgrade.previous_module.as_slice())
            || original
                .previous_version
                .is_some_and(|v| v != value.version)
        {
            return Err(Refusal::Binding);
        }
        available()?;
        check_time()?;
        if status(slot) != original {
            return Err(Refusal::Occupied);
        }
        let bytes = CanisterArgs { canister_id: child }
            .encode(1024)
            .expect("bounded start request");
        mutate(slot, |s| s.phase = RestartIssued(id));
        if management("start_canister", bytes, 0).await.is_err() {
            return Ok(status(slot));
        }
    }
    if let Ok(value) = inspect(&approval.upgrade).await
        && value.status == RuntimeStatus::Running
        && value.module_hash.as_deref() == Some(approval.upgrade.previous_module.as_slice())
        && status(slot).phase == RestartIssued(id)
    {
        mutate(slot, |s| s.phase = Restarted(id));
    }
    Ok(status(slot))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unsubmitted_upgrade_drops_its_dispatch_record() {
        for (issued, retry, i) in [
            (UpgradePhase::UploadIssued, UpgradePhase::Checked, 0),
            (UpgradePhase::InstallIssued, UpgradePhase::Uploaded, 1),
        ] {
            for error in [
                Failure::Rejected(5),
                Failure::Uncertain,
                Failure::NotSubmitted,
            ] {
                let mut status = UpgradeStatus {
                    phase: issued,
                    ..Default::default()
                };
                status.attempts[i] = 1;
                status.requests[i] = Some([1; 32]);
                record_step_failure(&mut status, error.clone());
                assert_eq!(status.failure, Some(error.clone()));
                if error == Failure::NotSubmitted {
                    assert_eq!(
                        (status.phase, status.attempts[i], status.requests[i]),
                        (retry, 0, None)
                    );
                } else {
                    assert_eq!(
                        (status.phase, status.attempts[i], status.requests[i]),
                        (issued, 1, Some([1; 32]))
                    );
                }
            }
        }
    }
}
