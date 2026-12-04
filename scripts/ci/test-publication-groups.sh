#!/usr/bin/env bash
# Exercise the publication Make path without contacting a simulator or registry.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
mkdir -p "$root/target"
fixture=$(mktemp -d "$root/target/publication-groups.XXXXXX")
cd "$fixture"
git init -q
mkdir -p scripts/ci scripts/dev ci bin target/server vendor/toko-tooling/scripts/ci
cp "$root"/{Makefile,Cargo.lock} .
mkdir qualification
cp "$root/qualification/Cargo.lock" qualification/
cp "$root"/scripts/ci/{release-group,publication-preflight}.sh scripts/ci/
cp "$root/scripts/ci/publication-gate.py" scripts/ci/
cp "$root/ci/cargo-release-groups.json" ci/
cp -R "$root/vendor/toko-tooling/make" vendor/toko-tooling/
cp -R "$root/vendor/toko-tooling/scripts/"* vendor/toko-tooling/scripts/
(cd "$root" && cargo metadata --locked --format-version 1 --no-deps) > metadata.json
# Record the selected groups at the supplier boundary. Admission and dispatch
# below use Canic's Makefile and the shared publication adapter.
cat > vendor/toko-tooling/scripts/ci/cargo-release-group.sh <<'STUB'
set -eu
case "$1" in
    plan) jq -ce --arg group "$2" '.groups[] | select(.name == $group)' ci/cargo-release-groups.json ;;
    version) echo 1.0.0 ;;
    *) exit 97 ;;
esac
STUB
# Simulator admission is a separate preflight test. Exercise the check-only call here.
cat > scripts/dev/prepare-server.sh <<'STUB'
set -eu
[[ $# == 1 && $1 == check && -x "$IC_TESTKIT_SERVER_DIRECTORY/pocket-ic" ]]
STUB
cat > bin/cargo <<'STUB'
#!/usr/bin/env bash
set -eu
case "$1" in
    -Vv) echo fixture-cargo ;;
    metadata) cat metadata.json ;;
    fetch|run) exit 0 ;;
    publish) printf '%s\n' "$@" > target/dispatch ;;
    *) exit 98 ;;
esac
STUB
cat > bin/stage <<'STUB'
#!/usr/bin/env bash
set -eu
[[ -f "$CARGO_PUBLISH_SELECTION_DIR/source" && ! -e "$CARGO_PUBLISH_ATTEMPT_DIR" ]]
printf '%s\n' "$CARGO_PUBLISH_ATTEMPT_DIR" > "target/$CARGO_PUBLISH_MODE-attempt"
printf '%s\n' "$@" >> target/stages
[[ -z "${FAIL_STAGE:-}" || " $* " != *" $FAIL_STAGE "* ]]
STUB
# The shared plan runner dispatches exact leaf targets through make.
export FIXTURE_MAKE
FIXTURE_MAKE=$(command -v make)
cat > bin/make <<'STUB'
#!/usr/bin/env bash
set -eu
if [[ " $* " == *" -- "* ]]; then exec "$PWD/bin/stage" "${@: -1}"; fi
exec "$FIXTURE_MAKE" "$@"
STUB
chmod +x bin/{cargo,stage,make}
mkdir -p .tools/ic/bin
cp /usr/bin/true .tools/ic/bin/icp
cp /usr/bin/true target/server/pocket-ic
printf 'target/\n' > .gitignore
git add .
git -c user.name=fixture -c user.email=fixture@localhost commit -qm fixture
git tag runtime-v1.0.0
export IC_TESTKIT_SERVER_DIRECTORY="$fixture/target/server" PATH="$fixture/bin:$PATH"
publish() {
    make --no-print-directory RELEASE_GROUP='runtime tools' MAKE="$fixture/bin/stage" "$@" publish
}
refuse() {
    if publish >target/refusal.log 2>&1; then echo 'expected publication refusal' >&2; exit 1; fi
    [[ ! -f target/dispatch ]]
}
refuse
grep -Fq 'Publication requires tag tools-v1.0.0' target/refusal.log
git tag tools-v1.0.0
git -c user.name=fixture -c user.email=fixture@localhost commit -qm next --allow-empty
git tag -f runtime-v1.0.0
refuse
grep -Fq 'Publication requires tag tools-v1.0.0' target/refusal.log
git tag -f tools-v1.0.0
FAIL_STAGE=lint refuse
grep -Fxq lint target/stages
: > target/stages
publish >target/success.log 2>&1
[[ $(grep -Fxc lint target/stages) == 1 && $(grep -Fxc publication-test target/stages) == 1 ]]
jq -r '.packages[] | select(.publish != []) | "\(.name)@\(.version)"' metadata.json | sort >target/expected
sed -n '/^--package$/{n;p;}' target/dispatch | sort >target/actual
diff -u target/expected target/actual
published=$(cat target/publish-attempt)
[[ $(head -n 1 "$published/intent") == publish && $(cat "$published/status") == 0 ]]
make --no-print-directory RELEASE_GROUP='runtime tools' MAKE="$fixture/bin/stage" publish-check >target/check.log 2>&1
checked=$(cat target/check-attempt)
[[ $checked != "$published" && $(head -n 1 "$checked/intent") == check && $(cat "$checked/status") == 0 ]]
grep -Fxq -- --dry-run target/dispatch
# A reconciled partial upload still qualifies the group and selects an exact version.
publish PACKAGE=canic-cli >target/remaining.log 2>&1
sed -n '/^--package$/{n;p;}' target/dispatch >target/remaining
[[ $(cat target/remaining) == "$(jq -r '.packages[] | select(.name == "canic-cli") | "\(.name)@\(.version)"' metadata.json)" ]]
printf 'Combined publication checked both tags, stopped on failure and dispatched the complete roster once.\n'

# Only a complete, same-host successful upload can back a standalone tools plan.
if [[ $(uname -sm) == 'Linux x86_64' && -s /etc/machine-id ]]; then
    mkdir -p crates/canic-cli/src/status
    echo '// presentation' > crates/canic-cli/src/status/store.rs
    git add crates
    git -c user.name=fixture -c user.email=fixture@localhost commit -qm display
    check_tools() {
        : >target/stages
        make --no-print-directory RELEASE_GROUP=tools MAKE="$fixture/bin/stage" publish-check >target/tools.log 2>&1
    }
    check_tools
    printf '%s\n' lint journey-test publication-test >target/narrow
    diff -u target/narrow target/stages
    if FAIL_STAGE=journey-test check_tools; then exit 1; fi
    if grep -Fxq publication-test target/stages; then exit 1; fi
    cp target/server/pocket-ic target/server/original
    printf 'changed simulator' >> target/server/pocket-ic
    check_tools
    grep -Fxq root-test target/stages
    mv target/server/original target/server/pocket-ic
    printf '1\n' > "$published/cargo-status"
    check_tools
    grep -Fxq root-test target/stages
    printf '0\n' > "$published/cargo-status"
    echo '# changed compiler inputs' >> Cargo.lock
    git add Cargo.lock
    git -c user.name=fixture -c user.email=fixture@localhost commit -qm dependency
    check_tools
    grep -Fxq root-test target/stages
fi
