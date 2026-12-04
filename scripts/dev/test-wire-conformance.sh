#!/usr/bin/env bash
# Run the same generated-client check an application can use in CI.
set -euo pipefail
repo=$(pwd -P)
mkdir -p target/tmp
scratch=$(mktemp -d "$repo/target/tmp/wire-conformance.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
git init --quiet "$scratch"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target}"
cli() { cargo run --quiet --locked --manifest-path "$repo/Cargo.toml" -p canic-cli -- "$@"; }
cli app init sample --source "$scratch/app" --canic-source "$repo"
cd "$scratch/app"
fixtures="$repo/qualification/fixtures/wire-conformance"
cp "$fixtures/actor.rs" starter-app/src/lib.rs
cp "$fixtures/witness.rs" starter-app/examples/conformance.rs
sed -i.bak '/^\[dev-dependencies\]$/a\
serde_json = "1"
' starter-app/Cargo.toml
cargo build --example conformance --message-format=json-render-diagnostics > "$scratch/witness.jsonl"
witness=$(jq -ers '[.[] | select(.target.name == "conformance" and .executable != null) | .executable] | last' "$scratch/witness.jsonl")
cli app export-wire --out generated
cp "$fixtures/routing.test.mjs" .
node routing.test.mjs "$witness"
cp "$fixtures/check.mjs" check.mjs
# The generated ESM sources must also load from CommonJS application workspaces.
echo '{"type":"commonjs"}' > package.json
node --experimental-transform-types check.mjs "$witness"
