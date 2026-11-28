//! Installed fixed greeting and shared metrics reader, with no persistent owner.
use canic::{
    method::Contract,
    metrics::{ReadMetrics, Report, Request},
    readiness,
};
use canic_greeting_witness::{GREET, Greeting, LIMITS};
use ic_testkit::pocket_ic::{CanisterId, nonblocking::PocketIc};
use ic_wire::Direction;

fn greeting_request(method: u64, direction: Direction, name: &str) -> Vec<u8> {
    canic::method::encode_frame(&name, canic::method::Frame { method, direction }, LIMITS).unwrap()
}

pub async fn check(pic: &PocketIc, canister: CanisterId, greeting: &str) {
    let caller = CanisterId::self_authenticating(b"demo visitor");
    check_readiness(pic, canister, caller).await;
    let name = "é".repeat(64); // Exactly 128 UTF-8 bytes.
    for method in ["greet", "probe"] {
        let bytes = greeting_request(GREET, Direction::Request, &name);
        let reply = if method == "greet" {
            pic.query_call(canister, caller, method, bytes).await
        } else {
            pic.update_call(canister, caller, method, bytes).await
        }
        .unwrap();
        let result: Greeting = canic::method::decode_frame(
            &reply,
            canic::method::Frame {
                method: GREET,
                direction: Direction::Response,
            },
            LIMITS,
        )
        .unwrap();
        assert_eq!(result.message, format!("{greeting}, {name}!"));
        for invalid in [
            vec![],
            vec![0; LIMITS.bytes + 1],
            greeting_request(GREET + 1, Direction::Request, "visitor"),
            greeting_request(GREET, Direction::Response, "visitor"),
            greeting_request(GREET, Direction::Request, &(name.clone() + "!")),
        ] {
            let result = if method == "greet" {
                pic.query_call(canister, caller, method, invalid).await
            } else {
                pic.update_call(canister, caller, method, invalid).await
            };
            assert!(result.is_err(), "{method} accepted invalid input");
        }
    }
    let request = ReadMetrics::encode_request(&Request::Timers).unwrap();
    for caller in [caller, CanisterId::anonymous()] {
        let reply = pic
            .query_call(canister, caller, "canic_metrics", request.clone())
            .await
            .unwrap();
        let Report::Timers(snapshot) = ReadMetrics::decode_reply(&reply).unwrap() else {
            panic!("expected timer report")
        };
        assert!(snapshot.observed_at_ns > 0);
        assert_eq!(snapshot.timers, None, "no provider is not zero counters");
    }
    let read_source = async |source| {
        let bytes = pic
            .query_call(
                canister,
                CanisterId::anonymous(),
                ReadMetrics::NAME,
                ReadMetrics::encode_request(&source).unwrap(),
            )
            .await
            .unwrap();
        ReadMetrics::decode_reply(&bytes).unwrap()
    };
    let Report::Endpoints(page) = read_source(Request::Endpoints(None)).await else {
        panic!("expected endpoint measurements")
    };
    assert!(
        page.measurements
            .iter()
            .any(|row| row.endpoint == "probe" && row.calls >= 1)
    );
    assert!(matches!(
        read_source(Request::Blob).await,
        Report::Unavailable
    ));
    for invalid in [
        vec![],
        vec![0; ReadMetrics::REQUEST.bytes + 1],
        greeting_request(GREET, Direction::Request, "visitor"),
    ] {
        assert!(
            pic.query_call(canister, caller, "canic_metrics", invalid)
                .await
                .is_err()
        );
    }
    assert!(
        pic.get_stable_memory(canister).await.is_empty(),
        "mounting created stable state"
    );
}

async fn check_readiness(pic: &PocketIc, canister: CanisterId, caller: CanisterId) {
    let request_frame = canic::method::Frame {
        method: readiness::METHOD,
        direction: Direction::Request,
    };
    let response_frame = canic::method::Frame {
        method: readiness::METHOD,
        direction: Direction::Response,
    };
    let request =
        canic::method::encode_frame(&(), request_frame, readiness::REQUEST_LIMITS).unwrap();
    let mut invalid = vec![
        vec![],
        vec![0; readiness::REQUEST_LIMITS.bytes + 1],
        request[..request.len() - 1].to_vec(),
        canic::method::encode_frame(&(), response_frame, readiness::REQUEST_LIMITS).unwrap(),
        greeting_request(GREET, Direction::Request, "visitor"),
    ];
    for claimed in [
        readiness::State::Unavailable,
        readiness::State::Fenced,
        readiness::State::Ready,
    ] {
        invalid.push(
            canic::method::encode_frame(&claimed, request_frame, readiness::REQUEST_LIMITS)
                .unwrap(),
        );
    }
    for caller in [caller, CanisterId::anonymous()] {
        for invalid in &invalid {
            assert!(
                pic.update_call(canister, caller, "canic_readiness", invalid.clone())
                    .await
                    .is_err()
            );
            // An invalid observation cannot replace the application's actual state.
            let reply = pic
                .update_call(canister, caller, "canic_readiness", request.clone())
                .await
                .unwrap();
            assert_eq!(
                canic::method::decode_frame::<readiness::State>(
                    &reply,
                    response_frame,
                    readiness::RESPONSE_LIMITS,
                )
                .unwrap(),
                readiness::State::Ready
            );
        }
    }
}
