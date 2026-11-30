use super::{ChildId, Request};

#[test]
fn services_round_trip_and_prior_ids_refuse() {
    for ordinal in [0, 1, 256, 32768] {
        let id = ChildId::service(ordinal).unwrap();
        assert_eq!(id.service_index(), Some(ordinal));
        let bytes =
            ic_wire::evolution::encode_closed_core(&id, ic_wire::Encoding::Payload, crate::LIMITS)
                .unwrap();
        assert_eq!(
            crate::tests::decode_payload::<ChildId>(&bytes, crate::LIMITS).unwrap(),
            id
        );
    }
    for tag in 0..=5 {
        assert!(crate::tests::decode_payload::<ChildId>(&[tag, 20], crate::LIMITS).is_err());
    }
}

#[test]
fn placement_slots_round_trip_and_cannot_enter_ordinary_requests() {
    for slot in ChildId::INSTANCES.into_iter().chain(ChildId::SHARDS) {
        assert!(slot.service_index().is_none());
        assert_eq!(ChildId::placement(slot.index()), Some(slot));
        if slot.index() >= ChildId::FIRST.index() {
            let legacy = ic_wire::evolution::encode_closed_core(
                &(73_u8, slot.index() as u32),
                ic_wire::Encoding::Payload,
                crate::LIMITS,
            )
            .unwrap();
            assert!(crate::tests::decode_payload::<ChildId>(&legacy, crate::LIMITS).is_err());
        }
        let frame = ic_wire::Encoding::Payload;
        let id = ic_wire::evolution::encode_closed_core(&slot, frame, crate::LIMITS).unwrap();
        assert_eq!(
            crate::tests::decode_payload::<ChildId>(&id, crate::LIMITS).unwrap(),
            slot
        );
        let request = ic_wire::evolution::encode_closed_core(
            &Request { slot, value: 1_u64 },
            frame,
            crate::LIMITS,
        )
        .unwrap();
        assert!(crate::tests::decode_payload::<Request<u64>>(&request, crate::LIMITS).is_err());
    }
}
