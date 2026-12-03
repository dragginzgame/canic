use super::*;
use ic_auth_wire::wire;

pub(in crate::auth) fn grant() -> Grant {
    Grant {
        receiver: Principal::from_slice(&[1]),
        audience: AudienceId {
            canonical_network_id: [1; 32],
            application_id: [2; 32],
        },
        issuer: Principal::from_slice(&[2]),
        key: [
            0xea, 0x4a, 0x6c, 0x63, 0xe2, 0x9c, 0x52, 0x0a, 0xbe, 0xf5, 0x50, 0x7b, 0x13, 0x2e,
            0xc5, 0xf9, 0x95, 0x47, 0x76, 0xae, 0xbe, 0xbe, 0x7b, 0x92, 0x42, 0x1e, 0xea, 0x69,
            0x14, 0x46, 0xd2, 0x2c,
        ],
        grant: DelegatedRoleGrant {
            target: wire::Text::new("user".into()).unwrap(),
            scopes: wire::List::new(vec![wire::Text::new("read".into()).unwrap()]).unwrap(),
        },
        not_before_ns: 1,
        expires_at_ns: 300_000_000_000,
    }
}

#[test]
fn authority_retains_exact_windows_and_terminal_revocation() {
    let grant = grant();
    let mut authority = Authority::new(grant.clone(), 1).unwrap();
    let request = Request {
        challenge: [1; 32],
        receipt_deadline_ns: RECEIPT_NS,
    };
    assert_eq!(
        authority.snapshot(Principal::from_slice(&[9]), request, 2),
        Err(Error::Binding)
    );
    let first = authority.snapshot(grant.receiver, request, 3).unwrap();
    assert_eq!(
        first.revision, 1,
        "refusals do not consume snapshot revision"
    );
    assert_eq!(
        authority.snapshot(grant.receiver, request, 2),
        Err(Error::Invalid)
    );
    assert_eq!(
        authority.snapshot(grant.receiver, request, 4).unwrap(),
        first
    );
    let changed = Request {
        receipt_deadline_ns: RECEIPT_NS + 1,
        ..request
    };
    assert_eq!(
        authority.snapshot(grant.receiver, changed, 5),
        Err(Error::Conflict)
    );
    // A refused pull still advances trusted time. It cannot consume a revision
    // or displace the previous receipt, even when the caller retries at that time.
    assert_eq!(
        authority.snapshot(grant.receiver, request, 4),
        Err(Error::Invalid)
    );
    assert_eq!(
        authority.snapshot(grant.receiver, request, 5).unwrap(),
        first
    );
    let bytes = authority.checkpoint().unwrap();
    assert!(Authority::reopen(Principal::anonymous(), &bytes).is_err());
    // The positional predecessor has a valid digest but no sparse root block.
    let positional = &bytes[32..bytes.len() - 1];
    let mut predecessor = <sha2::Sha256 as sha2::Digest>::digest(positional).to_vec();
    predecessor.extend_from_slice(positional);
    assert!(Authority::reopen(grant.receiver, &predecessor).is_err());
    let mut damaged = bytes.clone();
    *damaged.last_mut().unwrap() ^= 1;
    assert!(Authority::reopen(grant.receiver, &damaged).is_err());
    authority = Authority::reopen(grant.receiver, &bytes).unwrap();
    assert_eq!(
        authority.snapshot(grant.receiver, request, 4),
        Err(Error::Invalid)
    );
    assert_eq!(
        authority.snapshot(grant.receiver, request, 5).unwrap(),
        first
    );
    authority.revoke(6).unwrap();
    authority = Authority::reopen(grant.receiver, &authority.checkpoint().unwrap()).unwrap();
    authority.matches(&grant).unwrap(); // Configuration retry does not clear retirement.
    assert_eq!(
        authority.snapshot(grant.receiver, request, 7),
        Err(Error::Conflict)
    );
    let retired = authority
        .snapshot(
            grant.receiver,
            Request {
                challenge: [2; 32],
                ..request
            },
            8,
        )
        .unwrap();
    assert!(retired.revoked);
    assert_eq!(retired.revision, first.revision + 1);
    assert!(retired.generation > first.generation);
    assert_ne!(
        retired.metadata().unwrap().authority_digest,
        first.metadata().unwrap().authority_digest
    );
    assert_eq!(
        authority.snapshot(grant.receiver, retired.request, RECEIPT_NS),
        Err(Error::Expired)
    );
}

