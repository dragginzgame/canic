//! Hub-local durable placement for named shard pools.
#[cfg(test)]
mod tests;

use super::{Placement, ShardTarget, grow_shard};
pub use ic_platform_types::Principal;
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, adapter::StableBTreeMap};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

const LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 16384,
    allocation: 65536,
    nodes: 4096,
    depth: 16,
};

#[derive(Serialize, Deserialize)]
struct Pool {
    name: String,
    limit: u32,
    shards: Vec<Shard>,
}
#[derive(Serialize, Deserialize)]
struct Shard {
    target: ShardTarget,
    occupied: u32,
    draining: bool,
}
struct Roster {
    operator: Option<Principal>,
    root: Principal,
    pools: Vec<Pool>,
}
impl Roster {
    fn pool(&self, name: &str) -> Option<usize> {
        self.pools.iter().position(|p| p.name == name)
    }
}
// Values retain (current ordinal, previous ordinal). Equal ordinals mean initial assignment.
type Owners = StableBTreeMap<(u8, [u8; 30]), (u8, u8)>;

struct Index {
    roster: Roster,
    rows: StableBTreeMap<[u8; 3], Vec<u8>>,
    owners: Owners,
}
fn bytes(value: &impl Serialize) -> Vec<u8> {
    crate::wire::encode(value, ic_wire::Encoding::Payload, LIMITS).expect("route roster row")
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> T {
    crate::wire::decode(bytes, ic_wire::Encoding::Payload, LIMITS)
        .expect("retained route roster row")
}
impl Index {
    fn save_shard(&mut self, pool: usize, shard: usize) {
        self.rows.insert(
            [
                2,
                pool.try_into().expect("pool ordinal"),
                shard.try_into().expect("shard ordinal"),
            ],
            bytes(&self.roster.pools[pool].shards[shard]),
        );
    }
}
thread_local! {
    static INDEX: RefCell<Option<Index>> = const { RefCell::new(None) };
}

// Include the length so two principals differing by trailing zeroes stay distinct.
fn subject_key(subject: Principal) -> [u8; 30] {
    let bytes = subject.as_slice();
    let mut key = [0; 30];
    key[0] = u8::try_from(bytes.len()).expect("principal length");
    key[1..=bytes.len()].copy_from_slice(bytes);
    key
}

/// Open the Canic route index on two distinct leases from the hub's Storage bootstrap.
/// On install supply its routing Root. On upgrade pass `None` to reopen the retained binding.
/// # Panics
/// Refuses missing, foreign or inconsistent retained storage.
pub fn open(
    runtime: &MemoryRuntime<DefaultMemoryImpl>,
    roster_key: &str,
    owners_key: &str,
    install_root: Option<(Principal, Option<Principal>)>,
) {
    let fresh = install_root.is_some();
    let mut rows: StableBTreeMap<[u8; 3], Vec<u8>> =
        crate::storage::map(runtime, roster_key, fresh);
    if let Some((root, operator)) = install_root {
        assert!(
            operator.is_none_or(
                |p| p != Principal::anonymous() && p != Principal::management_canister()
            ),
            "invalid hub operator"
        );
        rows.insert([0, 0, 0], bytes(&(root, operator)));
    }
    let (root, operator) = decode(&rows.get(&[0, 0, 0]).expect("route authority"));
    let mut roster = Roster {
        root,
        operator,
        pools: Vec::new(),
    };
    for entry in rows.iter() {
        match *entry.key() {
            [0, 0, 0] => (),
            [1, n, 0] => {
                assert_eq!(usize::from(n), roster.pools.len(), "pool ordinal");
                let (name, limit) = decode(&entry.value());
                roster.pools.push(Pool {
                    name,
                    limit,
                    shards: Vec::new(),
                });
            }
            [2, n, i] => {
                let shards = &mut roster.pools[usize::from(n)].shards;
                assert_eq!(usize::from(i), shards.len(), "shard ordinal");
                shards.push(decode(&entry.value()));
            }
            _ => panic!("unknown route row"),
        }
    }
    let owners: Owners = crate::storage::map(runtime, owners_key, fresh);
    let occupied: u64 = roster
        .pools
        .iter()
        .flat_map(|p| p.shards.iter().map(move |s| (p.limit, s)))
        .map(|(limit, s)| {
            assert!(limit > 0 && s.occupied <= limit);
            u64::from(s.occupied)
        })
        .sum();
    assert_eq!(owners.len(), occupied, "retained route count");
    INDEX.set(Some(Index {
        roster,
        rows,
        owners,
    }));
}

/// Root retained when this hub was installed.
/// # Panics
/// Requires an opened route index.
#[must_use]
pub fn root() -> Principal {
    INDEX.with_borrow(|index| index.as_ref().expect("open routes").roster.root)
}

/// Read an existing assignment locally, including a reservation whose application write is pending.
/// # Panics
/// Requires an opened route index.
#[must_use]
pub fn get_shard(pool: &str, subject: Principal) -> Option<ShardTarget> {
    INDEX.with_borrow(|i| {
        let i = i.as_ref().expect("open routes");
        let n = i.roster.pool(pool)?;
        let (slot, _) = i.owners.get(&(
            u8::try_from(n).expect("pool namespace"),
            subject_key(subject),
        ))?;
        Some(i.roster.pools[n].shards[usize::from(slot)].target.clone())
    })
}

/// A failed authorization belongs to the application. Placement errors belong to Canic.
#[derive(Debug, PartialEq, Eq)]
pub enum ReservationError<E> {
    /// The application's check refused the request.
    Authorization(E),
    /// The route state or capacity reply could not establish an assignment.
    Placement(&'static str),
}

/// Reserve the subject's original shard, growing through Root only on exhaustion.
/// The application supplies its fallible authorization check.
/// Canic repeats it after each await before committing an assignment.
/// # Errors
/// Returns the original authorization refusal. Placement failures leave the growth ordinal retryable.
/// # Panics
/// Requires an open index. Conflicting replies or storage failures trap the message.
pub async fn assign_shard<E>(
    pool: &str,
    subject: Principal,
    authorize: impl Fn() -> Result<(), E>,
) -> Result<Placement, ReservationError<E>> {
    reserve(pool, subject, None, authorize).await
}

/// Ordered reservations. When growth stops, `routes.len()` identifies the first
/// unassigned input. Duplicate subjects have one entry per occurrence.
#[derive(Debug, PartialEq, Eq)]
pub struct BatchReservation {
    /// Routes in the same order as the assigned input prefix.
    pub routes: Vec<ShardTarget>,
    /// Root's pending or refused placement, or `None` when every input has a route.
    pub stopped: Option<Placement>,
}

/// Reserve routes under the existing pool grant. The application chooses the
/// bound `N`. Replaying the entire input reuses durable assignments.
/// # Errors
/// Authorization failures disclose no routes. Configuration and call errors
/// may leave an earlier prefix committed, which a retry recovers.
/// # Panics
/// Requires an opened index. Conflicting shard generations trap the message.
pub async fn assign_shards<const N: usize, E>(
    pool: &str,
    subjects: &crate::method::List<Principal, N>,
    authorize: impl Fn() -> Result<(), E>,
) -> Result<BatchReservation, ReservationError<E>> {
    reserve_batch(pool, subjects.as_slice(), None, authorize, grow_shard).await
}

/// Reserve a destination while preserving the account's active source route.
/// The application fences source writes before copying and verifies destination readiness.
/// # Errors
/// Preserves authorization refusals separately from changed or non-draining source routes.
pub async fn prepare_move<E>(
    pool: &str,
    subject: Principal,
    source: &ShardTarget,
    authorize: impl Fn() -> Result<(), E>,
) -> Result<Placement, ReservationError<E>> {
    reserve(pool, subject, Some(source), authorize).await
}

fn reservation_key(subject: Principal, moving: bool) -> [u8; 30] {
    let mut key = subject_key(subject);
    // Principal lengths occupy 0..=29. The high bit identifies a pending destination.
    if moving {
        key[0] |= 128;
    }
    key
}

async fn reserve<E>(
    pool: &str,
    subject: Principal,
    source: Option<&ShardTarget>,
    authorize: impl Fn() -> Result<(), E>,
) -> Result<Placement, ReservationError<E>> {
    let mut batch = reserve_batch(pool, &[subject], source, authorize, grow_shard).await?;
    Ok(batch.stopped.unwrap_or_else(|| {
        let target = batch.routes.pop().expect("one reserved subject");
        Placement::Assigned(target.allocation, target.shard.to_text())
    }))
}

impl Index {
    // Resolve move retries against the exact source generation before touching occupancy.
    fn existing_route(
        &self,
        pool: usize,
        namespace: u8,
        subject: Principal,
        source: Option<&ShardTarget>,
    ) -> Result<Option<ShardTarget>, &'static str> {
        let shards = &self.roster.pools[pool].shards;
        if let Some(source) = source {
            let (slot, previous) = self
                .owners
                .get(&(namespace, subject_key(subject)))
                .ok_or("unknown source route")?;
            let current = &shards[usize::from(slot)];
            if slot != previous && &shards[usize::from(previous)].target == source {
                return Ok(Some(current.target.clone()));
            }
            if &current.target != source || !current.draining {
                return Err("source route is not draining");
            }
        }
        Ok(self
            .owners
            .get(&(namespace, reservation_key(subject, source.is_some())))
            .map(|(slot, _)| shards[usize::from(slot)].target.clone()))
    }

    // No awaits in this pass. New assignments fill each eligible shard in order.
    fn fill(
        &mut self,
        pool: usize,
        subjects: &[Principal],
        source: Option<&ShardTarget>,
        routes: &mut Vec<ShardTarget>,
    ) -> Result<(), &'static str> {
        let namespace = u8::try_from(pool).expect("pool namespace");
        let mut slot = 0;
        let mut dirty = None;
        for &subject in &subjects[routes.len()..] {
            if let Some(target) = self.existing_route(pool, namespace, subject, source)? {
                routes.push(target);
                continue;
            }
            let roster = &self.roster.pools[pool];
            while slot < roster.shards.len()
                && (roster.shards[slot].draining || roster.shards[slot].occupied == roster.limit)
            {
                slot += 1;
            }
            if slot == roster.shards.len() {
                break;
            }
            let ordinal = u8::try_from(slot).expect("shard ordinal");
            let key = (namespace, reservation_key(subject, source.is_some()));
            assert!(
                self.owners.insert(key, (ordinal, ordinal)).is_none(),
                "route changed"
            );
            let shard = &mut self.roster.pools[pool].shards[slot];
            shard.occupied += 1;
            routes.push(shard.target.clone());
            if shard.occupied == self.roster.pools[pool].limit {
                self.save_shard(pool, slot);
                dirty = None;
            } else {
                dirty = Some(slot);
            }
        }
        if let Some(slot) = dirty {
            self.save_shard(pool, slot);
        }
        Ok(())
    }
}

