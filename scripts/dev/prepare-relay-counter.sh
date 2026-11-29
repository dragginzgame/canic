#!/usr/bin/env bash
# Build the supplier's tagged counter with the crates.io library in our qualification lock.
set -euo pipefail
checkout=${1:?expected an IC Relay Git checkout}
out=${2:?expected an absolute artifact directory}
revision=2d9634acd5241767767bb820ec12ea0577125daf
source=$(mktemp -d "$out/relay-source.XXXXXXXX")
trap 'rm -rf -- "$source"' EXIT
git -C "$checkout" archive "$revision" qualification LICENSE.md | tar -x -C "$source"
manifest="$source/qualification/Cargo.toml"
# The published library omits its qualification workspace. Keep the supplier
# lock, changing only the local library entry to our locked registry selection.
python3 - "$source/qualification" <<'PY'
from pathlib import Path
import sys
import tomllib

fixture = Path(sys.argv[1])
registry = next(p for p in tomllib.loads(Path("qualification/Cargo.lock").read_text())["package"] if p["name"] == "ic-relay")
for path, relative in [(fixture / "Cargo.toml", ".."), (fixture / "notifications/Cargo.toml", "../..")]:
    original = path.read_text()
    local = f'ic-relay = {{ path = "{relative}" }}'
    assert original.count(local) == 1
    path.write_text(original.replace(local, f'ic-relay = "={registry["version"]}"'))
lock = fixture / "Cargo.lock"
entry = f'name = "ic-relay"\nversion = "{registry["version"]}"\n'
original = lock.read_text()
assert original.count(entry) == 1
lock.write_text(original.replace(entry, entry + f'source = "{registry["source"]}"\nchecksum = "{registry["checksum"]}"\n'))
PY
export CARGO_TARGET_DIR="$out/relay-build"
cargo build --locked --release --manifest-path "$manifest" --target wasm32-unknown-unknown -p relay-counter-demo
cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/relay_counter_demo.wasm" "$out/relay-counter.wasm"
# Generate requests with Relay's public driver contract to avoid a second Action enum.
cp scripts/dev/relay-requests.rs "$source/qualification/examples/relay-requests.rs"
cargo run --quiet --locked --manifest-path "$manifest" --example relay-requests -- "$out"
