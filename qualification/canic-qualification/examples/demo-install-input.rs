//! Encode and check the two demo installation payloads that depend on the operator.
use canic::blob::{
    RPC_LIMITS,
    supplier::{caffeine::ManifestLimits, local::Limits},
};
use canic_asset_catalog::protocol as catalog;
use clap::{Parser, ValueEnum};
use ic_testkit::pocket_ic::CanisterId;
use std::{error::Error, fs, io::Write as _, path::Path};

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

#[derive(Clone, ValueEnum)]
enum App {
    AssetLibrary,
    MinerPool,
}

/// Encode or verify the selected operator's demo installation input.
#[derive(Parser)]
struct Args {
    app: App,
    operator: CanisterId,
}

fn main() -> Result<()> {
    let Args { app, operator } = Args::parse();
    if operator == CanisterId::anonymous() || operator == CanisterId::management_canister() {
        return Err("expected a named local ICP operator".into());
    }
    let bytes = match app {
        App::MinerPool => operator.as_slice().to_vec(),
        App::AssetLibrary => catalog_input(operator)?,
    };
    let directory = Path::new(".canic/demo-inputs");
    let output = directory.join("install.bin");
    if output.try_exists()? {
        if fs::read(output)? != bytes {
            return Err("retained demo installation input differs; select the original operator and restore its input".into());
        }
    } else {
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&bytes)?;
        file.persist_noclobber(output)?;
    }
    Ok(())
}
