#!/usr/bin/env bash
# Read Cargo's JSON build messages and require exactly one matching artifact path.
set -euo pipefail
kind=$1 target=$2 records=$3
jq -ers --arg kind "$kind" --arg target "$target" '
    [.[] | select(.reason == "compiler-artifact" and .target.name == $target)
     | if $kind == "wasm" then .filenames[] | select(endswith(".wasm"))
       elif $kind == "executable" then .executable | strings
       elif $kind == "test" then select(.target.kind == ["test"]) | .executable | strings
       else error("unknown artifact kind: " + $kind) end]
    | unique
    | if length == 1 then .[0]
      else error("expected one " + $kind + " for Cargo target " + $target + ", found " + (length | tostring)) end
' "$records"
