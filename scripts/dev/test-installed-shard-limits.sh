#!/usr/bin/env bash
# Exercise live Hub policy through signed fleet calls and a managed fleet restart.
set -euo pipefail
cli=$1
root=$2
icp="$root/.tools/ic/bin/icp"
work=$(mktemp -d)
export ICP_HOME="$work/operator" XDG_CONFIG_HOME="$work/config" ICP_TELEMETRY_DISABLED=1
export IC_TESTKIT_SERVER_DIRECTORY="${IC_TESTKIT_SERVER_DIRECTORY:-$root/target/qualification/server/prepared}"
cd "$work"
trap '"$cli" fleet stop --config canic.toml >/dev/null 2>&1 || true; rm -rf -- "$work"' EXIT
"$icp" identity new operator --storage plaintext --output-seed "$work/seed" >/dev/null
"$icp" identity default operator
example="$root/apps/examples/user-directory"
cp "$example/"*-nonce.bin .
sed "s|[.][.]/[.][.]/[.][.]/Cargo.toml|$root/Cargo.toml|g" "$example/canic.toml" > canic.toml
start() { "$cli" fleet start --icp-bin "$icp"; }
call() { "$cli" fleet call --canister hub --identity operator --icp-bin "$icp" --json "$@"; }
policy() {
    call observe-shard-pool shard | jq -e --argjson seats "$1" --argjson shards "$2" \
        '.result == {allocated:0, seats_per_shard:$seats, max_shards:$shards, supported:{max_shards:10,seats_per_shard:200000}}'
}
start
policy 100 1
call raise-shard-seats shard 150000 | jq -e '.result.raised'
policy 150000 1
operation=$(call raise-shard-seats shard 200000 | jq -er 'select(.result.raised) | .operation')
journal=".canic/apps/user-directory/fleets/local/$operation/call"
mv "$journal/reply.bin" lost-reply.bin
cp "$journal/signed.json" original-signed.json
"$cli" fleet reconcile "$operation" --identity operator --icp-bin "$icp" --json |
    jq -e --arg operation "$operation" '.call.operation == $operation'
cmp original-signed.json "$journal/signed.json"
cmp lost-reply.bin "$journal/reply.bin"
policy 200000 1
call raise-shard-seats shard 200000 | jq -e '.result.raised'
call raise-shard-count shard 2 | jq -e '.result.raised'
refused() {
    if call "$@" >refusal.log 2>&1; then
        echo "Hub accepted an invalid limit: $*" >&2
        exit 1
    fi
    grep -Fq InvalidPolicy refusal.log || { cat refusal.log >&2; exit 1; }
}
refused raise-shard-seats shard 150000
refused raise-shard-count shard 1
refused raise-shard-seats shard 200001
refused raise-shard-count shard 11
policy 200000 2
"$cli" fleet stop
start
policy 200000 2
# Reapply the retained deployment approval through the noninteractive placement stage.
placement=$("$cli" fleet placement review --identity operator --icp-bin "$icp" --json |
    jq -er 'select(.complete) | .operation')
"$cli" fleet placement apply "$placement" --identity operator --icp-bin "$icp" --json | jq -e '.complete'
policy 200000 2
