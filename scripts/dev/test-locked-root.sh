#!/usr/bin/env bash
# Build the supplied Root and native client from a generated downstream workspace.
set -euo pipefail
cli=$(realpath "${1:?pass the built Canic CLI}")
root=$(pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export CARGO_BUILD_BUILD_DIR
CARGO_BUILD_BUILD_DIR=$(cargo metadata --locked --no-deps --format-version 1 | jq -er .build_directory)
"$cli" app init consumer --source "$scratch/project" --canic-source "$root"
cd "$scratch/project"
cargo metadata --quiet --format-version 1 > /dev/null
cp Cargo.lock "$scratch/reviewed.lock"
"$cli" app build --canister root
cmp "$scratch/reviewed.lock" Cargo.lock
wasm=artifacts/root.wasm
"$cli" --json artifact endpoints "$wasm" | jq -e '
    [.endpoints[] | select(.mode == "update") | .name] |
    index("prepare_role_key") != null and index("approve_child_creation") != null
' > /dev/null
"$cli" --json artifact inspect "$wasm" | jq -e --argjson bytes "$(wc -c < "$wasm")" '
    .bytes == $bytes and .bytes > 0
' > /dev/null
artifacts/root.client encode prepare-role-key | jq -e '
    .method == "prepare_role_key" and (.arguments | length > 0)
' > /dev/null
