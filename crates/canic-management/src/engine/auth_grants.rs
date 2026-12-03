//! Root's per-receiver enrollment authority. A reserved empty key records the number of grants.
#[cfg(feature = "sharding")]
pub mod pool;
use super::STATE;
use canic::auth::enrollment::{Authority, Error, Grant, Request, Snapshot, types::Principal};
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, adapter::StableBTreeMap};

pub(super) type Rows = StableBTreeMap<Vec<u8>, Vec<u8>>;

pub(super) fn open(runtime: &MemoryRuntime<DefaultMemoryImpl>, fresh: bool) -> Rows {
    let mut rows: Rows = canic::storage::map(runtime, crate::storage::AUTH_HISTORY_KEY, fresh);
    if fresh {
        rows.insert(Vec::new(), vec![0]);
    }
    let count = grant_count(&rows);
    let mut grants = 0;
    for entry in rows.iter() {
        #[cfg(feature = "sharding")]
        if entry.key().len() == 32 {
            pool::validate_row(&rows, entry.key(), &entry.value());
            continue;
        }
        if entry.key().len() > 32 {
            let receiver = &entry.key()[..entry.key().len() - 32];
            assert!(
                receiver.len() <= 29
                    && rows.contains_key(&receiver.to_vec())
                    && entry.value().is_empty(),
                "invalid retired key"
            );
        } else if !entry.key().is_empty() {
            grants += 1;
            let receiver = Principal::try_from_slice(entry.key()).expect("invalid enrollment key");
            Authority::reopen(receiver, &entry.value()).expect("invalid retained enrollment");
        }
    }
    assert_eq!(grants, count, "invalid grant count");
    rows
}

// Keep existing counts byte-for-byte for maintenance custody. Older Roots
// refuse larger counts on reopen. The count checks completeness on upgrade.
fn grant_count(rows: &Rows) -> u64 {
    let count = rows.get(&Vec::new()).expect("missing enrollment count");
    match count.as_slice() {
        [n] => u64::from(*n),
        bytes => {
            let n = u64::from_le_bytes(bytes.try_into().expect("invalid enrollment count"));
            assert!(n > u64::from(u8::MAX), "invalid enrollment count");
            n
        }
    }
}

pub(super) fn commitment(rows: &Rows) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"canic.root.receiver_grants.v1");
    for entry in rows.iter() {
        let key = entry.key();
        let value = entry.value();
        hash.update((key.len() as u64).to_le_bytes());
        hash.update(key);
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    hash.finalize().into()
}

/// Whether Root has ever approved this receiver, including terminal revocations.
/// # Panics
/// Requires the management store to be open.
#[must_use]
pub fn contains(receiver: Principal) -> bool {
    !receiver.as_slice().is_empty()
        && STATE.with_borrow(|state| {
            state
                .as_ref()
                .expect("open Root")
                .auth_history
                .contains_key(&receiver.as_slice().to_vec())
        })
}

/// Admit an immutable grant, or check an exact configuration retry.
/// # Errors
/// Refuses invalid, conflicting or ineligible grants.
/// # Panics
/// Requires an open, consistent store.
pub fn configure(grant: Grant, now: u64, eligible: impl FnOnce() -> bool) -> Result<(), Error> {
    let receiver = grant.receiver;
    if receiver.as_slice().is_empty() {
        return Err(Error::Binding);
    }
    #[cfg(feature = "sharding")]
    if pool::has_membership(receiver) {
        return Err(Error::Binding);
    }
    if contains(receiver) {
        return STATE.with_borrow(|state| {
            let rows = &state.as_ref().expect("open Root").auth_history;
            let bytes = rows
                .get(&receiver.as_slice().to_vec())
                .expect("retained grant");
            Authority::reopen(receiver, &bytes)
                .expect("invalid retained grant")
                .matches(&grant)
        });
    }
    if !eligible() {
        return Err(Error::Binding);
    }
    STATE.with_borrow_mut(|state| {
        let rows = &mut state.as_mut().expect("open Root").auth_history;
        let count = grant_count(rows) + 1;
        let authority = Authority::new(grant, now)?;
        rows.insert(
            receiver.as_slice().to_vec(),
            authority.checkpoint().expect("grant budget"),
        );
        rows.insert(
            Vec::new(),
            u8::try_from(count).map_or_else(|_| count.to_le_bytes().to_vec(), |n| vec![n]),
        );
        crate::storage::changed();
        Ok(())
    })
}

fn change<T>(
    receiver: Principal,
    missing: Error,
    f: impl FnOnce(&mut Authority) -> Result<T, Error>,
) -> Result<T, Error> {
    STATE.with_borrow_mut(|state| {
        let rows = &mut state.as_mut().expect("open Root").auth_history;
        if rows.len() == 1 {
            return Err(Error::Closed);
        }
        let key = receiver.as_slice().to_vec();
        if key.is_empty() {
            return Err(missing);
        }
        let bytes = rows.get(&key).ok_or(missing)?;
        let mut authority = Authority::reopen(receiver, &bytes).expect("invalid retained grant");
        let result = f(&mut authority);
        let next = authority.checkpoint().expect("enrollment budget");
        if next != bytes {
            rows.insert(key, next);
            crate::storage::changed();
        }
        result
    })
}

/// Retire the original grant permanently.
/// # Errors
/// Refuses missing, conflicting or stale authority.
/// # Panics
/// Requires an open, consistent store.
pub fn revoke(grant: &Grant, now: u64) -> Result<(), Error> {
    #[cfg(feature = "sharding")]
    pool::synchronize(grant.receiver, now, false)?;
    change(grant.receiver, Error::Closed, |authority| {
        authority.matches(grant)?;
        authority.revoke(now)
    })
}

/// Return the snapshot bound to the calling receiver and original request.
/// # Errors
/// Preserves the enrollment contract's binding, clock and replay refusals.
/// # Panics
/// Requires an open, consistent store.
pub fn snapshot(caller: Principal, request: Request, now: u64) -> Result<Snapshot, Error> {
    #[cfg(feature = "sharding")]
    pool::synchronize(caller, now, true)?;
    snapshot_authority(caller, request, now)
}

fn snapshot_authority(caller: Principal, request: Request, now: u64) -> Result<Snapshot, Error> {
    change(caller, Error::Binding, |authority| {
        authority.snapshot(caller, request, now)
    })
}

/// Controller-approved replacement on the existing receiver's durable row.
/// # Errors
/// Refuses stale grants, retired keys and terminal revocations.
/// # Panics
/// Requires open, consistent grant storage.
pub fn replace(input: &canic::auth::enrollment::Replacement, now: u64) -> Result<(), Error> {
    let receiver = input.previous.receiver;
    #[cfg(feature = "sharding")]
    if pool::is_member(receiver) {
        return Err(Error::Binding);
    }
    let key = |public: &[u8; 32]| [receiver.as_slice(), public].concat();
    let rotates = input.key != input.previous.key;
    if rotates
        && STATE.with_borrow(|state| {
            state
                .as_ref()
                .expect("open Root")
                .auth_history
                .contains_key(&key(&input.key))
        })
    {
        return Err(Error::Conflict);
    }
    if change(receiver, Error::Binding, |authority| {
        authority.replace(input, now)
    })? && rotates
    {
        STATE.with_borrow_mut(|state| {
            state
                .as_mut()
                .expect("open Root")
                .auth_history
                .insert(key(&input.previous.key), Vec::new());
        });
    }
    Ok(())
}
