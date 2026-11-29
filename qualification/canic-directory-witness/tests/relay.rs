//! Reopen two Canic-managed allocations across a lost Relay acknowledgement.
use ic_platform_types::Principal;
use ic_relay::Channel;
use ic_storage::{StableKey, VectorMemory};

fn open(memory: &VectorMemory, fresh: bool, peer: Principal) -> Channel<VectorMemory> {
    const KEY: &str = "service.channel.v1";
    let runtime = canic::storage::bootstrap(memory.clone(), fresh, "service", &[KEY], 16);
    let lease = runtime
        .open_memory(&StableKey::parse(KEY).unwrap())
        .unwrap();
    Channel::open(lease, peer).unwrap()
}

#[test]
fn consumed_delivery_is_not_reapplied_after_both_services_reopen() {
    let a = Principal::from_slice(&[1]);
    let b = Principal::from_slice(&[2]);
    let left = VectorMemory::default();
    let right = VectorMemory::default();
    let sequence = {
        let mut sender = open(&left, true, b);
        let mut receiver = open(&right, true, a);
        let sequence = sender.enqueue(vec![42]).unwrap();
        let frame = sender.outbound().unwrap().clone();
        assert_eq!(receiver.accept(a, frame.clone()), Ok(sequence));
        assert_eq!(receiver.consume(), Some(frame));
        sequence
    };

    let mut sender = open(&left, false, b);
    let mut receiver = open(&right, false, a);
    let retry = sender.outbound().unwrap().clone();
    assert_eq!(receiver.accept(a, retry), Ok(sequence));
    assert_eq!(receiver.consume(), None);
    sender.acknowledge(b, sequence).unwrap();
    assert_eq!(sender.enqueue(vec![43]), Ok(sequence + 1));
}
