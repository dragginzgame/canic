//! Reserve a permanent principal under one fleet-approved service creation.
use super::{
    Asset, ChildId, Key, MANAGEMENT_LIMITS, STATE, Source, api, create_args, management, mgmt,
    ordinal, reserved_cycles,
};
use crate::engine::sharding::{Acquisition, Pools, capacity};
use canic_management_protocol::{
    CREATION_CYCLES, Refusal, application::ServiceReservation, stored,
};

enum Reservation {
    Existing(Option<String>),
    Dispatch(usize),
}

pub(in crate::engine::sharding) fn validate_reservations(pools: &Pools) {
    for (&slot, (terms, index)) in &pools.reservations {
        assert!(
            slot.service_index().is_some()
                && terms
                    .creation
                    .validate(
                        &api::canister_self().to_text(),
                        terms.creation.execute_at_ns
                    )
                    .is_ok()
        );
        let (source, asset) = &pools.standby[*index as usize];
        let raw = slot.index() as u32;
        assert!(
            match asset {
                Asset::Issued => source == &Source::Service(raw),
                Asset::ReservedChild(_, id) => *id == raw,
                Asset::Claimed(_, claim) => claim.slot == raw,
                _ => false,
            },
            "service reservation lost its inventory binding"
        );
    }
}

/// Reserve once for this exact slot and approval. An unknown result keeps its debit.
/// # Errors
/// Refuses conflicting authority, an expired dispatch, or exhausted capacity.
/// # Panics
/// Requires Root controller authority and intact Root custody.
pub async fn reserve_service(
    slot: ChildId,
    terms: ServiceReservation,
) -> Result<Option<String>, Refusal> {
    assert!(api::is_controller(&api::caller()));
    let maintenance = crate::engine::store_maintenance::active();
    let reserve = reserved_cycles();
    let reservation = STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("open Root");
        if let Some((original, index)) = state.pools.reservations.get(&slot) {
            if original != &terms {
                return Err(Refusal::Binding);
            }
            let principal = match &state.pools.standby[*index as usize].1 {
                Asset::Issued => None,
                Asset::ReservedChild(id, _) | Asset::Claimed(id, _) => Some(id.to_text()),
                _ => panic!("service reservation custody"),
            };
            return Ok(Reservation::Existing(principal));
        }
        if maintenance {
            return Err(Refusal::Occupied);
        }
        let index = slot.service_index().ok_or(Refusal::Binding)?;
        let bootstrap = state.metadata.bootstrap.ok_or(Refusal::Binding)?;
        if index >= bootstrap.services as usize
            || state
                .journal
                .rows()
                .get(&slot)
                .is_some_and(|j| j.0.approval.is_some())
            || state.pools.reserved_child(slot).is_some()
        {
            return Err(Refusal::Binding);
        }
        let now = api::time();
        terms
            .creation
            .validate(&api::canister_self().to_text(), now)?;
        if now < terms.creation.execute_at_ns {
            return Err(Refusal::Time);
        }
        let acquisition = state.pools.acquisition().map_err(|_| Refusal::Occupied)?;
        if ic_platform_runtime::raw::liquid_cycle_balance()
            < reserve + u128::from(acquisition.attachment())
        {
            return Err(Refusal::Reserve);
        }
        if state.pools.capacity.is_none() {
            capacity::initialize(
                state,
                stored::SubnetCapacity {
                    root: api::canister_self().to_text(),
                    max_children: bootstrap.max_children,
                    allow_large_subnet: bootstrap.allow_large_subnet,
                },
                usize::from(matches!(acquisition, Acquisition::Create)),
            )?;
        }
        let pools = &mut state.pools;
        let raw = slot.index() as u32;
        let (index, decision) = match acquisition {
            Acquisition::Reserve { index, principal } => {
                pools.standby[index].1 = Asset::ReservedChild(principal, raw);
                (index, Reservation::Existing(Some(principal.to_text())))
            }
            Acquisition::Create => {
                let index = pools.standby.len();
                pools.standby.push((Source::Service(raw), Asset::Issued));
                (index, Reservation::Dispatch(index))
            }
        };
        pools.reservations.insert(
            slot,
            (terms, u32::try_from(index).expect("inventory ordinal")),
        );
        state
            .pool
            .put(&Key::ServiceReservation(slot), &pools.reservations[&slot]);
        state
            .pool
            .put(&Key::Standby(ordinal(index)), &pools.standby[index]);
        Ok(decision)
    })?;
    let index = match reservation {
        Reservation::Existing(id) => return Ok(id),
        Reservation::Dispatch(index) => index,
    };
    let result = management(
        "create_canister",
        create_args(),
        u128::from(CREATION_CYCLES),
    )
    .await;
    let Some(id) = result
        .ok()
        .and_then(|bytes| mgmt::decode_created(&bytes, MANAGEMENT_LIMITS).ok())
        .map(|r| r.canister_id)
    else {
        return Ok(None);
    };
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().expect("open Root");
        let row = &mut state.pools.standby[index];
        assert_eq!(row, &(Source::Service(slot.index() as u32), Asset::Issued));
        row.1 = Asset::ReservedChild(id, slot.index() as u32);
        state.pool.put(&Key::Standby(ordinal(index)), row);
    });
    Ok(Some(id.to_text()))
}
