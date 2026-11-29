//! Explicit server preparation, separate from offline test admission.

use clap::{ArgGroup, Parser};
use ic_testkit::server::{PreparedServer, host_asset, prepare};
use std::{os::unix::fs::DirBuilderExt, path::PathBuf};

/// Inspect or prepare the qualification server.
#[derive(Parser)]
#[command(group(ArgGroup::new("mode").required(true).args(["asset", "check", "archive"])))]
struct Args {
    /// Print the asset URL and checksum for this host.
    #[arg(long)]
    asset: bool,
    /// Verify the prepared server offline.
    #[arg(long)]
    check: bool,
    /// Downloaded server archive.
    #[arg(requires = "gzip")]
    archive: Option<PathBuf>,
    /// Absolute path to the gzip executable.
    #[arg(value_name = "ABSOLUTE_GZIP", requires = "archive")]
    gzip: Option<PathBuf>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let directory = canic_qualification::server_directory();
    if args.asset {
        let asset = host_asset()?;
        println!("{}\n{}", asset.url, asset.archive_sha256);
    } else if args.check {
        println!("{}", PreparedServer::check(&directory)?.path().display());
    } else if let (Some(archive), Some(gzip)) = (args.archive, args.gzip) {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        println!("{}", prepare(&archive, &directory, &gzip)?.path().display());
    }
    Ok(())
}
