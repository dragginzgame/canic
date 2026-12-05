//! Independent hub grants and shared-shard placement over Store-backed child effects.
mod capacity;
mod drain;
pub mod funding;
pub mod payment;
mod persistence;
#[cfg(feature = "auth")]
mod receiver;
mod rows;
#[cfg(feature = "auth")]
pub(super) use receiver::{check_receiver_pool, enroll_verified};
use rows::{Key, ordinal};
mod singleton;
pub use singleton::configure_singleton;
pub mod standby;
#[cfg(test)]
mod tests;
mod workers;
pub use capacity::{configure_subnet_capacity, increase_pool_limit};
pub use drain::release_child_allocation;
pub(super) use rows::PlacementRows;
pub use workers::{configure_workers, lookup_worker};

use super::{STATE, api, delivery, snapshot};
use crate::{
    placement::{self, score, select},
    storage::Artifact,
};
use canic::sharding::{Allocation, Placement};
use canic_management_protocol::{
    Approval, CREATION_CYCLES, Phase, Refusal,
    children::ChildId,
    stored::{self, ShardPool},
};
use ic_platform_types::Principal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Width of the retained shard ledger. Entries follow SHARDS order, independent
// of the raw slot used in child journals and approvals.
const SLOT_COUNT: usize = 16;

fn shard_index(slot: ChildId) -> usize {
    ChildId::SHARDS
        .iter()
        .position(|id| *id == slot)
        .expect("shared shard slot")
}

#[derive(Serialize, Deserialize)]
struct Ledger {
    ordinals: Vec<ChildId>,
    approval: ShardPool,
    increases: Vec<u8>,
    generations: [Option<[u8; 32]>; SLOT_COUNT],
    principals: [Option<String>; SLOT_COUNT],
}

impl Ledger {
    fn allocated_slots(&self) -> impl Iterator<Item = ChildId> {
        ChildId::SHARDS
            .into_iter()
            .filter(|slot| self.generations[shard_index(*slot)].is_some())
    }
}

#[derive(Default)]
pub(super) struct Pools {
    receipts: crate::funding::receipts::History,
    evacuated: std::collections::BTreeSet<ChildId>,
    funding: BTreeMap<ChildId, funding::Grant>,
    startup_deposits: BTreeMap<ChildId, funding::StartupDeposit>,
    quotes: BTreeMap<payment::Owner, payment::Reservation>,
    payments: BTreeMap<[u8; 32], payment::Receipt>,
    returns: Vec<standby::Returned>,
    pub(super) retirements: BTreeMap<ChildId, standby::Retirement>,
    reserve_policy: Option<stored::StandbyPolicy>,
    permanent: std::collections::BTreeSet<ChildId>,
    draining: BTreeMap<ChildId, [u8; 32]>,
    shards: BTreeMap<String, Ledger>,
    capacity: Option<stored::SubnetCapacity>,
    instance_increases: Vec<u8>,
    instances: Option<stored::InstancePool>,
    projects: Vec<ProjectClaim>,
    project_by_request: BTreeMap<[u8; 32], usize>,
    singleton: Option<singleton::Registry>,
    workers: BTreeMap<String, workers::Workers>,
    standby: standby::Inventory,
    pub(super) reservations: BTreeMap<
        ChildId,
        (
            canic_management_protocol::application::ServiceReservation,
            u32,
        ),
    >,
}

#[derive(Serialize, Deserialize)]
struct ProjectClaim {
    request: [u8; 32],
    generation: [u8; 32],
    principal: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Acquisition {
    Reserve { index: usize, principal: Principal },
    Create,
}

impl Acquisition {
    pub(super) fn attachment(self, creation_cycles: u64) -> u64 {
        match self {
            Self::Reserve { .. } => 0,
            Self::Create => creation_cycles,
        }
    }
}

impl Pools {
    fn append_project(&mut self, claim: ProjectClaim) -> usize {
        let index = self.projects.len();
        assert!(
            self.project_by_request
                .insert(claim.request, index)
                .is_none(),
            "duplicate creation request"
        );
        self.projects.push(claim);
        index
    }

    pub(super) fn shard_pool_name(&self, slot: ChildId) -> Option<&str> {
        self.shard_at(slot)
            .map(|ledger| ledger.approval.pool.as_str())
    }

    fn shard_at(&self, slot: ChildId) -> Option<&Ledger> {
        let index = ChildId::SHARDS.iter().position(|id| *id == slot)?;
        self.shards
            .values()
            .find(|ledger| ledger.generations.get(index).is_some_and(Option::is_some))
    }

    pub(super) fn reserved_child(&self, slot: ChildId) -> Option<(usize, Principal)> {
        self.standby
            .iter()
            .enumerate()
            .find_map(|(index, (_, asset))| match asset {
                canic::sharding::standby::Asset::ReservedChild(id, raw)
                    if *raw == slot.index() as u32 =>
                {
                    Some((index, *id))
                }
                _ => None,
            })
    }

