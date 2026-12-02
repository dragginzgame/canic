#[test]
fn hub_routes_reopen_ten_thousand_subjects_and_isolate_named_pools() {
    use crate::sharding::{Allocation, Placement, ShardTarget, routes};
    use ic_platform_types::Principal;
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };
    let memory = ic_storage::DefaultMemoryImpl::default();
    let keys = ["hub.roster.v1", "hub.owners.v1"];
    let open = |fresh| {
        let runtime = crate::storage::bootstrap(memory.clone(), fresh, "hub", &keys, 256);
        routes::open(
            &runtime,
            keys[0],
            keys[1],
            fresh.then_some((
                Principal::from_slice(&[1, 1]),
                Some(Principal::from_slice(&[9, 1])),
            )),
        );
    };
    let target = |id: u8| ShardTarget {
        allocation: Allocation {
            slot: u32::from(id),
            generation: [id; 32],
        },
        shard: Principal::from_slice(&[id, 1]),
    };
    let assign = |pool: &str, subject| {
        let mut call = std::pin::pin!(routes::assign_shard(pool, subject, || Ok::<_, ()>(())));
        let Poll::Ready(Ok(Placement::Assigned(_, id))) =
            call.as_mut().poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("expected a local assignment")
        };
        id
    };
    open(true);
    let operator = Principal::from_slice(&[9, 1]);
    routes::configure_shard_routes(operator, "users", 10_000).unwrap();
    routes::configure_shard_routes(operator, "other", 1).unwrap();
    routes::record_shard("users", 0, target(2));
    for n in 0..10_000_u32 {
        assert_eq!(
            assign("users", Principal::from_slice(&n.to_le_bytes())),
            target(2).shard.to_text()
        );
    }
    routes::record_shard("users", 1, target(3));
    routes::record_shard("other", 0, target(4));
    let alice = Principal::from_slice(&0_u32.to_le_bytes());
    assert_eq!(assign("other", alice), target(4).shard.to_text());
    assert_eq!(
        assign("users", Principal::from_slice(&10_000_u32.to_le_bytes())),
        target(3).shard.to_text()
    );
    super::INDEX.set(None); // A canister upgrade drops all heap leases.
    open(false);
    assert_eq!(routes::get_shard("users", alice), Some(target(2)));
    assert_eq!(routes::get_shard("other", alice), Some(target(4)));
    assert_eq!(routes::get_shard("missing", alice), None);
}

#[test]
fn drain_preserves_both_reservations_through_reopen_and_exact_confirmation() {
    use super::*;
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };
    fn local<F: Future>(f: F) -> F::Output {
        match std::pin::pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(v) => v,
            Poll::Pending => panic!("unexpected remote growth"),
        }
    }
    let principal = |id| Principal::from_slice(&[id, 1]);
    let root = principal(1);
    let operator = principal(9);
    let alice = principal(2);
    let memory = DefaultMemoryImpl::default();
    let open = |fresh| {
        let keys = ["hub.routes.v1", "hub.owners.v1"];
        let runtime = crate::storage::bootstrap(memory.clone(), fresh, "hub", &keys, 8);
        super::open(
            &runtime,
            keys[0],
            keys[1],
            fresh.then_some((root, Some(operator))),
        );
    };
    let target = |slot| ShardTarget {
        shard: principal(slot),
        allocation: super::super::Allocation {
            slot: slot.into(),
            generation: [slot; 32],
        },
    };
    let a = target(3);
    let b = target(4);
    let c = target(5);
    open(true);
    assert_eq!(
        configure_shard_routes(alice, "users", 1),
        Err(super::super::ShardError::Unauthorized)
    );
    configure_shard_routes(operator, "users", 2).unwrap();
    configure_shard_routes(operator, "users", 2).unwrap();
    assert_eq!(
        configure_shard_routes(operator, "users", 3),
        Err(super::super::ShardError::InvalidPolicy)
    );
    for (n, shard) in [a.clone(), b.clone(), c.clone()].into_iter().enumerate() {
        record_shard("users", n.try_into().unwrap(), shard);
    }
    // A free local slot must still check permission before consuming occupancy.
    let denied = || Err("scope lost");
    assert_eq!(
        local(assign_shard("users", alice, denied)),
        Err(ReservationError::Authorization("scope lost"))
    );
    assert_eq!(get_shard("users", alice), None);
    assert_eq!(observe(operator, a.shard).unwrap().live_placements, 0);

    local(assign_shard("users", alice, || Ok::<_, ()>(()))).unwrap();
    // An exact retry also needs permission to return the retained assignment.
    assert_eq!(
        local(assign_shard("users", alice, denied)),
        Err(ReservationError::Authorization("scope lost"))
    );
    assert_eq!(get_shard("users", alice), Some(a.clone()));
    assert!(fence(alice, &a).is_err());
    assert_eq!(fence(operator, &a).unwrap().1, 1);
    assert_eq!(
        local(prepare_move("users", alice, &a, || Err("forbidden"))),
        Err(ReservationError::Authorization("forbidden"))
    );
    assert_eq!(observe(operator, b.shard).unwrap().live_placements, 0);
    local(prepare_move("users", alice, &a, || Ok::<_, ()>(()))).unwrap();
    INDEX.set(None);
    open(false);
    assert_eq!(get_shard("users", alice), Some(a.clone()));
    assert_eq!(observe(operator, b.shard).unwrap().live_placements, 1);
    assert!(confirm_move("users", alice, &a, &c).is_err());
    confirm_move("users", alice, &a, &b).unwrap();
    INDEX.set(None);
    open(false);
    confirm_move("users", alice, &a, &b).unwrap();
    assert_eq!(fence(operator, &a).unwrap().1, 0);
    assert_eq!(observe(operator, b.shard).unwrap().live_placements, 1);
    fence(operator, &c).unwrap();
    assert!(confirm_move("users", alice, &c, &b).is_err());
}