async fn reserve_batch<E>(
    pool: &str,
    subjects: &[Principal],
    source: Option<&ShardTarget>,
    authorize: impl Fn() -> Result<(), E>,
    grow: impl AsyncFn(Principal, &str, u8) -> Result<Placement, super::payment::AcquireError>,
) -> Result<BatchReservation, ReservationError<E>> {
    authorize().map_err(ReservationError::Authorization)?;
    let mut routes = Vec::with_capacity(subjects.len());
    let mut growth_stop = None;
    let mut awaited = false;
    let stopped = loop {
        let (root, ordinal) = INDEX
            .with_borrow_mut(|index| {
                let index = index.as_mut().expect("open routes");
                let n = index
                    .roster
                    .pool(pool)
                    .ok_or("shard routing policy missing")?;
                index.fill(n, subjects, source, &mut routes)?;
                Ok((
                    index.roster.root,
                    u8::try_from(index.roster.pools[n].shards.len()).expect("shard ordinal"),
                ))
            })
            .map_err(ReservationError::Placement)?;
        if routes.len() == subjects.len() {
            break None;
        }
        if let Some((requested, reason)) = growth_stop.take()
            && ordinal == requested
        {
            break Some(reason);
        }
        let reply = grow(root, pool, ordinal).await;
        awaited = true;
        authorize().map_err(ReservationError::Authorization)?;
        let result =
            reply.map_err(|_| ReservationError::Placement("shard capacity reply unavailable"))?;
        if let Some((allocation, shard)) = result
            .assigned_target()
            .map_err(ReservationError::Placement)?
        {
            record_shard(
                pool,
                ordinal,
                ShardTarget {
                    allocation: allocation.clone(),
                    shard,
                },
            );
        } else {
            // Recheck local routes and capacity another batch may have obtained during the await.
            growth_stop = Some((ordinal, result));
        }
    };
    if awaited && source.is_none() {
        // An explicitly confirmed evacuation may have moved a previously reserved subject.
        for (target, &subject) in routes.iter_mut().zip(subjects) {
            *target = get_shard(pool, subject).expect("retained assignment");
        }
    }
    Ok(BatchReservation { routes, stopped })
}

