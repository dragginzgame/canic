#!/usr/bin/env bash
# Keep version, manifest and lockfile edits in the shared release-group adapter.
set -euo pipefail
group=${RELEASE_GROUP:?select runtime or tools}
adapter=vendor/toko-tooling/scripts/ci/cargo-release-group.sh
case "$1" in
    roster)
        plan=$(bash "$adapter" plan "$group")
        # Private examples take the runtime version but never enter registry publication.
        cargo metadata --locked --no-deps --format-version 1 |
            jq -e --argjson plan "$plan" --args '
                [.packages[] | select(.publish != []) | .name] as $publishable |
                [$plan.members[] | select(. as $name | $publishable | index($name))] == $ARGS.positional
            ' "${@:2}" >/dev/null || { echo "Publication roster disagrees with the $group release group." >&2; exit 1; }
        ;;
    prepare)
        export RELEASE_PREVIOUS RELEASE_VERSION RELEASE_DATE
        RELEASE_PREVIOUS=$(bash "$adapter" version "$group")
        RELEASE_VERSION=${VERSION:?supply VERSION matching the pending group changelog}
        RELEASE_DATE=$(date -u +%F)
        export CARGO_RELEASE_METADATA_EDITOR CARGO_RELEASE_METADATA_MAX_BYTES=8388608
        CARGO_RELEASE_METADATA_EDITOR=$(bash vendor/toko-tooling/scripts/dev/install-rust-tools.sh \
            --consumer "$PWD" --package ic-build --version 0.84.1 --bin ic-build-release-metadata \
            --profile debug --features cli)
        bash "$adapter" prepare "$group"
        ;;
    tag)
        version=$(bash "$adapter" version "$group")
        tag="$group-v$version"
        [[ $(git rev-parse --verify "refs/tags/$tag^{commit}") == "$(git rev-parse HEAD)" ]] || {
            printf 'Publication requires tag %s on the release commit.\n' "$tag" >&2
            exit 1
        }
        ;;
    *) exit 2 ;;
esac