#[test]
fn expired_pending_work_cannot_renew_or_replace_newer_admission() {
    let (mut receiver, mut engine, mut authority) = receiver_engine();
    let first = response(&mut receiver, engine.state(), &mut authority, 2, 1);
    let late = duplicate(&first);
    let after_commit = duplicate(&first);
    assert_eq!(receiver.begin(3), Err(Error::Busy));
    assert_eq!(
        receiver.finish(engine.state(), first, RECEIPT_NS + 2),
        Err(Error::Expired)
    );
    assert!(engine.enrollment().is_none());
    authority.revoke(RECEIPT_NS + 3).unwrap();
    let next = response(
        &mut receiver,
        engine.state(),
        &mut authority,
        RECEIPT_NS + 3,
        2,
    );
    assert_eq!(
        receiver.finish(engine.state(), late, RECEIPT_NS + 4),
        Err(Error::Conflict)
    );
    assert!(engine.enrollment().is_none());
    receiver
        .finish(engine.state(), next, RECEIPT_NS + 4)
        .unwrap();
    let retained = receiver.current(RECEIPT_NS + 4).unwrap().clone();
    let metadata = engine.enrollment().unwrap();
    assert_eq!(metadata.challenge, [2; 32]);
    assert!(retained.revoked);
    assert_eq!(retained.request.receipt_deadline_ns, 2 * RECEIPT_NS + 3);
    assert_eq!(
        receiver.finish(engine.state(), after_commit, RECEIPT_NS + 5),
        Err(Error::Conflict)
    );
    assert_eq!(engine.enrollment(), Some(metadata));
    assert_eq!(receiver.current(RECEIPT_NS + 5), Ok(&retained));
}

fn receiver_engine() -> (
    Receiver,
    supplier::receiver_memory::StableReceiver,
    Authority,
) {
    let grant = grant();
    let memory = memory_config();
    let binding = memory.enrollment;
    let engine = fresh_engine(memory);
    (
        Receiver::new(binding, grant.audience(), 1).unwrap(),
        engine,
        Authority::new(grant, 1).unwrap(),
    )
}

pub(in crate::auth) fn response(
    receiver: &mut Receiver,
    engine: &mut supplier::receiver_memory::MemoryReceiver,
    authority: &mut Authority,
    now: u64,
    nonce: u8,
) -> Authenticated {
    let start = receiver.begin(now).unwrap();
    let pull = receiver
        .prepare(
            engine,
            Challenge {
                start,
                bytes: [nonce; 32],
            },
            now,
        )
        .unwrap();
    let snapshot = authority
        .snapshot(grant().receiver, pull.request, now)
        .unwrap();
    Authenticated { pull, snapshot }
}

#[test]
fn sign_in_refreshes_a_live_stale_snapshot_or_retries_an_interrupted_first_pull() {
    let (mut receiver, mut engine, mut authority) = receiver_engine();
    assert!(!receiver.needs_session_refresh(1));
    let (mut interrupted, _, _) = receiver_engine();
    interrupted.begin(1).unwrap();
    assert!(!interrupted.needs_session_refresh(RECEIPT_NS));
    assert!(interrupted.needs_session_refresh(1 + RECEIPT_NS));
    let first = response(&mut receiver, engine.state(), &mut authority, 2, 1);
    let stale = first.snapshot.expires_at_ns;
    let expires = first.snapshot.grant.expires_at_ns;
    receiver.finish(engine.state(), first, 2).unwrap();
    assert!(!receiver.needs_session_refresh(stale - 1));
    assert!(receiver.needs_session_refresh(stale));
    assert!(!receiver.needs_session_refresh(expires));
    let (mut reopened, _, _) = receiver_engine();
    reopened.reopen(receiver, stale);
    assert!(!reopened.needs_session_refresh(stale));
}

fn duplicate(response: &Authenticated) -> Authenticated {
    Authenticated {
        pull: Pull {
            authority: response.pull.authority,
            start: response.pull.start.clone(),
            request: response.pull.request,
        },
        snapshot: response.snapshot.clone(),
    }
}

