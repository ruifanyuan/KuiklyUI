#!/usr/bin/env bash
# KRJSON.h must be byte-identical in the renderer and the K/N cinterop folder.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../../../.." && pwd)"
A="$ROOT/core-render-ohos/src/main/cpp/libohos_render/api/include/Kuikly/KRJSON.h"
B="$ROOT/core/src/ohosArm64Main/ohosInterop/include/KRJSON.h"

if cmp -s "$A" "$B" || grep -q '#include "api/include/Kuikly/KRJSON.h"' "$B"; then
  # Either a byte-identical copy or a redirect stub that includes the
  # canonical header (cinterop include root is libohos_render).
  echo "KRJSON.h copies identical"
else
  echo "KRJSON.h differs between render and K/N cinterop:" >&2
  diff -u "$B" "$A" || true
  exit 1
fi
