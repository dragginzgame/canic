#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
mkdir -p target/publication
records=$(mktemp target/publication/build.XXXXXX.jsonl)
cargo build --locked -p canic-cli --message-format=json-render-diagnostics > "$records"
cli=$(bash scripts/dev/cargo-artifact.sh executable canic "$records")
if [[ $# == 0 || "${1:-}" == installed_shard_limits ]]; then
    bash scripts/dev/test-installed-shard-limits.sh "$cli" "$root"
    if [[ $# != 0 ]]; then exit 0; fi
fi

for entry in root:canic-root coordinator:canic-coordinator store:ic-wasm-store; do
    name=${entry%%:*}
    package=${entry#*:}
    "$cli" artifact build --package "$package" --json --output "target/publication/$name.wasm" > "target/publication/$name.json"
done
"$cli" artifact build --manifest qualification/Cargo.toml --package canic-greeting-witness --output target/publication/app.wasm --json > target/publication/app.json
bash scripts/dev/prepare-root-maintenance-fixture.sh target/publication/root.wasm target/publication/root-maintenance.wasm
for entry in root-faults:canic-root:fault-injection store-candidate:ic-wasm-store:maintenance-candidate; do
    name=${entry%%:*}
    rest=${entry#*:}
    "$cli" artifact build --package "${rest%%:*}" --features "${rest#*:}" --json --output "target/publication/$name.wasm" > "target/publication/$name.json"
done
if [[ $# == 0 || "${1:-}" == staged_deployment* || "${1:-}" == installed_pool_issuer ]]; then
    cargo build --locked -p canic-root --bin canic-root-client --message-format=json-render-diagnostics > "$records"
    cp -- "$(bash scripts/dev/cargo-artifact.sh executable canic-root-client "$records")" target/publication/root.client
    "$cli" artifact build --manifest qualification/Cargo.toml --package canic-directory-witness --features placement,funding,role-probe --output target/publication/registry.wasm --json > target/publication/registry.json
    "$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --features session-mount --output target/publication/receiver.wasm --json > target/publication/receiver.json
fi
if [[ $# == 0 || "${1:-}" == role_fleet* ]]; then
    "$cli" artifact build --manifest qualification/Cargo.toml --package canic-directory-witness --features role-probe --output target/publication/role-hub.wasm --json > target/publication/role-hub.json
fi
if [[ $# == 0 || "${1:-}" == counter_managed:: ]]; then
    "$cli" app build --config apps/examples/counter/canic.toml --canister counter --json > target/publication/counter-client.json
    for variant in v1 v2 fenced; do
        features=()
        case "$variant" in
            v2) features=(--features counter-v2) ;;
            fenced) features=(--features initially-fenced) ;;
        esac
        "$cli" artifact build --package example-counter "${features[@]}" --output "target/publication/counter-$variant.wasm" --json > "target/publication/counter-$variant.json"
    done
fi
if [[ $# == 0 || "${1:-}" == installed_pool_issuer ]]; then
    bash scripts/dev/test-installed-pool-issuer.sh "$cli" "$root/target/publication"
    if [[ $# != 0 ]]; then exit 0; fi
fi
CANIC_CLI="$cli" CANIC_PUBLICATION_ARTIFACTS="$root/target/publication" \
    cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --test publication "$@" -- --nocapture
