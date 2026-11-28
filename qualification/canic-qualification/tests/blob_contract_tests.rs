//! Compare supplier contracts, native inventory and actual calls to installed Wasm.
use super::*;
use blob::transport::{
    Contract, Management, Query, Update,
    inspection::{RequestSchema, ResponseSchema},
};
use canic::inspection;
use ic_wire::{
    Message,
    typescript::{self, Method, PayloadLimits, SchemaRegistry, Wire},
};
use std::{fs, path::Path, process::Command as Process};

fn check<C: Contract>(name: &str, mode: &str, dir: &Path)
where
    RequestSchema<C>: Wire,
    ResponseSchema<C>: Wire,
{
    let exports = canic_host::endpoints(&directory().join("original.wasm")).unwrap();
    let wasm = exports.iter().find(|export| export.name == name).unwrap();
    let inventory = inspection::methods("canic_asset_catalog", &Default::default()).unwrap();
    let native = &inventory[name];
    assert_eq!((wasm.mode, native.mode, native.id), (mode, mode, C::ID));
    fn schema<T: Wire>() -> serde_json::Value {
        let mut registry = SchemaRegistry::new(Default::default()).unwrap();
        registry.register::<T>("Root").unwrap();
        serde_json::from_str(&registry.finish().unwrap().metadata_json().unwrap()).unwrap()
    }
    assert_eq!(native.request.schema, schema::<Message<RequestSchema<C>>>());
    assert_eq!(native.reply.schema, schema::<Message<ResponseSchema<C>>>());
    for (installed, inspected, contract) in [
        (
            &wasm.request_limits,
            native.request_limits,
            C::REQUEST_LIMITS,
        ),
        (&wasm.reply_limits, native.reply_limits, C::RESPONSE_LIMITS),
    ] {
        let expected = serde_json::json!({"bytes":contract.bytes,"allocation":contract.allocation,
            "nodes":contract.nodes,"depth":contract.depth});
        assert_eq!(
            serde_json::to_value(installed.as_ref().unwrap()).unwrap(),
            expected
        );
        assert_eq!(serde_json::to_value(inspected).unwrap(), expected);
    }
    let mut registry = SchemaRegistry::new(Default::default()).unwrap();
    registry
        .register::<Message<RequestSchema<C>>>("Request")
        .unwrap();
    registry
        .register::<Message<ResponseSchema<C>>>("Response")
        .unwrap();
    let limits = |l: ic_wire::Limits| PayloadLimits {
        bytes: (l.bytes - 11) as u64,
        nodes: l.nodes as u64,
        depth: l.depth as u64,
    };
    let module = registry
        .finish()
        .unwrap()
        .method_module(
            &[Method {
                export: "codec",
                id: C::ID,
                request: "Request",
                response: "Response",
                request_limits: limits(C::REQUEST_LIMITS),
                response_limits: limits(C::RESPONSE_LIMITS),
            }],
            "./wire-runtime.ts",
            &Default::default(),
            |_| {},
        )
        .unwrap();
    fs::write(dir.join(format!("{name}.ts")), module).unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn generated_blob_contracts_match_catalogue_exports_and_installed_replies() {
    let dir = tempfile::tempdir().unwrap();
    check::<Update>("canic_blob_update", "update", dir.path());
    check::<Query>("canic_blob_query", "query", dir.path());
    check::<Management>("canic_blob_management", "update", dir.path());
    fs::write(dir.path().join("wire-runtime.ts"), typescript::RUNTIME).unwrap();
    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let target = install(pic).await.canister;
    let update = Update::encode_request(&Command::Drain(1)).unwrap();
    let query = Query::encode_request(&Inspection::Maintenance).unwrap();
    let management = Management::encode_request(&()).unwrap();
    let mutated = pic
        .update_call(target, actor(8), "canic_blob_update", update.clone())
        .await
        .unwrap();
    let observed = pic
        .query_call(target, actor(8), "canic_blob_query", query.clone())
        .await
        .unwrap();
    let refused = pic
        .update_call(
            target,
            actor(2),
            "canic_blob_management",
            management.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(
        Update::decode_response(&mutated).unwrap(),
        Ok(Outcome::Maintenance(_))
    ));
    assert!(matches!(
        Query::decode_response(&observed).unwrap(),
        Ok(Observation::Maintenance(_))
    ));
    assert_eq!(
        Management::decode_response(&refused).unwrap(),
        Err(BlobError::Denied)
    );
    fs::write(
        dir.path().join("frames.json"),
        serde_json::to_vec(&[(update, mutated), (query, observed), (management, refused)]).unwrap(),
    )
    .unwrap();
    fs::write(
        dir.path().join("verify.mjs"),
        include_str!("blob_contracts.mjs"),
    )
    .unwrap();
    assert!(
        Process::new("node")
            .arg("--experimental-transform-types")
            .arg("verify.mjs")
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn postcard_cut_refuses_populated_wire_store_without_replacing_it() {
    let (mut server, owner) = support::instance(&canic_qualification::server_directory()).await;
    let pic = owner.client();
    let client = install_bytes(
        pic,
        include_bytes!("../fixtures/blob-catalog-01150.wasm").to_vec(),
    )
    .await;
    first(&client).await;
    client.command(actor(8), Command::Drain(1)).await.unwrap();
    let asset = client.asset(actor(1), 1).await.unwrap();
    let bytes = pic.get_stable_memory(client.canister).await;
    client
        .upgrade("candidate.wasm", frame(app::UPGRADE, &()))
        .await
        .unwrap_err();
    assert_eq!(pic.get_stable_memory(client.canister).await, bytes);
    assert_eq!(client.asset(actor(1), 1).await.unwrap(), asset);
    client
        .command(actor(8), Command::Activate(1))
        .await
        .unwrap();
    assert_eq!(
        owner.close(std::time::Duration::from_secs(10)).await,
        ic_testkit::server::Deletion::Attempted
    );
    assert!(server.stop().unwrap().process.cleanup.is_empty());
}