/// Approve one pool's immutable routing limit on this hub.
#[doc(hidden)]
pub fn configure_shard_routes(
    caller: Principal,
    pool: &str,
    limit: u32,
) -> Result<(), super::ShardError> {
    use super::ShardError;
    INDEX.with_borrow_mut(|index| {
        let index = index.as_mut().expect("open routes");
        if index.roster.operator != Some(caller) {
            return Err(ShardError::Unauthorized);
        }
        if pool.is_empty() || pool.len() > 64 || !(1..=super::MAX_KEYS_PER_SHARD).contains(&limit) {
            return Err(ShardError::InvalidPolicy);
        }
        if let Some(n) = index.roster.pool(pool) {
            return (index.roster.pools[n].limit == limit)
                .then_some(())
                .ok_or(ShardError::InvalidPolicy);
        }
        if index.roster.pools.len() >= 32 {
            return Err(ShardError::InvalidPolicy);
        }
        index.roster.pools.push(Pool {
            name: pool.to_owned(),
            limit,
            shards: vec![],
        });
        let n = u8::try_from(index.roster.pools.len() - 1).unwrap();
        index.rows.insert([1, n, 0], bytes(&(pool, limit)));
        Ok(())
    })
}

fn record_shard(pool: &str, ordinal: u8, target: ShardTarget) {
    INDEX.with_borrow_mut(|i| {
        let i = i.as_mut().expect("open routes");
        let n = i.roster.pool(pool).expect("configured pool");
        let shards = &mut i.roster.pools[n].shards;
        if let Some(old) = shards.get(usize::from(ordinal)) {
            assert_eq!(old.target, target, "capacity binding changed");
        } else {
            assert_eq!(usize::from(ordinal), shards.len());
            assert!(!shards.iter().any(|s| s.target.shard == target.shard));
            shards.push(Shard {
                target,
                occupied: 0,
                draining: false,
            });
            i.save_shard(n, usize::from(ordinal));
        }
    });
}

