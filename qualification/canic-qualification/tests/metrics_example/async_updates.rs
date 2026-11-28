//! Compare instruction samples while changing work in exactly one execution context.
use super::*;
use ic_testkit::pocket_ic::nonblocking::PocketIc;

mod protocol {
    use canic::method_descriptor as update;
    include!("../../../canic-greeting-witness/examples/async_metrics/handlers.rs");
}
use protocol::{measured, remote_work};

pub(super) async fn check(pic: &PocketIc, installer: CanisterId, root_codec: &Path) {
    let wasm =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../target/metrics/wasm32-unknown-unknown/release/examples/async_metrics.wasm",
        ))
        .expect("run make metrics-test");
    let install = async || {
        let id = pic
            .create_canister_with_settings(Some(installer), None)
            .await;
        pic.add_cycles(id, 2_000_000_000_000).await;
        pic.install_canister(id, wasm.clone(), vec![], Some(installer))
            .await;
        id
    };
    let caller = install().await;
    let peer = install().await;
    let report = async |id| {
        let bytes = pic
            .query_call(
                id,
                installer,
                ReadMetrics::NAME,
                ReadMetrics::encode_request(&Request::Endpoints(None)).unwrap(),
            )
            .await
            .unwrap();
        ReadMetrics::decode_reply(&bytes).unwrap()
    };
    let read = async |id, name: &str| {
        let Report::Endpoints(page) = report(id).await else {
            panic!("expected endpoint report");
        };
        page.measurements
            .into_iter()
            .find(|row| row.endpoint == name)
            .unwrap()
    };
    let run = async |target: String, before, remote, after, trap| {
        pic.update_call(
            caller,
            installer,
            measured::NAME,
            measured::encode_request(&(target, before, remote, after, trap)).unwrap(),
        )
        .await
    };
    let reply = run(String::new(), 0, 0, 0, false).await.unwrap();
    assert_eq!(measured::decode_reply(&reply).unwrap(), Err(1));
    assert_eq!(read(caller, measured::NAME).await.calls, 1);

    let sample = async |before, remote, after| {
        let reply = run(peer.to_text(), before, remote, after, false)
            .await
            .unwrap();
        measured::decode_reply(&reply).unwrap().unwrap();
        read(caller, measured::NAME).await.latest
    };
    let idle = sample(0, 0, 0).await;
    let peer_idle = read(peer, remote_work::NAME).await.latest;
    let busy_peer = sample(0, 80, 0).await;
    let peer_extra = read(peer, remote_work::NAME).await.latest - peer_idle;
    assert!(peer_extra > 100_000);
    assert!(busy_peer.abs_diff(idle) < peer_extra / 10);
    let before = sample(80, 0, 0).await;
    let after = sample(0, 0, 80).await;
    assert!(before > idle + peer_extra / 2 && after > idle + peer_extra / 2);

    let serial = read(caller, measured::NAME).await;

    // Submit both ingresses before advancing the simulator to their callbacks.
    let submit = async |units| {
        pic.submit_call(
            caller,
            installer,
            measured::NAME,
            measured::encode_request(&(peer.to_text(), units, 0, 0, false)).unwrap(),
        )
        .await
        .unwrap()
    };
    let light = submit(0).await;
    let heavy = submit(80).await;
    let mut overlap = Vec::new();
    for message in [light, heavy] {
        overlap.push(
            measured::decode_reply(&pic.await_call(message).await.unwrap())
                .unwrap()
                .unwrap(),
        );
    }
    overlap.sort_unstable();
    assert_eq!(overlap, [1, 2]);
    let row = read(caller, measured::NAME).await;
    assert_eq!(row.calls, 7);
    assert!(row.maximum.abs_diff(before.max(after)) < peer_extra / 10);
    let expected_total = serial.average.unwrap() * serial.calls + idle + before;
    assert!((row.average.unwrap() * row.calls).abs_diff(expected_total) < peer_extra / 10);
    let trap = run(peer.to_text(), 0, 0, 0, true).await.unwrap_err();
    assert!(
        trap.reject_message.contains("qualification callback trap"),
        "{trap:?}"
    );
    assert_eq!(read(caller, measured::NAME).await, row);
    assert_eq!(read(peer, remote_work::NAME).await.calls, 7);

    pic.update_call(
        caller,
        installer,
        remote_work::NAME,
        remote_work::encode_request(&1).unwrap(),
    )
    .await
    .unwrap();
    let report = report(caller).await;
    let Report::Endpoints(page) = &report else {
        panic!("expected endpoint report")
    };
    assert_eq!(page.measurements.len(), 2);
    assert_eq!(page.measurements[0], row);
    assert_eq!(page.measurements[1].endpoint, remote_work::NAME);
    assert_eq!(page.measurements[1].calls, 1);
    let json = codec::decode(
        root_codec,
        &ObserveChildMetrics::encode_reply(&report).unwrap(),
    )
    .unwrap();
    assert_eq!(json, serde_json::to_value(report).unwrap());
}
