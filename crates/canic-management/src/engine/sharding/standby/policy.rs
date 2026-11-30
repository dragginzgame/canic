//! Fleet refill policy and per-principal adoption reservations.
use super::super::{Key, ordinal};
use super::{Asset, Refill, STATE, Source, api, available, create_issued, reserved_cycles};
use crate::engine::{MANAGEMENT_LIMITS, sharding};
use canic::sharding::standby::StandbyPoolError;
use canic_management_protocol::{CREATION_CYCLES, stored::StandbyPolicy};
use ic_platform_protocol::{management as mgmt, placement};
use ic_platform_runtime::call::{Call, Outcome, Wait};
use ic_platform_types::Principal;
use ic_timers::{Lifetime, Observation, Once, OnceDemand, OnceNext, OnceResult};
use std::cell::RefCell;

thread_local! {
    static TIMER: RefCell<Option<Once>> = const { RefCell::new(None) };
}

pub(in crate::engine) fn validate(p: &StandbyPolicy, cap: u32) -> Result<(), StandbyPoolError> {
    let cap = cap.min(u32::from(
        canic_management_protocol::stored::MAX_STANDBY_POOL_ENTRIES,
    )) as u8;
    if p.root != api::canister_self().to_text()
        || p.minimum_available > cap
        || p.maximum_creations > cap
        || p.expires_at_ns == 0
    {
        return Err(StandbyPoolError::InvalidApproval(
            "standby pool bounds differ from the addressed Root and subnet ceiling".into(),
        ));
    }
    Ok(())
}

/// Retain standing refill terms and arm a demand-driven fill.
/// # Errors
/// Refuses changed terms, competing custody and capacity overflow.
/// # Panics
/// Requires an opened Root and its controller.
pub fn configure(policy: StandbyPolicy) -> Result<(), StandbyPoolError> {
    assert!(api::is_controller(&api::caller()));
    sharding::admit_pool_change(false)
        .map_err(|e| StandbyPoolError::CustodyOccupied(format!("{e:?}")))?;
    STATE.with_borrow_mut(|s| -> Result<(), StandbyPoolError> {
        let s = s.as_mut().unwrap();
        let pools = &mut s.pools;
        let cap = pools
            .capacity
            .as_ref()
            .ok_or_else(|| StandbyPoolError::Capacity("configure subnet capacity first".into()))?
            .max_children;
        validate(&policy, cap)?;
        if pools
            .reserve_policy
            .as_ref()
            .is_some_and(|old| old != &policy)
        {
            return Err(StandbyPoolError::ApprovalConflict(
                "standby pool approval differs".into(),
            ));
        }
        pools.reserve_policy = Some(policy);
        s.pool
            .put(&Key::StandbyPolicy, pools.reserve_policy.as_ref().unwrap());
        Ok(())
    })?;
    wake();
    Ok(())
}