    pub(super) fn acquisition(&self) -> Result<Acquisition, Placement> {
        if let Some((index, (principal, _))) = self
            .standby
            .iter()
            .enumerate()
            .filter_map(|(index, (_, asset))| Some((index, self.available_spare(index, asset)?)))
            .min_by_key(|(_, (id, balance))| (balance.is_none(), *balance, *id))
        {
            Ok(Acquisition::Reserve { index, principal })
        } else if self.full() {
            Err(Placement::Full)
        } else {
            Ok(Acquisition::Create)
        }
    }

    fn available_spare(
        &self,
        index: usize,
        asset: &canic::sharding::standby::Asset,
    ) -> Option<(Principal, Option<u128>)> {
        standby::available(asset).filter(|_| !self.reserved_for_payment(index))
    }

    fn reserved_for_payment(&self, index: usize) -> bool {
        self.quotes
            .values()
            .any(|q| q.index == Some(index) && api::time() < q.deadline)
    }

    fn pool_limit(&self) -> u8 {
        u8::try_from(self.subnet_limit()).unwrap_or(u8::MAX)
    }

    fn subnet_limit(&self) -> u32 {
        self.capacity
            .as_ref()
            .map_or(stored::DEFAULT_SUBNET_CHILD_LIMIT, |c| c.max_children)
    }

    fn shard_slots(&self, ledger: &Ledger) -> Vec<ChildId> {
        let limit = usize::from(
            ledger
                .increases
                .last()
                .copied()
                .unwrap_or(ledger.approval.max_shards),
        );
        let mut slots: Vec<_> = ledger.allocated_slots().collect();
        let free = limit.saturating_sub(slots.len());
        slots.extend(
            ChildId::SHARDS
                .into_iter()
                .filter(|slot| self.shard_at(*slot).is_none())
                .take(free),
        );
        slots
    }

    fn instance_slots(&self, grant: &stored::InstancePool) -> &'static [ChildId] {
        let count = self
            .instance_increases
            .last()
            .copied()
            .unwrap_or(grant.max_instances);
        &ChildId::INSTANCES[..usize::from(count)]
    }

    pub(super) fn scheduled_spares(&self, journals: &BTreeMap<ChildId, super::Journal>) -> u128 {
        use canic::sharding::standby::Asset;
        // Only inventory and retired shard identities can own a standby claim.
        self.standby
            .iter()
            .filter_map(|(_, asset)| match asset {
                Asset::Claimed(_, a) | Asset::Released(_, a) | Asset::Reset(_, a, ..) => {
                    Some(ChildId::from_raw(a.slot))
                }
                _ => None,
            })
            .chain(self.retirements.keys().copied())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter(|slot| {
                journals
                    .get(slot)
                    .is_some_and(|j| j.0.phase == Phase::Scheduled)
                    && self.standby_claim(*slot).is_some()
            })
            .map(|slot| {
                let cycles = journals[&slot]
                    .0
                    .approval
                    .as_ref()
                    .expect("scheduled approval")
                    .creation_cycles;
                if cycles == CREATION_CYCLES
                    || self.created_for_service(slot)
                    || self.startup_deposits.contains_key(&slot)
                {
                    u128::from(cycles)
                } else {
                    0
                }
            })
            .sum()
    }

    pub(super) fn reserved_service_cycles(&self, slot: ChildId) -> Option<u64> {
        self.reservations
            .get(&slot)
            .map(|(terms, _)| terms.creation.creation_cycles)
    }

    fn created_for_service(&self, slot: ChildId) -> bool {
        self.reservations.get(&slot).is_some_and(|(_, index)| {
            self.standby[*index as usize].0
                == canic::sharding::standby::Source::Service(slot.index() as u32)
        })
    }

    pub(super) fn standby_claim(&self, slot: ChildId) -> Option<Principal> {
        use canic::sharding::standby::{Asset, Source};
        for (origin, asset) in &self.standby {
            if let Asset::Claimed(id, allocation)
            | Asset::Released(id, allocation)
            | Asset::Reset(id, allocation, ..) = asset
                && allocation.slot == slot.index() as u32
            {
                let donated = matches!(origin, Source::Worker(t) | Source::Shard(t) if t.allocation == *allocation);
                return (!donated).then_some(*id);
            }
        }
        // The original shard journal survives return. Its paid creation stays charged
        // even after another allocation claims the principal.
        let retirement = self.retirements.get(&slot)?;
        if !self.archived(slot) {
            return None;
        }
        let target = retirement.target();
        let donated = self
            .standby
            .iter()
            .any(|(source, _)| matches!(source, Source::Shard(original) if original == &target));
        (!donated).then_some(target.shard)
    }

