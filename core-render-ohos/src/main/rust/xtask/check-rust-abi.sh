#!/usr/bin/env bash
# Only kr-ffi may declare KRJSON* symbols and only kr-json may call them.
# No Rust code may include or depend on the C++ Box.h internals.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STATUS=0

while IFS= read -r f; do
  case "$f" in
    */kr-ffi/src/json.rs|*/kr-json/src/lib.rs|*/kr-json/host/*) continue ;;
  esac
  echo "forbidden KRJSON reference outside kr-ffi/kr-json: $f" >&2
  STATUS=1
done < <(grep -rlE 'KRJSON(Retain|Release|Parse|Dump|New|Get|Array|Object|Equals|String)' "$ROOT/crates" || true)

if grep -rn 'Box\.h' "$ROOT/crates" --include='*.rs' --include='*.toml' --include='*.cpp' | grep -v 'kr-json/build.rs' | grep -v '^.*//' ; then
  echo "Rust must not touch json/Box.h" >&2
  STATUS=1
fi

[[ $STATUS -eq 0 ]] && echo "rust ABI rules OK"
exit $STATUS