/// Reserve the exact candidate before any handoff. Retries observe the retained row.
/// # Errors
/// Refuses conflicting provenance, occupied capacity and unresolved custody.
/// # Panics
/// Requires an opened Root and its controller.
pub async fn adopt(
    candidate: &canic_management_protocol::stored::StandbyImport,
    check_grant: fn(Principal) -> Result<(), String>,
) -> Result<Asset, StandbyPoolError> {
    let caller = api::caller();
    assert!(api::is_controller(&caller));
    let parse = |text: &str| {
        text.parse::<Principal>()
            .ok()
            .filter(|p| {
                p.to_text() == text && p.as_slice().last() == Some(&1) && *p != api::canister_self()
            })
            .ok_or_else(|| {
                StandbyPoolError::InvalidApproval(format!("invalid adoption principal {text}"))
            })
    };
    let id = parse(&candidate.principal)?;
    let former = candidate.previous_root.as_deref().map(parse).transpose()?;
    if former == Some(id) {
        return Err(StandbyPoolError::InvalidApproval(
            "candidate cannot be its own former Root".into(),
        ));
    }
    let verify = candidate.already_held
        && STATE.with_borrow(|s| {
            !s.as_ref()
                .unwrap()
                .pools
                .standby
                .iter()
                .any(|(source, _)| matches!(source,Source::Imported(p,..) if *p==id))
        });
    if verify {
        if former.is_some() {
            return Err(StandbyPoolError::WrongAsset(
                "former Root must release the candidate before destination custody".into(),
            ));
        }
        verify_candidate(id, candidate.minimum_cycles, caller).await?;
    }
    check_grant(id).map_err(StandbyPoolError::CustodyOccupied)?;
    sharding::admit_pool_change(true)
        .map_err(|e| StandbyPoolError::CustodyOccupied(format!("{e:?}")))?;
    STATE.with_borrow_mut(|s| {
        let s = s.as_mut().unwrap();
        let pools = &mut s.pools;
        for (source, asset) in &pools.standby {
            if let Source::Imported(p, original, floor) = source
                && *p == id
            {
                if former != *original || *floor != candidate.minimum_cycles {
                    return Err(StandbyPoolError::ApprovalConflict(
                        "previous Root or balance floor differs from original adoption".into(),
                    ));
                }
                return Ok(asset.clone());
            }
        }
        let used = if pools.capacity.is_some() {
            pools.occupied_slots()
        } else {
            s.admitted
        };
        if used >= candidate.max_children as usize || (pools.capacity.is_some() && pools.full()) {
            return Err(StandbyPoolError::Capacity(
                "no remaining subnet capacity".into(),
            ));
        }
        if pools
            .standby
            .iter()
            .any(|(_, a)| matches!(a, Asset::Issued))
            || s.journal
                .rows()
                .values()
                .any(|j| j.0.attempts[0] > 0 && j.0.worker.is_none())
        {
            return Err(StandbyPoolError::CustodyOccupied(
                "unresolved creation prevents proving import uniqueness".into(),
            ));
        }
        let text = &candidate.principal;
        if s.journal
            .rows()
            .values()
            .any(|j| j.0.worker.as_ref() == Some(text))
            || s.artifact
                .rows()
                .values()
                .filter_map(|a| a.sources())
                .any(|a| a.creation.reference.store == *text)
            || pools.standby.iter().any(|(_, a)| match a {
                Asset::Issued => false,
                Asset::ReservedChild(id, _)
                | Asset::Transfer(id, ..)
                | Asset::AwaitingRelease(id)
                | Asset::Empty(id)
                | Asset::Quarantined(id, _)
                | Asset::AwaitingHandoff(id)
                | Asset::Available(id, _)
                | Asset::Claimed(id, _)
                | Asset::Released(id, _)
                | Asset::Reset(id, ..) => id.to_text() == *text,
            })
        {
            return Err(StandbyPoolError::CustodyOccupied(
                "import principal already belongs to this fleet".into(),
            ));
        }
        let floor = pools
            .reserve_policy
            .as_ref()
            .map_or(std::num::NonZeroU64::MIN, |p| p.minimum_import_cycles);
        if candidate.minimum_cycles < floor {
            return Err(StandbyPoolError::BalanceBelowMinimum(format!(
                "adoption requests a floor of {} cycles; Root requires at least {floor}",
                candidate.minimum_cycles
            )));
        }
        if pools.capacity.is_none() {
            // First adoption reuses the installation ceiling and includes all previously admitted services.
            let bootstrap = s.metadata.bootstrap;
            let capacity = canic_management_protocol::stored::SubnetCapacity {
                root: api::canister_self().to_text(),
                max_children: bootstrap.map_or(
                    canic_management_protocol::stored::DEFAULT_SUBNET_CHILD_LIMIT,
                    |b| b.max_children,
                ),
                allow_large_subnet: bootstrap.is_some_and(|b| b.allow_large_subnet),
            };
            sharding::capacity::initialize(s, capacity, 1).map_err(|e| {
                StandbyPoolError::Capacity(format!("subnet ceiling prevents adoption: {e:?}"))
            })?;
        }
        let pools = &mut s.pools;
        let asset = if verify {
            Asset::Quarantined(
                id,
                api::time().saturating_add(canic::topology::attestation::LIFETIME_NS),
            )
        } else if former.is_some() {
            Asset::AwaitingRelease(id)
        } else {
            Asset::AwaitingHandoff(id)
        };
        let i = pools.standby.len();
        pools.standby.push((
            Source::Imported(id, former, candidate.minimum_cycles),
            asset.clone(),
        ));
        s.pool.put(&Key::Standby(ordinal(i)), &pools.standby[i]);
        Ok(asset)
    })
}

