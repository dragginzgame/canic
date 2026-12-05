//! Keep paid refill outcomes outside the disposable canister.
use super::super::{MANAGEMENT_LIMITS, create_args, management, reserved_cycles};
use super::{Key, ordinal};
use super::{STATE, api};
use canic::sharding::standby::StandbyPoolError;
use canic::sharding::{
    Allocation,
    standby::{Asset, Refill, Source},
};
use canic_management_protocol::{
    CREATION_CYCLES, Failure, children::ChildId, stored::MAX_STANDBY_POOL_ENTRIES,
};
use ic_platform_protocol::management as mgmt;
use ic_platform_types::Principal;

/// Read active retirements. The cursor bounds work even across empty pages.
/// # Panics
/// Requires an open Root and its controller as caller.
#[must_use]
pub fn list_retiring(
    start: u32,
) -> (
    Vec<canic_management_protocol::stored::RetiringRow>,
    Option<u32>,
) {
    use canic_management_protocol::stored::RetiringRow;
    assert!(api::is_controller(&api::caller()));
    STATE.with_borrow(|state| {
        let state = state.as_ref().expect("open Root");
        let mut page = state.pools.retirements.range(ChildId::from_raw(start)..);
        let rows = page
            .by_ref()
            .take(32)
            .filter_map(|(_, retirement)| {
                let child = &retirement.input.approval;
                retirement.active().then(|| RetiringRow {
                    phase: retirement.phase.label().into(),
                    principal: child.child.clone(),
                    slot: child.slot,
                    proof_deadline_ns: retirement.proof_deadline,
                })
            })
            .collect();
        let next = page.next().map(|(_, r)| r.input.approval.slot);
        (rows, next)
    })
}

mod service;
pub use service::reserve_service;
pub(super) use service::validate_reservations;
pub mod policy;
pub mod transfer;

pub(super) type Inventory = Vec<(Source, Asset)>;

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Returned {
    pub target: canic::sharding::ShardTarget,
    pub deadline: u64,
    pub balance: u128,
}

/// Can a new receiver grant be bound to this principal at this stage of its lifecycle?
/// # Panics
/// Requires opened Root custody.
#[must_use]
pub fn permits_enrollment(receiver: Principal) -> bool {
    STATE.with_borrow(|s| {
        let pools = &s.as_ref().unwrap().pools;
        !pools
            .retirements
            .values()
            .any(|r| r.target().shard == receiver && r.active())
            && !pools.standby.iter().any(|(_, asset)| {
                !matches!(asset, Asset::Claimed(..)) && asset.principal() == Some(receiver)
            })
    })
}

// Check the original operator again when a custody observation resumes.
fn authorize_change(controller: Principal) -> Result<(), StandbyPoolError> {
    if !api::is_controller(&controller) {
        return Err(StandbyPoolError::Unauthorized(
            "Root controller required".into(),
        ));
    }
    super::admit_pool_change(false).map_err(|e| StandbyPoolError::CustodyOccupied(format!("{e:?}")))
}

/// Observe retained approvals without changing the pool.
/// # Panics
/// Requires the Root controller and an opened ledger.
#[must_use]
pub fn inspect() -> Vec<(Source, Asset)> {
    assert!(api::is_controller(&api::caller()));
    STATE.with_borrow(|s| s.as_ref().unwrap().pools.standby.clone())
}

