#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
mkdir -p target/growth
cargo test --locked -p canic-management-protocol --lib
records=$(mktemp target/growth/clients.XXXXXX.jsonl)
cargo build --locked -p canic-cli --message-format=json-render-diagnostics > "$records"
cli=$(bash scripts/dev/cargo-artifact.sh executable canic "$records")
"$cli" artifact build --json --manifest qualification/Cargo.toml --package canic-profile-worker --output target/growth/worker.wasm > target/growth/worker.json
for variant in v2 reject; do
    feature=profile-v2
    if [[ "$variant" == reject ]]; then feature=reject-upgrade; fi
    "$cli" artifact build --json --manifest qualification/Cargo.toml --package canic-profile-worker --features "$feature" --output "target/growth/worker-$variant.wasm" > "target/growth/worker-$variant.json"
done
for variant in manager faults maintenance; do
    features=()
    case "$variant" in
        faults) features=(--features fault-injection) ;;
        maintenance) features=(--features maintenance-candidate) ;;
    esac
    "$cli" artifact build --json --manifest qualification/Cargo.toml --package canic-profile-manager "${features[@]}" --output "target/growth/$variant.wasm" > "target/growth/$variant.json"
done
"$cli" artifact build --package ic-wasm-store --output target/growth/store.wasm --json > target/growth/store.json
cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --test growth -- --nocapture