/// Commit the exact prepared move after the app has verified the destination.
/// Replaying a completed move acknowledges the same binding.
/// # Errors
/// Refuses a different active source, unreserved destination or changed allocation.
/// # Panics
/// Requires an opened route index with consistent retained occupancy.
pub fn confirm_move(
    pool: &str,
    subject: Principal,
    source: &ShardTarget,
    destination: &ShardTarget,
) -> Result<(), &'static str> {
    INDEX.with_borrow_mut(|index| {
        let i = index.as_mut().expect("open routes");
        let n = i.roster.pool(pool).ok_or("unknown pool")?;
        let shards = &mut i.roster.pools[n].shards;
        let from = shards
            .iter()
            .position(|s| &s.target == source && s.draining)
            .ok_or("invalid draining source")?;
        let to = shards
            .iter()
            .position(|s| &s.target == destination)
            .ok_or("unknown destination")?;
        if from == to {
            return Err("source equals destination");
        }
        let namespace = u8::try_from(n).expect("pool namespace");
        let key = (namespace, subject_key(subject));
        let pending = (namespace, reservation_key(subject, true));
        let (current, previous) = i.owners.get(&key).ok_or("unknown subject")?;
        let current = usize::from(current);
        if current == to && usize::from(previous) == from {
            return Ok(());
        }
        if current != from || i.owners.get(&pending).map(|(slot, _)| usize::from(slot)) != Some(to)
        {
            return Err("route reservation changed");
        }
        i.owners.remove(&pending);
        i.owners.insert(
            key,
            (u8::try_from(to).unwrap(), u8::try_from(from).unwrap()),
        );
        shards[from].occupied -= 1;
        i.save_shard(n, from);
        Ok(())
    })
}

/// Release an account after the application has removed its data from a draining shard.
/// # Errors
/// Refuses a changed generation, active shard, different route or unfinished move.
/// # Panics
/// Requires an opened route index.
pub fn release(pool: &str, subject: Principal, target: &ShardTarget) -> Result<(), &'static str> {
    INDEX.with_borrow_mut(|index| {
        let i = index.as_mut().expect("open routes");
        let n = i.roster.pool(pool).ok_or("unknown pool")?;
        let shards = &mut i.roster.pools[n].shards;
        let slot = shards
            .iter()
            .position(|s| &s.target == target)
            .ok_or("assignment changed")?;
        if !shards[slot].draining {
            return Err("shard is not draining");
        }
        let namespace = u8::try_from(n).expect("pool namespace");
        if i.owners
            .contains_key(&(namespace, reservation_key(subject, true)))
        {
            return Err("move pending");
        }
        let key = (namespace, subject_key(subject));
        if let Some((current, _)) = i.owners.get(&key) {
            if usize::from(current) != slot {
                return Err("assignment changed");
            }
            i.owners.remove(&key);
            shards[slot].occupied -= 1;
            i.save_shard(n, slot);
        }
        Ok(())
    })
}

