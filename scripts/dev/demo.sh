#!/usr/bin/env bash
# Serve the shared console for one persistent repository example.
set -euo pipefail
repo=$(cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$repo"
signer="$repo/.tools/ic/bin/icp"
principal=$("$signer" identity principal)
directory=$(cargo run --quiet --locked --manifest-path qualification/Cargo.toml \
    -p canic-qualification --example prepare-demo -- "${DEMO_APP:-counter}" "$principal")
cd "$directory"
canic fleet start --fleet local --icp-bin "$signer"
printf 'Demo directory: %s\nCtrl-C closes the console. To stop this fleet, run canic fleet stop from that directory.\n' "$directory"
exec canic fleet show --fleet local --serve --port 0
