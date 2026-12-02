#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
mkdir -p target/profile
cargo test --locked --manifest-path qualification/Cargo.toml -p canic-profile-worker -p canic-profile-protocol -p canic-profile-client
records=$(mktemp target/profile/client.XXXXXX.jsonl)
cargo build --locked -p canic-cli --message-format=json-render-diagnostics > "$records"
cargo build --locked --manifest-path qualification/Cargo.toml -p canic-profile-client --message-format=json-render-diagnostics >> "$records"
cli=$(bash scripts/dev/cargo-artifact.sh executable canic "$records")
client=$(bash scripts/dev/cargo-artifact.sh executable canic-profile "$records")
for variant in v1 v2 reject; do
    features=()
    case "$variant" in
        v2) features=(--features profile-v2) ;;
        reject) features=(--features reject-upgrade) ;;
    esac
    "$cli" artifact build --json --manifest qualification/Cargo.toml --package canic-profile-worker "${features[@]}" > "target/profile/$variant.json"
    cp -- "$(jq -r .wasm "target/profile/$variant.json")" "target/profile/$variant.wasm"
done
"$cli" artifact build --json --manifest qualification/Cargo.toml --package canic-profile-entry --features named-profile-witness > target/profile/entry.json
cp -- "$(jq -r .wasm target/profile/entry.json)" target/profile/entry.wasm
CANIC_CLI="$cli" CANIC_PROFILE_CLIENT="$client" cargo test --locked \
    --manifest-path qualification/Cargo.toml -p canic-qualification --test profile -- --nocapture