#[test]
fn complete_reply_validation_precedes_atomic_metadata_and_entry_installation() {
    // These deliberately forged authenticated markers are private unit-test
    // construction. Public callers can only obtain one from a direct IC call.
    for fault in 0..9 {
        let (mut receiver, mut engine, mut authority) = receiver_engine();
        let mut reply = response(&mut receiver, engine.state(), &mut authority, 2, 1);
        match fault {
            0 => reply.pull.authority = Principal::from_slice(&[4]),
            1 => reply.snapshot.grant.receiver = Principal::from_slice(&[4]),
            2 => reply.snapshot.grant.audience.application_id = [9; 32],
            3 => reply.snapshot.request.challenge = [9; 32],
            4 => reply.snapshot.request.receipt_deadline_ns += 1,
            5 => reply.snapshot.issued_at_ns += 1,
            6 => reply.snapshot.expires_at_ns = reply.snapshot.issued_at_ns,
            7 => {
                reply.snapshot.grant.grant.scopes = wire::List::new(vec![
                    wire::Text::new("z".into()).unwrap(),
                    wire::Text::new("a".into()).unwrap(),
                ])
                .unwrap()
            }
            8 => reply.snapshot.grant.key = [0; 32],
            _ => unreachable!(),
        }
        assert!(
            receiver.finish(engine.state(), reply, 2).is_err(),
            "fault {fault}"
        );
        assert!(engine.enrollment().is_none());
        assert_eq!(receiver.current(2), Err(Error::Closed));
    }
    let (mut receiver, mut engine, mut authority) = receiver_engine();
    let first = response(&mut receiver, engine.state(), &mut authority, 2, 1);
    let replay = duplicate(&first);
    let late = duplicate(&first);
    receiver.finish(engine.state(), first, 2).unwrap();
    let metadata = engine.enrollment().unwrap();
    receiver.finish(engine.state(), replay, 3).unwrap();
    assert_eq!(engine.enrollment(), Some(metadata));
    let newer = response(&mut receiver, engine.state(), &mut authority, 4, 2);
    assert_eq!(
        receiver.finish(engine.state(), late, 5),
        Err(Error::Conflict)
    );
    receiver.finish(engine.state(), newer, 5).unwrap();
    assert_eq!(
        engine.enrollment().unwrap().authority_digest,
        metadata.authority_digest
    );

    authority.revoke(6).unwrap();
    let revoked = response(&mut receiver, engine.state(), &mut authority, 6, 3);
    receiver.finish(engine.state(), revoked, 6).unwrap();
    let retired = engine.enrollment().unwrap();
    let mut revived = response(&mut receiver, engine.state(), &mut authority, 7, 4);
    revived.snapshot.revoked = false;
    revived.snapshot.generation += 1;
    assert_eq!(
        receiver.finish(engine.state(), revived, 7),
        Err(Error::Conflict)
    );
    assert_eq!(engine.enrollment(), Some(retired));
    assert!(receiver.current(7).unwrap().revoked);
    assert!(!receiver.needs_session_refresh(7 + FRESHNESS_NS));
}

pub(in crate::auth) fn memory_config() -> supplier::receiver_memory::MemoryConfig {
    use supplier::{
        receiver_memory::{
            EnrollmentBinding, LoginLimits, MemoryConfig, SessionCapacity, UnknownLogoutLimits,
        },
        verification::VerificationCosts,
    };
    let grant = grant();
    let binding = EnrollmentBinding {
        receiver: grant.receiver,
        authority: Principal::from_slice(&[3]),
    };
    MemoryConfig {
        audience: grant.audience(),
        enrollment: binding,
        login: LoginLimits {
            max_device_slots: 1,
            max_login_ttl_ns: 300_000_000_000,
            max_retained_device_slots: 1,
        },
        capacity: SessionCapacity {
            max_sessions: 1,
            max_replays: 2,
            max_replays_per_account: 2,
            max_encoded_bytes: 4096,
        },
        verification_capacity: 10,
        refill_interval_ns: 1_000_000_000,
        verification_costs: VerificationCosts {
            ed25519: 1,
            certified: 2,
        },
        unknown_logout: UnknownLogoutLimits {
            max_denials: 1,
            capacity: 1,
            refill_interval_ns: 1_000_000_000,
        },
    }
}

pub(in crate::auth) fn fresh_engine(
    memory: supplier::receiver_memory::MemoryConfig,
) -> supplier::receiver_memory::StableReceiver {
    let key = "auth.receiver.engine.v1";
    let runtime = crate::storage::bootstrap(
        ic_storage::DefaultMemoryImpl::default(),
        true,
        "auth",
        &[key],
        320,
    );
    supplier::receiver_memory::StableReceiver::new_fresh(
        runtime
            .open_memory(&ic_storage::StableKey::parse(key).unwrap())
            .unwrap(),
        memory,
        1,
    )
    .unwrap()
}
