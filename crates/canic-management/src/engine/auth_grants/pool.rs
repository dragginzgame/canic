//! Pool approvals and verified installations share Root's retained Auth custody.
use super::{Rows, STATE, change};
use canic::auth::enrollment::{Authority, Error, Grant, Pool, Replacement, types::Principal};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
enum Record {
    Policy {
        grant: Grant<Pool>,
        generation: u64,
        revoked: bool,
        previous: Option<Box<Replacement<Pool>>>,
    },
    Member {
        receiver: Principal,
        generation: [u8; 32],
        placement: [u8; 32],
        returned: bool,
        confirmed: bool,
    },
    Archived {
        receiver: Principal,
        generation: [u8; 32],
        placement: [u8; 32],
        authority: Vec<u8>,
    },
    RetiredKey {
        placement: [u8; 32],
        key: [u8; 32],
    },
}

// Principal keys have at most 29 bytes. Retired individual keys have at least 33.
fn key(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(b"canic.root.pool_receiver.v1");
    hash.update([kind]);
    for part in parts {
        hash.update(part);
    }
    hash.finalize().to_vec()
}

fn policy_key(placement: &[u8; 32]) -> Vec<u8> {
    key(0, &[placement])
}
fn member_key(receiver: Principal) -> Vec<u8> {
    key(1, &[receiver.as_slice()])
}

const LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 65536,
    allocation: 524288,
    nodes: 65536,
    depth: 20,
};
fn decode_record(bytes: &[u8]) -> Record {
    let (expected, payload) = bytes
        .split_at_checked(32)
        .expect("truncated pool enrollment");
    assert_eq!(
        expected,
        &Sha256::digest(payload)[..],
        "damaged pool enrollment"
    );
    crate::storage::decode_payload(payload, LIMITS).expect("retained pool enrollment")
}
fn read(rows: &Rows, id: &Vec<u8>) -> Option<Record> {
    rows.get(id).map(|bytes| decode_record(&bytes))
}
fn put(rows: &mut Rows, id: Vec<u8>, record: &Record) {
    let payload =
        ic_wire::evolution::encode_closed_core(record, ic_wire::Encoding::Payload, LIMITS)
            .expect("bounded pool enrollment");
    let mut bytes = Sha256::digest(&payload).to_vec();
    bytes.extend(payload);
    rows.insert(id, bytes);
    crate::storage::changed();
}
pub(super) fn validate_row(rows: &Rows, id: &[u8], bytes: &[u8]) {
    let record = decode_record(bytes);
    let expected = match record {
        Record::Policy {
            grant,
            generation,
            previous,
            ..
        } => {
            assert!(generation > 0 && (generation == 1) == previous.is_none());
            assert_eq!(
                grant.receiver.root,
                ic_platform_runtime::system::canister_self()
            );
            Authority::new(grant.for_receiver(grant.receiver.root), grant.not_before_ns)
                .expect("valid pool grant");
            policy_key(&grant.receiver.placement)
        }
        Record::Member {
            receiver,
            placement,
            ..
        } => {
            assert!(
                rows.contains_key(&receiver.as_slice().to_vec())
                    && rows.contains_key(&policy_key(&placement))
            );
            member_key(receiver)
        }
        Record::Archived {
            receiver,
            generation,
            placement,
            authority,
        } => {
            assert!(rows.contains_key(&policy_key(&placement)));
            assert!(
                Authority::reopen(receiver, &authority)
                    .expect("archived receiver authority")
                    .current_grant()
                    .2
            );
            key(3, &[receiver.as_slice(), &generation])
        }
        Record::RetiredKey {
            placement,
            key: retired,
        } => {
            assert!(rows.contains_key(&policy_key(&placement)));
            key(2, &[&placement, &retired])
        }
    };
    assert_eq!(expected, id, "pool enrollment key");
}

fn with_rows<T>(f: impl FnOnce(&mut Rows) -> T) -> T {
    STATE.with_borrow_mut(|s| f(&mut s.as_mut().expect("open Root").auth_history))
}

/// Approve an immutable placement branch under this Root.
pub fn configure(grant: Grant<Pool>, now: u64) -> Result<(), Error> {
    if grant.receiver.root != ic_platform_runtime::system::canister_self() {
        return Err(Error::Binding);
    }
    let id = policy_key(&grant.receiver.placement);
    if let Some(Record::Policy {
        grant: old,
        revoked,
        ..
    }) = with_rows(|rows| read(rows, &id))
    {
        return if old == grant && !revoked {
            Ok(())
        } else {
            Err(Error::Conflict)
        };
    }
    Authority::new(grant.for_receiver(grant.receiver.root), now)?;
    super::super::sharding::check_receiver_pool(&grant)?;
    with_rows(|rows| {
        put(
            rows,
            id,
            &Record::Policy {
                grant,
                generation: 1,
                revoked: false,
                previous: None,
            },
        )
    });
    Ok(())
}

