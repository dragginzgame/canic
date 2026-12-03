#!/usr/bin/env bash
# Installed CLI proof of two independent networks and a populated stop/reopen.
set -euo pipefail
repo=$(cd -- "$(dirname -- "$0")/../.." && pwd)
mkdir -p "$repo/target"
workspace=$(mktemp -d "$repo/target/local-fleets.XXXXXX")
cd "$workspace"
git init --quiet "$workspace"
mkdir -p apps/examples/counter
cat > apps/examples/counter/canic.toml <<TOML
[apps.counter.canisters.counter]
parent = "root"
type = "counter"
wasm = "artifacts/counter.wasm"
build = { manifest = "$repo/Cargo.toml", package = "example-counter", client = "example-counter-client" }
TOML
for fleet in first second; do
    canic fleet init "$fleet" --network local --app counter
done
cleanup() {
    canic fleet stop --app counter --fleet first
    canic fleet stop --app counter --fleet second
}
trap cleanup EXIT
canic fleet start --app counter --fleet first
canic fleet start --app counter --fleet second
canic --json fleet list --app counter | jq -e '[.fleets[].local_state] == ["running","running"] and ([.fleets[].network.url] | unique | length) == 2'
canic app build --app counter
scope=(--app counter --fleet first --identity anonymous)
operation=$(canic --json fleet plan "${scope[@]}" | jq -er .operation)
for ((attempt=0; attempt<40; attempt++)); do
    canic --json fleet apply "$operation" "${scope[@]}" > apply.json
    if jq -e '.children[0].outcome.module_hash != null' apply.json > /dev/null; then break; fi
    sleep 1
done
jq -e '.children[0].outcome.module_hash != null' apply.json > /dev/null
canic --json fleet call "${scope[@]}" --canister counter increment > before.json
canic fleet stop --app counter --fleet first
canic --json fleet list --app counter | jq -e '[.fleets[].local_state] == ["stopped","running"]'
canic fleet start --app counter --fleet first
canic --json fleet call "${scope[@]}" --canister counter read > after.json
jq -en --slurpfile a before.json --slurpfile b after.json '$a[0].canister == $b[0].canister and $a[0].result.Ok.value == 1 and $b[0].result == $a[0].result'
canic --json fleet status --app counter --fleet first | jq -e --slurpfile a apply.json '([.canisters[].canister] | sort) == ([$a[0].root.canister,$a[0].store.canister,$a[0].children[0].outcome.canister] | sort)'
