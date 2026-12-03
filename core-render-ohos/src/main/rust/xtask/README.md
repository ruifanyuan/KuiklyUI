# xtask

Migration gates for `libkuikly.so`. Run from this directory.

| Script | Gate | Fail means |
|---|---|---|
| `symbol-snapshot.sh <libkuikly.so> [--update]` | S1/S2/S3 exported symbols equal `baseline/libkuikly.so.symbols` | ABI drifted |
| `header-diff.sh` | `KRJSON.h` equals the K/N cinterop copy | K/N and render disagree on the KRJSON ABI |
| `check-rust-abi.sh` | Only `kr-ffi` / `kr-json` mention `KRJSON*` or `Box.h` | Someone bypassed the KRJSON C ABI |

`baseline/libkuikly.so.symbols` was taken from the last pure-C++ build
(`llvm-nm -D --defined-only`), 2026-12-02. Regenerate only with `--update`
and only together with an intentional ABI change.