mod batch {
    use super::super::*;
    use crate::{method::List, sharding::Allocation};
    use std::{
        cell::Cell,
        future::{Future, poll_fn},
        pin::{Pin, pin},
        task::{Context, Poll, Waker},
    };

    const POOL: &str = "wallets";
    fn id(n: u8) -> Principal {
        Principal::from_slice(&[n, 1])
    }

    fn target(n: u8) -> ShardTarget {
        ShardTarget {
            allocation: Allocation {
                slot: n.into(),
                generation: [n; 32],
            },
            shard: id(n),
        }
    }

    fn open_pool(memory: DefaultMemoryImpl, fresh: bool) {
        let keys = ["hub.roster.v1", "hub.owners.v1"];
        let runtime = crate::storage::bootstrap(memory, fresh, "hub", &keys, 32);
        open(
            &runtime,
            keys[0],
            keys[1],
            fresh.then_some((id(1), Some(id(9)))),
        );
        configure_shard_routes(id(9), POOL, 2).unwrap();
    }

    fn poll<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn ready<F: Future>(future: F) -> F::Output {
        let Poll::Ready(out) = poll(pin!(future)) else {
            panic!("unexpected wait")
        };
        out
    }

    #[test]
    fn overlapping_growth_replays_in_order_across_reopen() {
        let memory = DefaultMemoryImpl::default();
        open_pool(memory.clone(), true);
        let a = target(3);
        let b = target(4);
        record_shard(POOL, 0, a.clone());
        let wallets = [id(11), id(11), id(12), id(13), id(14), id(15)];
        let allow = || Ok::<_, ()>(());
        let waiting = Cell::new(true);
        let mut first = pin!(reserve_batch(
            POOL,
            &wallets,
            None,
            allow,
            async |_, _, ordinal| {
                if ordinal == 1 {
                    poll_fn(|_| {
                        if waiting.get() {
                            Poll::Pending
                        } else {
                            Poll::Ready(())
                        }
                    })
                    .await;
                    Ok(Placement::Busy)
                } else {
                    assert_eq!(ordinal, 2);
                    Ok(Placement::Full)
                }
            }
        ));
        assert!(poll(first.as_mut()).is_pending());
        assert_eq!(observe(id(9), a.shard).unwrap().live_placements, 2);
        let overlapping = [id(13), id(12)];
        let second = ready(reserve_batch(
            POOL,
            &overlapping,
            None,
            allow,
            async |_, _, ordinal| {
                assert_eq!(ordinal, 1);
                Ok(Placement::Assigned(b.allocation.clone(), b.shard.to_text()))
            },
        ))
        .unwrap();
        assert_eq!(second.routes, [b.clone(), a.clone()]);
        assert_eq!(second.stopped, None);

        waiting.set(false);
        let Poll::Ready(Ok(partial)) = poll(first.as_mut()) else {
            panic!("expected partial batch")
        };
        // The stale Busy reply cannot hide the routes now available on the second shard.
        assert_eq!(
            partial.routes,
            [a.clone(), a.clone(), a.clone(), b.clone(), b.clone()]
        );
        assert_eq!(partial.stopped, Some(Placement::Full));
        assert_eq!(get_shard(POOL, id(15)), None);

        INDEX.set(None);
        open_pool(memory, false);
        let replay = ready(reserve_batch(
            POOL,
            &wallets,
            None,
            allow,
            async |_, _, ordinal| {
                assert_eq!(ordinal, 2);
                Ok(Placement::Full)
            },
        ))
        .unwrap();
        assert_eq!(replay.routes, partial.routes);
        assert_eq!(replay.stopped, Some(Placement::Full));
        assert_eq!(observe(id(9), a.shard).unwrap().live_placements, 2);
        assert_eq!(observe(id(9), b.shard).unwrap().live_placements, 2);
        let known = List::<_, 5>::new(wallets[..5].to_vec()).unwrap();
        assert_eq!(
            ready(assign_shards(POOL, &known, allow)).unwrap().routes,
            replay.routes
        );
    }

