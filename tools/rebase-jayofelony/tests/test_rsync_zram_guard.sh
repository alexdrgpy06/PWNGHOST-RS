#!/bin/sh
# Verifies sync_dir refuses to mirror an empty source over a non-empty
# destination, which would destroy the only persistent copy of the data.
set -u

SCRIPT="$(dirname "$0")/../overlay/usr/local/bin/rsync-zram.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

SRC="$TMP/src"
DST="$TMP/dst"
mkdir -p "$SRC" "$DST"
echo "irreplaceable" > "$DST/potfile"

# shellcheck disable=SC1090
. "$SCRIPT" --source-only

fails=0

sync_dir "$SRC" "$DST" 2>/dev/null
if [ ! -f "$DST/potfile" ]; then
    echo "FAIL: empty source wiped a non-empty destination"
    fails=$((fails + 1))
else
    echo "ok: empty source did not wipe destination"
fi

echo "payload" > "$SRC/potfile"
sync_dir "$SRC" "$DST" 2>/dev/null
if [ "$(cat "$DST/potfile")" != "payload" ]; then
    echo "FAIL: non-empty source did not sync"
    fails=$((fails + 1))
else
    echo "ok: non-empty source synced"
fi

if [ ! -d "$TMP/missing" ]; then
    sync_dir "$TMP/missing" "$DST" 2>/dev/null
    if [ ! -f "$DST/potfile" ]; then
        echo "FAIL: missing source wiped destination"
        fails=$((fails + 1))
    else
        echo "ok: missing source did not wipe destination"
    fi
fi

[ "$fails" -eq 0 ] || exit 1
echo "all guard tests passed"
