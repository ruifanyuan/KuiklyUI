#!/usr/bin/env bash
# Usage: ohos-open-page.sh <pageName> [out-dir]
#
# Launches the demo on the emulator (127.0.0.1:5555), clears the pageName
# field, types <pageName>, taps the jump button and saves a screenshot plus
# the app's hilog to <out-dir> (default: logs/kuikly_ohos_page).
#
# Emulator coordination: only one user at a time. The lock is a directory
# (/tmp/kuikly_ohos_emulator.lock); a lock older than 10 minutes is stale.
set -euo pipefail

PAGE="${1:?usage: ohos-open-page.sh <pageName> [out-dir]}"
OUT="${2:-logs/kuikly_ohos_page}"
HDC="${KUIKLY_HDC:-/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/toolchains/hdc}"
TARGET="${KUIKLY_OHOS_TARGET:-127.0.0.1:5555}"
BUNDLE="com.tencent.kuiklyohosdemo"
FIELD_X=430; FIELD_Y=1040; JUMP_X=1120; JUMP_Y=1045

mkdir -p "$OUT"
LOCK=/tmp/kuikly_ohos_emulator.lock
LOCKED=0
[[ -e "$LOCK" && ! -d "$LOCK" ]] && unlink "$LOCK" 2>/dev/null || true
for _ in $(seq 1 60); do
  if mkdir "$LOCK" 2>/dev/null; then
    LOCKED=1
    break
  fi
  if [[ -n "$(find "$LOCK" -maxdepth 0 -mmin +10 2>/dev/null)" ]]; then
    rmdir "$LOCK" 2>/dev/null || true
    continue
  fi
  sleep 5
done
if [[ "$LOCKED" -ne 1 ]]; then
  echo "emulator busy: $LOCK is held by another session" >&2
  exit 3
fi
trap 'rmdir "$LOCK" 2>/dev/null || true' EXIT

hdc() { "$HDC" -t "$TARGET" "$@"; }

hdc shell aa force-stop "$BUNDLE" >/dev/null 2>&1 || true
hdc shell aa start -a EntryAbility -b "$BUNDLE" | tail -1
sleep 6

hdc shell uitest uiInput click "$FIELD_X" "$FIELD_Y" >/dev/null
sleep 1
# Clear whatever the IME restored: DEL is keyevent 2055.
hdc shell "for i in \$(seq 1 40); do uitest uiInput keyEvent 2055 >/dev/null 2>&1; done"
sleep 1
hdc shell uitest uiInput inputText "$FIELD_X" "$FIELD_Y" "$PAGE" >/dev/null
sleep 1
hdc shell uitest uiInput click "$JUMP_X" "$JUMP_Y" >/dev/null
sleep 4
hdc shell uitest uiInput click "$JUMP_X" "$JUMP_Y" >/dev/null || true
sleep 5

PID="$(hdc shell pidof "$BUNDLE" | tr -d '\r')"
echo "pid=$PID"
if [[ -n "$PID" ]]; then
  hdc shell "hilog -P $PID -x" > "$OUT/ohos.log" 2>&1
  echo "KRRender errors: $(grep 'KRRender' "$OUT/ohos.log" | grep -ci 'error\|fail' || true)"
fi
hdc shell "hilog -x" > "$OUT/hilog_full.log" 2>&1
echo "cppcrash lines: $(grep -ci 'cppcrash\|Uncaught Kotlin exception' "$OUT/hilog_full.log" || true)"
hdc shell snapshot_display -f /data/local/tmp/kr_page.jpeg >/dev/null 2>&1
hdc file recv /data/local/tmp/kr_page.jpeg "$OUT/screen.jpeg" >/dev/null 2>&1
echo "screenshot: $OUT/screen.jpeg"