/// Read local occupancy as the bound hub operator.
pub fn observe_shard(principal: Principal) -> Result<super::ShardStatus, super::ShardError> {
    observe(ic_platform_runtime::system::caller(), principal)
}

fn observe(
    caller: Principal,
    principal: Principal,
) -> Result<super::ShardStatus, super::ShardError> {
    INDEX.with_borrow(|index| {
        let index = index.as_ref().expect("open routes");
        if index.roster.operator != Some(caller) {
            return Err(super::ShardError::Unauthorized);
        }
        let mut shards = index
            .roster
            .pools
            .iter()
            .flat_map(|pool| &pool.shards)
            .filter(|shard| shard.target.shard == principal);
        let shard = shards.next().ok_or(super::ShardError::UnknownShard)?;
        if shards.next().is_some() {
            return Err(super::ShardError::GenerationChanged);
        }
        Ok(shard.status())
    })
}

impl Shard {
    fn status(&self) -> super::ShardStatus {
        super::ShardStatus {
            target: self.target.clone(),
            draining: self.draining,
            live_placements: self.occupied,
        }
    }
}

fn fence(caller: Principal, target: &ShardTarget) -> Result<(Principal, u32), super::ShardError> {
    INDEX.with_borrow_mut(|index| {
        let index = index.as_mut().expect("open routes");
        if index.roster.operator != Some(caller) {
            return Err(super::ShardError::Unauthorized);
        }
        let (pool, slot, shard) = index
            .roster
            .pools
            .iter_mut()
            .enumerate()
            .find_map(|(p, pool)| {
                pool.shards
                    .iter_mut()
                    .enumerate()
                    .find(|(_, shard)| shard.target == *target)
                    .map(|(slot, shard)| (p, slot, shard))
            })
            .ok_or(super::ShardError::GenerationChanged)?;
        let occupied = shard.occupied;
        if !shard.draining {
            shard.draining = true;
            index.save_shard(pool, slot);
        }
        Ok((index.roster.root, occupied))
    })
}

/// Fence the exact generation locally. Release it to its creator once evacuated.
/// # Errors
/// A lost release acknowledgement is recovered by repeating the same drain.
/// # Panics
/// Requires an open hub.
pub async fn begin_shard_drain(target: ShardTarget) -> Result<u32, super::ShardError> {
    let (root, occupied) = fence(ic_platform_runtime::system::caller(), &target)?;
    if occupied == 0 {
        crate::method::call::<super::ReleaseChildAllocation>(
            root,
            10,
            &(target.shard, target.allocation),
        )
        .await
        .map_err(|_| super::ShardError::ReleaseUnconfirmed)?
        .map_err(|reason| match reason {
            super::ReleaseError::Unauthorized => super::ShardError::Unauthorized,
            super::ReleaseError::UnknownAllocation => super::ShardError::GenerationChanged,
        })?;
    }
    Ok(occupied)
}

/// Mount direct operator inspection and drain on the owning hub.
#[macro_export]
macro_rules! mount_hub_routes {
    () => {
        #[$crate::__canic_update(contract = $crate::sharding::ConfigureShardRoutes)]
        fn configure_shard_routes(
            input: (String, u32),
        ) -> Result<(), $crate::sharding::ShardError> {
            $crate::sharding::routes::configure_shard_routes(
                $crate::__private::runtime::system::caller(),
                &input.0,
                input.1,
            )
        }
        #[$crate::__canic_update(contract = $crate::sharding::ObserveShard)]
        fn observe_shard(
            shard: $crate::sharding::routes::Principal,
        ) -> Result<$crate::sharding::ShardStatus, $crate::sharding::ShardError> {
            $crate::sharding::routes::observe_shard(shard)
        }
        #[$crate::__canic_update(contract = $crate::sharding::BeginShardDrain)]
        async fn begin_shard_drain(
            target: $crate::sharding::ShardTarget,
        ) -> Result<u32, $crate::sharding::ShardError> {
            $crate::sharding::routes::begin_shard_drain(target).await
        }
    };
}
