#!/usr/bin/env bash
# Exercise the downstream command in a fresh source workspace with zero fleets.
set -euo pipefail
repo=$(pwd -P)
mkdir -p target/tmp
scratch=$(mktemp -d "$repo/target/tmp/wire-starter.XXXXXXXX")
git init --quiet "$scratch"
trap 'rm -rf -- "$scratch"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target}"
cli() { cargo run --quiet --locked --manifest-path "$repo/Cargo.toml" -p canic-cli -- "$@"; }
cli app init sample --source "$scratch/app" --canic-source "$repo"
mkdir "$scratch/candidates"
export TMPDIR="$scratch/candidates"
cd "$scratch/app"
check() { cli app check-wire; }
candidate() {
    if check >"$scratch/result" 2>&1; then
        echo "Expected Wire contract drift" >&2
        exit 1
    fi
    cat "$scratch/result" >&2
    sed -n 's/^ *Review generated candidate: //p' "$scratch/result"
}
baseline=wire-baseline/sample/contracts.json
check
# Keep the package and slot identities fixed while exercising both inspector spellings.
sed -i.bak 's/name = "starter-app"/name = "starter_app"/' starter-app/Cargo.toml
sed -i.bak 's/package = "starter-app"/package = "starter_app"/' canic.toml
cargo metadata --format-version 1 >/dev/null
check
# An auto-discovered original target must not shadow the declared kebab-case target.
echo 'fn main() { panic!("wrong Wire inspector"); }' >starter-app/examples/starter_app-wire.rs
cli app export-wire --out kebab-client
rm starter-app/examples/starter_app-wire.rs
sed -i.bak 's/name = "starter-app-wire"/name = "starter_app-wire"/' starter-app/Cargo.toml
check
cli app export-wire --out original-client
diff -r kebab-client original-client
# Link a real retained Once and prove its private update stays out of the client.
sed -i.bak '/^\[dependencies\]$/a\
ic-timers = "0.46.13"\
ic-platform-runtime = "0.23.30"
' starter-app/Cargo.toml
echo 'mod lifecycle;' >>starter-app/src/lib.rs
cat >starter-app/src/lifecycle.rs <<'RS'
canic::mount_lifecycle!(install = timers, reopen = timers);
fn timers() {
    ic_timers::initialize().unwrap();
    ic_timers::bind_once(["sample", "app", "once"], ic_timers::Lifetime::Retained, async || {
        ic_timers::OnceResult { observation: ic_timers::Observation::NoWork, next: ic_timers::OnceNext::Stop }
    }).unwrap();
}
RS
cargo metadata --format-version 1 >/dev/null
check
cli app export-wire --out generated
cli artifact endpoints artifacts/app.wasm --json | jq -e '
  any(.endpoints[]; .name == "__ic_scheduling_once" and .mode == "update" and .argument == null) and
  any(.endpoints[]; .name == "greet" and .argument == "String" and .reply == "Greeting")
' >/dev/null
grep -F 'transport.query(canisterId, "greet"' generated/service-0.ts >/dev/null
if grep -Fq '__ic_scheduling_once' generated/*.ts; then
    echo "Timer executor leaked into the generated client" >&2
    exit 1
fi
# A provider owns the raw Candid update and its client. Validate its actual IC export.
cat >>starter-app/src/lib.rs <<'RS'

mod provider {
    use ic_platform_runtime as runtime;
    const EMPTY_ARGS: &[u8] = b"DIDL\0\0";
    #[runtime::update(runtime = runtime, name = "provider_ping", guard = admit,
        decode = decode, encode = encode, max_bytes = 6, on_error = fail)]
    fn ping((): ()) {}
    fn admit() -> Result<(), &'static str> { Ok(()) }
    fn decode(bytes: &[u8]) -> Result<(), &'static str> {
        (bytes == EMPTY_ARGS).then_some(()).ok_or("expected empty Candid arguments")
    }
    fn encode((): ()) -> Result<Vec<u8>, &'static str> { Ok(EMPTY_ARGS.to_vec()) }
    fn fail(error: impl std::fmt::Debug) -> ! { runtime::system::trap(&format!("{error:?}")) }
}
RS
cat >>canic.toml <<'TOML'

[apps.sample.canisters.app.build.candid_exports]
provider_ping = "update"
TOML
check
cli app export-wire --out mixed-client
if grep -Fq 'provider_ping' mixed-client/*.ts; then
    echo "Provider method leaked into Wire client" >&2
    exit 1
fi
# The mandatory reader has a typed reply in the starter baseline.
jq -e '.app.canic_logs.mode == "query" and .app.canic_metrics.mode == "query" and (.app.canic_metrics.reply.schema | length > 1)' "$baseline" >/dev/null
test ! -e .canic
# A running fleet with different approval terms must not affect client generation.
cat >>canic.toml <<'TOML'

[apps.sample.fleets.local.network]
kind = "Local"
TOML
python3 - "$repo" <<'PY'
import fcntl
import json
from pathlib import Path
import subprocess
import sys

fleet = Path(".canic/local/sample/local")
fleet.mkdir(parents=True)
(fleet / "ready").touch()
(fleet / "network.json").write_text(json.dumps(dict(
    kind="Local", url="http://localhost:4943/", routing_canister="aaaaa-aa",
    root_key="00" * 133,
)))
binding = fleet / "controller.json"
original = json.dumps(dict(controller="operator", seconds=60, first_start_ns=1,
                           expires_at_ns=60000000001, terms="original")).encode()
binding.write_bytes(original)
with (fleet / "owner.lock").open("w") as owner:
    fcntl.flock(owner, fcntl.LOCK_EX)
    cli = ["cargo", "run", "--quiet", "--locked", "--manifest-path",
           f"{sys.argv[1]}/Cargo.toml", "-p", "canic-cli", "--"]
    subprocess.run(cli + ["app", "export-wire", "--out", "client-with-local-fleet"], check=True)
    assert Path("client-with-local-fleet/service-0.ts").is_file()
    assert binding.read_bytes() == original
PY

# Field-only change in a disposable actor. Every export name, mode and ID must survive.
sed -i.bak 's/pub message: String/pub message: String, pub revision: u32/;s/message: format!/revision: 1, message: format!/' starter-app/src/lib.rs
generated=$(candidate)
jq -e --slurp '
  (map(.app | map_values({mode,id})) | .[0] == .[1]) and
  (.[0].app.greet.reply.schema != .[1].app.greet.reply.schema) and
  (.[0].app.canic_metrics == .[1].app.canic_metrics)
' "$baseline" "$generated" >/dev/null
# An installed-only export missing from native inspection must fail before baseline comparison.
cat >>starter-app/src/lib.rs <<'RS'

#[cfg(target_arch = "wasm32")]
#[canic::query]
fn wasm_only() -> u32 { 1 }
RS
if check >"$scratch/result" 2>&1; then
    echo "Expected Wasm export mismatch" >&2
    exit 1
fi
grep -F "disagree with Wasm exports" "$scratch/result"
