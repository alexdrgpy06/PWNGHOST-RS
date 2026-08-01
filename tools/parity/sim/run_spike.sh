#!/bin/bash
# Phase 0 feasibility spike -- THROWAWAY. Determines whether the tweaked
# pwnagotchi can run headless under qemu-arm against our mock bettercap and
# expose an observable surface (web /ui PNG + / state).
#
# Run INSIDE the existing rebase container (it already has qemu-arm-static +
# losetup + python3), privileged, with the repo mounted at /repo:
#
#   docker run --rm --privileged -v "I:\PWNGHOST-RS:/repo" \
#     pwnghost-rebase-jayofelony bash /repo/tools/parity/sim/run_spike.sh
#
# Everything it prints feeds tools/parity/sim/spike_notes.md. It does NOT fail
# the build on a negative result -- a NO-GO is a valid, informative outcome.
set -u

REPO="${REPO:-/repo}"
BASE_XZ="${BASE_XZ:-$REPO/tools/rebase-jayofelony/pwnagotchi-2.8.9-32bit.img.xz}"
PARITY="$REPO/tools/parity"
WORK="${WORK:-/tmp/spike}"   # override + mount to persist base.img across runs
ROOT_MNT="$WORK/root"
RAW="$WORK/base.img"
MOCK_PORT=8081
PWN_WEB=8080

say() { echo "=== $* ==="; }
mkdir -p "$WORK" "$ROOT_MNT"

cleanup() {
    say "cleanup"
    pkill -f mock_bettercap_full.py 2>/dev/null || true
    umount "$ROOT_MNT/proc" 2>/dev/null || true
    umount "$ROOT_MNT/sys"  2>/dev/null || true
    umount "$ROOT_MNT/dev"  2>/dev/null || true
    umount "$ROOT_MNT"       2>/dev/null || true
    [ -n "${ROOT_LOOP:-}" ] && losetup -d "$ROOT_LOOP" 2>/dev/null || true
}
trap cleanup EXIT
ROOT_LOOP=""

say "1. decompress base image"
[ -f "$BASE_XZ" ] || { echo "MISSING base image: $BASE_XZ"; exit 1; }
[ -f "$RAW" ] || xz -dc "$BASE_XZ" > "$RAW"
ls -la "$RAW"

say "2. find root partition offset/size (MBR partition 2)"
read -r ROOT_OFFSET ROOT_SIZE <<< "$(python3 - "$RAW" <<'PYEOF'
import struct, sys
with open(sys.argv[1], "rb") as f:
    mbr = f.read(512)
parts = []
for i in range(4):
    o = 446 + i * 16
    ptype = mbr[o + 4]
    lba = struct.unpack("<I", mbr[o + 8:o + 12])[0]
    secs = struct.unpack("<I", mbr[o + 12:o + 16])[0]
    if ptype and secs:
        parts.append((lba * 512, secs * 512))
# partition 2 = root (ext4); largest is a safe fallback
root = parts[1] if len(parts) > 1 else max(parts, key=lambda p: p[1])
print(root[0], root[1])
PYEOF
)"
echo "root offset=$ROOT_OFFSET size=$ROOT_SIZE"

say "3. loop-mount rootfs"
ROOT_LOOP="$(losetup -f)"
losetup -o "$ROOT_OFFSET" --sizelimit "$ROOT_SIZE" "$ROOT_LOOP" "$RAW"
mount "$ROOT_LOOP" "$ROOT_MNT"
mount -t proc  proc "$ROOT_MNT/proc" 2>/dev/null || true
mount -t sysfs sys  "$ROOT_MNT/sys"  2>/dev/null || true
mount -o bind /dev  "$ROOT_MNT/dev"  2>/dev/null || true
cp "$(command -v qemu-arm-static)" "$ROOT_MNT/usr/bin/" 2>/dev/null || true
echo "pwnagotchi entrypoints found:"
ls "$ROOT_MNT"/usr/local/bin/pwnagotchi* "$ROOT_MNT"/usr/bin/pwnagotchi* 2>/dev/null || echo "  (none in bin dirs)"
# The console script that actually starts the agent (jayofelony: pwnagotchi.cli:main).
PWN_BIN=""
for c in /usr/local/bin/pwnagotchi /usr/bin/pwnagotchi; do
    [ -f "$ROOT_MNT$c" ] && { PWN_BIN="$c"; break; }
