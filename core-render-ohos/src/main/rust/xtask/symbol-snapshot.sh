#!/usr/bin/env bash
# Usage: symbol-snapshot.sh <libkuikly.so> [--update]
set -euo pipefail

SO="${1:?usage: symbol-snapshot.sh <libkuikly.so> [--update]}"
UPDATE="${2:-}"
HERE="$(cd "$(dirname "$0")" && pwd)"
BASELINE="$HERE/baseline/libkuikly.so.symbols"

NM="${KUIKLY_LLVM_NM:-}"
if [[ -z "$NM" ]]; then
  for cand in "${OHOS_SDK_NATIVE:-/nonexistent}/llvm/bin/llvm-nm" \
              "${DEVECO_SDK_HOME:-/Applications/DevEco-Studio.app/Contents/sdk}/default/openharmony/native/llvm/bin/llvm-nm" \
              "$(command -v llvm-nm 2>/dev/null || true)"; do
    if [[ -x "$cand" ]]; then NM="$cand"; break; fi
  done
fi
[[ -x "$NM" ]] || { echo "llvm-nm not found; set KUIKLY_LLVM_NM" >&2; exit 2; }

CURRENT="$(mktemp)"
trap 'rm -f "$CURRENT"' EXIT
"$NM" -D --defined-only "$SO" | awk '{print $3}' \
  | grep -E '^(KR|com_tencent_kuikly_)' \
  | grep -v '^KRBridge_' \
  | sort -u > "$CURRENT"

# Bridge symbols are internal to libkuikly.so (C++ <-> Rust); report, don't gate.
BRIDGE="$("$NM" -D --defined-only "$SO" | awk '{print $3}' | grep '^KRBridge_' | sort -u | tr '\n' ' ')"
echo "bridge symbols: ${BRIDGE:-<none>}"

if [[ "$UPDATE" == "--update" ]]; then
  mkdir -p "$(dirname "$BASELINE")"
  cp "$CURRENT" "$BASELINE"
  echo "baseline updated: $(wc -l < "$BASELINE" | tr -d ' ') symbols"
  exit 0
fi

if [[ ! -f "$BASELINE" ]]; then
  echo "baseline missing: $BASELINE (run with --update on a known-good build)" >&2
  exit 2
fi

# No `diff -u`: the DevEco `toolchains/diff` on PATH (first in the HAP build
# environment) rejects `-u`. Compare with `cmp` and list the drift with `comm`.
if cmp -s "$BASELINE" "$CURRENT"; then
  echo "symbol snapshot OK: $(wc -l < "$CURRENT" | tr -d ' ') symbols"
else
  echo "symbol snapshot FAILED: exported ABI changed" >&2
  echo "- only in baseline (removed):" >&2
  comm -23 "$BASELINE" "$CURRENT" | sed 's/^/    /' >&2
  echo "+ only in $SO (added):" >&2
  comm -13 "$BASELINE" "$CURRENT" | sed 's/^/    /' >&2
  exit 1
fi