    pub(super) fn archived(&self, slot: ChildId) -> bool {
        self.retirements
            .get(&slot)
            .is_some_and(|r| r.phase == stored::RetirementPhase::Returned)
    }

    pub(super) fn withdrawn(&self, slot: ChildId) -> bool {
        self.retirements.contains_key(&slot)
            || self.standby.iter().any(|(_, asset)| {
                standby::released_binding(asset).is_some_and(|(_, a)| a.slot == slot.index() as u32)
            })
    }
}

fn valid_limits(a: &ShardPool) -> bool {
    (1..=stored::MAX_SHARDS).contains(&a.max_shards) && !a.pool.is_empty() && a.pool.len() <= 64
}

// The approved parent and Root must agree through every recognized envelope.
fn check_shard_topology(grant: &ShardPool) -> Result<Option<canic::topology::Install>, Refusal> {
    let topology = canic::topology::Install::approved(grant.arguments.as_slice())
        .map_err(|_| Refusal::Binding)?;
    if let Some(install) = &topology
        && (install.root.to_text() != grant.root || install.parent.to_text() != grant.hub)
    {
        return Err(Refusal::Binding);
    }
    Ok(topology)
}

pub(crate) fn occupied() -> bool {
    STATE.with_borrow(|s| {
        s.as_ref().is_some_and(|s| {
            s.pools.capacity.is_some() || !s.pools.shards.is_empty() || s.pools.instances.is_some()
        })
    })
}

pub(crate) fn snapshot_eligible(slot: ChildId) -> bool {
    STATE.with_borrow(|s| {
        let pools = &s.as_ref().expect("open engine").pools;
        pools.permanent.contains(&slot)
            || (pools.capacity.is_none() && pools.shards.is_empty() && pools.instances.is_none())
    })
}

/// Ordinary staging is available alongside placement only under an explicit backstop.
pub(crate) fn has_capacity() -> bool {
    STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.pools.capacity.is_some()))
}

fn retain_permanent(state: &mut super::State, slot: ChildId) {
    if state.pools.permanent.insert(slot) {
        state.pool.put(&Key::Permanent(slot), &());
    }
}

pub(super) fn retain_child(
    slot: ChildId,
    generation: [u8; 32],
    origin: super::Origin,
    selected: Acquisition,
) {
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().expect("open Root");
        if state.pools.capacity.is_some() {
            if matches!(origin, super::Origin::Permanent(_)) {
                retain_permanent(state, slot);
            }
            standby::reserve(&mut state.pools, slot, generation, selected);
            if let Acquisition::Reserve { index, .. } = selected {
                state
                    .pool
                    .put(&Key::Standby(ordinal(index)), &state.pools.standby[index]);
            }
        }
    });
    standby::policy::wake();
}

pub(super) fn worker_generation(slot: ChildId) -> Option<[u8; 32]> {
    STATE.with_borrow(|s| {
        s.as_ref()?
            .pools
            .worker_at(slot)
            .map(|(_, claim)| claim.generation)
    })
}

impl Pools {
    fn caller_pool(&self, pool: &str) -> &Ledger {
        self.shards
            .get(pool)
            .filter(|ledger| ledger.approval.hub == api::caller().to_text())
            .expect("calling hub must own requested shard pool")
    }
}

fn existing_grant<G: PartialEq>(previous: &G, proposed: &G) -> Result<(), Refusal> {
    if previous == proposed {
        Ok(())
    } else {
        Err(Refusal::Occupied)
    }
}

fn admit_grant<G>(
    grant: G,
    expires_at_ns: u64,
    creation_budget: u64,
    prior: impl FnOnce(&super::State, &G) -> Option<Result<(), Refusal>>,
    validate: impl FnOnce(&G) -> Result<(), Refusal>,
    insert: impl FnOnce(&mut Pools, &mut PlacementRows, G) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    assert!(api::is_controller(&api::caller()));
    if let Some(result) = STATE.with_borrow(|s| prior(s.as_ref().expect("open Root"), &grant)) {
        return result;
    }
    admit_pool_change(false)?;
    if creation_budget > canic_management_protocol::MAX_CREATION_BUDGET {
        return Err(Refusal::Binding);
    }
    validate(&grant)?;
    if expires_at_ns <= api::time() {
        return Err(Refusal::Time);
    }
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().expect("open Root");
        insert(&mut state.pools, &mut state.pool, grant)?;

        Ok(())
    })
}