/// Uncertified aggregate report; uses the same eligibility rules as the refill timer.
#[must_use]
pub fn spare_counts() -> Option<canic_management_protocol::stored::SpareCounts> {
    use canic_management_protocol::stored::{RefillStatus, SpareCounts};
    STATE.with_borrow(|s| {
        let pools = &s.as_ref()?.pools;
        let mut ready = 0;
        let mut issued = 0;
        let mut paid = 0;
        for (index, (source, asset)) in pools.standby.iter().enumerate() {
            ready += u32::from(available(asset).is_some() && !pools.reserved_for_payment(index));
            issued += u32::from(matches!(asset, Asset::Issued));
            paid += u8::from(matches!(source, Source::Automatic(_)));
        }
        let Some(p) = &pools.reserve_policy else {
            return Some(SpareCounts {
                ready,
                creations_used: paid,
                min_available_spares: 0,
                maximum_creations: 0,
                refill: RefillStatus::Unconfigured,
            });
        };
        let refill = if ready >= u32::from(p.minimum_available) {
            RefillStatus::AtTarget
        } else if ready + issued >= u32::from(p.minimum_available) {
            RefillStatus::AwaitingCreation
        } else if paid >= p.maximum_creations {
            RefillStatus::AllowanceSpent
        } else if pools.full() {
            RefillStatus::SubnetFull
        } else if api::time() >= p.expires_at_ns {
            RefillStatus::Expired
        } else if sharding::admit_pool_change(false).is_err() {
            RefillStatus::Occupied
        } else if ic_platform_runtime::raw::liquid_cycle_balance()
            < reserved_cycles() + u128::from(CREATION_CYCLES)
        {
            RefillStatus::Underfunded
        } else {
            RefillStatus::Due
        };
        Some(SpareCounts {
            ready,
            min_available_spares: p.minimum_available,
            creations_used: paid,
            maximum_creations: p.maximum_creations,
            refill,
        })
    })
}

fn demand() -> Option<Refill> {
    let expires_at_ns =
        STATE.with_borrow(|s| Some(s.as_ref()?.pools.reserve_policy.as_ref()?.expires_at_ns))?;
    let counts = spare_counts()?;
    if counts.refill != canic_management_protocol::stored::RefillStatus::Due {
        return None;
    }
    Some(Refill {
        root: api::canister_self(),
        sequence: counts.creations_used,
        cycles: CREATION_CYCLES,
        expires_at_ns,
    })
}

async fn step() -> OnceResult {
    let mut observation = Observation::NoWork;
    if let Some(input) = demand() {
        let source = Source::Automatic(input);
        let index = STATE.with_borrow_mut(|s| {
            let s = s.as_mut().unwrap();
            let index = s.pools.standby.len();
            s.pools.standby.push((source.clone(), Asset::Issued));
            s.pool
                .put(&Key::Standby(ordinal(index)), &s.pools.standby[index]);
            index
        });
        observation = if create_issued(index, source).await.is_ok() {
            Observation::Success
        } else {
            Observation::ExpectedFailure
        };
    }
    OnceResult {
        observation,
        next: demand().map_or(OnceNext::Stop, |_| OnceNext::At(api::time())),
    }
}

pub(in crate::engine) fn wake() {
    if demand().is_none() {
        return;
    }
    TIMER.with_borrow_mut(|t| {
        let timer = t.get_or_insert_with(|| {
            ic_timers::bind_once(["canic", "reserve", "fill"], Lifetime::Retained, step)
                .expect("standby pool timer")
        });
        timer
            .set(OnceDemand::At(api::time()))
            .expect("schedule standby pool refill");
    });
}

pub(super) async fn subnet(id: Principal) -> Result<Principal, StandbyPoolError> {
    let registry = "rwlgt-iiaaa-aaaaa-aaaaa-cai".parse().expect("NNS Registry");
    let args = placement::encode_get_subnet_for_canister_args(id, 256)
        .map_err(|_| StandbyPoolError::InvalidObservation("invalid lookup".into()))?;
    let reply = Call::new(
        registry,
        "get_subnet_for_canister",
        Wait::Bounded { seconds: 10 },
    )
    .owned_args(args)
    .execute()
    .await
    .map_err(|_| StandbyPoolError::InvalidObservation("registry unavailable".into()))?;
    if let Outcome::Reply(bytes) = reply.into_parts().0
        && let Ok(placement::PlacementResult::Ok(row)) =
            placement::decode_get_subnet_for_canister_response(&bytes, MANAGEMENT_LIMITS)
        && let Some(subnet) = row.subnet_id
    {
        return Ok(subnet);
    }
    Err(StandbyPoolError::InvalidObservation(
        "registry did not establish placement".into(),
    ))
}

/// Restrict import requests to the controller and declared former Roots.
/// # Errors
/// Refuses callers without a handoff role.
pub fn import_caller() -> Result<(), &'static str> {
    let caller = api::caller();
    if api::is_controller(&caller)
        || STATE.with_borrow(|s| {
            s.as_ref().is_some_and(|s| {
                s.pools.standby.iter().any(
                |(source, _)| matches!(source, Source::Imported(_, Some(old), _) if *old==caller),
            )
            })
        })
    {
        Ok(())
    } else {
        Err("controller or former Root required")
    }
}

