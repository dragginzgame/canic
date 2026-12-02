#!/usr/bin/env bash
# Keep version, manifest and lockfile edits in the shared release-group adapter.
set -euo pipefail
group=${RELEASE_GROUP:?select runtime or tools}
adapter=vendor/toko-tooling/scripts/ci/cargo-release-group.sh
case "$group" in
    runtime|tools) groups=("$group") ;;
    'runtime tools')
        [[ "$1" != prepare ]] || { echo 'Prepare each group with its own VERSION.' >&2; exit 2; }
        groups=(runtime tools) ;;
    *) echo 'Select runtime, tools, or "runtime tools" for publication.' >&2; exit 2 ;;
esac
metadata_editor() {
    bash vendor/toko-tooling/scripts/dev/install-rust-tools.sh "$@" --consumer "$PWD" \
        --package ic-build --version 0.84.1 --bin ic-build-release-metadata --profile debug --features cli
}

case "$1" in
    roster)
        members=()
        for selected in "${groups[@]}"; do
            plan=$(bash "$adapter" plan "$selected")
            members+=("$(jq -ce '.members' <<< "$plan")")
        done
        roster=$(printf '%s\n' "${members[@]}" | jq -sc add)
        # Private examples take the runtime version but never enter registry publication.
        cargo metadata --locked --no-deps --format-version 1 |
            jq -e --argjson roster "$roster" --args '
                [.packages[] | select(.publish != []) | .name] as $publishable |
                [$roster[] | select(. as $name | $publishable | index($name))] == $ARGS.positional
            ' "${@:2}" >/dev/null || { echo "Publication roster disagrees with the $group release group." >&2; exit 1; }
        ;;
    project-tools)
        [[ "$group" == tools && $# == 3 ]] || exit 2
        export CARGO_RELEASE_METADATA_EDITOR CARGO_RELEASE_METADATA_MAX_BYTES=8388608
        CARGO_RELEASE_METADATA_EDITOR=$(metadata_editor --check)
        adapter="$PWD/$adapter"
        cd "$2"
        export RELEASE_VERSION="$3" RELEASE_DATE=2000-01-01 RELEASE_PREVIOUS
        RELEASE_PREVIOUS=$(bash "$adapter" version tools)
        bash "$adapter" prepare tools
        ;;
    prepare)
        export RELEASE_PREVIOUS RELEASE_VERSION RELEASE_DATE
        RELEASE_PREVIOUS=$(bash "$adapter" version "$group")
        RELEASE_VERSION=${VERSION:?supply VERSION matching the pending group changelog}
        RELEASE_DATE=$(date -u +%F)
        export CARGO_RELEASE_METADATA_EDITOR CARGO_RELEASE_METADATA_MAX_BYTES=8388608
        CARGO_RELEASE_METADATA_EDITOR=$(metadata_editor)
        bash "$adapter" prepare "$group"
        ;;
    tag)
        for selected in "${groups[@]}"; do
            version=$(bash "$adapter" version "$selected")
            tag="$selected-v$version"
            [[ $(git rev-parse --verify "refs/tags/$tag^{commit}") == "$(git rev-parse HEAD)" ]] || {
                printf 'Publication requires tag %s on the release commit.\n' "$tag" >&2
                exit 1
            }
        done
        ;;
    *) exit 2 ;;
esac