/// Approve the exact hub, retained artifact and lifetime ceilings once.
/// # Errors
/// An occupied owner or invalid approval cannot reserve a pool.
/// # Panics
/// Requires controller authority and a successfully opened Root.
pub fn configure(a: ShardPool) -> Result<(), Refusal> {
    let expires = a.expires_at_ns;
    let budget = a.creation_budget;
    admit_grant(
        a,
        expires,
        budget,
        |state, a| {
            let pools = &state.pools;
            if a.max_shards > pools.pool_limit()
                || pools.workers.values().any(|w| !compatible(a, &w.grant))
            {
                return Some(Err(Refusal::Binding));
            }
            if let Some(l) = pools.shards.get(&a.pool) {
                return Some(existing_grant(&l.approval, a));
            }
            if (!pools.shards.is_empty() && pools.capacity.is_none())
                || pools.shards.len() >= usize::from(pools.pool_limit().min(stored::MAX_SHARDS))
                || pools
                    .shards
                    .values()
                    .any(|other| other.approval.reference.store != a.reference.store)
            {
                return Some(Err(Refusal::Binding));
            }
            pools
                .instances
                .as_ref()
                .filter(|i| a.hub == i.hub || !compatible(a, i))
                .map(|_| Err(Refusal::Binding))
        },
        |a| {
            let hub = Principal::from_text(&a.hub).map_err(|_| Refusal::Binding)?;
            if !valid_limits(a)
                || a.root != api::canister_self().to_text()
                || hub.to_text() != a.hub
                || hub.as_slice().last() != Some(&1)
                || hub == api::canister_self()
                || a.hub == a.reference.store
            {
                return Err(Refusal::Binding);
            }
            if let Some(topology) = check_shard_topology(a)?
                && let Some(trust) =
                    canic::topology::directory::DbService::decode_if_present(&topology.application)
                        .map_err(|_| Refusal::Binding)?
            {
                super::application::verify_issuer_key(&trust)?;
            }
            Ok(())
        },
        |pools, rows, a| {
            delivery::admit(&a.reference, &a.reference.manifest.hash)?;
            let name = a.pool.clone();
            pools.shards.insert(
                name.clone(),
                Ledger {
                    ordinals: Vec::new(),
                    increases: Vec::new(),
                    approval: a,
                    generations: [None; SLOT_COUNT],
                    principals: Default::default(),
                },
            );
            rows.put(&Key::Shard(name.clone()), &pools.shards[&name]);
            Ok(())
        },
    )
}

// An explicit backstop accounts for existing ordinary reservations. Historical
// grants without that backstop retain their placement-only layout.
fn admit_pool_change(admitting_capacity: bool) -> Result<(), Refusal> {
    if super::store_maintenance::observe().is_some()
        || (!admitting_capacity
            && !occupied()
            && super::service_slots()
                .into_iter()
                .any(|s| snapshot(s).phase != Phase::Empty))
    {
        return Err(Refusal::Occupied);
    }
    Ok(())
}

fn compatible(shared: &ShardPool, instances: &stored::InstancePool) -> bool {
    shared.root == instances.root
        && shared.reference.store == instances.reference.store
        && shared.pool != instances.component
}

fn validate_instance(a: &stored::InstancePool) -> Result<(), Refusal> {
    let install = canic::topology::Install::approved(a.arguments.as_slice())
        .map_err(|_| Refusal::Binding)?
        .ok_or(Refusal::Binding)?;
    validate_pool_install(a, &install)
}

fn validate_pool_install(
    a: &stored::InstancePool,
    install: &canic::topology::Install,
) -> Result<(), Refusal> {
    let hub = Principal::from_text(&a.hub).map_err(|_| Refusal::Binding)?;
    if a.root != api::canister_self().to_text()
        || hub.to_text() != a.hub
        || hub.as_slice().last() != Some(&1)
        || a.hub == a.root
        || a.hub == a.reference.store
        || a.component.is_empty()
        || a.component.len() > 64
        || !(1..=stored::MAX_INSTANCES).contains(&a.max_instances)
    {
        return Err(Refusal::Binding);
    }
    if install.root != api::canister_self() || install.parent != hub {
        return Err(Refusal::Binding);
    }
    delivery::admit(&a.reference, &a.reference.manifest.hash)
}

/// Retain the controller's exact dedicated-instance grant without issuing effects.
/// # Errors
/// Refuses conflicting authority, invalid bindings, or a new expired grant.
/// # Panics
/// Requires the Root controller and an opened placement ledger.
pub fn configure_instances(a: stored::InstancePool) -> Result<(), Refusal> {
    let expires = a.expires_at_ns;
    let budget = a.creation_budget;
    admit_grant(
        a,
        expires,
        budget,
        |state, a| {
            let pools = &state.pools;
            if a.max_instances > pools.pool_limit()
                || pools
                    .workers
                    .values()
                    .any(|w| !workers::separate(a, &w.grant))
            {
                return Some(Err(Refusal::Binding));
            }
            if let Some(previous) = &pools.instances {
                return Some(existing_grant(previous, a));
            }
            pools
                .shards
                .values()
                .find(|l| l.approval.hub == a.hub || !compatible(&l.approval, a))
                .map(|_| Err(Refusal::Binding))
        },
        validate_instance,
        |pools, rows, a| {
            rows.put(&Key::Instances, &a);
            pools.instances = Some(a);
            Ok(())
        },
    )
}

