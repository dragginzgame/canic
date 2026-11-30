#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
mkdir -p target/journey
if [[ ${1:-workspace} == workspace ]]; then
    cargo test --locked -p canic-host --lib
    cargo test --locked -p canic-cli --bin canic
fi
records=$(mktemp target/journey/build.XXXXXX.jsonl)
cargo build --locked -p canic-cli --message-format=json-render-diagnostics > "$records"
cli=$(jq -sr '[.[] | select(.reason == "compiler-artifact" and .target.name == "canic") | .executable | select(. != null)] | unique | if length == 1 then .[0] else error("expected one CLI") end' "$records")
if [[ ${1:-workspace} == workspace ]]; then
    bash scripts/dev/test-locked-root.sh "$cli"
fi
"$cli" artifact build --json --package canic-greeting-witness --manifest qualification/Cargo.toml > target/journey/v1.json
v1=$(jq -r '.wasm' target/journey/v1.json)
cp "$v1" target/journey/hello-v1.wasm
"$cli" artifact build --json --package canic-greeting-witness --manifest qualification/Cargo.toml --features greeting-v2 > target/journey/v2.json
v2=$(jq -r '.wasm' target/journey/v2.json)
cp "$v2" target/journey/hello-v2.wasm
case ${1:-workspace} in
    workspace) "$cli" artifact build --package canic-root --output target/journey/root.wasm ;;
    released-root)
        # Use the released source and its committed supplier lock for the installed Root.
        released=$(mktemp -d "$root/target/journey/released-root.XXXXXXXX")
        trap 'rm -rf -- "$released"' EXIT
        git archive v0.288.0 | tar -x -C "$released"
        "$cli" artifact build --manifest "$released/Cargo.toml" --package canic-root --output "$root/target/journey/root.wasm"
        ;;
    *) echo 'expected workspace or released-root' >&2; exit 2 ;;
esac
"$cli" artifact build --package ic-wasm-store --output target/journey/store.wasm
CANIC_CLI="$cli" CANIC_HELLO_V1="$root/target/journey/hello-v1.wasm" CANIC_HELLO_V2="$root/target/journey/hello-v2.wasm" \
    cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --test journey -- --nocapture