/// Retire a reviewed branch, including receivers that have not pulled the revocation yet.
pub fn revoke(grant: &Grant<Pool>) -> Result<(), Error> {
    with_rows(|rows| {
        let id = policy_key(&grant.receiver.placement);
        let Some(Record::Policy {
            grant: old,
            generation,
            revoked,
            previous,
        }) = read(rows, &id)
        else {
            return Err(Error::Binding);
        };
        if &old != grant {
            return Err(Error::Conflict);
        }
        if !revoked {
            put(
                rows,
                id,
                &Record::Policy {
                    grant: old,
                    generation,
                    revoked: true,
                    previous,
                },
            );
        }
        Ok(())
    })
}

/// Replace the verification key or extend the deadline under explicit operator approval.
pub fn replace(input: Replacement<Pool>, now: u64) -> Result<(), Error> {
    with_rows(|rows| {
        let placement = input.previous.receiver.placement;
        let id = policy_key(&placement);
        let Some(Record::Policy {
            mut grant,
            generation,
            revoked,
            previous,
        }) = read(rows, &id)
        else {
            return Err(Error::Binding);
        };
        if revoked {
            return Err(Error::Conflict);
        }
        if previous.as_deref() == Some(&input) {
            return Ok(());
        }
        if generation != input.generation || grant != input.previous {
            return Err(Error::Conflict);
        }
        if input.expires_at_ns < grant.expires_at_ns || now >= input.expires_at_ns {
            return Err(Error::Expired);
        }
        if grant.key == input.key && grant.expires_at_ns == input.expires_at_ns
            || rows.contains_key(&key(2, &[&placement, &input.key]))
        {
            return Err(Error::Conflict);
        }
        let old = grant.key;
        grant.key = input.key;
        grant.expires_at_ns = input.expires_at_ns;
        Authority::new(grant.for_receiver(grant.receiver.root), now)?;
        let generation = generation.checked_add(1).ok_or(Error::Closed)?;
        if old != grant.key {
            put(
                rows,
                key(2, &[&placement, &old]),
                &Record::RetiredKey {
                    placement,
                    key: old,
                },
            );
        }
        put(
            rows,
            id,
            &Record::Policy {
                grant,
                generation,
                revoked: false,
                previous: Some(Box::new(input)),
            },
        );
        Ok(())
    })
}

pub(crate) fn bind(receiver: Principal, generation: [u8; 32], placement: [u8; 32], now: u64) {
    let policy = with_rows(|rows| read(rows, &policy_key(&placement)));
    let Some(Record::Policy {
        grant,
        revoked: false,
        ..
    }) = policy
    else {
        return;
    };
    if now < grant.not_before_ns || now >= grant.expires_at_ns {
        return;
    }
    if super::contains(receiver) {
        if !returned(receiver) {
            return;
        }
        let authority =
            Authority::new(grant.for_receiver(receiver), now).expect("validated pool terms");
        with_rows(|rows| {
            rows.insert(
                receiver.as_slice().to_vec(),
                authority.checkpoint().expect("bounded receiver authority"),
            )
        });
    } else {
        super::configure(grant.for_receiver(receiver), now, || true).expect("validated pool terms");
    }
    with_rows(|rows| {
        put(
            rows,
            member_key(receiver),
            &Record::Member {
                receiver,
                generation,
                placement,
                returned: false,
                confirmed: false,
            },
        )
    });
}

fn member(rows: &Rows, receiver: Principal) -> Option<Record> {
    let record = read(rows, &member_key(receiver))?;
    assert!(matches!(record, Record::Member { .. }), "pool member row");
    Some(record)
}

pub(super) fn has_membership(receiver: Principal) -> bool {
    with_rows(|rows| member(rows, receiver).is_some())
}

/// True while the original installation still holds the pool grant.
#[must_use]
pub fn is_member(receiver: Principal) -> bool {
    with_rows(|rows| {
        matches!(
            member(rows, receiver),
            Some(Record::Member {
                returned: false,
                ..
            })
        )
    })
}

/// Historical membership after verified retirement and return to inventory.
#[must_use]
pub fn returned(receiver: Principal) -> bool {
    with_rows(|rows| {
        matches!(
            member(rows, receiver),
            Some(Record::Member { returned: true, .. })
        )
    })
}

/// Seal receiver authority in the transaction that closes role issuance.
pub(crate) fn seal(receiver: Principal, generation: [u8; 32], now: u64) {
    let member = with_rows(|rows| member(rows, receiver));
    if let Some(Record::Member {
        generation: bound,
        returned: false,
        ..
    }) = member
    {
        assert_eq!(bound, generation, "retiring receiver generation");
        change(receiver, Error::Binding, |a| a.revoke(now)).expect("seal verified receiver");
    }
}