/// Read a bounded page from the controller inventory, including pending creations.
/// # Panics
/// Requires an opened Root and its controller.
#[must_use]
pub fn list(
    start: u32,
) -> (
    Vec<canic_management_protocol::stored::StandbyRow>,
    Option<u32>,
) {
    use canic_management_protocol::stored::StandbyRow;
    assert!(api::is_controller(&api::caller()));
    STATE.with_borrow(|s| {
        let pools = &s.as_ref().unwrap().pools;
        let mut rows = Vec::new();
        for (index, (source, asset)) in pools
            .standby
            .iter()
            .enumerate()
            .skip(start as usize)
            .take(32)
        {
            let state = match asset {
                Asset::Issued => "creation issued",
                Asset::CreationRejected(_) => "creation rejected",
                Asset::CreationNotSubmitted => "creation not submitted",
                Asset::Empty(_) | Asset::Available(_, _) => {
                    if pools.available_spare(index, asset).is_some() {
                        "ready"
                    } else {
                        "reserved for payment"
                    }
                }
                Asset::Claimed(_, _) => "claimed",
                Asset::Released(_, _) => "released",
                Asset::Reset(..) => "reset in progress",
                Asset::AwaitingHandoff(_) => "awaiting handoff",
                Asset::AwaitingRelease(_) => "awaiting release",
                Asset::Quarantined(_, _) => "quarantined",
                Asset::Transfer(_, _, _, phase) => match phase {
                    canic::sharding::standby::TransferPhase::Confirmed => "transferred",
                    _ => "transfer in progress",
                },
                Asset::ReservedChild(_, _) => "reserved for service",
            };
            let source = match source {
                Source::Service(_) => "service creation",
                Source::Automatic(_) => "automatic refill",
                Source::Refill(_) => "manual refill",
                Source::Imported(..) => "import",
                Source::Worker(_) => "worker",
                Source::Shard(_) => "shard",
            };
            rows.push(StandbyRow {
                principal: asset.principal().map(|id| id.to_text()),
                state: state.into(),
                source: source.into(),
            });
        }
        let next = start as usize + rows.len();
        (
            rows,
            (next < pools.standby.len()).then(|| u32::try_from(next).expect("standby ordinal")),
        )
    })
}

/// Create a fresh empty canister under one expiring, replayable approval.
/// # Errors
/// Refuses changed or out-of-sequence authority, insufficient funding or exhausted capacity.
/// # Panics
/// Requires the Root controller and opened placement state.
pub async fn refill(input: Refill) -> Result<Asset, StandbyPoolError> {
    assert!(api::is_controller(&api::caller()));
    if input.root != api::canister_self() || input.cycles != CREATION_CYCLES {
        return Err(StandbyPoolError::InvalidApproval(
            "wrong Root or creation debit".into(),
        ));
    }
    let original = STATE.with_borrow(|s| {
        s.as_ref()
            .unwrap()
            .pools
            .standby
            .iter()
            .find_map(|(source, asset)| {
                let Source::Refill(approval) = source else {
                    return None;
                };
                (approval.sequence == input.sequence).then(|| {
                    if approval == &input {
                        refill_result(asset.clone())
                    } else {
                        Err(StandbyPoolError::ApprovalConflict(
                            "refill approval differs".into(),
                        ))
                    }
                })
            })
    });
    if let Some(result) = original {
        return result;
    }
    super::admit_pool_change(false)
        .map_err(|e| StandbyPoolError::CustodyOccupied(format!("{e:?}")))?;
    let now = api::time();
    if input.expires_at_ns <= now || input.expires_at_ns - now > 600_000_000_000 {
        return Err(StandbyPoolError::Deadline(
            "refill requires a deadline within ten minutes".into(),
        ));
    }
    if ic_platform_runtime::raw::liquid_cycle_balance()
        < reserved_cycles() + u128::from(input.cycles)
    {
        return Err(StandbyPoolError::InsufficientCycles(
            "insufficient Root cycle reserve".into(),
        ));
    }
    let index = STATE.with_borrow_mut(|s| {
        let state = s.as_mut().unwrap();
        if state.pools.capacity.is_none() || state.pools.full() {
            return Err(StandbyPoolError::Capacity(
                "no approved subnet capacity".into(),
            ));
        }
        if state
            .pools
            .standby
            .iter()
            .filter(|(source, _)| matches!(source, Source::Refill(_)))
            .count()
            != usize::from(input.sequence)
            || input.sequence == MAX_STANDBY_POOL_ENTRIES
        {
            return Err(StandbyPoolError::Capacity(
                "refill sequence outside retained capacity".into(),
            ));
        }
        let index = state.pools.standby.len();
        state
            .pools
            .standby
            .push((Source::Refill(input.clone()), Asset::Issued));
        state
            .pool
            .put(&Key::Standby(ordinal(index)), &state.pools.standby[index]);
        Ok(index)
    })?;
    create_issued(index, Source::Refill(input)).await
}

