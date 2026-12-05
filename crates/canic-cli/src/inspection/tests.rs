use super::*;

#[test]
fn status_requires_a_complete_v1_response() {
    let response = protocol::Response {
        schema: [7; 32],
        admission: protocol::Admission::Maintenance,
    };
    let frame = |method, direction| {
        canic::method::encode_frame(
            &response,
            canic::method::Frame { method, direction },
            protocol::LIMITS,
        )
        .unwrap()
    };
    let bytes = frame(
        ic_wire::method_id("canic.db.status.v1"),
        Direction::Response,
    );
    assert_eq!(decode(&bytes).unwrap(), response);
    assert!(render(&response).contains("Maintenance"));
    let wrong_method = ic_wire::method_id("test.unrelated.v1");
    assert!(decode(&frame(wrong_method, Direction::Response)).is_err());
    assert!(decode(&frame(protocol::INSPECT, Direction::Request)).is_err());
    assert!(decode(&bytes[..bytes.len() - 1]).is_err());
    assert!(decode(&vec![0; protocol::LIMITS.bytes + 1]).is_err());
}
