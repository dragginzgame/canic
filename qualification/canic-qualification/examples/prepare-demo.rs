//! Prepare the persistent catalog for a repository example.
use canic::blob::{
    RPC_LIMITS,
    supplier::{caffeine::ManifestLimits, local::Limits},
};
use canic_asset_catalog::protocol as catalog;
use ic_testkit::pocket_ic::CanisterId;
use std::{
    error::Error,
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn catalog_input(operator: CanisterId) -> Result<Vec<u8>> {
    let owner = operator.as_slice().try_into()?;
    let input = catalog::Installation {
        users: [
            owner,
            CanisterId::self_authenticating(b"asset-library second demo user")
                .as_slice()
                .try_into()?,
        ],
        manager: owner,
        limits: Limits {
            manifest: ManifestLimits {
                max_content_bytes: 100.try_into()?,
                max_chunks: 1.try_into()?,
                max_headers: 1.try_into()?,
                max_header_bytes: 100.try_into()?,
            },
            uploads: 64.try_into()?,
            references: 64.try_into()?,
            logical_bytes: 1000.try_into()?,
            exposure_bytes: 1000.try_into()?,
        },
    };
    Ok(canic::method::encode_frame(
        &input,
        canic::method::Frame {
            method: catalog::INIT,
            direction: ic_wire::Direction::Request,
        },
        RPC_LIMITS,
    )?)
}

fn check_prepared(directory: &Path, principal: &str) -> Result<()> {
    if fs::read_to_string(directory.join("operator"))? != principal {
        return Err("select the original ICP account for this prepared demo".into());
    }
    canic_host::load_config(&directory.join("canic.toml"))?;
    Ok(())
}

fn main() -> Result<()> {
    let [app, principal]: [String; 2] = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "expected example name and local operator principal")?;
    if !app.bytes().all(|c| c.is_ascii_lowercase() || c == b'-') || app.is_empty() {
        return Err("expected an example app name".into());
    }
    let operator = CanisterId::from_text(&principal)?;
    if operator == CanisterId::anonymous() || operator == CanisterId::management_canister() {
        return Err("select a named local ICP account before preparing a demo".into());
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let source = repo.join("apps/examples").join(&app);
    let parent = repo.join("target/demos");
    fs::create_dir_all(&parent)?;
    let destination = parent.join(&app);
    if destination.is_dir() {
        check_prepared(&destination, &principal)?;
        println!("{}", destination.display());
        return Ok(());
    }
    let mut config: toml::Table = fs::read_to_string(source.join("canic.toml"))?.parse()?;
    let scratch = tempfile::tempdir_in(&parent)?;
    let directory = scratch.path();
    let definition = &mut config["apps"][&app];
    for (_, slot) in definition["canisters"]
        .as_table_mut()
        .ok_or("expected canisters")?
        .iter_mut()
    {
        let build = &mut slot["build"];
        let manifest = source
            .join(
                build["manifest"]
                    .as_str()
                    .ok_or("expected build manifest")?,
            )
            .canonicalize()?;
        build["manifest"] = manifest.to_str().ok_or("invalid manifest path")?.into();
    }
    if app == "user-directory" {
        definition["canisters"]["hub"]["build"]["features"]
            .as_array_mut()
            .ok_or("expected hub features")?
            .push("role-service".into());
    }
    let fleets = definition["fleets"]
        .as_table_mut()
        .ok_or("expected fleets")?;
    fleets.retain(|name, _| name == "local");
    let fleet = fleets
        .get_mut("local")
        .ok_or("expected local fleet")?
        .as_table_mut()
        .ok_or("expected fleet table")?;
    let input = match app.as_str() {
        "asset-library" => Some(("library", catalog_input(operator)?)),
        "miner-pool" => Some(("pool", operator.as_slice().to_vec())),
        "user-directory" => {
            fleet.insert(
                "role_receivers".into(),
                toml::Value::Array(vec!["hub".into()]),
            );
            let nonce = fs::read(source.join("shard-nonce.bin"))?;
            fs::write(directory.join("shard-nonce.bin"), nonce)?;
            Some(("hub", b"demo-user-hub-v1".to_vec()))
        }
        _ => None,
    };
    if let Some((name, bytes)) = input {
        fs::write(directory.join("install.bin"), bytes)?;
        fleet.insert(
            "service_install_args".into(),
            toml::Value::Table(
                [(name.to_owned(), "install.bin".into())]
                    .into_iter()
                    .collect(),
            ),
        );
    }
    let expiry = (SystemTime::now() + Duration::from_secs(7 * 86400))
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    for kind in ["shard_pools", "worker_pools"] {
        if let Some(pools) = fleet.get_mut(kind) {
            for pool in pools.as_array_mut().ok_or("expected pool list")? {
                pool.as_table_mut()
                    .ok_or("expected pool table")?
                    .insert("expires_at_ns".into(), i64::try_from(expiry)?.into());
            }
        }
    }
    if source.join("wire-baseline").is_dir() {
        std::os::unix::fs::symlink(
            source.join("wire-baseline"),
            directory.join("wire-baseline"),
        )?;
    }
    fs::write(directory.join("operator"), &principal)?;
    fs::write(
        directory.join("canic.toml"),
        toml::to_string_pretty(&config)?,
    )?;
    canic_host::load_config(&directory.join("canic.toml"))?;
    match fs::rename(directory, &destination) {
        Ok(()) => (),
        Err(_) if destination.is_dir() => check_prepared(&destination, &principal)?,
        Err(error) => return Err(error.into()),
    }
    println!("{}", destination.display());
    Ok(())
}
