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
RSYNC_ZRAM_SOURCE_ONLY=1 . "$SCRIPT"

fails=0

sync_dir "$SRC" "$DST" 2>/dev/null
if [ ! -f "$DST/potfile" ]; then
    echo "FAIL: empty source wiped a non-empty destination"
    fails=$((fails + 1))
else
    echo "ok: empty source did not wipe destination"
fi

# The happy path is the only assertion here that needs a working rsync, and
# rsync is absent on the Windows dev host (git-bash ships none). Skip it there
# rather than installing a stand-in: a fake rsync on PATH would shadow the real
# one for everything else on the machine, and a guard test that depends on a
# hand-rolled --delete implementation is testing the stand-in, not the guard.
# The two assertions that matter -- that sync_dir REFUSES in the destructive
# cases -- need no rsync at all and always run.
echo "payload" > "$SRC/potfile"
if command -v rsync >/dev/null 2>&1; then
    sync_dir "$SRC" "$DST" 2>/dev/null
    if [ "$(cat "$DST/potfile")" != "payload" ]; then
        echo "FAIL: non-empty source did not sync"
        fails=$((fails + 1))
    else
        echo "ok: non-empty source synced"
    fi
else
    # Still exercise the guard's decision, just not rsync's copying: sync_dir
    # must RETURN 0 here (it decided to proceed), even though rsync then no-ops.
    if sync_dir "$SRC" "$DST" 2>/dev/null; then
        echo "ok: non-empty source passed the guard (rsync absent, copy not verified)"
    else
        echo "FAIL: guard refused a legitimate non-empty source"
        fails=$((fails + 1))
    fi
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

# --- mountpoint-refusal branch ---------------------------------------------
# The subtlest guard: a stale, non-empty leftover directory from before a
# failed re-mount (source exists, is non-empty, but is not a mountpoint).
# `mountpoint` doesn't exist on the Windows git-bash dev host, so stub it via
# a directory prepended to PATH -- created and destroyed entirely inside
# $TMP (removed by the EXIT trap), never touching a system location such as
# /usr/local/bin. PATH is restored right after use.
STUBBIN="$TMP/stubbin"
mkdir -p "$STUBBIN"
cat > "$STUBBIN/mountpoint" <<'EOF'
#!/bin/sh
# Always report "not a mountpoint" so the refusal branch is exercised
# regardless of what the real filesystem thinks of $TMP.
exit 1
EOF
chmod +x "$STUBBIN/mountpoint"

SRC3="$TMP/src3"
DST3="$TMP/dst3"
mkdir -p "$SRC3" "$DST3"
echo "stale leftover" > "$SRC3/leftover"
echo "irreplaceable2" > "$DST3/potfile"

OLDPATH="$PATH"
PATH="$STUBBIN:$PATH"
export PATH
sync_dir "$SRC3" "$DST3" 2>/dev/null
rc=$?
PATH="$OLDPATH"
export PATH

if [ "$rc" -eq 0 ]; then
    echo "FAIL: non-empty, non-mountpoint source was not refused"
    fails=$((fails + 1))
elif [ ! -f "$DST3/potfile" ]; then
    echo "FAIL: non-mountpoint source wiped destination"
    fails=$((fails + 1))
else
    echo "ok: non-empty, non-mountpoint source refused"
fi

[ "$fails" -eq 0 ] || exit 1
echo "all guard tests passed"
