#!/usr/bin/env bash
# Every OH_* symbol the remaining C++ uses must have a Rust declaration in
# kr-ffi (bindgen output or hand-written module), so a view/module port never
# blocks on a missing binding.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CPP="$ROOT/../cpp"
total=0; missing=0
while read -r s; do
  total=$((total+1))
  if ! grep -rqE " (fn|static|const|struct|union|type|enum) $s\b" "$ROOT/crates/kr-ffi/src"; then
    missing=$((missing+1)); echo "missing binding: $s"
  fi
done < <(grep -rohE '\bOH_[A-Za-z0-9_]+\b' "$CPP/libohos_render" | grep -E '^OH_[A-Za-z0-9_]{3,}$' | grep -vE '_$|^OH_ArkUI_$|OH_CURRENT_API_VERSION$|OH_DRAWING_SUCCESS$|OH_ArkUI_GetModuleInterface$|^OH_\*$|^OH_ArkUI_NodeEvent$|^OH_ArkUI_StyledString$|^OH_ArkUI_TextEditor$' | sort -u)
echo "OH_* used by C++: $total, missing in kr-ffi: $missing"
[[ $missing -eq 0 ]]
