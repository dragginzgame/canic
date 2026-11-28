use super::*;

fn compare<T: Serialize + ?Sized>(
    value: &T,
    frame: Encoding,
    limits: Limits,
) -> Result<Vec<u8>, Error> {
    let mut previous = Vec::new();
    let expected = evolution::encode_projected_into(&mut previous, frame, limits, |_| {
        Ok(evolution::Projected::empty(value))
    })
    .map(<[u8]>::to_vec);
    let actual = encode(value, frame, limits);
    assert_eq!(actual, expected, "{frame:?} {limits:?}");
    actual
}

#[test]
fn closed_core_preserves_bytes_and_budget_refusals() {
    let limits = Limits {
        bytes: 256,
        allocation: 16384,
        nodes: 256,
        depth: 32,
    };
    let method = method_id("canic.test.reply.v1");
    let data = vec![Some(("picture".to_string(), vec![0u16, 128, 512])), None];
    for frame in [
        Encoding::Payload,
        Encoding::Frame {
            method,
            direction: Direction::Request,
        },
        Encoding::Frame {
            method,
            direction: Direction::Response,
        },
    ] {
        compare(&(), frame, limits).unwrap();
        compare("unsized text", frame, limits).unwrap();
        let bytes = compare(&data, frame, limits).unwrap();
        assert_eq!(bytes.len(), encoded_len(&data, frame, limits).unwrap());
        assert_eq!(
            decode::<Vec<Option<(String, Vec<u16>)>>>(&bytes, frame, limits).unwrap(),
            data
        );
        for budget in 0..=bytes.len() + 1 {
            let _ = compare(
                &data,
                frame,
                Limits {
                    bytes: budget,
                    ..limits
                },
            );
        }
        for budget in 0..=32 {
            let _ = compare(
                &data,
                frame,
                Limits {
                    nodes: budget,
                    ..limits
                },
            );
            let _ = compare(
                &data,
                frame,
                Limits {
                    depth: budget,
                    ..limits
                },
            );
        }
        for budget in 0..=1024 {
            let _ = compare(
                &data,
                frame,
                Limits {
                    allocation: budget,
                    ..limits
                },
            );
        }
    }
}
