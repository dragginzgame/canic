#!/usr/bin/env bash
# Exercise the checkout-selected ICP signer with an isolated operator and fixed fleet inputs.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../.."
root=$PWD
make install-ic-tools ic-tools-check qualification-setup
icp="$root/.tools/ic/bin/icp"
[[ "$("$icp" --version)" == "icp 1.9.0" ]]
mkdir -p target
fixture=$(mktemp -d "$root/target/signer-test.XXXXXXXX")
records="$fixture/build.jsonl"
cargo build --locked -p canic-cli --message-format=json-render-diagnostics > "$records"
cli=$(jq -ers '[.[] | select(.reason == "compiler-artifact" and .target.name == "canic") | .executable | select(. != null)] | unique | if length == 1 then .[0] else error("expected CLI executable") end' "$records")
"$cli" app build --config apps/examples/counter/canic.toml
cp -R apps/examples/counter/artifacts "$fixture/artifacts"
cd "$fixture"
git init --quiet "$fixture"
export ICP_HOME="$fixture/operator" XDG_CONFIG_HOME="$fixture/config" ICP_TELEMETRY_DISABLED=1
trap '"$cli" fleet stop >/dev/null 2>&1 || true; rm -rf -- "$fixture/operator" "$fixture/config" "$fixture/seed"' EXIT
"$icp" identity new test-operator --storage plaintext --output-seed "$fixture/seed"
"$icp" identity default test-operator
"$icp" identity principal --identity test-operator
cat > canic.toml <<'TOML'
[apps.counter.canisters.root]
type = "root"
wasm = "artifacts/root.wasm"
[apps.counter.canisters.store]
parent = "root"
type = "wasm-store"
wasm = "artifacts/wasm_store.wasm"
[apps.counter.canisters.counter]
parent = "root"
type = "app"
wasm = "artifacts/app.wasm"
[apps.counter.fleets.local.network]
kind = "Local"
TOML
signed_attempts() {
    find .canic -type f -name signed.json -exec shasum -a 256 {} \; | LC_ALL=C sort
}
"$cli" fleet start
signed_attempts > first.sha256
test -s first.sha256
cp .canic/local/counter/local/connection.json first.json
"$cli" fleet stop
"$cli" fleet start
signed_attempts > resumed.sha256
cmp first.sha256 resumed.sha256
jq -e --slurpfile first first.json '.canisters == $first[0].canisters and (.canisters | length == 3)' .canic/local/counter/local/connection.json