done
echo "chosen console script: ${PWN_BIN:-<none>}"
[ -n "$PWN_BIN" ] && { echo "--- head of $PWN_BIN ---"; head -5 "$ROOT_MNT$PWN_BIN"; }
echo "pwnagotchi.cli importable under qemu?"
chroot "$ROOT_MNT" /usr/bin/qemu-arm-static /usr/bin/python3 -c "import pwnagotchi.cli; print('cli import OK')" 2>&1 | tail -3
echo "python in rootfs:"; chroot "$ROOT_MNT" /usr/bin/qemu-arm-static /usr/bin/python3 --version 2>&1 | head -1

say "4. configure pwnagotchi: bettercap -> mock, keep-pwnagotchi tweaks"
CFG="$ROOT_MNT/etc/pwnagotchi/config.toml"
mkdir -p "$(dirname "$CFG")"
# OVERWRITE, not append. pwnagotchi's loader merges defaults.toml (shipped,
# already defines [main]/[bettercap]/[ui.web]/etc, confirmed by reading
# pwnagotchi/pwnagotchi/defaults.toml in this repo's vendored checkout) with
# /etc/pwnagotchi/config.toml as the user-override layer. Appending dotted-key
# lines onto whatever the base image's OWN config.toml already contains
# collided with keys it already defines under the same [table] headers --
# confirmed on the first spike run: "Duplicate keys! (line 18 column 1 char
# 505)", which aborted config load before the agent ever started. A single
# self-contained file has no duplicates by construction.
if [ -f "$CFG" ]; then
    cp "$CFG" "$CFG.orig"
    echo "backed up original config to $CFG.orig"
fi
cat > "$CFG" <<TOML
# Phase 0 spike config -- overwritten, see run_spike.sh for why.
main.iface = "wlan0mon"

[bettercap]
hostname = "127.0.0.1"
port = $MOCK_PORT

[ui.web]
enabled = true
address = "0.0.0.0"
port = $PWN_WEB

[main.plugins.grid]
enabled = false

[main.plugins.auto_update]
enabled = false

[personality.ai]
enabled = false
TOML
echo "wrote self-contained spike config to $CFG"

say "5. start mock bettercap on :$MOCK_PORT (shared net ns with chroot)"
python3 "$PARITY/mock_bettercap_full.py" --port "$MOCK_PORT" >$WORK/mock.log 2>&1 &
sleep 2
curl -s "http://127.0.0.1:$MOCK_PORT/session" >/dev/null && echo "mock up" || echo "mock NOT reachable"

say "6. launch pwnagotchi headless under qemu (console script, then cli module)"
PWN_LOG="$WORK/pwn.log"
echo "launching via console script: ${PWN_BIN:-/usr/local/bin/pwnagotchi} --manual (unbuffered)"
( chroot "$ROOT_MNT" /usr/bin/qemu-arm-static /usr/bin/env PYTHONUNBUFFERED=1 \
    /usr/bin/python3 "${PWN_BIN:-/usr/local/bin/pwnagotchi}" --manual \
    >"$PWN_LOG" 2>&1 & ) || true
say "7. poll web surface (qemu is slow -- RSA keygen + init can take minutes)"
WEB_CODE="000"
for i in $(seq 1 60); do   # up to ~5 min (5s * 60)
    # curl -w prints "000" on connection-refused; do NOT add `|| echo` (it
    # concatenates to "000000" and false-triggers). Empty only if curl absent.
    WEB_CODE="$(curl -s -o /dev/null -w "%{http_code}" "http://127.0.0.1:$PWN_WEB/" 2>/dev/null)"
    [ -z "$WEB_CODE" ] && WEB_CODE="000"
    if [ "$WEB_CODE" != "000" ]; then
        echo "web / responded HTTP $WEB_CODE after ~$((i*5))s"
        break
    fi
    [ $((i % 6)) -eq 0 ] && echo "  ...still waiting (~$((i*5))s), pwnagotchi log $(wc -l < "$PWN_LOG" 2>/dev/null || echo 0) lines"
    sleep 5
done
echo "--- pwnagotchi log (last 40 lines) ---"
tail -40 "$PWN_LOG" 2>/dev/null || echo "  (no log)"
echo "--- surfaces ---"
echo -n "web / : $WEB_CODE"; echo
echo -n "web /ui: "; curl -s "http://127.0.0.1:$PWN_WEB/ui" -o $WORK/frame.png -w "%{http_code} %{size_download}B\n" 2>/dev/null || echo "no-response"
file $WORK/frame.png 2>/dev/null || true

say "DONE -- transcribe results into tools/parity/sim/spike_notes.md"
