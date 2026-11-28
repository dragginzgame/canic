use crate::{
    FUND, FUNDING_STATUS, Fault, FundingOutcome, FundingRequest, FundingStatus, LIMITS,
    MAX_MANAGEMENT_REQUEST_BYTES, Phase, START, STATUS, Status,
};

#[test]
fn maximum_retained_evidence_remains_observable() {
    for phase in [Phase::Issued, Phase::Recorded] {
        let state = Status {
            phase,
            fault: Some(Fault::AfterResultWrite),
            attempts: u8::MAX,
            request: vec![u8::MAX; MAX_MANAGEMENT_REQUEST_BYTES],
            reserved_cycles: u128::MAX,
            child: Some(vec![u8::MAX; 29]),
            refunded_cycles: Some(u128::MAX),
            later_work_entered: true,
        };
        for method in [START, STATUS] {
            let frame = canic::method::encode_frame(
                &state,
                canic::method::Frame {
                    method,
                    direction: ic_wire::Direction::Response,
                },
                LIMITS,
            )
            .expect("maximum evidence must fit the declared status budget");
            let decoded: Status = canic::method::decode_frame(
                &frame,
                canic::method::Frame {
                    method,
                    direction: ic_wire::Direction::Response,
                },
                LIMITS,
            )
            .expect("maximum evidence must remain decodable");
            assert_eq!(decoded, state);
        }
    }
}

#[test]
fn maximum_funding_evidence_remains_observable() {
    for outcome in [
        None,
        Some(FundingOutcome::Deposited),
        Some(FundingOutcome::Rejected { code: u32::MAX }),
    ] {
        let state = FundingStatus {
            phase: Phase::Recorded,
            intent: Some(FundingRequest {
                target: vec![u8::MAX; 29],
                cycles: u128::MAX,
                fault: Fault::LaterWork,
            }),
            attempts: u8::MAX,
            request: vec![u8::MAX; MAX_MANAGEMENT_REQUEST_BYTES],
            reserved_cycles: u128::MAX,
            outcome,
            refunded_cycles: Some(u128::MAX),
            later_work_entered: true,
        };
        for method in [FUND, FUNDING_STATUS] {
            let frame = canic::method::encode_frame(
                &state,
                canic::method::Frame {
                    method,
                    direction: ic_wire::Direction::Response,
                },
                LIMITS,
            )
            .expect("maximum funding evidence must fit the declared budget");
            let decoded: FundingStatus = canic::method::decode_frame(
                &frame,
                canic::method::Frame {
                    method,
                    direction: ic_wire::Direction::Response,
                },
                LIMITS,
            )
            .expect("maximum funding evidence must remain decodable");
            assert_eq!(decoded, state);
        }
    }
}