fn resolve(
    state: &super::State,
    ledger: &Ledger,
    slot: ChildId,
    generation: [u8; 32],
) -> Placement {
    resolve_claim(
        state,
        slot,
        generation,
        ledger.principals[shard_index(slot)].as_deref(),
        state.pools.retirements.contains_key(&slot),
    )
}

fn resolve_claim(
    state: &super::State,
    slot: ChildId,
    generation: [u8; 32],
    principal: Option<&str>,
    unavailable: bool,
) -> Placement {
    let allocation = Allocation {
        slot: u32::try_from(slot.index()).unwrap(),
        generation,
    };
    if unavailable {
        return Placement::Unavailable(allocation, principal.map(str::to_owned));
    }
    placement::resolve(
        allocation,
        principal,
        state.artifact.rows()[&slot]
            .sources()
            .map(|source| source.creation.operation),
        &state.journal.rows()[&slot].0,
    )
}

/// Record the first verified worker in the same callback that commits readiness.
pub(super) fn bind_ready(slot: ChildId, pid: &str) {
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().unwrap();
        let expected = state.artifact.rows()[&slot]
            .sources()
            .expect("child source")
            .creation
            .operation;
        let bind = |generation, original: &mut Option<String>| {
            assert_eq!(expected, generation, "child generation changed");
            if let Some(previous) = original {
                assert_eq!(pid, previous, "child identity changed");
                false
            } else {
                *original = Some(pid.to_owned());
                true
            }
        };
        if let Some(index) = ChildId::INSTANCES.iter().position(|id| *id == slot) {
            if let Some(claim) = state.pools.projects.get_mut(index) {
                if bind(claim.generation, &mut claim.principal) {
                    state.pool.put(&Key::Project(ordinal(index)), claim);
                }
            } else {
                let (name, index, claim) = state
                    .pools
                    .workers
                    .iter_mut()
                    .find_map(|(name, pool)| {
                        pool.claims
                            .iter_mut()
                            .enumerate()
                            .find(|(_, c)| c.slot == slot && !c.returned)
                            .map(|(i, c)| (name, i, c))
                    })
                    .expect("claimed worker");
                if bind(claim.generation, &mut claim.principal) {
                    state
                        .pool
                        .put(&Key::WorkerClaim(name.clone(), ordinal(index)), claim);
                }
            }
        } else if let Some(index) = ChildId::SHARDS.iter().position(|id| *id == slot)
            && let Some(ledger) = state
                .pools
                .shards
                .values_mut()
                .find(|l| l.generations[index].is_some())
            && bind(
                ledger.generations[index].unwrap(),
                &mut ledger.principals[index],
            )
        {
            state
                .pool
                .put(&Key::Shard(ledger.approval.pool.clone()), ledger);
        }
    });
}

fn allocate_shard(pool: &str, ordinal: u8, paid: Option<payment::Settlement>) -> Placement {
    let candidate = STATE.with_borrow(|s| {
        let state = s.as_ref().expect("open Root");
        let pools = &state.pools;
        let ledger = pools.caller_pool(pool);
        if let Some(slot) = ledger.ordinals.get(usize::from(ordinal)) {
            return Err(resolve(
                state,
                ledger,
                *slot,
                ledger.generations[shard_index(*slot)].expect("retained allocation"),
            ));
        }
        if usize::from(ordinal) != ledger.ordinals.len() {
            return Err(Placement::GrowthRefused);
        }
        let mut key = [0; 32];
        key[0] = ordinal;
        let mut free = None;
        for slot in pools.shard_slots(ledger) {
            if let Some(generation) = ledger.generations[shard_index(slot)] {
                if !pools.draining.contains_key(&slot)
                    && !matches!(
                        resolve(state, ledger, slot, generation),
                        Placement::Assigned(..)
                    )
                {
                    return Err(Placement::Busy);
                }
            } else {
                let candidate = if slot == ChildId::SHARDS[0] {
                    0
                } else if slot == ChildId::SHARDS[1] {
                    1
                } else {
                    slot.index() as u32
                };
                select(
                    &mut free,
                    score(&[pool.as_bytes(), &[0xff], &key, &candidate.to_le_bytes()]),
                    slot,
                );
            }
        }
        free.map(|(_, slot)| slot).ok_or(Placement::Full)
    });
    let slot = match candidate {
        Ok(slot) => slot,
        Err(outcome) => return outcome,
    };
    let now = api::time();
    let growth = STATE.with_borrow(|s| {
        let pools = &s.as_ref().unwrap().pools;
        let ledger = &pools.shards[pool];
        let approval = &ledger.approval;
        let origin = paid.ok_or(Placement::GrowthRefused)?.origin();
        if now >= approval.expires_at_ns {
            return Err(Placement::GrowthRefused);
        }
        Ok((
            origin,
            approval.reference.clone(),
            approval.arguments.clone(),
            approval.expires_at_ns,
        ))
    });
    let (origin, reference, arguments, expires) = match growth {
        Ok(terms) => terms,
        Err(outcome) => return outcome,
    };
    let Some(generation) = create(origin, slot, reference, arguments, now, expires) else {
        return Placement::GrowthRefused;
    };
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().unwrap();
        let ledger = state.pools.shards.get_mut(pool).unwrap();
        ledger.ordinals.push(slot);
        ledger.generations[shard_index(slot)] = Some(generation);
        state.pool.put(&Key::Shard(pool.to_owned()), ledger);
        resolve(state, &state.pools.shards[pool], slot, generation)
    })
}

