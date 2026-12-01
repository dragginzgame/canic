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
    CREATION_CYCLES, children::ChildId, stored::MAX_STANDBY_POOL_ENTRIES,
};
use ic_platform_protocol::management as mgmt;
use ic_platform_types::Principal;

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
        !pools.retirements.values().any(|r| {
            r.target().shard == receiver
                && r.phase != canic_management_protocol::stored::RetirementPhase::Returned
        }) && !pools.standby.iter().any(|(_, asset)| match asset {
            Asset::ReservedChild(id, _)
            | Asset::Transfer(id, ..)
            | Asset::AwaitingRelease(id)
            | Asset::AwaitingHandoff(id)
            | Asset::Quarantined(id, _)
            | Asset::Empty(id)
            | Asset::Available(id, _)
            | Asset::Released(id, _)
            | Asset::Reset(id, ..) => *id == receiver,
            _ => false,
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
            let (id, state) = match asset {
                Asset::Issued => (None, "creation issued"),
                Asset::Empty(id) | Asset::Available(id, _) => (
                    Some(id),
                    if pools.reserved_for_payment(index) {
                        "reserved for payment"
                    } else {
                        "ready"
                    },
                ),
                Asset::Claimed(id, _) => (Some(id), "claimed"),
                Asset::Released(id, _) => (Some(id), "released"),
                Asset::Reset(id, ..) => (Some(id), "reset in progress"),
                Asset::AwaitingHandoff(id) => (Some(id), "awaiting handoff"),
                Asset::AwaitingRelease(id) => (Some(id), "awaiting release"),
                Asset::Quarantined(id, _) => (Some(id), "quarantined"),
                Asset::Transfer(id, _, _, phase) => (
                    Some(id),
                    match phase {
                        canic::sharding::standby::TransferPhase::Confirmed => "transferred",
                        _ => "transfer in progress",
                    },
                ),
                Asset::ReservedChild(id, _) => (Some(id), "reserved for service"),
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
                principal: id.map(Principal::to_text),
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
                        Ok(asset.clone())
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
    let id = create_for_issued_row(index, source, cycles, Asset::Empty)
        .await
        .map_err(|e| StandbyPoolError::RefillIssued(format!("refill issued: {e}")))?;
    STATE.with_borrow(|s| log_surplus(&s.as_ref().unwrap().pools));
    Ok(Asset::Empty(id))
}

// The caller has already retained the debit and its inventory row. An uncertain
// response leaves that row issued so another request cannot replace the debit.
async fn create_for_issued_row(
    index: usize,
    source: Source,
    cycles: u64,
    asset: impl FnOnce(Principal) -> Asset,
) -> Result<Principal, String> {
    let bytes = management("create_canister", create_args(), u128::from(cycles))
        .await
        .map_err(|e| format!("{e:?}"))?;
    let id = mgmt::decode_created(&bytes, MANAGEMENT_LIMITS)
        .map_err(|_| "unreadable principal".to_string())?
        .canister_id;
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().expect("open Root");
        let entry = &mut state.pools.standby[index];
        assert_eq!(entry, &(source, Asset::Issued));
        entry.1 = asset(id);
        state.pool.put(&Key::Standby(ordinal(index)), entry);
    });
    Ok(id)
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
        .filter(|(_, asset)| available(asset).is_some())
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