    #[test]
    fn retry_after_missing_growth_reply_uses_same_ordinal_and_keeps_occupancy() {
        let memory = DefaultMemoryImpl::default();
        open_pool(memory.clone(), true);
        let a = target(3);
        let b = target(4);
        record_shard(POOL, 0, a.clone());
        let subjects = [id(11), id(12), id(13)];
        let allow = || Ok::<_, ()>(());
        let missing = ready(reserve_batch(
            POOL,
            &subjects,
            None,
            allow,
            async |_, _, ordinal| {
                assert_eq!(ordinal, 1);
                Err(crate::sharding::payment::AcquireError::Call(
                    crate::method::CallError::Reply(ic_wire::Error::Trailing),
                ))
            },
        ));
        assert_eq!(
            missing,
            Err(ReservationError::Placement(
                "shard capacity reply unavailable"
            ))
        );
        INDEX.set(None);
        open_pool(memory.clone(), false);
        assert_eq!(observe(id(9), a.shard).unwrap().live_placements, 2);

        // Drop the successful batch reply as if it never reached the application.
        let _ = ready(reserve_batch(
            POOL,
            &subjects,
            None,
            allow,
            async |_, _, ordinal| {
                assert_eq!(ordinal, 1);
                Ok(Placement::Assigned(b.allocation.clone(), b.shard.to_text()))
            },
        ))
        .unwrap();
        INDEX.set(None);
        open_pool(memory, false);
        let all = List::<_, 3>::new(subjects.to_vec()).unwrap();
        let replay = ready(assign_shards(POOL, &all, allow)).unwrap();
        assert_eq!(replay.routes, [a.clone(), a.clone(), b.clone()]);
        assert_eq!(replay.stopped, None);
        assert_eq!(observe(id(9), a.shard).unwrap().live_placements, 2);
        assert_eq!(observe(id(9), b.shard).unwrap().live_placements, 1);
    }

    #[test]
    fn pending_and_revoked_batches_preserve_only_the_reserved_prefix() {
        open_pool(DefaultMemoryImpl::default(), true);
        let a = target(3);
        let b = target(4);
        record_shard(POOL, 0, a.clone());
        let subjects = [id(11), id(12), id(13)];
        let pending = Placement::Pending(b.allocation.clone());
        let partial = ready(reserve_batch(
            POOL,
            &subjects,
            None,
            || Ok::<_, ()>(()),
            async |_, _, _| Ok(pending.clone()),
        ))
        .unwrap();
        assert_eq!(partial.routes, [a.clone(), a.clone()]);
        assert_eq!(partial.stopped, Some(pending));

        let permitted = Cell::new(true);
        let authorize = || permitted.get().then_some(()).ok_or("revoked");
        let lost = ready(reserve_batch(
            POOL,
            &subjects,
            None,
            authorize,
            async |_, _, ordinal| {
                assert_eq!(ordinal, 1);
                permitted.set(false);
                Ok(Placement::Assigned(b.allocation.clone(), b.shard.to_text()))
            },
        ));
        assert_eq!(lost, Err(ReservationError::Authorization("revoked")));
        assert_eq!(get_shard(POOL, id(13)), None);
        assert!(observe(id(9), b.shard).is_err());
        assert_eq!(observe(id(9), a.shard).unwrap().live_placements, 2);
        let known = List::<_, 1>::new(vec![id(11)]).unwrap();
        assert_eq!(
            ready(assign_shards(POOL, &known, authorize)),
            Err(ReservationError::Authorization("revoked"))
        );
    }
}
