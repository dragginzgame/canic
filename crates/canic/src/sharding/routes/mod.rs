//! Hub-local durable placement for named shard pools.
#[cfg(test)]
mod tests;

use super::{Placement, PoolLimit, PoolStatus, ShardError, ShardTarget, grow_shard};
pub use ic_platform_types::Principal;
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, adapter::StableBTreeMap};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

// A distinct header key fences the predecessor (Root-owned count) on both upgrade and downgrade.
const HUB_POLICY_HEADER: [u8; 3] = [0, 1, 0];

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
    max_shards: u8,
    shards: Vec<Shard>,
}
#[derive(Serialize, Deserialize)]
struct Shard {
    target: ShardTarget,
    occupied: u32,
    draining: bool,
    closed: bool,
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
    fn save_pool(&mut self, index: usize) {
        let p = &self.roster.pools[index];
        self.rows.insert(
            [1, index.try_into().expect("pool ordinal"), 0],
            bytes(&(&p.name, p.limit, p.max_shards)),
        );
    }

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
        rows.insert(HUB_POLICY_HEADER, bytes(&(root, operator)));
    }
    let (root, operator) = decode(&rows.get(&HUB_POLICY_HEADER).expect("route authority"));
    let mut roster = Roster {
        root,
        operator,
        pools: Vec::new(),
    };
    for entry in rows.iter() {
        match *entry.key() {
            HUB_POLICY_HEADER => (),
            [1, n, 0] => {
                assert_eq!(usize::from(n), roster.pools.len(), "pool ordinal");
                let (name, limit, max_shards) = decode(&entry.value());
                assert!(
                    (1..=super::MAX_KEYS_PER_SHARD).contains(&limit)
                        && (1..=super::MAX_POOL_SHARDS).contains(&max_shards)
                );
                roster.pools.push(Pool {
                    name,
                    limit,
                    max_shards,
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
    assert!(
        roster
            .pools
            .iter()
            .all(|p| p.shards.len() <= usize::from(p.max_shards))
    );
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
            while slot < roster.shards.len() && !roster.shards[slot].accepting(roster.limit) {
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
        let (root, ordinal, maximum) = INDEX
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
                    index.roster.pools[n].max_shards,
                ))
            })
            .map_err(ReservationError::Placement)?;
        if routes.len() == subjects.len() {
            break None;
        }
        if ordinal >= maximum {
            break Some(Placement::Full);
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

fn with_operator<T>(
    caller: Principal,
    f: impl FnOnce(&mut Index) -> Result<T, ShardError>,
) -> Result<T, ShardError> {
    INDEX.with_borrow_mut(|index| {
        let index = index.as_mut().expect("open routes");
        if index.roster.operator != Some(caller) {
            return Err(ShardError::Unauthorized);
        }
        f(index)
    })
}

/// Open a named pool once. Replay preserves all retained limits.
/// # Errors
/// Refuses unauthorized callers or invalid pool names and counts.
pub fn open_shard_pool(caller: Principal, pool: &str) -> Result<(), ShardError> {
    with_operator(caller, |index| {
        if pool.is_empty() || pool.len() > 64 {
            return Err(ShardError::InvalidPolicy);
        }
        if index.roster.pool(pool).is_some() {
            return Ok(());
        }
        let n = index.roster.pools.len();
        if n >= 32 {
            return Err(ShardError::InvalidPolicy);
        }
        index.roster.pools.push(Pool {
            name: pool.to_owned(),
            limit: 100,
            max_shards: 1,
            shards: Vec::new(),
        });
        index.save_pool(n);
        Ok(())
    })
}

/// Raise one absolute limit without changing any account route.
/// # Errors
/// Refuses unauthorized callers, unknown pools, reductions and unsupported limits.
pub fn raise_shard_pool_limit(
    caller: Principal,
    pool: &str,
    limit: PoolLimit,
) -> Result<(), ShardError> {
    with_operator(caller, |index| {
        let n = index.roster.pool(pool).ok_or(ShardError::UnknownShard)?;
        let p = &mut index.roster.pools[n];
        match limit {
            PoolLimit::Seats(v) if (p.limit..=super::MAX_KEYS_PER_SHARD).contains(&v) => {
                p.limit = v
            }
            PoolLimit::Shards(v) if (p.max_shards..=super::MAX_POOL_SHARDS).contains(&v) => {
                p.max_shards = v
            }
            _ => return Err(ShardError::InvalidPolicy),
        }
        index.save_pool(n);
        Ok(())
    })
}

/// Read the active limits even before the first shard is created.
/// # Errors
/// Refuses unauthorized callers and unknown pools.
/// # Panics
/// Requires an opened index with a valid, bounded shard roster.
pub fn observe_shard_pool(caller: Principal, pool: &str) -> Result<PoolStatus, ShardError> {
    with_operator(caller, |index| {
        let n = index.roster.pool(pool).ok_or(ShardError::UnknownShard)?;
        let p = &index.roster.pools[n];
        Ok(PoolStatus {
            max_shards: p.max_shards,
            seats_per_shard: p.limit,
            allocated: p.shards.len().try_into().expect("pool roster"),
        })
    })
}

fn record_shard(pool: &str, ordinal: u8, target: ShardTarget) {
    INDEX.with_borrow_mut(|i| {
        let i = i.as_mut().expect("open routes");
        let n = i.roster.pool(pool).expect("configured pool");
        assert!(ordinal < i.roster.pools[n].max_shards);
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
                closed: false,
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
            .flat_map(|pool| pool.shards.iter().map(move |shard| (pool.limit, shard)))
            .filter(|(_, shard)| shard.target.shard == principal);
        let (limit, shard) = shards.next().ok_or(super::ShardError::UnknownShard)?;
        if shards.next().is_some() {
            return Err(super::ShardError::GenerationChanged);
        }
        Ok(shard.status(limit))
    })
}

impl Shard {
    fn accepting(&self, limit: u32) -> bool {
        !self.closed && !self.draining && self.occupied < limit
    }
    fn status(&self, limit: u32) -> super::ShardStatus {
        super::ShardStatus {
            target: self.target.clone(),
            draining: self.draining,
            accepting: self.accepting(limit),
            admissions_closed: self.closed,
            seats_per_shard: limit,
            live_placements: self.occupied,
        }
    }
}

fn fence(
    caller: Principal,
    target: &ShardTarget,
    drain: bool,
) -> Result<(Principal, u32), super::ShardError> {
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
        if !shard.closed || (drain && !shard.draining) {
            shard.closed = true;
            shard.draining |= drain;
            index.save_shard(pool, slot);
        }
        Ok((index.roster.root, occupied))
    })
}

/// Close new admissions locally and retain the exact allocation.
/// # Errors
/// Refuses unauthorized callers and stale targets.
pub fn close_shard_admissions(caller: Principal, target: &ShardTarget) -> Result<(), ShardError> {
    fence(caller, target, false).map(|_| ())
}

/// Fence the exact generation locally. Release it to its creator once evacuated.
/// # Errors
/// A lost release acknowledgement is recovered by repeating the same drain.
/// # Panics
/// Requires an open hub.
pub async fn begin_shard_drain(target: ShardTarget) -> Result<u32, super::ShardError> {
    let (root, occupied) = fence(ic_platform_runtime::system::caller(), &target, true)?;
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
        #[$crate::__canic_update(contract = $crate::sharding::OpenShardPool)]
        fn open_shard_pool(pool: String) -> Result<(), $crate::sharding::ShardError> {
            $crate::sharding::routes::open_shard_pool(
                $crate::__private::runtime::system::caller(),
                &pool,
            )
        }
        #[$crate::__canic_update(contract = $crate::sharding::RaiseShardPoolLimit)]
        fn raise_shard_pool_limit(
            input: (String, $crate::sharding::PoolLimit),
        ) -> Result<(), $crate::sharding::ShardError> {
            $crate::sharding::routes::raise_shard_pool_limit(
                $crate::__private::runtime::system::caller(),
                &input.0,
                input.1,
            )
        }
        #[$crate::__canic_update(contract = $crate::sharding::ObserveShardPool)]
        fn observe_shard_pool(
            pool: String,
        ) -> Result<$crate::sharding::PoolStatus, $crate::sharding::ShardError> {
            $crate::sharding::routes::observe_shard_pool(
                $crate::__private::runtime::system::caller(),
                &pool,
            )
        }
        #[$crate::__canic_update(contract = $crate::sharding::CloseShardAdmissions)]
        fn close_shard_admissions(
            target: $crate::sharding::ShardTarget,
        ) -> Result<(), $crate::sharding::ShardError> {
            $crate::sharding::routes::close_shard_admissions(
                $crate::__private::runtime::system::caller(),
                &target,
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
