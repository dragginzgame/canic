//! One real sender and receiver under the same installing Root.
use super::*;
use ic_testkit::held::{Catalog, Fixture, Limits, Reply};

async fn measurement(
    client: &Client<'_>,
    endpoint: &str,
) -> canic::metrics::performance::Measurement {
    use canic::method::Contract;
    use canic::metrics::{ReadMetrics, Report, Request};
    let bytes = client
        .pic
        .query_call(
            client.id,
            client.operator,
            ReadMetrics::NAME,
            ReadMetrics::encode_request(&Request::Endpoints(None)).unwrap(),
        )
        .await
        .unwrap();
    let Report::Endpoints(page) = ReadMetrics::decode_reply(&bytes).unwrap() else {
        panic!("expected endpoint measurements");
    };
    page.measurements
        .into_iter()
        .find(|row| row.endpoint == endpoint)
        .unwrap()
}

pub(super) async fn exercise(root: &Client<'_>, accounts: CanisterId, project: CanisterId) {
    let pic = root.pic;
    let sender = Client {
        pic,
        id: project,
        operator: root.id,
    };
    verify_wait_modes(&sender).await;
    let receiver = Client {
        pic,
        id: accounts,
        operator: root.id,
    };
    let sync = async || {
        sender
            .update::<_, Result<u64, String>>(
                "send_sync",
                ic_wire::method_id("send_sync"),
                &None::<CanisterId>,
                canic::method::LIMITS,
            )
            .await
    };
    // Project is ready, but the accounts hub missed its directory publication.
    assert_eq!(sync().await, Err("sync unconfirmed".into()));
    assert_eq!(publish(root, "accounts_hub", 2).await, Ok(2));
    assert_eq!(sync().await, Ok(1));

    let request = |name, input: &()| {
        canic::method::encode_frame(
            input,
            canic::method::Frame {
                method: ic_wire::method_id(name),
                direction: ic_wire::Direction::Request,
            },
            canic::method::LIMITS,
        )
        .unwrap()
    };
    assert!(query_service::<bool>(pic, accounts, "certificate_available", ()).await);
    assert!(
        !sender
            .update::<_, bool>(
                "probe_certificate",
                ic_wire::method_id("probe_certificate"),
                &(),
                canic::method::LIMITS
            )
            .await
    );
    for caller in [root.id, accounts, root.operator] {
        // Even malformed input is refused by the guard before Wire decoding.
        let reject = pic
            .update_call(accounts, caller, "project_sync", vec![])
            .await
            .unwrap_err();
        assert!(
            reject.reject_message.contains("unexpected topology sender"),
            "{reject:?}"
        );
    }
    for caller in [project, root.id] {
        assert!(
            pic.query_call(accounts, caller, "sync_count", request("sync_count", &()))
                .await
                .is_ok()
        );
    }
    assert!(
        pic.query_call(
            accounts,
            root.operator,
            "sync_count",
            request("sync_count", &())
        )
        .await
        .is_err()
    );

    canic_qualification::upgrade_stopped(
        pic,
        accounts,
        std::fs::read(artifacts().join("directory.wasm")).unwrap(),
        vec![],
        Some(root.id),
    )
    .await
    .unwrap();
    assert_eq!(sync().await, Ok(1));
    let immediate = measurement(&receiver, "project_sync").await;
    assert_eq!(immediate.calls, 1);
    assert!(immediate.latest > 0);
    let pause = async |value: bool| {
        receiver
            .update::<_, ()>(
                "pause_writes",
                ic_wire::method_id("pause_writes"),
                &value,
                canic::method::LIMITS,
            )
            .await;
    };
    let gate = pic.create_canister().await;
    let catalog = Catalog::new(
        &[Reply {
            method: "hold",
            bytes: &[],
        }],
        Limits {
            slots: 1,
            name_bytes: 8,
            reply_bytes: 0,
        },
    )
    .unwrap();
    let mut held = Fixture::new(
        pic,
        gate.to_text().parse().unwrap(),
        &catalog,
        100_000_000_000,
        8192,
    )
    .await
    .unwrap();
    pic.add_cycles(gate, 1_000_000_000_000).await;
    pic.install_canister(gate, held.wasm().to_vec(), vec![], None)
        .await;
    let frame = |direction| canic::method::Frame {
        method: ic_wire::method_id("send_sync"),
        direction,
    };
    let msg = pic
        .submit_call(
            project,
            root.id,
            "send_sync",
            canic::method::encode_frame(
                &Some(gate),
                frame(ic_wire::Direction::Request),
                canic::method::LIMITS,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let mut token = None;
    for _ in 0..40 {
        pic.tick().await;
        token = held.pending(pic).await.unwrap().pop();
        if token.is_some() {
            break;
        }
    }
    let token = token.expect("admitted call reached barrier");
    assert_eq!(measurement(&receiver, "project_sync").await, immediate);
    pause(true).await;
    assert_eq!(sync().await, Err("writes paused".into()));
    let refused = measurement(&receiver, "project_sync").await;
    assert_eq!(refused.calls, 2);
    pause(false).await;
    held.release(pic, &token).await.unwrap();
    let reply = pic.await_call(msg).await.unwrap();
    assert_eq!(
        canic::method::decode_frame::<Result<u64, String>>(
            &reply,
            frame(ic_wire::Direction::Response),
            canic::method::LIMITS
        )
        .unwrap(),
        Err("write permission changed".into())
    );
    let resumed = measurement(&receiver, "project_sync").await;
    assert_eq!(resumed.calls, 3);
    assert!(resumed.latest > immediate.latest && resumed.latest > refused.latest);
    assert_eq!(sync().await, Ok(2));
    let row = measurement(&receiver, "project_sync").await;
    assert_eq!(row.calls, 4);
    let client = artifacts().join("root.client");
    let command = ["observe-child-metrics", "0", "endpoints"].map(str::to_owned);
    let request = canic_host::application::codec::encode(&client, &command).unwrap();
    let reply = pic
        .update_call(root.id, root.operator, &request.method, request.arguments)
        .await
        .unwrap();
    let report = canic_host::application::codec::decode(&client, &reply).unwrap();
    let rows = report["Endpoints"]["measurements"].as_array().unwrap();
    assert!(rows.contains(&serde_json::to_value(row).unwrap()));
    assert!(
        rows.iter()
            .any(|row| row["endpoint"] == "pause_writes" && row["calls"] == 2)
    );
}

// Observe the replica-provided deadline on the receiving side of an actual call.
// Platform Runtime 0.23.23 has no msg_deadline accessor. This test fixture imports
// the IC primitive and returns one of two ordinary Wire responses.
async fn verify_wait_modes(sender: &Client<'_>) {
    let pic = sender.pic;
    let target = pic.create_canister().await;
    pic.add_cycles(target, 1_000_000_000_000).await;
    let frame = canic::method::Frame {
        method: 0x4341_4e49_4300_0067,
        direction: ic_wire::Direction::Response,
    };
    let reply = |value| canic::method::encode_frame(&value, frame, canic::method::LIMITS).unwrap();
    let bounded = reply(true);
    let unbounded = reply(false);
    let bytes = |frame: &[u8]| {
        frame
            .iter()
            .map(|byte| format!(r"\{byte:02x}"))
            .collect::<String>()
    };
    let wasm = wat::parse_str(format!(
        r#"(module
        (import "ic0" "msg_deadline" (func $deadline (result i64)))
        (import "ic0" "msg_reply_data_append" (func $append (param i32 i32)))
        (import "ic0" "msg_reply" (func $reply))
        (memory (export "memory") 1)
        (data (i32.const 0) "{bounded_frame}{unbounded_frame}")
        (global $calls (mut i32) (i32.const 0))
        (func (export "canister_update has_deadline") (local $remaining i32)
            (global.set $calls (i32.add (global.get $calls) (i32.const 1)))
            (if (i32.eq (global.get $calls) (i32.const 3))
                (then (local.set $remaining (i32.const 100000))
                      (loop $busy
                        (local.set $remaining (i32.sub (local.get $remaining) (i32.const 1)))
                        (br_if $busy (local.get $remaining)))))
            (if (i64.eqz (call $deadline))
                (then (call $append (i32.const {offset}) (i32.const {unbounded_len})))
                (else (call $append (i32.const 0) (i32.const {offset}))))
            (call $reply)))"#,
        bounded_frame = bytes(&bounded),
        unbounded_frame = bytes(&unbounded),
        offset = bounded.len(),
        unbounded_len = unbounded.len(),
    ))
    .unwrap();
    pic.install_canister(target, wasm, vec![], None).await;
    let mut samples = Vec::new();
    for seconds in [Some(5u32), Some(5), Some(5), None] {
        let has_deadline: bool = sender
            .update(
                "probe_wait",
                ic_wire::method_id("probe_wait"),
                &(target, seconds),
                canic::method::LIMITS,
            )
            .await;
        assert_eq!(has_deadline, seconds.is_some());
        samples.push(measurement(sender, "probe_wait").await.latest);
    }
    // Same caller path and reply, but the third call executes 100,000 remote loop iterations.
    assert!(samples[1].abs_diff(samples[2]) < 10_000, "{samples:?}");
}
