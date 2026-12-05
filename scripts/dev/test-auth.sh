#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
browser=false
if [[ "${1:-}" == --profile-browser ]]; then
    browser=true
    shift
    : "${CANIC_AUTH_BROWSER_EXECUTABLE:?Select an explicitly prepared Chromium executable}"
fi
mkdir -p target/auth
records=$(mktemp target/auth/build.XXXXXX.jsonl)
cargo build --locked -p canic-cli --message-format=json-render-diagnostics > "$records"
cli=$(bash scripts/dev/cargo-artifact.sh executable canic "$records")
"$cli" artifact build --package canic-root --output target/auth/root.wasm --json > target/auth/root.json
if [[ "$browser" == true ]]; then
    "$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --features profile --output target/auth/profile.wasm --json > target/auth/profile.json
    cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --features profile-state --test auth_browser "$@" -- --ignored --nocapture
    exit
fi
cargo test --locked -p canic --features auth-enrollment,auth-issuer auth::
"$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --output target/auth/receiver.wasm --json > target/auth/receiver.json
"$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --features session-mount --output target/auth/stable.wasm --json > target/auth/stable.json
"$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --features threshold-issuer --output target/auth/threshold.wasm --json > target/auth/threshold.json
"$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --features damaged-checkpoint --output target/auth/damaged.wasm --json > target/auth/damaged.json
"$cli" artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --features changed-login-limit --output target/auth/changed-login-limit.wasm --json > target/auth/changed-login-limit.json
cargo build --locked --manifest-path qualification/Cargo.toml -p canic-auth-witness --features named-service --example named-service --target wasm32-unknown-unknown --release --message-format=json-render-diagnostics > "$records"
cp -- "$(bash scripts/dev/cargo-artifact.sh wasm named-service "$records")" target/auth/named-service.wasm
"$cli" --json artifact endpoints target/auth/named-service.wasm | jq -e '[.endpoints[].name] as $e | ($e | contains(["registries", "set_member"])) and ([$e[] | select(. == "canic_open_shard_pool" or . == "canic_raise_shard_pool_limit" or . == "canic_close_shard_admissions" or . == "canic_observe_shard_pool" or . == "canic_observe_shard" or . == "canic_begin_shard_drain")] == [])' >/dev/null
CANIC_CLI="$cli" cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --test auth "$@" -- --nocapture