fn sealed_authority(rows: &Rows, receiver: Principal) -> Option<Vec<u8>> {
    let bytes = rows.get(&receiver.as_slice().to_vec())?;
    Authority::reopen(receiver, &bytes)
        .expect("retiring receiver authority")
        .current_grant()
        .2
        .then_some(bytes)
}

/// Check the exact sealed installation before allowing its retirement.
/// # Panics
/// Traps if Root cannot reopen its retained receiver authority.
#[must_use]
pub fn sealed(receiver: Principal, generation: [u8; 32]) -> bool {
    with_rows(|rows| {
        matches!(member(rows, receiver), Some(Record::Member { generation: g, returned: false, .. }) if g == generation)
            && sealed_authority(rows, receiver).is_some()
    })
}

/// Called only while committing a verified, empty standby return.
pub(crate) fn archive(receiver: Principal, generation: [u8; 32]) {
    with_rows(|rows| {
        let Some(Record::Member {
            generation: bound,
            placement,
            returned: false,
            ..
        }) = member(rows, receiver)
        else {
            return;
        };
        assert_eq!(bound, generation, "return receiver generation");
        let authority = sealed_authority(rows, receiver).expect("return requires sealed receiver");
        put(
            rows,
            key(3, &[receiver.as_slice(), &generation]),
            &Record::Archived {
                receiver,
                generation,
                placement,
                authority,
            },
        );
        put(
            rows,
            member_key(receiver),
            &Record::Member {
                receiver,
                generation,
                placement,
                returned: true,
                confirmed: false,
            },
        );
    });
}

pub(super) fn synchronize(receiver: Principal, now: u64, for_snapshot: bool) -> Result<(), Error> {
    let Some(Record::Member {
        placement,
        returned,
        ..
    }) = with_rows(|rows| member(rows, receiver))
    else {
        return Ok(());
    };
    if for_snapshot && returned {
        return Err(Error::Binding);
    }
    synchronize_placement(receiver, placement, now)
}

fn synchronize_placement(receiver: Principal, placement: [u8; 32], now: u64) -> Result<(), Error> {
    let Some(Record::Policy { grant, revoked, .. }) =
        with_rows(|rows| read(rows, &policy_key(&placement)))
    else {
        panic!("missing receiver policy");
    };
    change(receiver, Error::Binding, |authority| {
        let (prior, generation, closed) = authority.current_grant();
        if closed {
            return Ok(());
        }
        if revoked {
            return authority.revoke(now);
        }
        if prior.key != grant.key || prior.expires_at_ns != grant.expires_at_ns {
            authority.replace(
                &Replacement {
                    previous: prior.clone(),
                    generation,
                    key: grant.key,
                    expires_at_ns: grant.expires_at_ns,
                },
                now,
            )?;
        }
        Ok(())
    })
}

/// Exchange the caller's snapshot and its acknowledgement. The placement receipt tracks first acceptance only.
pub fn exchange(
    receiver: Principal,
    input: canic::auth::enrollment::PoolRequest,
    now: u64,
) -> Result<canic::auth::enrollment::PoolReply, Error> {
    use canic::auth::enrollment::{PoolReply, PoolRequest};
    let Some(Record::Member {
        generation,
        placement,
        confirmed,
        returned: false,
        ..
    }) = with_rows(|rows| member(rows, receiver))
    else {
        return Err(Error::Binding);
    };
    synchronize_placement(receiver, placement, now)?;
    match input {
        PoolRequest::Pull(request) => Ok(PoolReply::Snapshot {
            snapshot: Box::new(super::snapshot_authority(receiver, request, now)?),
            confirmation_needed: !confirmed,
        }),
        PoolRequest::Accepted(request) => {
            change(receiver, Error::Binding, |a| {
                a.accepts_confirmation(request, now)
                    .then_some(())
                    .ok_or(Error::Conflict)
            })?;
            if !confirmed {
                with_rows(|rows| {
                    put(
                        rows,
                        member_key(receiver),
                        &Record::Member {
                            receiver,
                            generation,
                            placement,
                            returned: false,
                            confirmed: true,
                        },
                    )
                });
            }
            Ok(PoolReply::Confirmed)
        }
    }
}

/// Project an installed assignment whose receiver has yet to acknowledge its first snapshot.
#[must_use]
pub fn placement(value: canic::sharding::Placement) -> canic::sharding::Placement {
    use canic::sharding::Placement;
    if let Placement::Assigned(allocation, text) = &value
        && let Ok(receiver) = Principal::from_text(text)
        && with_rows(
            |rows| matches!(member(rows,receiver),Some(Record::Member{generation,confirmed:false,returned:false,..}) if generation==allocation.generation),
        )
    {
        return Placement::EnrollmentPending(allocation.clone(), text.clone());
    }
    value
}
