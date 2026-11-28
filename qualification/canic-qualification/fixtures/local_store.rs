//! Local Root and Wasm Store used by installed qualification fleets.
use canic_management_protocol::stored::{STORE_CHUNK_LIMITS, STORE_LIMITS};
use ic_testkit::pocket_ic::{CanisterId, nonblocking::PocketIc};
use ic_wasm_store_protocol as store;
use serde::{Serialize, de::DeserializeOwned};

pub(crate) struct Client<'a> {
    pub(crate) pic: &'a PocketIc,
    pub(crate) id: CanisterId,
    pub(crate) operator: CanisterId,
}
impl Client<'_> {
    #[allow(dead_code, reason = "used by installed placement fixtures")]
    pub(crate) async fn observe_creation(
        &self,
        slot: canic_management_protocol::children::ChildId,
    ) -> canic_management_protocol::Status {
        use canic_management_protocol::children::{OBSERVE_STATUS, ObserveStatus, ObservedStatus};
        match self
            .update(
                "observe_child_status",
                OBSERVE_STATUS,
                &ObserveStatus::Creation(slot),
                canic_management_protocol::LIMITS,
            )
            .await
        {
            ObservedStatus::Creation(status) => status,
            ObservedStatus::Upgrade(_) => panic!("expected creation status"),
        }
    }

    pub(crate) async fn update<T: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        id: u64,
        input: &T,
        limits: ic_wire::Limits,
    ) -> R {
        let reply = self
            .pic
            .update_call(
                self.id,
                self.operator,
                method,
                canic::method::encode_frame(
                    input,
                    canic::method::Frame {
                        method: id,
                        direction: ic_wire::Direction::Request,
                    },
                    limits,
                )
                .unwrap(),
            )
            .await
            .unwrap_or_else(|e| panic!("{method} on {}: {e:?}", self.id));
        canic::method::decode_frame(
            &reply,
            canic::method::Frame {
                method: id,
                direction: ic_wire::Direction::Response,
            },
            limits,
        )
        .unwrap()
    }

    pub(crate) async fn publish_named(
        &self,
        name: &str,
        version: &str,
        bytes: &[u8],
    ) -> store::Manifest {
        self.publish_with_chunks(name, version, bytes, store::CHUNK_BYTES)
            .await
    }

    pub(crate) async fn publish_with_chunks(
        &self,
        name: &str,
        version: &str,
        bytes: &[u8],
        chunk_bytes: usize,
    ) -> store::Manifest {
        let manifest = store::Manifest {
            release: store::Release {
                name: name.into(),
                version: version.into(),
            },
            hash: store::digest(bytes),
            bytes: bytes.len() as u64,
            chunks: bytes.chunks(chunk_bytes).map(store::digest).collect(),
        };
        self.update::<_, Result<store::Status, store::Error>>(
            "prepare",
            store::PREPARE,
            &manifest,
            STORE_LIMITS,
        )
        .await
        .unwrap();
        for (index, bytes) in bytes.chunks(chunk_bytes).enumerate() {
            self.update::<_, Result<store::Status, store::Error>>(
                "put",
                store::PUT,
                &store::Put {
                    release: manifest.release.clone(),
                    index: index as u32,
                    bytes: bytes.to_vec(),
                },
                STORE_CHUNK_LIMITS,
            )
            .await
            .unwrap();
        }
        self.update::<_, Result<store::Status, store::Error>>(
            "publish",
            store::PUBLISH,
            &manifest.release,
            STORE_LIMITS,
        )
        .await
        .unwrap();
        manifest
    }
}

#[allow(
    dead_code,
    reason = "some qualification targets install their own Root"
)]
pub(crate) async fn fixture_with_code(
    pic: &PocketIc,
    root_wasm: Vec<u8>,
    store_wasm: Vec<u8>,
) -> (Client<'_>, Client<'_>) {
    let operator = CanisterId::self_authenticating(b"Store bootstrap operator");
    let root = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    let supplier = pic
        .create_canister_with_settings(Some(operator), None)
        .await;
    for (id, wasm) in [(root, root_wasm), (supplier, store_wasm)] {
        pic.add_cycles(id, 10_000_000_000_000).await;
        pic.install_canister(id, wasm, vec![], Some(operator)).await;
    }
    (
        Client {
            pic,
            id: root,
            operator,
        },
        Client {
            pic,
            id: supplier,
            operator,
        },
    )
}