// Dispatch only after the exact debit and inventory slot have been retained.
async fn create_issued(index: usize, source: Source) -> Result<Asset, StandbyPoolError> {
    let (Source::Refill(input) | Source::Automatic(input)) = &source else {
        unreachable!()
    };
    let cycles = input.cycles;
    let asset = create_for_issued_row(index, source, cycles, Asset::Empty)
        .await
        .map_err(|error| StandbyPoolError::RefillIssued(format!("refill issued: {error:?}")))?;
    let asset = refill_result(asset)?;
    STATE.with_borrow(|s| log_surplus(&s.as_ref().unwrap().pools));
    Ok(asset)
}

fn refill_result(asset: Asset) -> Result<Asset, StandbyPoolError> {
    match asset {
        Asset::CreationNotSubmitted => Err(StandbyPoolError::CreationNotSubmitted),
        Asset::CreationRejected(code) => Err(StandbyPoolError::CreationRejected(code)),
        other => Ok(other),
    }
}

fn creation_outcome(
    reply: Result<Vec<u8>, Failure>,
    asset: impl FnOnce(Principal) -> Asset,
) -> Result<Asset, Failure> {
    match reply {
        Ok(bytes) => mgmt::decode_created(&bytes, MANAGEMENT_LIMITS)
            .map(|created| asset(created.canister_id))
            .map_err(|_| Failure::InvalidReply),
        Err(Failure::NotSubmitted) => Ok(Asset::CreationNotSubmitted),
        Err(Failure::Rejected(code)) => Ok(Asset::CreationRejected(code)),
        Err(unknown) => Err(unknown),
    }
}

// The caller has already retained the debit and its inventory row. An uncertain
// response leaves that row issued so another request cannot replace the debit.
async fn create_for_issued_row(
    index: usize,
    source: Source,
    cycles: u64,
    asset: impl FnOnce(Principal) -> Asset,
) -> Result<Asset, Failure> {
    let reply = management("create_canister", create_args(), u128::from(cycles)).await;
    let outcome = creation_outcome(reply, asset)?;
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().expect("open Root");
        let entry = &mut state.pools.standby[index];
        assert_eq!(entry, &(source, Asset::Issued));
        entry.1 = outcome.clone();
        state.pool.put(&Key::Standby(ordinal(index)), entry);
    });
    Ok(outcome)
}

pub(in crate::engine) fn needs_service_top_up(slot: ChildId, target: u64) -> bool {
    STATE.with_borrow(|s| s.as_ref().unwrap().pools.needs_service_top_up(slot, target))
}

pub(in crate::engine) fn claimed(slot: ChildId) -> Option<Principal> {
    STATE.with_borrow(|s| s.as_ref().unwrap().pools.standby_claim(slot))
}

// A newly created spare has no observed working balance until management reports it.
pub(super) fn available(asset: &Asset) -> Option<(Principal, Option<u128>)> {
    match asset {
        Asset::Empty(id) => Some((*id, None)),
        Asset::Available(id, balance) => Some((*id, Some(*balance))),
        _ => None,
    }
}

pub(in crate::engine::sharding) fn reserve(
    pools: &mut super::Pools,
    slot: ChildId,
    generation: [u8; 32],
    selected: super::Acquisition,
) {
    if let super::Acquisition::Reserve {
        index,
        principal: id,
    } = selected
    {
        let asset = &mut pools.standby[index].1;
        assert_eq!(
            match &*asset {
                Asset::ReservedChild(id, raw) if *raw == slot.index() as u32 => Some(*id),
                other => available(other).map(|(id, _)| id),
            },
            Some(id),
            "selected spare changed"
        );
        *asset = Asset::Claimed(
            id,
            Allocation {
                slot: slot.index() as u32,
                generation,
            },
        );
    } else if pools.reserve_policy.is_some() {
        canic::logging::record(
            canic::logging::Level::Warn,
            "standby_pool",
            &format!(
                "pool empty; child {} scheduled for approved creation",
                slot.index()
            ),
        );
    }
}

