#!/usr/bin/env bash
# Run against the same CLI and prepared Wasms as installed placement qualification.
set -euo pipefail
cli=$1
assets=$2
root=$(cd "$assets/../.." && pwd)
icp="$root/.tools/ic/bin/icp"
work=$(mktemp -d)
export ICP_HOME="$work/operator" XDG_CONFIG_HOME="$work/config" ICP_TELEMETRY_DISABLED=1
export IC_TESTKIT_SERVER_DIRECTORY="${IC_TESTKIT_SERVER_DIRECTORY:-$root/target/qualification/server/prepared}"
cd "$work"
trap '"$cli" fleet stop --config canic.toml >/dev/null 2>&1 || true; rm -rf -- "$work"' EXIT
"$icp" identity new operator --storage plaintext --output-seed "$work/seed"
"$icp" identity default operator
mkdir artifacts
cp "$assets"/{root,store,registry,receiver}.wasm artifacts/
cat > canic.toml <<'TOML'
[apps.test.canisters.root]
type = "root"
wasm = "artifacts/root.wasm"
[apps.test.canisters.store]
type = "wasm-store"
parent = "root"
wasm = "artifacts/store.wasm"
[apps.test.canisters.registry]
type = "registry"
parent = "root"
wasm = "artifacts/registry.wasm"
[apps.test.canisters.directory]
type = "directory"
parent = "root"
wasm = "artifacts/receiver.wasm"
[apps.test.canisters.project]
type = "project"
parent = "registry"
wasm = "artifacts/receiver.wasm"
[apps.test.fleets.local]
network = { kind = "Local" }
local_service_cycles = { registry = 4000000000000, directory = 3000000000000 }
local_fixture = { program = "fixture" }
[apps.test.fleets.local.registry]
root = "root"
store = "store"
component = "project"
release = { name = "project", version = "1" }
max_instances = 2
creation_budget = 2_000_000_000_000
[apps.test.fleets.local.receiver_policy]
root = "root"
types = ["directory", "project"]
issuer = { service = "registry" }
role = "user"
network_id = "1111111111111111111111111111111111111111111111111111111111111111"
audience_id = "2222222222222222222222222222222222222222222222222222222222222222"
limits = { default_session_secs = 60, max_session_secs = 1800, max_proof_ttl_ns = 60000000000 }
[[apps.test.fleets.local.auth]]
receiver = "directory"
key = "installed_issuer"
scopes = ["read"]
not_before_ns = 1
expires_at_ns = 9000000000000000000
[apps.test.fleets.local.pool_auth.project]
key = "installed_issuer"
scopes = ["read"]
not_before_ns = 1
expires_at_ns = 9000000000000000000
TOML
cat > fixture <<'FIXTURE'
#!/usr/bin/env bash
set -euo pipefail
input=$(cat)
case $(jq -r .phase <<<"$input") in
    prepare_pool_issuer)
        jq -e '.issuer == .connection.canisters.registry and .issuer == .receiver_policy.issuer' <<<"$input" >/dev/null
        jq --arg key "$(cat key)" '{issuer, key:$key}' <<<"$input" ;;
    initialize)
        jq -e '.connection.placement_approvals | length > 0' <<<"$input" >/dev/null
        test -f allow-initialize
        echo '{}' ;;
    *) exit 1 ;;
esac
FIXTURE
chmod +x fixture
# Stop immediately before the first refresh signature so the direct grant already has a receipt.
export TEST_ICP="$icp" TEST_FLEET="$work"
cat > signer <<'SIGNER'
#!/usr/bin/env bash
if [[ ${4:-} == refresh_auth_receiver && ! -f "$TEST_FLEET/allow-refresh" ]]; then
    touch "$TEST_FLEET/refresh-attempted"
    exit 1
fi
exec "$TEST_ICP" "$@"
SIGNER
chmod +x signer
start() { "$cli" fleet start --config canic.toml --icp-bin "$work/signer"; }
printf '00%.0s' {1..32} > key
if start > invalid.log 2>&1; then exit 1; fi
if ! grep -q 'invalid or weak Ed25519' invalid.log; then cat invalid.log >&2; exit 1; fi
test -z "$(find .canic -name review.cbor -path '*/placement/*' -print -quit)"
echo ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c > key
if start > interrupted.log 2>&1; then exit 1; fi
if [[ ! -f refresh-attempted ]]; then cat interrupted.log >&2; exit 1; fi
find .canic -name signed.json -type f -exec sha256sum {} + > before-refresh
touch allow-refresh
if start > first.log 2>&1; then exit 1; fi
if ! grep -q 'local_fixture.program.*failed' first.log; then cat first.log >&2; exit 1; fi
attempts() { find .canic -name signed.json -type f -exec sha256sum {} + | LC_ALL=C sort; }
sha256sum --check --quiet before-refresh
attempts > original
test -s original
touch allow-initialize
echo d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a > key
if start > changed.log 2>&1; then exit 1; fi
grep -q 'differs from the placement review' changed.log
attempts | cmp original -
echo ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c > key
start
attempts | cmp original -
jq -e '.fixture == {} and (.placement_approvals | length > 0)' .canic/local/test/local/connection.json
jq -e '[.placement_approvals[] | select(.component == "directory") | .method] == ["change_auth_access", "refresh_auth_receiver"]' .canic/local/test/local/connection.json
sed -i '/^scopes = /{0,/^scopes = /s/"read"/"read", "write"/;}' canic.toml
if start > broader.log 2>&1; then exit 1; fi
grep -q 'permanent service Auth differs' broader.log
attempts | cmp original -
sed -i 's/registry = 4000000000000/registry = 5000000000000/' canic.toml
if start > changed-allocation.log 2>&1; then exit 1; fi
grep -q 'differs from bootstrap allocation' changed-allocation.log
attempts | cmp original -
