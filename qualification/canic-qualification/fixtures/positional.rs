//! Historical Wasms use the current header and positional body without a sparse block.
use ic_wire::{Direction, Limits};
use serde::{Serialize, de::DeserializeOwned};

pub(crate) fn request<T: Serialize>(input: &T, method: u64, limits: Limits) -> Vec<u8> {
    let mut bytes = canic::method::encode_frame(
        input,
        canic::method::Frame {
            method,
            direction: Direction::Request,
        },
        limits,
    )
    .unwrap();
    assert_eq!(bytes.pop(), Some(0), "expected an empty sparse block");
    bytes
}

pub(crate) fn reply<T: DeserializeOwned>(mut bytes: Vec<u8>, method: u64, limits: Limits) -> T {
    bytes.push(0);
    canic::method::decode_frame(
        &bytes,
        canic::method::Frame {
            method,
            direction: Direction::Response,
        },
        limits,
    )
    .unwrap()
}