// Called on admission to the ready inventory, never by an observation or retry.
fn log_surplus(pools: &super::Pools) {
    let Some(policy) = &pools.reserve_policy else {
        return;
    };
    let ready = pools
        .standby
        .iter()
        .enumerate()
        .filter(|(index, (_, asset))| pools.available_spare(*index, asset).is_some())
        .count();
    if ready > usize::from(policy.minimum_available) {
        canic::logging::record(
            canic::logging::Level::Info,
            "standby_pool",
            &format!(
                "{ready} ready canisters exceed target {}; surplus retained for operator action",
                policy.minimum_available
            ),
        );
    }
}

pub(super) fn released_binding(asset: &Asset) -> Option<(Principal, &Allocation)> {
    match asset {
        Asset::Released(id, allocation) | Asset::Reset(id, allocation, ..) => {
            Some((*id, allocation))
        }
        _ => None,
    }
}

/// Observe the original hub's receipt and withdraw the released allocation from worker lookup.
/// # Errors
/// Requires an exact live claim and an affirmative reply from the recorded worker hub.
/// # Panics
/// Requires Root's controller and opened custody.
pub async fn confirm_release(target: canic::sharding::ShardTarget) -> Result<(), StandbyPoolError> {
    let controller = api::caller();
    assert!(api::is_controller(&controller));
    let claimed = Asset::Claimed(target.shard, target.allocation.clone());
    let released = Asset::Released(target.shard, target.allocation.clone());
    let slot = ChildId::placement(target.allocation.slot as usize)
        .ok_or_else(|| StandbyPoolError::InvalidApproval("unknown worker slot".into()))?;
    if !ChildId::INSTANCES.contains(&slot) {
        return Err(StandbyPoolError::WrongAsset(
            "released worker allocation required".into(),
        ));
    }
    let already_released = |pools: &super::Pools| {
        pools.returns.iter().any(|r| r.target == target)
            || pools
                .standby
                .iter()
                .any(|(_, a)| released_binding(a) == Some((target.shard, &target.allocation)))
    };
    let hub = match STATE.with_borrow(|s| {
        let state = s.as_ref().unwrap();
        if already_released(&state.pools) {
            return Ok(None);
        }
        let (workers, actual) = state
            .pools
            .worker_at(slot)
            .ok_or_else(|| StandbyPoolError::NotConfigured("missing worker allowance".into()))?;
        workers
            .minimum_reuse_cycles()
            .map_err(|e| StandbyPoolError::NotConfigured(e.into()))?;
        if actual.generation != target.allocation.generation
            || actual.principal.as_deref() != Some(&target.shard.to_text())
        {
            return Err(StandbyPoolError::ApprovalConflict(
                "worker binding changed".into(),
            ));
        }
        Ok(Some(
            Principal::from_text(&workers.grant.hub).expect("approved worker hub"),
        ))
    })? {
        Some(binding) => binding,
        None => return Ok(()),
    };
    if !canic::method::call::<canic::sharding::standby::WorkerReleased>(hub, 10, &target)
        .await
        .map_err(|e| {
            StandbyPoolError::AwaitingConfirmation(format!("hub release unconfirmed: {e:?}"))
        })?
    {
        return Err(StandbyPoolError::AwaitingConfirmation(
            "hub still owns worker".into(),
        ));
    }
    authorize_change(controller)?;
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().unwrap();
        if already_released(&state.pools) {
            return Ok(());
        }
        let index = if let Some(index) = state.pools.standby.iter().position(|(_, a)| a == &claimed)
        {
            state.pools.standby[index].1 = released;
            index
        } else {
            let status = &state
                .journal
                .rows()
                .get(&slot)
                .ok_or_else(|| StandbyPoolError::WrongAsset("missing worker journal".into()))?
                .0;
            if status.phase != canic_management_protocol::Phase::Ready
                || status.attempts[0] != 1
                || status.worker.as_deref() != Some(target.shard.to_text().as_str())
            {
                return Err(StandbyPoolError::WrongAsset(
                    "missing original paid worker creation".into(),
                ));
            }
            state
                .pools
                .standby
                .push((Source::Worker(target.clone()), released));
            state.pools.standby.len() - 1
        };
        state
            .pool
            .put(&Key::Standby(ordinal(index)), &state.pools.standby[index]);
        Ok(())
    })
}