fn create(
    origin: super::Origin,
    slot: ChildId,
    reference: stored::Reference,
    arguments: canic_management_protocol::application::Arguments,
    now: u64,
    deadline: u64,
) -> Option<[u8; 32]> {
    let input = stored::Stage {
        approval: Approval {
            manager: api::canister_self().to_text(),
            module_hash: reference.manifest.hash,
            creation_cycles: CREATION_CYCLES,
            execute_at_ns: now,
            expires_at_ns: deadline.min(now.saturating_add(600_000_000_000)),
        },
        reference,
    };
    assert!(STATE.with_borrow(|s| {
        s.as_ref()
            .unwrap()
            .journal
            .rows()
            .get(&slot)
            .is_none_or(|j| j.0.phase == Phase::Empty)
    }));
    let admitted = if !input.reference.upgrade_hooks && arguments.as_slice().is_empty() {
        let creation = delivery::retained(slot, stored::STAGE, &input);
        super::admit(
            origin,
            slot,
            input.approval,
            Artifact::Stored(stored::Sources {
                creation,
                upgrades: vec![],
            }),
        )
    } else {
        super::application::admit_creation(
            origin,
            slot,
            canic_management_protocol::application::Stage {
                source: input,
                arguments,
            },
        )
    };
    if admitted.is_err() {
        return None;
    }
    let generation = delivery::source(slot, false)
        .expect("admitted creation")
        .operation;
    STATE.with_borrow(|s| {
        assert!(
            !s.as_ref().unwrap().worker_history.contains_key(&generation),
            "allocation generation already returned"
        )
    });
    Some(generation)
}

fn validate_subnet_claims(
    pools: &Pools,
    journal: &BTreeMap<ChildId, super::Journal>,
    archived_workers: u64,
) {
    assert!(
        pools
            .permanent
            .iter()
            .all(|slot| journal.contains_key(slot)),
        "permanent service reservation"
    );
    for &slot in journal.keys().filter(|s| s.service_index().is_some()) {
        assert_eq!(
            pools.permanent.contains(&slot),
            journal[&slot].0.approval.is_some() && pools.shard_at(slot).is_none(),
            "permanent service reservation"
        );
    }
    assert_eq!(
        pools.used() - usize::try_from(archived_workers).expect("bounded worker history"),
        journal
            .values()
            .filter(|entry| entry.0.approval.is_some())
            .count(),
        "subnet reservation custody"
    );
}

