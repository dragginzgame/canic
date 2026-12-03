//! Matched, scoped endpoints for the opt-in size measurement in scripts/dev.
//! Keep the live receiver lifecycle linked so authorization can actually succeed.
#![allow(
    unexpected_cfgs,
    reason = "the measurement driver selects the final crate's experiment"
)]
extern crate canic_auth_witness as _;

#[cfg(any(endpoint_impl = "platform", endpoint_impl = "shared"))]
use canic::method as wire;
use canic::method::{List, Text};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Request {
    key: u64,
    labels: List<Text<32>, 8>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    key: u64,
    count: u32,
}

fn handle(request: &Request) -> Reply {
    Reply {
        key: request.key,
        count: request.labels.as_slice().len() as u32,
    }
}

macro_rules! endpoint {
    ($kind:ident, $name:ident, $export:literal) => {
        mod $name {
            use super::*;
            #[cfg(not(any(endpoint_impl = "platform", endpoint_impl = "shared")))]
            #[canic::$kind(name = $export, scope = "read")]
            fn execute(input: Request) -> Reply { handle(&input) }

            #[cfg(any(endpoint_impl = "platform", endpoint_impl = "shared"))]
            mod manual {
                use super::*;
                use ic_platform_runtime as platform;
                const ID: u64 = wire::method_id($export);
                canic::__canic_inspect!(wire, $export, $kind, ID, Request, Reply, wire::LIMITS, wire::LIMITS);
                fn admit() -> Result<(), String> { wire::admit_request::<Request>() }
                fn decode(bytes: &[u8]) -> Result<Request, wire::Error> {
                    decode_request(bytes, ID)
                }
                #[allow(clippy::needless_pass_by_value)]
                fn encode(reply: Reply) -> Result<Vec<u8>, wire::Error> {
                    encode_reply(&reply, ID)
                }
                #[platform::$kind(runtime = platform, guard = admit, decode = decode,
                    max_bytes = wire::LIMITS.bytes, on_error = wire::fail, name = $export, encode = encode)]
                fn execute(input: Request) -> Reply {
                    measured!($kind, $export, {
                        let _auth = canic::auth::session::require_authorization("read");
                        handle(&input)
                    })
                }
            }
        }
    }
}

#[cfg(any(endpoint_impl = "platform", endpoint_impl = "shared"))]
macro_rules! measured {
    (query, $name:literal, $body:block) => {
        $body
    };
    (update, $name:literal, $body:block) => {{
        let start = canic::metrics::performance::start(0);
        let reply = $body;
        canic::metrics::performance::finish($name, 0, start);
        reply
    }};
}

#[cfg(any(endpoint_impl = "platform", endpoint_impl = "shared"))]
#[cfg_attr(endpoint_impl = "shared", inline(never))]
#[cfg_attr(endpoint_impl = "platform", inline(always))]
fn decode_request(bytes: &[u8], method: u64) -> Result<Request, wire::Error> {
    wire::decode_frame(
        bytes,
        wire::Frame {
            method,
            direction: wire::Direction::Request,
        },
        wire::LIMITS,
    )
}

#[cfg(any(endpoint_impl = "platform", endpoint_impl = "shared"))]
#[cfg_attr(endpoint_impl = "shared", inline(never))]
#[cfg_attr(endpoint_impl = "platform", inline(always))]
fn encode_reply(reply: &Reply, method: u64) -> Result<Vec<u8>, wire::Error> {
    wire::encode_frame(
        reply,
        wire::Frame {
            method,
            direction: wire::Direction::Response,
        },
        wire::LIMITS,
    )
}

macro_rules! probes {
    ($kind:ident) => {
        endpoint!($kind, probe_01, "probe_01");
        #[cfg(any(probes = "2", probes = "8"))]
        endpoint!($kind, probe_02, "probe_02");
        #[cfg(probes = "8")]
        mod rest {
            use super::*;
            endpoint!($kind, probe_03, "probe_03");
            endpoint!($kind, probe_04, "probe_04");
            endpoint!($kind, probe_05, "probe_05");
            endpoint!($kind, probe_06, "probe_06");
            endpoint!($kind, probe_07, "probe_07");
            endpoint!($kind, probe_08, "probe_08");
        }
    };
}
#[cfg(not(probe_update))]
probes!(query);
#[cfg(probe_update)]
probes!(update);
