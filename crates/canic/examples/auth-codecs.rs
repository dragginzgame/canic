//! Generate the browser issuer codecs from the actual mounted Rust contracts.
use canic::auth::{
    issuer::{self, Issue, Logout, Lookup, Refusal, Renew, Revoked, Status},
    protocol::{
        CredentialEnvelope, Logout as ReceiverLogout,
        model::{LogoutResult, PortableCredential},
    },
};
use ic_auth_wire::wire;
use std::fs;
use wire::{
    Bytes, Limits, List, Text,
    typescript::{self, Method, PayloadLimits, SchemaLimits, SchemaRegistry, Wire},
};

fn payload(limits: Limits) -> PayloadLimits {
    PayloadLimits {
        bytes: (limits.bytes - 11) as u64,
        nodes: limits.nodes as u64,
        depth: limits.depth as u64,
    }
}

fn module<Q: Wire, R: Wire>(id: u64, request: Limits, response: Limits, issuer: bool) -> String {
    let registry = if issuer {
        let mut types = std::collections::BTreeMap::new();
        for (name, root) in [
            (
                "Request",
                canic::inspection::issuer_root::<Q>(&Default::default()).unwrap(),
            ),
            (
                "Response",
                canic::inspection::issuer_root::<R>(&Default::default()).unwrap(),
            ),
        ] {
            for (key, node) in root.schema.as_object().unwrap() {
                let name = if key == "Root" { name } else { key };
                if let Some(old) = types.insert(name.to_owned(), node.clone()) {
                    assert_eq!(&old, node);
                }
            }
        }
        typescript::ValidatedRegistry::from_metadata(&types, SchemaLimits::default()).unwrap()
    } else {
        let mut registry = SchemaRegistry::new(SchemaLimits::default()).unwrap();
        registry.register::<Q>("Request").unwrap();
        registry.register::<R>("Response").unwrap();
        registry.finish().unwrap()
    };
    registry
        .method_module(
            &[Method {
                export: "codec",
                id,
                request: "Request",
                response: "Response",
                request_limits: payload(request),
                response_limits: payload(response),
            }],
            "./wire-runtime.js",
            &Default::default(),
            |report| eprint!("{report}"),
        )
        .unwrap()
}

#[derive(clap::Parser)]
#[command(about = "Generate browser issuer codecs")]
struct Args {
    /// Destination directory for generated files.
    directory: std::path::PathBuf,
}

fn main() -> std::io::Result<()> {
    let Args { directory } = clap::Parser::parse();
    fs::create_dir_all(&directory)?;
    let request = issuer::REQUEST_LIMITS;
    let response = issuer::RESPONSE_LIMITS;
    for (name, source) in [
        (
            "issue",
            module::<Issue, Result<Status, Refusal>>(issuer::ISSUE, request, response, true),
        ),
        (
            "renew",
            module::<Renew, Result<Status, Refusal>>(issuer::RENEW, request, response, true),
        ),
        (
            "reconcile",
            module::<Lookup, Result<Status, Refusal>>(issuer::RECONCILE, request, response, true),
        ),
        (
            "logout",
            module::<Logout, Result<Revoked, Refusal>>(issuer::LOGOUT, request, response, true),
        ),
        (
            "credential",
            module::<PortableCredential, PortableCredential>(
                CredentialEnvelope::ID,
                CredentialEnvelope::REQUEST_LIMITS,
                CredentialEnvelope::RESPONSE_LIMITS,
                false,
            ),
        ),
        (
            "receiver-logout",
            module::<wire::Message<()>, wire::Message<LogoutResult>>(
                ReceiverLogout::ID,
                ReceiverLogout::REQUEST_LIMITS,
                ReceiverLogout::RESPONSE_LIMITS,
                false,
            ),
        ),
    ] {
        fs::write(directory.join(format!("{name}.ts")), source)?;
    }
    fs::write(directory.join("wire-runtime.ts"), typescript::RUNTIME)?;
    // Native-produced bytes are consumed by the browser tests, independently of
    // the generated JS encoder/decoder. Synthetic proofs establish codec parity only.
    let input = Issue {
        epoch: 1,
        operation_id: [2; 32],
        login_epoch: 3,
        login_id: [4; 32],
        browser_public_key: [5; 32],
        grants: List::new(vec![canic::auth::protocol::model::DelegatedRoleGrant {
            target: Text::new("profile".into()).unwrap(),
            scopes: List::new(vec![Text::new("read".into()).unwrap()]).unwrap(),
        }])
        .unwrap(),
    };
    let credential = PortableCredential {
        claims: Bytes::new(vec![1, 2, 3]).unwrap(),
        proof: canic::auth::protocol::model::PortableProof::Ed25519(
            Bytes::new(vec![4; 64]).unwrap(),
        ),
    };
    let reply = Ok::<_, Refusal>(Status::Issued {
        credential,
        admission_deadline_ns: 900,
    });
    let request_bytes = canic::method::encode_frame(
        &input,
        canic::method::Frame {
            method: issuer::ISSUE,
            direction: wire::Direction::Request,
        },
        request,
    )
    .unwrap();
    let reply_bytes = canic::method::encode_frame(
        &reply,
        canic::method::Frame {
            method: issuer::ISSUE,
            direction: wire::Direction::Response,
        },
        response,
    )
    .unwrap();
    fs::write(
        directory.join("native-vectors.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"request": request_bytes, "response": reply_bytes}),
        )
        .unwrap(),
    )
}