pub(super) fn validate_claims(state: &super::State) {
    for (&slot, d) in &state.pools.startup_deposits {
        let approval = state.journal.rows()[&slot]
            .0
            .approval
            .as_ref()
            .expect("startup deposit approval");
        assert!(
            state.pools.permanent.contains(&slot)
                && !state.pools.created_for_service(slot)
                && state.pools.standby_claim(slot) == Some(d.child)
        );
        assert!(
            approval.creation_cycles > CREATION_CYCLES
                && d.amount > 0
                && d.amount <= approval.creation_cycles
                && d.status.attempts == 1
                && d.status.charged_cycles == d.amount
        );
    }
    #[cfg(feature = "role-issuer")]
    super::role_issuer::validate_closures(state, |p, g| {
        drain::closed_assignment(&state.pools, p, g)
    });
    singleton::validate(state);
    let claims = &state.pools.projects;
    let pools = &state.pools;
    for (_, asset) in &pools.standby {
        if let canic::sharding::standby::Asset::Claimed(id, allocation) = asset {
            let slot = ChildId::from_raw(allocation.slot);
            let journal = &state.journal.rows()[&slot].0;
            let approval = journal.approval.as_ref().expect("claimed admission");
            assert_eq!(
                state.artifact.rows()[&slot]
                    .sources()
                    .map_or(approval.module_hash, |s| s.creation.operation),
                allocation.generation
            );
            assert!(journal.worker.as_ref().is_none_or(|p| p == &id.to_text()));
            assert_eq!(journal.attempts[0], 0);
        }
    }
    let mut archived_workers = 0u64;
    for claim in pools
        .workers
        .values()
        .flat_map(|pool| &pool.claims)
        .filter(|claim| claim.returned)
    {
        assert!(
            state.worker_history.contains_key(&claim.generation),
            "missing returned worker custody"
        );
        archived_workers += 1;
    }
    assert_eq!(archived_workers, state.worker_history.len());
    if pools.capacity.is_some() {
        validate_subnet_claims(pools, state.journal.rows(), archived_workers);
    } else {
        assert_eq!(
            state
                .journal
                .rows()
                .keys()
                .any(|s| ChildId::INSTANCES.contains(s)),
            !claims.is_empty()
        );
    }
    for slot in ChildId::SHARDS {
        if let Some((ledger, generation)) = pools.shard_at(slot).and_then(|ledger| {
            ledger
                .generations
                .get(shard_index(slot))
                .copied()
                .flatten()
                .map(|generation| (ledger, generation))
        }) {
            validate_allocation(
                state,
                slot,
                generation,
                ledger.principals[shard_index(slot)].as_deref(),
                &ledger.approval.reference,
                &ledger.approval.arguments,
            );
        } else {
            assert!(
                state
                    .artifact
                    .rows()
                    .get(&slot)
                    .and_then(Artifact::sources)
                    .is_none(),
                "unclaimed shard source"
            );
        }
    }
    for (index, slot) in ChildId::INSTANCES.into_iter().enumerate() {
        let Some(journal) = state.journal.rows().get(&slot) else {
            assert!(claims.get(index).is_none() && pools.worker_at(slot).is_none());
            continue;
        };
        let source = state.artifact.rows()[&slot].sources();
        let (grant, generation, principal) = if let Some(claim) = claims.get(index) {
            (
                pools.instances.as_ref().expect("project grant"),
                claim.generation,
                claim.principal.as_deref(),
            )
        } else if let Some((workers, claim)) = pools.worker_at(slot) {
            (&workers.grant, claim.generation, claim.principal.as_deref())
        } else {
            assert!(source.is_none() && journal.0.phase == Phase::Empty);
            continue;
        };
        validate_allocation(
            state,
            slot,
            generation,
            principal,
            &grant.reference,
            &grant.arguments,
        );
    }
}

// A role can only be derived from the exact bytes Root installed. Check both
// pool families against the same retained installation and readiness evidence.
fn validate_allocation(
    state: &super::State,
    slot: ChildId,
    generation: [u8; 32],
    principal: Option<&str>,
    reference: &stored::Reference,
    arguments: &canic_management_protocol::application::Arguments,
) {
    let (sources, installed_args) = match &state.artifact.rows()[&slot] {
        Artifact::Stored(sources) => (sources, &[][..]),
        Artifact::Application(sources, app) => (sources, app.creation.as_slice()),
        Artifact::Empty => panic!("placement requires a Store source"),
    };
    assert_eq!(
        installed_args,
        arguments.as_slice(),
        "placement install arguments"
    );
    assert_eq!(&sources.creation.reference, reference, "placement release");
    assert_eq!(
        sources.creation.operation, generation,
        "placement generation"
    );
    let journal = &state.journal.rows()[&slot].0;
    assert!(journal.approval.is_some());
    assert_eq!(
        principal.is_some(),
        journal.phase == Phase::Ready,
        "placement readiness"
    );
    if principal.is_some() {
        assert_eq!(principal, journal.worker.as_deref(), "placement principal");
    }
}

/// Observe the original project creation without issuing an effect.
/// # Panics
/// Requires the approved project hub.
#[must_use]
pub fn lookup_instance(request: &[u8; 32]) -> canic::sharding::payment::PlacementReply<Placement> {
    use canic::sharding::payment::{InstanceRequest, PlacementReply};
    STATE.with_borrow(|s| {
        let state = s.as_ref().unwrap();
        let caller = api::caller().to_text();
        let grant = state
            .pools
            .instances
            .as_ref()
            .filter(|grant| grant.hub == caller)
            .expect("configured instance grant required");
        let Some(&index) = state.pools.project_by_request.get(request) else {
            return PlacementReply {
                value: Placement::Unknown,
                instance: None,
            };
        };
        let claim = &state.pools.projects[index];
        let slot = ChildId::INSTANCES[index];
        PlacementReply {
            instance: Some(InstanceRequest {
                registry: grant.hub.parse().expect("retained registry principal"),
                key: claim.request,
            }),
            value: resolve_claim(
                state,
                slot,
                claim.generation,
                claim.principal.as_deref(),
                false,
            ),
        }
    })
}

