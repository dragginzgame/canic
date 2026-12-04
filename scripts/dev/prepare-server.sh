#!/usr/bin/env bash
# Explicit setup uses the locked supplier CLI. Check mode is entirely offline.
set -euo pipefail
umask 077
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)
directory=${IC_TESTKIT_SERVER_DIRECTORY:-$root/target/qualification/server/prepared}
tool=(bash "$root/vendor/toko-tooling/scripts/dev/install-rust-tools.sh" --consumer "$root"
    --package ic-testkit --lockfile "$root/qualification/Cargo.lock" --bin ic-testkit-server --profile release --features cli)
case "${1:-setup}" in
    check) launcher=$("${tool[@]}" --check); exec "$launcher" check "$directory" ;;
    setup) launcher=$("${tool[@]}") ;;
    *) echo 'usage: prepare-server.sh [setup|check]' >&2; exit 2 ;;
esac
if [[ -e "$directory/pocket-ic" || -L "$directory/pocket-ic" ]]; then
    exec "$launcher" check "$directory"
fi
mkdir -p "$root/target/qualification" "$(dirname -- "$directory")"
attempt=$(mktemp -d "$root/target/qualification/setup.XXXXXXXX")
exec "$launcher" setup "$directory" "$attempt/evidence" "$(command -v curl)" "$(command -v gzip)"