/// Read the candidate-specific release record without advancing the handoff.
/// # Errors
/// Only the former Root declared for this candidate may observe it.
pub fn handoff_status(id: Principal) -> Result<Asset, StandbyPoolError> {
    STATE.with_borrow(|s| {
        let pools = &s
            .as_ref()
            .ok_or_else(|| StandbyPoolError::NotConfigured("Root not opened".into()))?
            .pools;
        pools.standby.iter().find(|(source, _)| matches!(source, Source::Imported(p, Some(old), _) if *p==id && *old==api::caller()))
            .map(|(_, asset)| asset.clone())
            .ok_or_else(|| StandbyPoolError::WrongAsset("missing import custody".into()))
    })
}

/// Observe sole empty custody, retain a two-hour cutoff, and admit after a second observation.
/// # Errors
/// Requires a named surplus principal on Root's subnet with a sufficient balance.
/// # Panics
/// Requires an opened Root and its controller.
pub async fn import(id: Principal) -> Result<Asset, StandbyPoolError> {
    let caller = api::caller();
    let (index, before, floor, former) = STATE.with_borrow(|s| {
        let pools = &s.as_ref().unwrap().pools;
        pools
            .standby
            .iter()
            .enumerate()
            .find_map(|(index, (source, asset))| match source {
                Source::Imported(p, old, floor) if *p == id => {
                    Some((index, asset.clone(), *floor, *old == Some(caller)))
                }
                _ => None,
            })
            .ok_or_else(|| {
                StandbyPoolError::WrongAsset("principal has no adoption reservation".into())
            })
    })?;
    if former && matches!(before, Asset::AwaitingRelease(_)) {
        sharding::admit_pool_change(false)
            .map_err(|e| StandbyPoolError::CustodyOccupied(format!("{e:?}")))?;
        return STATE.with_borrow_mut(|s| {
            let s = s.as_mut().unwrap();
            s.pools.standby[index].1 = Asset::AwaitingHandoff(id);
            s.pool
                .put(&Key::Standby(ordinal(index)), &s.pools.standby[index]);
            Ok(Asset::AwaitingHandoff(id))
        });
    }
    if !api::is_controller(&caller) {
        return if former {
            Ok(before)
        } else {
            Err(StandbyPoolError::Unauthorized("wrong former Root".into()))
        };
    }
    match before {
        Asset::AwaitingHandoff(_) => {}
        Asset::Quarantined(_, deadline) if api::time() >= deadline => {}
        _ => return Ok(before),
    }
    let balance = verify_candidate(id, floor, caller).await?;
    sharding::admit_pool_change(false)
        .map_err(|e| StandbyPoolError::CustodyOccupied(format!("{e:?}")))?;
    STATE.with_borrow_mut(|s| {
        let s = s.as_mut().unwrap();
        let entry = &mut s.pools.standby[index].1;
        if *entry == before {
            *entry = if matches!(before, Asset::AwaitingHandoff(_)) {
                Asset::Quarantined(
                    id,
                    api::time().saturating_add(canic::topology::attestation::LIFETIME_NS),
                )
            } else {
                Asset::Available(id, balance)
            };
            let result = entry.clone();
            if available(&result).is_some() {
                super::log_surplus(&s.pools);
            }
            s.pool
                .put(&Key::Standby(ordinal(index)), &s.pools.standby[index]);
            Ok(result)
        } else {
            Ok(entry.clone())
        }
    })
}

async fn verify_candidate(
    id: Principal,
    floor: std::num::NonZeroU64,
    caller: Principal,
) -> Result<u128, StandbyPoolError> {
    let root_subnet = subnet(api::canister_self()).await?;
    let candidate_subnet = subnet(id).await?;
    if root_subnet != candidate_subnet {
        return Err(StandbyPoolError::WrongSubnet(format!(
            "cannot import {id}: registry reports subnet {candidate_subnet}, but Root requires {root_subnet}"
        )));
    }
    let args = mgmt::CanisterArgs { canister_id: id }
        .encode(256)
        .expect("principal");
    let (status, balance) = super::reset::observe_target(&args).await?;
    if !api::is_controller(&caller) {
        return Err(StandbyPoolError::Unauthorized(
            "import caller no longer controls Root".into(),
        ));
    }
    if status.module_hash.is_some() {
        return Err(StandbyPoolError::WrongAsset(format!(
            "cannot import {id}: candidate still has installed code"
        )));
    }
    if status.status != ic_platform_protocol::management_snapshots::Status::Running {
        return Err(StandbyPoolError::WrongAsset(format!(
            "cannot import {id}: candidate must be running, observed {:?}",
            status.status
        )));
    }
    if balance < u128::from(floor.get()) {
        return Err(StandbyPoolError::BalanceBelowMinimum(format!(
            "cannot import {id}: balance {balance} cycles is below the approved minimum {}",
            floor.get()
        )));
    }
    Ok(balance)
}