fn instance(request: [u8; 32], paid: Option<payment::Settlement>) -> Placement {
    let previous = lookup_instance(&request).value;
    if previous != Placement::Unknown {
        return previous;
    }
    let selection = STATE.with_borrow(|s| {
        let pools = &s.as_ref().unwrap().pools;
        let grant = pools.instances.as_ref().unwrap();
        let count = pools.projects.len();
        let slots = pools.instance_slots(grant);
        let slot = *slots
            .get(count)
            .filter(|slot| pools.worker_at(**slot).is_none())
            .ok_or(Placement::Full)?;
        let origin = paid.ok_or(Placement::GrowthRefused)?.origin();
        Ok((grant.clone(), slot, origin))
    });
    let (grant, slot, origin) = match selection {
        Ok(selected) => selected,
        Err(outcome) => return outcome,
    };
    let now = api::time();
    if now >= grant.expires_at_ns {
        return Placement::GrowthRefused;
    }
    let Some(generation) = create(
        origin,
        slot,
        grant.reference,
        grant.arguments,
        now,
        grant.expires_at_ns,
    ) else {
        return Placement::GrowthRefused;
    };
    STATE.with_borrow_mut(|s| {
        let state = s.as_mut().unwrap();
        let i = state.pools.append_project(ProjectClaim {
            request,
            generation,
            principal: None,
        });
        state
            .pool
            .put(&Key::Project(ordinal(i)), &state.pools.projects[i]);
    });
    lookup_instance(&request).value
}

#[cfg(feature = "role-issuer")]
pub(super) struct AssignedRole {
    pub canister_type: String,
    pub generation: [u8; 32],
    /// A shard can close issuance after its hub acknowledges zero occupancy during drain.
    pub evacuated_shard: Option<bool>,
}

#[cfg(feature = "role-issuer")]
pub(super) fn assigned_role(
    subject: Principal,
) -> Result<AssignedRole, canic::topology::attestation::RoleError> {
    use canic::topology::attestation::RoleError;
    let caller = subject.to_text();
    STATE.with_borrow(|s| {
        let state = s.as_ref().expect("open Root");
        let (&slot, journal) = state
            .journal
            .rows()
            .iter()
            .find(|(slot, journal)| {
                !state.pools.withdrawn(**slot)
                    && journal.0.worker.as_deref() == Some(caller.as_str())
            })
            .ok_or(RoleError::Unassigned)?;
        if !journal.ready_for_role() {
            return Err(RoleError::Unavailable);
        }
        let Artifact::Application(sources, app) = &state.artifact.rows()[&slot] else {
            return Err(RoleError::Unassigned);
        };
        let generation = sources.creation.operation;
        if let Some(registry) = &state.pools.singleton
            && let Some(binding) = canic::topology::Install::approved(app.creation.as_slice())
                .map_err(|_| RoleError::InvalidBinding)?
            && let Some((_, parent)) = state.pools.project(binding.parent)
            && registry.children.get(&parent.generation) == Some(&(slot, generation))
        {
            if sources.creation.reference != registry.grant.reference
                || app.creation
                    != singleton::arguments(&registry.grant, binding.parent)
                        .map_err(|_| RoleError::InvalidBinding)?
            {
                return Err(RoleError::InvalidBinding);
            }
            return Ok(AssignedRole {
                canister_type: binding.canister_type,
                generation,
                evacuated_shard: None,
            });
        }
        if slot.service_index().is_some()
            && let Some(named) = super::directory::named_service(slot)
        {
            return Ok(AssignedRole {
                canister_type: named.canister_type,
                generation,
                evacuated_shard: None,
            });
        }
        let (original, principal, args, reference, hub, shard) =
            if let Some(index) = ChildId::INSTANCES.iter().position(|id| *id == slot) {
                let claim = state
                    .pools
                    .projects
                    .get(index)
                    .ok_or(RoleError::Unassigned)?;
                let grant = state
                    .pools
                    .instances
                    .as_ref()
                    .ok_or(RoleError::InvalidBinding)?;
                (
                    Some(claim.generation),
                    &claim.principal,
                    &grant.arguments,
                    &grant.reference,
                    &grant.hub,
                    None,
                )
            } else {
                let ledger = state.pools.shard_at(slot).ok_or(RoleError::Unassigned)?;
                let index = shard_index(slot);
                (
                    ledger.generations[index],
                    &ledger.principals[index],
                    &ledger.approval.arguments,
                    &ledger.approval.reference,
                    &ledger.approval.hub,
                    Some(state.pools.evacuated.contains(&slot)),
                )
            };
        if original != Some(generation)
            || principal.as_deref() != Some(&caller)
            || app.creation != *args
            || sources.creation.reference != *reference
        {
            return Err(RoleError::GenerationChanged);
        }
        let install = canic::topology::Install::approved(args.as_slice())
            .map_err(|_| RoleError::InvalidBinding)?
            .ok_or(RoleError::InvalidBinding)?;
        if install.root != api::canister_self() || install.parent.to_text() != *hub {
            return Err(RoleError::InvalidBinding);
        }
        Ok(AssignedRole {
            canister_type: install.canister_type,
            generation,
            evacuated_shard: shard,
        })
    })
}
