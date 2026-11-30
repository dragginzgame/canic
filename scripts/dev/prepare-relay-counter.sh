#!/usr/bin/env bash
# Build the supplier's tagged counter with the crates.io library in our qualification lock.
set -euo pipefail
checkout=${1:?expected an IC Relay Git checkout}
out=${2:?expected an absolute artifact directory}
revision=cd39a8f4b045caa37846ec4d95478642b3499b4f
source=$(mktemp -d "$out/relay-source.XXXXXXXX")
trap 'rm -rf -- "$source"' EXIT
git -C "$checkout" archive "$revision" qualification LICENSE.md | tar -x -C "$source"
manifest="$source/qualification/Cargo.toml"
# The published library omits its qualification workspace. Keep the supplier
# lock and use its existing Clap selection for the native request generator.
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
    updated = original.replace(local, f'ic-relay = "={registry["version"]}"')
    if path == fixture / "Cargo.toml":
        clap = next(p for p in tomllib.loads((fixture / "Cargo.lock").read_text())["package"] if p["name"] == "clap")
        updated = updated.replace("[dev-dependencies]\n", f'[dev-dependencies]\nclap = {{ version = "={clap["version"]}", features = ["derive"] }}\n')
    path.write_text(updated)
lock = fixture / "Cargo.lock"
entry = f'name = "ic-relay"\nversion = "{registry["version"]}"\n'
original = lock.read_text()
assert original.count(entry) == 1
demo = 'name = "relay-counter-demo"\nversion = "0.1.0"\ndependencies = [\n "canic",\n "canic-root",\n'
assert original.count(demo) == 1
original = original.replace(demo, demo + ' "clap",\n')
lock.write_text(original.replace(entry, entry + f'source = "{registry["source"]}"\nchecksum = "{registry["checksum"]}"\n'))
PY
export CARGO_TARGET_DIR="$out/relay-build"
cargo build --locked --release --manifest-path "$manifest" --target wasm32-unknown-unknown -p relay-counter-demo
cp "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/relay_counter_demo.wasm" "$out/relay-counter.wasm"
# Generate requests with Relay's public driver contract to avoid a second Action enum.
cp scripts/dev/relay-requests.rs "$source/qualification/examples/relay-requests.rs"
cargo run --quiet --locked --manifest-path "$manifest" --example relay-requests -- "$out"
