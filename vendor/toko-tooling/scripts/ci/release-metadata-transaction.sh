#!/usr/bin/env bash
# Source-only preparation mechanics. Callers own rendering, validation, the
# selected relative file inventory and exclusive source/state namespace custody.

# Refuse aliasing through any selected path component, not only its final name.
release_metadata_regular() {
    local root="$1" path="$2" parent
    [[ -n "$path" && "$path" != /* ]] || return 1
    case "/$path/" in *'/../'*|*'/./'*|*'//'*) return 1 ;; esac
    case "$path" in *$'\n'*|*$'\r'*) return 1 ;; esac
    parent="$path"
    while :; do
        [[ ! -L "$root/$parent" ]] || return 1
        [[ "$parent" == */* ]] || break
        parent="${parent%/*}"
    done
    [[ -f "$root/$path" ]]
}

# shellcheck disable=SC2329 # Invoked by the transaction's EXIT trap.
release_metadata_rollback() {
    local status="$1" scratch="$2" path
    shift 2
    trap - EXIT INT TERM
    [[ "$status" != 0 ]] || status=1
    for path in "$@"; do
        if release_metadata_regular . "$path" &&
            release_metadata_regular "$scratch/original" "$path" &&
            cp -p -- "$scratch/original/$path" "./$path"; then
            continue
        fi
        printf 'Metadata restoration failed: %s\n' "$path" >&2
        status=1
    done
    printf 'Failed preparation; originals retained: %s\n' "$scratch" >&2
    exit "$status"
}

# Bash 3.2 unwinds function locals before EXIT on explicit failure. Bind
# recovery paths when arming the trap and read the exit status when it fires.
release_metadata_arm_rollback() {
    local paths
    printf -v paths ' %q' "$@"
    # shellcheck disable=SC2064 # The quoted path arguments must expand now.
    trap 'release_metadata_rollback "$?"'"$paths" EXIT
}

# Run in a subshell so traps never replace the adapter's traps. RENDER receives
# original and candidate roots; CHECK receives no arguments and reads the working
# payload. Both callbacks must propagate failures explicitly (or be executables).
# No Git, Cargo, staging, version selection or release-recovery dispatch occurs.
# Caught failures restore bytes/modes and retain originals/candidates. SIGKILL
# leaves the printed evidence for the caller's existing reconciliation workflow.
release_metadata_prepare() (
    set -euo pipefail
    [[ $# -ge 4 ]] || exit 2
    local template="$1" render="$2" check="$3" file other scratch
    shift 3
    local selected=()
    for file in "$@"; do
        release_metadata_regular . "$file" || exit 1
        for other in ${selected[@]+"${selected[@]}"}; do
            [[ "$file" != "$other" ]] || exit 1
        done
        selected+=("$file")
    done
    scratch="$(mktemp -d "$template")" || exit $?
    printf 'Release preparation originals retained: %s\n' "$scratch" >&2
    release_metadata_arm_rollback "$scratch"
    trap 'exit 130' INT
    trap 'exit 143' TERM
    mkdir "$scratch/original" "$scratch/candidate" || exit $?
    for file in "${selected[@]}"; do
        if [[ "$file" == */* ]]; then
            mkdir -p -- "$scratch/original/${file%/*}" "$scratch/candidate/${file%/*}" || exit $?
        fi
        cp -p -- "./$file" "$scratch/original/$file" || exit $?
        cmp -- "./$file" "$scratch/original/$file" || exit $?
    done
    "$render" "$scratch/original" "$scratch/candidate" || exit $?
    for file in "${selected[@]}"; do
        release_metadata_regular "$scratch/candidate" "$file" || exit 1
        release_metadata_regular . "$file" || exit 1
        cmp -- "./$file" "$scratch/original/$file" || exit $?
    done
    release_metadata_arm_rollback "$scratch" "$@"
    for file in "${selected[@]}"; do
        cp -- "$scratch/candidate/$file" "./$file" || exit $?
    done
    "$check" || exit $?
    # Validation is read-only: a successful callback cannot silently alter the
    # rendered payload that it has just qualified.
    for file in "${selected[@]}"; do
        release_metadata_regular . "$file" || exit 1
        cmp -- "$scratch/candidate/$file" "./$file" || exit $?
    done
    trap - EXIT INT TERM
    rm -rf -- "$scratch"
)