mod reset;
pub(super) use reset::observe_target;
pub use reset::reset;

mod shard;
pub(in crate::engine) use shard::Retirement;
#[cfg(feature = "role-issuer")]
pub use shard::retire;

/// Reserve a fresh refill for a permanent service; exact retries retain the principal.
/// # Errors
/// Refuses a conflicting slot, payment claim, or nonempty canister.
/// # Panics
/// Requires Root controller authority.
pub fn reserve_child(
    slot: ChildId,
    principal: Principal,
) -> Result<(), canic_management_protocol::Refusal> {
    use canic_management_protocol::Refusal;
    assert!(api::is_controller(&api::caller()));
    if super::super::store_maintenance::active() {
        return Err(Refusal::Occupied);
    }
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().expect("open Root");
        let count = state.service_count();
        let service_index = slot.service_index().ok_or(Refusal::Binding)?;
        let pools = &mut state.pools;
        if let Some((_, id)) = pools.reserved_child(slot) {
            return if id == principal {
                Ok(())
            } else {
                Err(Refusal::Occupied)
            };
        }
        if let Some(id) = pools.standby_claim(slot) {
            return if id == principal {
                Ok(())
            } else {
                Err(Refusal::Occupied)
            };
        }
        if pools.reservations.contains_key(&slot) {
            return Err(Refusal::Occupied);
        }
        if (service_index > count
            && ChildId::service(service_index - 1)
                .and_then(|prior| pools.reserved_child(prior))
                .is_none())
            || state
                .journal
                .rows()
                .get(&slot)
                .is_some_and(|j| j.0.approval.is_some())
        {
            return Err(Refusal::Binding);
        }
        let index = pools
            .standby
            .iter()
            .position(|(_, a)| *a == Asset::Empty(principal))
            .ok_or(Refusal::Binding)?;
        if pools.reserved_for_payment(index) {
            return Err(Refusal::Occupied);
        }
        pools.standby[index].1 = Asset::ReservedChild(principal, slot.index() as u32);
        state
            .pool
            .put(&Key::Standby(ordinal(index)), &pools.standby[index]);
        Ok(())
    })
}

#[cfg(test)]
mod creation_tests {
    use super::*;

    #[test]
    fn definitive_refusal_releases_capacity_and_replays_for_each_owner() {
        let mut pools = super::super::Pools::default();
        pools.standby.push((Source::Service(1), Asset::Issued));
        assert_eq!(pools.occupied_slots(), 1);
        for reply in [Err(Failure::Uncertain), Ok(vec![])] {
            assert!(creation_outcome(reply, Asset::Empty).is_err());
        }
        let rejected = creation_outcome(Err(Failure::Rejected(4)), Asset::Empty).unwrap();
        pools.standby[0].1 = rejected.clone();
        assert_eq!(pools.occupied_slots(), 0);
        assert_eq!(
            service::reservation_result(&rejected),
            Err(canic_management_protocol::Refusal::CreationRejected(4))
        );
        assert_eq!(
            refill_result(rejected),
            Err(StandbyPoolError::CreationRejected(4))
        );
        assert_eq!(service::reservation_result(&Asset::Issued), Ok(None));
    }
}
