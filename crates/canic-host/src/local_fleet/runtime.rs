//! Private background owner launched by the foreground CLI.
use super::{clear, exists, selection};
use crate::{Error, Network, Result, store, supplier};
use ic_testkit::{
    pocket_ic::{PocketIcBuilder, StartServerParams, start_server},
    server::PreparedServer,
};
use std::{
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    time::Duration,
};

struct Server(std::process::Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn server_directory(path: &Path) -> Result<PathBuf> {
    let asset = match std::env::var_os("IC_TESTKIT_SERVER_DIRECTORY") {
        Some(dir) => PathBuf::from(dir),
        None => path
            .ancestors()
            .map(|dir| dir.join("target/qualification/server/prepared"))
            .find(|candidate| candidate.is_dir())
            .ok_or_else(|| Error::Invalid(
                "prepare PocketIC with make qualification-setup, or set IC_TESTKIT_SERVER_DIRECTORY".into()
            ))?,
    };
    let binary = asset.join("pocket-ic");
    if !std::fs::metadata(&binary).is_ok_and(|meta| {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }) {
        return Err(Error::Invalid(format!(
            "expected a PocketIC executable at {}. Prepare it with make qualification-setup in the Canic checkout, or select a prepared directory with IC_TESTKIT_SERVER_DIRECTORY.",
            binary.display()
        )));
    }
    Ok(asset)
}

/// Run the selected fleet until its stop request completes.
/// # Errors
/// Refuses missing replica state or an existing owner. An interrupted checkpoint remains fenced.
/// # Panics
/// The PocketIC client traps on a rejected simulator request.
pub async fn serve(path: &Path, app: Option<&str>, fleet: Option<&str>) -> Result<()> {
    let (_, _, dir, _) = selection(path, app, fleet)?;
    let dir = dir.canonicalize().map_err(supplier)?;
    let _owner = crate::sidecar_lock::acquire(&dir.join("owner.lock")).map_err(supplier)?;
    if exists(&dir.join("dirty"))? {
        return Err(Error::Blocked("unclean local simulator state".into()));
    }
    let directory = server_directory(path)?;
    let asset = PreparedServer::check(&directory).map_err(|err| {
        Error::Invalid(format!(
            "PocketIC in {} failed verification: {err}",
            directory.display()
        ))
    })?;
    let binding = dir.join("network.json");
    let state_dir = dir.join("replica");
    let old: Option<Network> = if exists(&binding)? {
        Some(store::json(&binding)?)
    } else {
        None
    };
    if old.is_some() != exists(&state_dir.join("topology.json"))? {
        return Err(Error::Blocked(
            "retained simulator state and network binding disagree".into(),
        ));
    }
    let port = if let Some(network) = &old {
        url::Url::parse(network.url())
            .map_err(supplier)?
            .port()
            .ok_or_else(|| Error::Invalid("missing local gateway port".into()))?
    } else {
        0
    };
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(supplier)?;
    let port = listener.local_addr().map_err(supplier)?.port();
    fs::create_dir_all(&state_dir).map_err(supplier)?;
    let (child, endpoint) = start_server(StartServerParams {
        server_binary: Some(asset.path().to_owned()),
        ttl: Some(Duration::from_secs(120)),
        ..Default::default()
    })
    .await;
    let mut server = Server(child);
    store::put(&dir.join("dirty"), b"")?;
    let mut builder = PocketIcBuilder::new()
        .with_state_dir(state_dir)
        .with_server_url(endpoint.clone())
        .with_max_request_time_ms(Some(60_000));
    if old.is_none() {
        builder = builder.with_nns_subnet().with_application_subnet();
    }
    let mut pic = builder.build_async().await;
    let route = if let Some(Network::Local {
        routing_canister, ..
    }) = &old
    {
        let route = routing_canister.parse().map_err(supplier)?;
        if !pic.canister_exists(route).await {
            return Err(Error::Blocked(
                "local routing canister missing after restart".into(),
            ));
        }
        route
    } else {
        pic.create_canister().await
    };
    let root_subnet = pic
        .topology()
        .await
        .get_nns()
        .ok_or_else(|| Error::Blocked("missing local NNS subnet".into()))?
        .to_text();
    let root_key = pic
        .root_key()
        .await
        .ok_or_else(|| Error::Blocked("missing local root key".into()))?;
    drop(listener);
    let url = pic.make_live(Some(port)).await;
    let network = Network::Local {
        url: url.to_string(),
        root_key: crate::hex(&root_key),
        root_subnet: Some(root_subnet),
        routing_canister: route.to_text(),
    };
    network.validate()?;
    if let Some(old) = old {
        if old != network {
            return Err(Error::Blocked(
                "restored fleet network identity changed".into(),
            ));
        }
    } else {
        store::put_json(&binding, &network)?;
    }
    store::put(&dir.join("ready"), b"")?;
    let mut last_probe = std::time::Instant::now();
    while !exists(&dir.join("stop"))? {
        if server.0.try_wait().map_err(supplier)?.is_some() {
            return Err(Error::Blocked("local PocketIC server exited".into()));
        }
        if last_probe.elapsed() >= Duration::from_secs(30) {
            pic.get_time().await;
            last_probe = std::time::Instant::now();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    clear(&dir, "ready")?;
    pic.stop_live().await;
    // This dedicated server contains only instance zero. Require an acknowledged
    // deletion (which flushes its state) before reaping the server.
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(supplier)?
        .delete(endpoint.join("instances/0").map_err(supplier)?)
        .send()
        .await
        .map_err(supplier)?
        .error_for_status()
        .map_err(supplier)?;
    drop(pic);
    drop(server);
    clear(&dir, "dirty")?;
    clear(&dir, "stop")
}
