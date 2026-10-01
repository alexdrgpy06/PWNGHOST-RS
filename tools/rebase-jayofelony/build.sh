#!/bin/bash -e
# build.sh - Rebase PWNGHOST-RS onto a jayofelony/pwnagotchi release image
# (see the BASE_VERSION case statement below for supported versions and
# why each is a candidate), instead of building the OS from scratch via
# pi-gen.
#
# Why: this project's own from-scratch pi-gen build has spent real
# engineering effort this session getting USB gadget networking right; a
# real, actively-maintained pwnagotchi image already has that solved
# along with real nexmon monitor-mode/injection support for both
# BCM43430 (Pi Zero W) and BCM43436B0 (Pi Zero 2W) -- confirmed directly
# by decompressing and inspecting the actual kernel module, not inferred
# from a package name (see tools/rebase-jayofelony/README.md for the
# full findings, including which base versions actually boot on real
# hardware -- that's still being narrowed down as of this revision).
# Rather than re-deriving that hardware-enablement layer, this script
# keeps it untouched and strips out everything specific to the Python
# pwnagotchi/bettercap/pwngrid stack, replacing it with our own compiled
# pwnghost-rs binary and systemd units.
#
# This does NOT replace or modify the existing pi-gen build in any way --
# it produces a separate, alternate image so both can be compared.
#
# Usage: BOARD=pi-zero-w BASE_VERSION=2.8.9 ./build.sh
#   BOARD: pi-zero-w or pi-zero-2w
#   BASE_VERSION: 2.8.9 (default), 2.9.5.3, or bullseye64 (64-bit, pi-zero-2w only)
# Requires: an already cross-compiled artifacts/ dir from this directory's
#   Dockerfile.crosscompile (NOT the repo-root Dockerfile.builder -- see
#   README.md's glibc-baseline note), holding
#   {pwnghost-rs,wlan_keepalive} under each of:
#     artifacts/arm-unknown-linux-gnueabihf/    (pi-zero-w)
#     artifacts/armv7-unknown-linux-gnueabihf/  (pi-zero-2w, 32-bit)
#     artifacts/aarch64-unknown-linux-gnu/      (pi-zero-2w, BASE_VERSION=bullseye64)
#   `make artifacts-rebase` from the repo root builds and extracts all three.
# Must run inside the Docker image built from this directory's Dockerfile
# (privileged, for loop-mount + chroot).

set -euo pipefail

# Bullseye only -- 2.9.5.3 (Bookworm) has confirmed real-hardware boot
# problems on both boards (kernel panic on Pi Zero 2W, blank-HDMI hang on
# Pi Zero W, see the BASE_VERSION case statement below) and is never the
# right default despite being what jayofelony's own repo currently tags
# "latest". 2.8.9 (32-bit bullseye) is the confirmed-working base for
# both boards; bullseye64/2.6.4 is the opt-in 64-bit variant for
# pi-zero-2w only, never picked by default.
BASE_VERSION="${BASE_VERSION:-2.8.9}"

# 64-bit bases (currently just bullseye64) are only viable on Pi Zero 2W
# hardware -- Pi Zero W's BCM2835/ARM1176JZF-S is ARMv6, 32-bit only, and
# physically cannot boot an aarch64 kernel at all. Checked here, early,
# so a bad BOARD/BASE_VERSION combination fails fast instead of partway
# through a multi-minute image download.
case "$BASE_VERSION" in
    bullseye64) IS_64BIT=1 ;;
    *) IS_64BIT=0 ;;
esac

# Docker containers typically only pre-populate a handful of /dev/loopN
# device nodes -- `losetup -f` happily reports the next free NAME (e.g.
# /dev/loop9) even when that node doesn't actually exist yet, and the
# subsequent attach fails with "No such file or directory" (confirmed by
# a real first run of this script). This needs two loop devices at once
# (boot + root), so make sure enough nodes exist up front rather than
# assuming the container's defaults are enough.
for i in $(seq 0 15); do
    [ -e "/dev/loop$i" ] || mknod -m 660 "/dev/loop$i" b 7 "$i"
done

# binfmt_misc is a kernel-global facility: registering qemu-arm at Docker
# *build* time (this image's Dockerfile installs qemu-user-static via
# apt) does not persist into a later, separate `docker run` -- each run
# gets a fresh mount namespace, and the registration from the build-time
# container is long gone. Confirmed the hard way on a real first run:
# the strip/splice chroot steps got most of the way through, then failed
# with "qemu-arm: Could not open '/lib/ld-linux-armhf.so.3'" the moment a
# later chroot command executed an armhf binary. Re-register at runtime,
# every run, rather than assuming the image already has it.
mount -t binfmt_misc binfmt_misc /proc/sys/fs/binfmt_misc 2>/dev/null || true
update-binfmt --remove qemu-arm 2>/dev/null || true
update-binfmt --enable qemu-arm 2>/dev/null || true
# Same story for aarch64, only actually needed for a bullseye64 build --
# harmless no-op registration otherwise.
update-binfmt --remove qemu-aarch64 2>/dev/null || true
update-binfmt --enable qemu-aarch64 2>/dev/null || true

# `update-binfmt` isn't guaranteed to exist (confirmed on real hardware:
# missing entirely in one run despite having worked in a prior run of
# the exact same image -- Docker Desktop's own WSL2 VM can already have
# ARM emulation registered under a *different* name, e.g. `arm` instead
# of `qemu-arm`, via its own bundled binfmt provisioning, which survives
# VM restarts independently of anything this script does). Accept
# whichever handler is actually present rather than hardcoding one name.
BOARD="${BOARD:?Set BOARD=pi-zero-w or BOARD=pi-zero-2w}"
if [ "$IS_64BIT" = "1" ] && [ "$BOARD" != "pi-zero-2w" ]; then
    echo "build.sh: BASE_VERSION='$BASE_VERSION' is a 64-bit base, only supported on BOARD=pi-zero-2w (got BOARD='$BOARD')" >&2
    exit 1
fi
case "$BOARD" in
    pi-zero-w)  RUST_TARGET="arm-unknown-linux-gnueabihf" ;;
    pi-zero-2w)
        if [ "$IS_64BIT" = "1" ]; then
            RUST_TARGET="aarch64-unknown-linux-gnu"
        else
            RUST_TARGET="armv7-unknown-linux-gnueabihf"
        fi
        ;;
    *) echo "build.sh: unknown BOARD='$BOARD' (expected pi-zero-w or pi-zero-2w)" >&2; exit 1 ;;
esac

# KEEP_PWNAGOTCHI=1 builds an *alternate* image variant: the stock jayofelony
# Python pwnagotchi stack is left fully intact (NOT stripped, and pwnghost-rs is
# NOT installed), and only our generic, non-conflicting board/SD-card hardening
# is layered on top. Default (unset/0) is the normal rebase build that replaces
# pwnagotchi with pwnghost-rs. Every pwnghost-rs-specific step below is guarded
# on this so the default path stays byte-identical.
KEEP_PWNAGOTCHI="${KEEP_PWNAGOTCHI:-0}"
if [ "$KEEP_PWNAGOTCHI" = "1" ]; then
    echo "build.sh: KEEP_PWNAGOTCHI=1 -- keeping stock Python pwnagotchi, adding hardening only"
fi

# Candidate binfmt handler names differ by target architecture -- an
# aarch64 chroot needs qemu-aarch64 registered, not qemu-arm, and vice
# versa. Same "Docker Desktop's WSL2 VM may already have this registered
# under a short name" caveat as before applies to both families.
if [ "$IS_64BIT" = "1" ]; then
    BINFMT_CANDIDATES="qemu-aarch64 aarch64"
    BINFMT_INTERPRETER_DEFAULT="/usr/bin/qemu-aarch64-static"
else
    BINFMT_CANDIDATES="qemu-arm arm"
    BINFMT_INTERPRETER_DEFAULT="/usr/bin/qemu-arm-static"
fi

BINFMT_HANDLER=""
for candidate in $BINFMT_CANDIDATES; do
    if [ -e "/proc/sys/fs/binfmt_misc/$candidate" ]; then
        BINFMT_HANDLER="$candidate"
        break
    fi
done
if [ -z "$BINFMT_HANDLER" ]; then
    echo "build.sh: no binfmt_misc handler registered for this target (checked: $BINFMT_CANDIDATES) -- chroot commands will not run" >&2
    exit 1
fi
echo "build.sh: using binfmt handler '$BINFMT_HANDLER'"

# The registered handler's own `interpreter` path is whatever *that*
# registration says (Docker Desktop's own `arm`/`aarch64` handlers point
# at `/usr/bin/qemu-arm`/`/usr/bin/qemu-aarch64`, not the `-static`
# filenames this image's Dockerfile installs). Whatever it is, that exact
# path has to exist inside the chroot too, since the kernel resolves it
# relative to the executing process's own root, not this container's.
# Read it dynamically instead of assuming a name.
BINFMT_INTERPRETER="$(awk '/^interpreter /{print $2}' "/proc/sys/fs/binfmt_misc/$BINFMT_HANDLER")"
if [ -z "$BINFMT_INTERPRETER" ]; then
    BINFMT_INTERPRETER="$BINFMT_INTERPRETER_DEFAULT"
fi

WORK_DIR="${WORK_DIR:-/work}"
ARTIFACTS_DIR="${ARTIFACTS_DIR:-$WORK_DIR/artifacts}"
OVERLAY_DIR="${OVERLAY_DIR:-$WORK_DIR/overlay}"
# Files installed onto the FAT boot partition (readable/editable from Windows
# by just putting the SD card in a PC), as opposed to OVERLAY_DIR which is the
# rootfs overlay.
BOOTFILES_DIR="${BOOTFILES_DIR:-$WORK_DIR/bootfiles}"

# Fail fast if the artifacts for THIS target were never built.
#
# Step 6 below is the first thing that touches them, and by then this script
# has already downloaded (up to ~1GB), decompressed, loop-mounted and
# chrooted the base image -- several minutes of work thrown away for a
# missing file that is knowable right now. This bites hardest on the
# aarch64/bullseye64 path: an artifacts/ dir extracted before aarch64 was a
# supported target contains only the two armhf triples, and every earlier
# step succeeds identically for both, so the failure surfaces late and looks
# unrelated to the real cause. Skipped for KEEP_PWNAGOTCHI=1, which never
# installs our binaries at all.
if [ "${KEEP_PWNAGOTCHI:-0}" != "1" ]; then
    for required in pwnghost-rs wlan_keepalive; do
        if [ ! -f "$ARTIFACTS_DIR/$RUST_TARGET/$required" ]; then
            echo "build.sh: missing $ARTIFACTS_DIR/$RUST_TARGET/$required" >&2
            echo "build.sh: BOARD='$BOARD' BASE_VERSION='$BASE_VERSION' needs the '$RUST_TARGET' artifacts." >&2
            echo "build.sh: build them first with 'make artifacts-rebase' from the repo root (see README.md)." >&2
            exit 1
        fi
    done
fi

# RAW_IMG/BOOT_MNT/ROOT_MNT below are fixed paths under WORK_DIR, not
# scoped per board/run -- two `build.sh` invocations against the same
# WORK_DIR (e.g. a manual run and an unrelated automated/agent-driven one
# kicked off around the same time) will silently race on the same
# base.img and mount points, and on `losetup -f` picking loop devices
# from the same shared host kernel table under --privileged. One run's
# EXIT cleanup trap unmounting things out from under the other's rsync
# mid-copy reproduces exactly the "overlay files silently missing after
# rsync" failure this was debugged from -- confirmed as the likely cause,
# not reproduced with a byte-for-byte-identical single run once nothing
# else was touching WORK_DIR. Fail fast and loud instead of racing.
LOCK_FILE="$WORK_DIR/.build.lock"
exec 9>"$LOCK_FILE"
if ! flock -n 9; then
    echo "build.sh: another build is already running against WORK_DIR=$WORK_DIR (lock: $LOCK_FILE) -- refusing to race it. Wait for it to finish, or use a separate WORK_DIR." >&2
    exit 1
fi

# Which jayofelony release to rebase onto. Real hardware testing across
# several candidates so far (all confirmed to have genuine nexmon --
# decompressed and grepped the *active* brcmfmac.ko directly, not
# inferred from a package name, since that's the one check that's
# actually proven reliable across versions):
#   - v2.9.5.4 (Trixie, the original base): hangs black-screen/no-LED on
#     Pi Zero W, and kernel panics on Pi Zero 2W were also seen on the
#     v2.9.5.3-rebased image, so this whole 2.9.x lineage's real-hardware
#     compatibility on these two boards is still unresolved, not just a
#     v2.9.5.4-vs-Trixie problem as first assumed.
#   - v2.9.5.3 (Bookworm): built and shipped as rebased-v2, but the user
#     saw a kernel panic on Pi Zero 2W and a stuck/blank-HDMI hang after
#     the first-boot user/pass prompt on Pi Zero W -- not yet confirmed
#     whether that's this base image itself or something in this script's
#     modifications; still an open question.
#   - v2.8.9 (bullseye): the user's own direct prior experience is that
#     this one actually boots and runs on this exact hardware. Different
#     install layout from the two above -- pwnagotchi is a system-wide
#     pip install (/usr/local/lib/python3.9/dist-packages/pwnagotchi),
#     not an isolated venv, and there's no Go/Rust toolchain to strip at
#     all (confirmed absent, not just untested).
#   - bullseye64 (v2.6.4, from the separate jayofelony/pwnagotchi-bullseye
#     repo, NOT jayofelony/pwnagotchi -- that repo's own v2.8.9 also has a
#     "-64bit" asset but it's built on Bookworm despite the version number
#     matching the 32-bit bullseye one, confirmed by mounting it directly:
#     /etc/os-release there is bookworm, not bullseye, so it doesn't
#     avoid whatever's causing the v2.9.5.3/Bookworm boot problems above.
#     v2.6.4 is the *last* pwnagotchi-bullseye release with a real arm64
#     asset -- v2.8.4, that repo's actual latest, dropped back to armhf-
#     only. Pi Zero 2W-only: Pi Zero W's ARMv6 SoC cannot run an aarch64
#     kernel at all, checked earlier via the IS_64BIT/BOARD guard. Directly
#     confirmed by mounting the real image (read-only loop mount, same
#     method as every other version note here): genuine Debian 11
#     bullseye, kernel 6.1.21-v8+, brcmfmac.ko has real nexmon patches
#     (grepped nexmon_nl_ioctl_handler / brcmf_cfg80211_nexmon_set_channel
#     / nexmon/patches/driver/brcmfmac_6.1.y-nexmon/*.c paths out of the
#     active module directly, not inferred), pwnagotchi is the same
#     system-wide pip install layout as v2.8.9 above (not a venv), same
#     three systemd units (bettercap/pwnagotchi/pwngrid-peer), and
#     cmdline.txt/config.txt already carry dwc2/g_ether same as the
#     others. Real-hardware boot validation on Pi Zero 2W is still
#     pending -- this is a currently-untested candidate being added
#     because the user's own separate hands-on testing indicates a
#     bullseye64 image boots reliably where 2.9.5.3/Bookworm didn't, not
#     because this pipeline has proven it end to end yet.
case "$BASE_VERSION" in
    2.9.5.3)
        IMG_XZ="$WORK_DIR/pwnagotchi-2.9.5.3-32bit.img.xz"
        IMG_URL="https://github.com/jayofelony/pwnagotchi/releases/download/v2.9.5.3/pwnagotchi-2.9.5.3-32bit.img.xz"
        IMG_SHA256="e2f691a4b974afeffe05071b42a0c14e54b127aa491a9d54de9820f6bd2df69b"
        ;;
    2.8.9)
        IMG_XZ="$WORK_DIR/pwnagotchi-2.8.9-32bit.img.xz"
        IMG_URL="https://github.com/jayofelony/pwnagotchi/releases/download/v2.8.9/pwnagotchi-2.8.9-32bit.img.xz"
        IMG_SHA256="030c7d759cd130ef00bd6e8e741461b9aaea1f013c1a6be9eb2e87062066aa0f"
        ;;
    bullseye64)
        IMG_XZ="$WORK_DIR/pwnagotchi-rpi-bullseye-2.6.4-arm64.img.xz"
        IMG_URL="https://github.com/jayofelony/pwnagotchi-bullseye/releases/download/v2.6.4/pwnagotchi-rpi-bullseye-2.6.4-arm64.img.xz"
        IMG_SHA256="ba21a1ee196f5bb8171a0932329e7fab478ffd7fb19f84412e6df96670f90299"
        ;;
    *)
        echo "build.sh: unknown BASE_VERSION='$BASE_VERSION' (expected 2.9.5.3, 2.8.9, or bullseye64)" >&2
        exit 1
        ;;
esac

RAW_IMG="$WORK_DIR/base.img"
BOOT_MNT="$WORK_DIR/mnt-boot"
ROOT_MNT="$WORK_DIR/mnt-root"
# BASE_VERSION is part of the output name -- without it, building
# BASE_VERSION=2.8.9 for a board silently overwrote a previous
# BASE_VERSION=2.9.5.3 build for the same board (confirmed the hard way:
# lost track of which build was actually being tested on real hardware).
if [ "$KEEP_PWNAGOTCHI" = "1" ]; then
    # Distinct name so the keep-pwnagotchi variant never clobbers the Rust image.
    OUT_IMG="$WORK_DIR/pwnagotchi-hardened-${BOARD}-${BASE_VERSION}.img"
    OUT_XZ="$WORK_DIR/pwnagotchi-hardened-${BOARD}-${BASE_VERSION}.img.xz"
else
    OUT_IMG="$WORK_DIR/pwnghost-rs-rebased-${BOARD}-${BASE_VERSION}.img"
    OUT_XZ="$WORK_DIR/pwnghost-rs-rebased-${BOARD}-${BASE_VERSION}.img.xz"
fi

log() { echo -e "\e[32m=== $* ===\e[0m"; }

# --- 1. Download + verify -------------------------------------------------
if [ ! -f "$IMG_XZ" ]; then
    log "Downloading base image"
    curl -L -o "$IMG_XZ" "$IMG_URL"
fi
log "Verifying checksum"
echo "${IMG_SHA256}  ${IMG_XZ}" | sha256sum -c -

log "Decompressing"
rm -f "$RAW_IMG"
xz -dk -c "$IMG_XZ" > "$RAW_IMG"

# --- 2. Parse MBR, extract partition offsets ------------------------------
log "Parsing partition table"
read -r BOOT_OFFSET BOOT_SIZE ROOT_OFFSET ROOT_SIZE <<< "$(python3 - "$RAW_IMG" <<'PYEOF'
import struct, sys
path = sys.argv[1]
with open(path, 'rb') as f:
    mbr = f.read(512)
parts = []
for i in range(4):
    e = mbr[446 + i*16 : 446 + (i+1)*16]
    ptype = e[4]
    if ptype == 0:
        continue
    lba = struct.unpack('<I', e[8:12])[0]
    sectors = struct.unpack('<I', e[12:16])[0]
    parts.append((ptype, lba * 512, sectors * 512))
# boot = FAT partition (type 0x0c/0x0b/0x06), root = Linux (type 0x83)
boot = next(p for p in parts if p[0] in (0x0c, 0x0b, 0x06))
root = next(p for p in parts if p[0] == 0x83)
print(boot[1], boot[2], root[1], root[2])
PYEOF
)"
log "boot: offset=$BOOT_OFFSET size=$BOOT_SIZE / root: offset=$ROOT_OFFSET size=$ROOT_SIZE"

# --- 3. Loop-mount both partitions, writable ------------------------------
# The cleanup trap is registered BEFORE any loop/mount operation begins
# (not after, as an earlier revision had it) so a failure partway through
# this setup -- confirmed to happen for real: losetup failing on the
# second device if the container didn't have enough /dev/loopN nodes --
# still tears down whatever had already been attached, rather than
# leaking a mounted loop device out of a script that already exited.
BOOT_LOOP=""
ROOT_LOOP=""
cleanup() {
    set +e
    umount "$ROOT_MNT/proc" 2>/dev/null
    umount "$ROOT_MNT/sys" 2>/dev/null
    umount "$ROOT_MNT/dev" 2>/dev/null
    umount "$BOOT_MNT" 2>/dev/null
    umount "$ROOT_MNT" 2>/dev/null
    [ -n "$BOOT_LOOP" ] && losetup -d "$BOOT_LOOP" 2>/dev/null
    [ -n "$ROOT_LOOP" ] && losetup -d "$ROOT_LOOP" 2>/dev/null
}
trap cleanup EXIT

mkdir -p "$BOOT_MNT" "$ROOT_MNT"
BOOT_LOOP="$(losetup -f)"
losetup -o "$BOOT_OFFSET" --sizelimit "$BOOT_SIZE" "$BOOT_LOOP" "$RAW_IMG"
ROOT_LOOP="$(losetup -f)"
losetup -o "$ROOT_OFFSET" --sizelimit "$ROOT_SIZE" "$ROOT_LOOP" "$RAW_IMG"
mount "$BOOT_LOOP" "$BOOT_MNT"
mount "$ROOT_LOOP" "$ROOT_MNT"

# --- 4. Set up chroot (qemu-{arm,aarch64}-static, depending on target) ----
log "Setting up chroot"
QEMU_STATIC_BIN="/usr/bin/qemu-arm-static"
[ "$IS_64BIT" = "1" ] && QEMU_STATIC_BIN="/usr/bin/qemu-aarch64-static"
cp "$QEMU_STATIC_BIN" "$ROOT_MNT$QEMU_STATIC_BIN"
# Also place it at whatever path the active binfmt registration's own
# `interpreter` field points to, if that's a different filename (see the
# binfmt handler detection above) -- the kernel resolves that path
# relative to the chroot's own root, so it has to exist there under
# that exact name too, not just as the plain `qemu-*-static` name.
if [ "$BINFMT_INTERPRETER" != "$QEMU_STATIC_BIN" ]; then
    mkdir -p "$ROOT_MNT$(dirname "$BINFMT_INTERPRETER")"
    cp "$QEMU_STATIC_BIN" "$ROOT_MNT$BINFMT_INTERPRETER"
fi
mount --bind /proc "$ROOT_MNT/proc"
mount --bind /sys "$ROOT_MNT/sys"
mount --bind /dev "$ROOT_MNT/dev"

# --- 5. Strip Python pwnagotchi/pwngrid stack + toolchains ----------------
# Every path here was confirmed by directly inspecting a mounted copy of
# the specific release(s) targeted (see README.md) -- nothing here is
# guessed from install scripts alone, since paths have genuinely differed
# between releases (the pwnagotchi venv location differs from what
# v2.9.5.x's own install script source suggests; v2.8.9 doesn't use a
# venv at all -- see BASE_VERSION comment above). `rm -rf` on a path that
# doesn't exist on a given base version is a silent no-op, so this list
# is deliberately a superset covering every version this script supports
# rather than branching per-version.
#
# Phase 1 of the rework switched this project's capture backend from
# AngryOxide to bettercap (AngryOxide cannot capture at all on this
# hardware's FullMAC/nexmon chip -- see crates/bettercap's doc comment),
# so unlike earlier revisions of this script, bettercap's real binary
# (`/usr/local/bin/bettercap`) is now KEPT -- pwnghost-rs drives it
# directly over its REST API, the same architecture real pwnagotchi uses.
# Only the original jayofelony systemd unit is removed here; our own
# replacement (`overlay/etc/systemd/system/bettercap.service`, pointed at
# our own api.rest credentials) is installed by the overlay-copy step
# below. pwngrid (mesh) is a separate, not-yet-decided workstream (see
# REWORK_PLAN.md) and stays removed.
if [ "$KEEP_PWNAGOTCHI" = "1" ]; then
    log "Keeping stock pwnagotchi/pwngrid stack (skipping strip)"
else
log "Stripping Python pwnagotchi/pwngrid stack (keeping bettercap's binary)"
chroot "$ROOT_MNT" /bin/bash -euo pipefail -c '
systemctl disable pwnagotchi.service 2>/dev/null || true
rm -f /etc/systemd/system/pwnagotchi.service \
      /etc/systemd/system/bettercap.service
rm -f /usr/bin/pwnagotchi /usr/bin/pwnagotchi-launcher /usr/local/bin/pwnagotchi
# pwngrid (the Go mesh peer daemon) is deliberately KEPT: it is what makes
# peers work at all. The Rust MeshManager encodes and decodes mesh
# information elements correctly but nothing ever feeds it real data, so
# with pwngrid deleted the peer count was structurally pinned at zero and no
# amount of UI work could change that. jayofelony ships a working
# pwngrid-peer.service and a prebuilt /usr/local/bin/pwngrid, so the cheapest
# correct answer is to stop removing them and re-enable the unit below,
# rather than author a replacement. Its keys live in /etc/pwnagotchi, which
# this strip leaves in place.
rm -rf /home/pi/.pwn /home/pi/bettercap /home/pi/pwngrid
rm -f /home/pi/firmware-nexmon_0.2_all.deb.1 /home/pi/firmware-nexmon_0.2_all.deb.2
rm -rf /usr/local/go
rm -rf /root/.cargo /root/.rustup
# v2.8.9-style system-wide pip install (no isolated venv) -- remove the
# package and its metadata directly rather than a venv rm -rf.
rm -rf /usr/local/lib/python3.9/dist-packages/pwnagotchi \
       /usr/local/lib/python3.9/dist-packages/pwnagotchi-*.dist-info
apt-get purge -y golang-go golang-1.2* build-essential 2>/dev/null || true
apt-get autoremove -y --purge 2>/dev/null || true
apt-get clean
rm -rf /var/lib/apt/lists/*
'
fi

# --- 6. Splice in our own binary + config + systemd units -----------------
if [ "$KEEP_PWNAGOTCHI" != "1" ]; then
log "Installing pwnghost-rs ($RUST_TARGET) + overlay"
install -m 755 "$ARTIFACTS_DIR/$RUST_TARGET/pwnghost-rs" "$ROOT_MNT/usr/local/bin/pwnghost-rs"
install -m 755 "$ARTIFACTS_DIR/$RUST_TARGET/wlan_keepalive" "$ROOT_MNT/usr/local/bin/wlan_keepalive"
# static/ must live next to the binary, not be found via CWD (see
# server.rs's static_dir() -- pwnghost-rs.service's CWD is "/", not the
# binary's directory, which is exactly why /static/* 404'd before this
# fix). Staged into $ARTIFACTS_DIR/static the same way the cross-compiled
# binaries above are staged before build.sh runs (see this task's own
# manual step below) -- $ARTIFACTS_DIR is outside the Docker bind mount's
# reach otherwise.
if [ -d "$ARTIFACTS_DIR/static" ]; then
    cp -r "$ARTIFACTS_DIR/static" "$ROOT_MNT/usr/local/bin/static"
else
    echo "build.sh: WARN $ARTIFACTS_DIR/static missing -- /static/* will 404 on this image" >&2
fi
fi

# AngryOxide is no longer part of this image (Phase 1 of the rework
# replaced it with bettercap -- kept installed on this base image already,
# see step 5 above -- because AngryOxide cannot capture at all on this
# hardware's FullMAC/nexmon chip; confirmed on real hardware: Frames: 0,
# high ERs, "NetworkDown"/os error 132 (ERFKILL), across every attempt).
# hcxtools is still needed (hcxpcapngtool validates bettercap's captures
# exactly as it did AngryOxide's). iw is needed by our own wifi-country.sh
# (overlay/usr/local/bin/wifi-country.sh) -- confirmed missing on real
# hardware: `iw reg set` and raspi-config's own `do_wifi_country` (which
# also shells out to iw) were both silently failing (masked by `|| true`),
# leaving the kernel's regulatory domain stuck at the generic/restrictive
# "00" world default despite the marker file claiming the country was
# configured -- a real, non-hardware explanation for near-zero real 802.11
# frames being received even though monitor mode and channel hopping both
# report success at every other layer.
# bluez-tools provides /usr/bin/bt-agent, the NoInputNoOutput pairing agent our
# bt-agent.service runs. Confirmed missing on real hardware: bt-agent.service
# crash-looped ("Failed to locate executable /usr/bin/bt-agent") hundreds of
# times, so no pairing agent was ever registered -- which is exactly why a phone
# trying to pair for Bluetooth tethering was rejected/"forgot the device"
# immediately. Installing bluez-tools makes the agent actually run.
log "Installing hcxtools + iw + bluez-tools"
chroot "$ROOT_MNT" /bin/bash -euo pipefail -c "
export DEBIAN_FRONTEND=noninteractive
# Raspberry Pi's own mirror (raspbian.raspberrypi.org, the source for the
# 'rpi' component hcxtools lives in) has been observed refusing
# connections or failing to serve its component index intermittently --
# confirmed transient (a plain connectivity test to the same host
# succeeds moments later) but real enough to have failed 3 build attempts
# in a row. Retry the whole update+install a few times with backoff
# rather than letting one flaky window fail the entire multi-minute image
# build.
for attempt in 1 2 3 4 5; do
    if apt-get update && apt-get install -y --no-install-recommends curl ca-certificates hcxtools iw bluez-tools; then
        break
    fi
    if [ \"\$attempt\" = 5 ]; then
        echo 'build.sh: apt-get update/install failed 5 times, giving up' >&2
        exit 1
    fi
    echo \"build.sh: apt-get update/install failed (attempt \$attempt/5), retrying in \$((attempt * 10))s\" >&2
    sleep \$((attempt * 10))
done
apt-get clean
rm -rf /var/lib/apt/lists/*
"

# This base image's config.txt enables dtoverlay=spi1-3cs (SPI1 with 3
# chip-selects: CE0=GPIO18, CE1=GPIO17, CE2=GPIO16) for every board
# variant ([pi0]/[pi3]/[pi4] sections). We don't use SPI1 for anything,
# but CE1=GPIO17 is the exact same pin the Waveshare e-Paper HAT uses for
# its RST line (BUSY=24, DC=25, RST=17 -- Waveshare's standard pinout).
# Confirmed on real hardware via strace: pwnghost-rs's GPIO_GET_LINEHANDLE_IOCTL
# for pin 17 fails with EBUSY (already claimed by the spi1-3cs overlay at
# boot), which is why the display previously failed to initialize.
# Disabling this overlay (verified live over SSH to fix it) frees GPIO17
# back to plain GPIO use.
log "Disabling dtoverlay=spi1-3cs (conflicts with e-ink RST on GPIO17)"
sed -i 's/^dtoverlay=spi1-3cs/#dtoverlay=spi1-3cs/' "$BOOT_MNT/config.txt"

# BCM GPIO3 is both I2C1 SCL and the PiSugar S button line. If I2C1 is active
# the kernel owns that line and the button watcher cannot claim it -- which is
# precisely how the old Lua watcher failed: completely silently, with the
# button simply never working and nothing in any log to explain it.
#
# Nothing in this stack uses I2C: the e-ink panel is SPI, and the memtemp /
# ups_lite plugins are disabled by default. The PiSugar S itself has no I2C at
# all (PiSugar's own docs: the S series "does not support data communication"),
# so there is nothing to lose here. If you ever add a real I2C peripheral, move
# the button to another pin via [buttons] pin in /etc/pwnghost/config.toml.
log "Disabling I2C1 so GPIO3 is free for the PiSugar S button"
sed -i 's/^dtparam=i2c_arm=on/#dtparam=i2c_arm=on/' "$BOOT_MNT/config.txt"
if ! grep -q '^dtparam=i2c_arm=off' "$BOOT_MNT/config.txt"; then
    printf '\n# GPIO3 is the PiSugar S button line; I2C1 would take it.\ndtparam=i2c_arm=off\n' \
        >> "$BOOT_MNT/config.txt"
fi

# pwnghost.conf: runtime kill-switches on the FAT boot partition, so a
# subsystem can be disabled by editing a text file from Windows -- one boot per
# experiment, no rebuild, no reflash. This is the only control channel that
# works on a device with no serial adapter and no SSH, and it is the companion
# to the bootstage.txt breadcrumb trail the daemon writes to this same
# partition (see crates/pwnghost-rs/src/bootcfg.rs).
#
# NOT overwritten if it already exists: on a re-flash the user's own bisect
# settings are worth more than our defaults, and the daemon's own defaults are
# already the safe ones if the file is missing entirely.
if [ -f "$BOOTFILES_DIR/pwnghost.conf" ]; then
    if [ -f "$BOOT_MNT/pwnghost.conf" ]; then
        log "Keeping existing pwnghost.conf on boot partition"
    else
        log "Installing pwnghost.conf (boot-partition kill-switches) "
        install -m 644 "$BOOTFILES_DIR/pwnghost.conf" "$BOOT_MNT/pwnghost.conf"
    fi
else
    log "WARNING: $BOOTFILES_DIR/pwnghost.conf not found; daemon will fall back to built-in safe defaults"
fi

# Un-silence the HDMI console.
#
# The base image ships `quiet` in cmdline.txt, which suppresses kernel messages
# on the console that `console=tty1` (already present) would otherwise display.
# On a device that hangs hard, the last kernel line before the hang is the
# single most informative artifact available -- and it is exactly what `quiet`
# throws away. There is no serial adapter attached and journald is zram-backed,
# so without this the HDMI output is the only live channel there is, and it was
# being muted.
#
# `loglevel=8 ignore_loglevel` makes the kernel emit everything to the console,
# so a brcmfmac/SDIO oops is distinguishable from a plain userspace stall by
# photographing the screen. Cost is a noisier boot; that is a good trade while
# the freeze is unexplained. Idempotent: safe to re-run on an already-built
# image.
log "Un-silencing kernel console (removing 'quiet', raising loglevel)"
sed -i 's/[[:space:]]*\bquiet\b//g' "$BOOT_MNT/cmdline.txt"
if ! grep -q 'ignore_loglevel' "$BOOT_MNT/cmdline.txt"; then
    # cmdline.txt must remain a SINGLE line -- the bootloader ignores anything
    # after the first newline, so append in place rather than with `echo >>`.
    sed -i '1s/$/ loglevel=8 ignore_loglevel/' "$BOOT_MNT/cmdline.txt"
fi

# Escalation options for kernel-level capture, shipped COMMENTED OUT.
#
# These are deliberately not enabled by default: ramoops + a hardware watchdog
# converts a freeze into an automatic reset, which is the right trade only once
# someone has decided they want reset-loop behaviour over a frozen screen, and
# the UART lines are useless without a USB-TTL adapter physically attached.
# Shipping them commented means escalating is a Notepad edit on the FAT
# partition rather than another full rebuild.
if ! grep -q 'PWNGHOST DIAGNOSTIC OPTIONS' "$BOOT_MNT/config.txt"; then
    log "Appending commented-out diagnostic options to config.txt"
    cat >> "$BOOT_MNT/config.txt" <<'EOF'

# ---- PWNGHOST DIAGNOSTIC OPTIONS (all disabled; uncomment to use) ----------
# Serial console. cmdline.txt already carries console=serial0,115200, but the
# UART is off, so a serial cable produces nothing until you uncomment these.
# disable-bt moves the stable PL011 UART onto GPIO14/15.
#enable_uart=1
#dtoverlay=disable-bt
#
# Kernel panic capture across a reboot (ramoops.dtbo ships in this image).
# Recovered output appears in /sys/fs/pstore on the next boot. Only useful in
# combination with a watchdog reset -- pulling the power loses DRAM contents.
#dtoverlay=ramoops
# ---------------------------------------------------------------------------
EOF
fi

# PWNGHOST_LAB_DIAGNOSTICS=1 (default for this build): actively enables
# ramoops + the hardware watchdog, rather than leaving them as the commented
# reference block above. This is for an active reboot-loop investigation
# (constant restarts, uptime resetting, root cause unknown) where converting a
# freeze into a captured reset is strictly more useful than a silent hang --
# not something to ship by default once the cause is found. Set
# PWNGHOST_LAB_DIAGNOSTICS=0 to skip and keep the old commented-only behavior.
PWNGHOST_LAB_DIAGNOSTICS="${PWNGHOST_LAB_DIAGNOSTICS:-1}"
if [ "$PWNGHOST_LAB_DIAGNOSTICS" = "1" ] && ! grep -q 'PWNGHOST LAB DIAGNOSTICS (active)' "$BOOT_MNT/config.txt"; then
    log "Enabling ramoops + hardware watchdog (active lab diagnostics)"
    cat >> "$BOOT_MNT/config.txt" <<'EOF'

# ---- PWNGHOST LAB DIAGNOSTICS (active) -------------------------------------
# Hardware watchdog (bcm2835_wdt): if the kernel itself hangs (not just a
# userspace service), the SoC resets after RuntimeWatchdogSec (systemd side,
# set in build.sh). Without dtparam=watchdog=on there is no hardware watchdog
# device for systemd to pet at all, so a true kernel-level hang would never be
# noticed or reset -- it would just sit there.
dtparam=watchdog=on

# Kernel panic capture across a reboot -- recovered output appears in
# /sys/fs/pstore on the NEXT boot after a watchdog-triggered reset. This is
# what actually answers "did the kernel panic" instead of guessing from
# symptoms.
dtoverlay=ramoops
# ---------------------------------------------------------------------------
EOF
fi

# Make systemd itself pet the hardware watchdog enabled above (dtparam=
# watchdog=on alone only creates the /dev/watchdog device -- nothing pets it
# without this). RuntimeWatchdogSec=15 means: if systemd's own main loop
# (PID 1) stalls for 15s -- which happens on a genuine kernel-level hang, not
# just one crashed service -- the hardware resets the board. Applies to BOTH
# image variants (OS-level, not app-level); part of the same active lab
# diagnostics gate as the config.txt block above.
if [ "$PWNGHOST_LAB_DIAGNOSTICS" = "1" ] && [ -f "$ROOT_MNT/etc/systemd/system.conf" ]; then
    log "Setting RuntimeWatchdogSec=15 in systemd system.conf"
    if grep -q '^#\?RuntimeWatchdogSec=' "$ROOT_MNT/etc/systemd/system.conf"; then
        sed -i 's/^#\?RuntimeWatchdogSec=.*/RuntimeWatchdogSec=15/' "$ROOT_MNT/etc/systemd/system.conf"
    else
        echo 'RuntimeWatchdogSec=15' >> "$ROOT_MNT/etc/systemd/system.conf"
    fi
fi

# USB gadget: keep the base image's own `modules-load=dwc2,g_ether` exactly as
# jayofelony ships it (confirmed directly by mounting the real base image --
# cmdline.txt carries plain `modules-load=dwc2,g_ether`, no idVendor/idProduct
# override, no extra systemd gadget unit at all).
#
# A previous revision of this project replaced g_ether with a hand-rolled
# libcomposite NCM+ACM gadget, on the theory that Windows 11 doesn't have an
# inbox RNDIS driver. In practice, on the actual test machine, BOTH that NCM
# gadget AND a from-scratch RNDIS attempt enumerated as "unknown device" --
# meaning the gadget descriptors were not the (or not the only) problem, and
# diverging from jayofelony's own long-field-tested, proven-working g_ether
# setup bought nothing. `g_ether` is a COMPOSITE gadget (RNDIS + CDC-ECM in one
# device): Windows' inbox rndismp6.sys binds the RNDIS function, Linux/macOS
# use CDC-ECM natively -- no per-OS configuration needed, which is exactly why
# it is what the wider pwnagotchi community actually runs. Leaving cmdline.txt
# untouched here (no sed strip) is the fix.

# Modest overclock + matching over_voltage, user-requested. Per-board values
# since Zero W (BCM2835, single-core ARM1176JZF-S) and Zero 2W (BCM2710A1,
# quad-core Cortex-A53) have different stock clocks and safe headroom --
# these are conservative, widely-used community values for each chip, not
# independently validated against this project's own hardware yet. NOTE:
# raising over_voltage/arm_freq *increases* peak current draw, which is the
# opposite direction from mitigating the still-unresolved reboot-loop
# investigation (see HANDOFF.md) -- only worth doing once power delivery
# itself is confirmed not to be the cause.
# Overclock is now OPT-IN (default OFF). over_voltage/arm_freq raise peak current
# draw, which -- on a Pi Zero 2W already power-marginal with e-ink + WiFi monitor
# mode (worse off a PC USB port) -- aggravates the reboot-loop / SDIO firmware
# instability we chase in docs/parity/STABILITY_SPEC.md. Stock clocks are the
# safe default; set PWNGHOST_OVERCLOCK=1 only once power delivery is confirmed.
if [ "${PWNGHOST_OVERCLOCK:-0}" = "1" ]; then
    log "Applying overclock + over_voltage for $BOARD (PWNGHOST_OVERCLOCK=1)"
    case "$BOARD" in
        pi-zero-w)
            cat >> "$BOOT_MNT/config.txt" <<'EOF'

# Modest overclock (Pi Zero W / BCM2835, stock 1000MHz)
over_voltage=2
arm_freq=1100
EOF
            ;;
        pi-zero-2w)
            cat >> "$BOOT_MNT/config.txt" <<'EOF'

# Modest overclock (Pi Zero 2W / BCM2710A1, stock 1000MHz)
over_voltage=4
arm_freq=1200
EOF
            ;;
    esac
else
    log "Skipping overclock (stock clocks; set PWNGHOST_OVERCLOCK=1 to enable)"
fi

# overlay/ (see this directory) carries our own config.toml,
# pwnghost-rs.service, wlan_keepalive.service, monstart/monstop, and the
# reliability units (zram-backed logging, bootlog, safe-shutdown) ported
# verbatim from pi-gen/stage5 -- deliberately excludes anything
# USB-gadget/NetworkManager-related, since this base image's own
# rpi-usb-gadget package + NetworkManager setup is the thing being kept
# intact, not replaced.
#
# -K (--keep-dirlinks) is required: this rootfs is usrmerged (/lib is a
# symlink to usr/lib), but overlay/ has a real directory at
# lib/systemd/system-shutdown/. Without -K, rsync's default behavior when
# the source has a real directory where the destination has a symlink is
# to delete the destination symlink and create a real directory in its
# place -- destroying the /lib -> usr/lib symlink and, with it, every
# other path that resolved through it (confirmed the hard way on a real
# run: the very next chroot command failed with "qemu-arm: Could not open
# '/lib/ld-linux-armhf.so.3'", because that file actually lives at
# /usr/lib/ld-linux-armhf.so.3 and was only reachable via the now-gone
# symlink). This is the exact same bug already documented in
# pi-gen/stage5/01-runtime-overlay/00-run.sh for the from-scratch build --
# missed here because this script wasn't written by copying that one.
if [ "$KEEP_PWNAGOTCHI" = "1" ]; then
    # Keep-pwnagotchi variant: DO NOT rsync the full pwnghost-rs overlay (it would
    # overwrite pwnagotchi's own bettercap.service and install our config/daemon).
    # Copy only the generic, non-conflicting hardening the stock base was verified
    # to lack: wifi-country/rfkill (helps capture) + boot diagnostics. zram-backed
    # logging + safe-shutdown are a deliberate follow-up, added once this base is
    # confirmed to boot with pwnagotchi intact.
    log "Installing hardening-only overlay (keeping pwnagotchi)"
    # wifi-country.sh drops a marker under /etc/pwnghost; create it so the
    # oneshot completes cleanly even though the Rust config dir isn't installed.
    install -d -m 755 "$ROOT_MNT/etc/pwnghost"
    install -D -m 644 "$OVERLAY_DIR/etc/systemd/system/wifi-country.service" "$ROOT_MNT/etc/systemd/system/wifi-country.service"
    install -D -m 755 "$OVERLAY_DIR/usr/local/bin/wifi-country.sh"            "$ROOT_MNT/usr/local/bin/wifi-country.sh"
    install -D -m 644 "$OVERLAY_DIR/etc/systemd/system/bootlog.service"       "$ROOT_MNT/etc/systemd/system/bootlog.service"
    install -D -m 755 "$OVERLAY_DIR/usr/local/bin/bootlog.sh"                 "$ROOT_MNT/usr/local/bin/bootlog.sh"
    # Diagnostic-only, same active reboot-loop investigation as the Rust image
    # (see healthbeat.sh's own doc comment) -- generic, doesn't touch pwnagotchi.
    install -D -m 644 "$OVERLAY_DIR/etc/systemd/system/healthbeat.service"     "$ROOT_MNT/etc/systemd/system/healthbeat.service"
    install -D -m 644 "$OVERLAY_DIR/etc/systemd/system/healthbeat.timer"       "$ROOT_MNT/etc/systemd/system/healthbeat.timer"
    install -D -m 755 "$OVERLAY_DIR/usr/local/bin/healthbeat.sh"               "$ROOT_MNT/usr/local/bin/healthbeat.sh"
    # Disable WiFi power-save (SDIO monitor-mode crash trigger, STABILITY_SPEC A1).
    install -D -m 644 "$OVERLAY_DIR/etc/udev/rules.d/70-wifi-powersave-off.rules" "$ROOT_MNT/etc/udev/rules.d/70-wifi-powersave-off.rules"
    # Configure pwnagotchi for the Waveshare 2.13" V4 e-ink. The base ships the
    # driver (ui/hw/waveshare2in13_V4.py) but leaves the display disabled and
    # its example points at the wrong panel ("waveshare_2"). Append the correct
    # overrides to pwnagotchi's user config.toml. Type string "waveshare_4" is
    # what pwnagotchi's own factory maps to WaveshareV4 (verified from the base
    # image's ui/hw/__init__.py). rotation=180 matches this panel; ui.fps stays
    # at pwnagotchi's default 0 (event-driven refresh -- calm, no ghosting, via
    # pwnagotchi's own battle-tested V4 driver). GPIO17 for the e-ink RST is
    # freed by the dtoverlay=spi1-3cs disable already applied above.
    if [ -f "$ROOT_MNT/etc/pwnagotchi/config.toml" ]; then
        cat >> "$ROOT_MNT/etc/pwnagotchi/config.toml" <<'PWNCFG'

# --- pwnghost hardening: enable the Waveshare 2.13" V4 e-ink display ---
ui.display.enabled = true
ui.display.type = "waveshare_4"
ui.display.rotation = 180

# --- pwnghost hardening: stop the pwngrid mesh crash-loop ---
# pwngrid (the Go mesh peer daemon on 127.0.0.1:8666) panics on startup on this
# board, so its port is dead. pwnagotchi registers an on-face-change callback
# that POSTs a mesh advertisement to :8666 -- with pwngrid down every face change
# raises an unhandled ConnectionError that crashes the whole daemon, which
# systemd then restarts every ~40s (the observed crash-loop; see the traceback
# in pwnagotchi.log and docs/parity/STABILITY_SPEC.md). personality.advertise
# gates whether that callback is even registered (mesh/utils.py::start_advertising),
# so disabling it removes the crash path. The grid plugin (online leaderboard)
# also needs pwngrid + internet, so disable it too. Standalone pwning is
# unaffected -- only the opt-in online mesh is.
personality.advertise = false
main.plugins.grid.enabled = false
main.plugins.grid.report = false

# --- pwnghost hardening: disable the RL "AI" brain on the 512MB Zero 2W ---
# The TensorFlow-Lite brain load spikes memory hard on 512MB RAM, thrashing the
# zram swap; on this board that triggered a single EXT4 inode-checksum corruption
# plus bad page maps in the concurrent iw channel-hopper, freezing forward
# progress right after "entering auto mode" (the observed "stuck on waiting").
# The AI failed to start anyway ("AI not loaded"). It only tunes the channel-hop
# policy via reinforcement learning -- pwnagotchi captures handshakes fine on the
# deterministic default -- so disabling it removes the trigger with no loss.
ai.enabled = false
PWNCFG
        log "Enabled Waveshare V4 e-ink in pwnagotchi config.toml"
    else
        echo "build.sh: WARN /etc/pwnagotchi/config.toml missing -- display not configured" >&2
    fi
    # The pwngrid mesh is unused here (advertise/grid disabled above) and its Go
    # daemon panics on startup on this board, so remove it entirely: mask the
    # service so nothing -- boot, dependency, or manual start -- can bring it
    # back up. Standalone pwning does not need the mesh.
    chroot "$ROOT_MNT" /bin/bash -c 'systemctl enable wifi-country.service bootlog.service healthbeat.timer 2>/dev/null || true; systemctl mask pwngrid-peer.service 2>/dev/null || true'
    # Bump pwnagotchi to --debug logging for the active reboot-loop
    # investigation (same effort as pwnghost-rs's --log-level debug in the
    # non-KEEP_PWNAGOTCHI branch). pwnagotchi.service's ExecStart invokes the
    # launcher without --debug by default (pwnagotchi/log.py: args.debug gates
    # DEBUG vs INFO level); append it if not already present, tolerant of
    # whatever exact ExecStart line the base image ships rather than assuming
    # its exact contents.
    if [ -f "$ROOT_MNT/etc/systemd/system/pwnagotchi.service" ]; then
        chroot "$ROOT_MNT" /bin/bash -c '
            f=/etc/systemd/system/pwnagotchi.service
            if ! grep -q -- "--debug" "$f"; then
                sed -i "/^ExecStart=/ s/\$/ --debug/" "$f"
                echo "build.sh: appended --debug to pwnagotchi.service ExecStart"
            fi
        '
    else
        echo "build.sh: WARN pwnagotchi.service not found -- --debug not applied" >&2
    fi
else
rsync -a -K "$OVERLAY_DIR/" "$ROOT_MNT/"
# ROOT_MNT is a loop-mounted ext4 filesystem living inside base.img, which
# itself sits on WORK_DIR -- a Docker Desktop bind mount from the Windows
# host (virtiofs/9p). Confirmed the hard way: files rsync just wrote were
# verifiably present via a plain `ls` on ROOT_MNT immediately afterward,
# yet the very next `chroot` below -- a fresh chroot() re-resolving paths
# from scratch -- got ENOENT for those exact same files. That's a
# read-after-write visibility gap somewhere in the nested
# bind-mount/loop-device stack, not a real missing-file bug. `sync`
# forces the write-back before anything re-resolves paths through this
# mount, which is cheap here (single-digit MB of overlay data).
sync "$ROOT_MNT"

# The chroot step below reads files this same rsync just wrote. Confirmed
# by direct diagnosis (stat *inside* a chroot on this exact path returns
# a valid inode with correct size/mtime, yet the *next* separate chroot()
# call on the same path gets ENOENT) that this is a transient visibility
# race somewhere in the nested loop-device-inside-a-Windows-virtiofs-bind-
# mount stack, not a real missing-file bug and not something this script
# can fix at the root (candidates: virtiofs metadata caching, WSL2 mount
# propagation lag, antivirus scanning the loop-backed image file
# mid-write -- unconfirmed, no way to isolate further from inside the
# container). The whole block is idempotent (mkdir -p, chmod, and
# `systemctl enable` on an already-enabled unit are all safe to repeat),
# so retry it as a unit with a settle delay rather than trying to patch
# around one specific failure mode blind.
OVERLAY_INSTALL_ATTEMPTS=5
for attempt in $(seq 1 "$OVERLAY_INSTALL_ATTEMPTS"); do
    if chroot "$ROOT_MNT" /bin/bash -euo pipefail -c '
mkdir -p /etc/pwnghost/conf.d /etc/pwnghost/handshakes /var/log/pwnghost /var/tmp/pwnghost /var/lib/pwnghost /var/tmp/pwnghost/bettercap-output
# ABSOLUTE modes, never chmod +x. This used to be a series of `chmod +x`
# calls, which is a local root privilege escalation on this pipeline: the
# overlay arrives via rsync from a Windows/NTFS bind mount that carries no
# usable Unix mode bits (see the systemd-unit comment further down for the
# first-party evidence that this really happens), so a file can land 0666.
# `chmod +x` then ORs in the x bits and leaves g+w/o+w alone, turning 0666
# into 0777 -- a world-writable file that systemd, udev, run-parts and
# bettercap all execute AS ROOT. Any local account could rewrite one and
# choose what root runs on the next start. Setting 0755 outright clears the
# group/other write bits in the same call, which is the whole point.
#
# Named explicitly rather than via /usr/local/bin/*.sh: the glob also
# matches whatever the base image already ships in that directory, and
# rewriting the mode of files this overlay does not own is not this
# script/s job.
chmod 0755 /usr/bin/monstart \
           /usr/bin/monstop \
           /usr/local/bin/bootlog.sh \
           /usr/local/bin/buffer-cleaner.sh \
           /usr/local/bin/healthbeat.sh \
           /usr/local/bin/rsync-zram.sh \
           /usr/local/bin/safe-shutdown.sh \
           /usr/local/bin/wifi-country.sh \
           /usr/local/bin/zram-setup.sh \
           /usr/local/bin/zram-teardown.sh \
           /usr/local/bin/pwnghost-monstart-if-needed \
           /usr/local/bin/bt-pan-connect \
           /usr/local/bin/bt-pan-disconnect \
           /lib/systemd/system-shutdown/safe-shutdown.sh \
           /etc/update-motd.d/01-motd
# Notes on the less obvious entries above:
#   - safe-shutdown.sh under /lib/systemd/system-shutdown/ is executed by
#     systemd as root on EVERY shutdown, so it is the worst one to leave
#     world-writable.
#   - bt-pan-connect/disconnect have no .sh extension, so no *.sh glob ever
#     covered them.
#   - 01-motd must be executable for run-parts (invoked by pam_motd) to run
#     it at all -- otherwise the stale base-image MOTD this replaces would
#     silently keep winning. It runs as root on every login.
chown root:root /usr/bin/monstart /usr/bin/monstop /usr/local/bin/*.sh \
                /usr/local/bin/pwnghost-monstart-if-needed \
                /usr/local/bin/bt-pan-connect /usr/local/bin/bt-pan-disconnect \
                /lib/systemd/system-shutdown/safe-shutdown.sh \
                /etc/update-motd.d/01-motd 2>/dev/null || true
# The overlay is bind-mounted in from a Windows/NTFS host, whose file
# modes do not survive the Docker Desktop bind-mount + rsync chain
# reliably -- confirmed the hard way: systemd warned these two were
# "marked executable"/"marked world-writable" on a real run despite the
# source files being 644 on disk. Set the correct mode explicitly here
# instead of trusting whatever rsync copied.
#
# Named explicitly (not a *.service/*.timer glob over the whole
# directory) -- a glob also matches every pre-existing unit this base
# image already ships, including at least one dangling symlink on
# v2.8.9 (dbus-org.freedesktop.ModemManager1.service), on which chmod
# fails outright and, under set -e, aborted the entire strip+install
# step on a real run.
chmod 644 /etc/systemd/system/pwnghost-rs.service \
          /etc/systemd/system/bettercap.service \
          /etc/systemd/system/wlan_keepalive.service \
          /etc/systemd/system/wifi-country.service \
          /etc/systemd/system/zram-log.service \
          /etc/systemd/system/zram-data.service \
          /etc/systemd/system/rsync-zram.service \
          /etc/systemd/system/rsync-zram.timer \
          /etc/systemd/system/buffer-cleaner.service \
          /etc/systemd/system/buffer-cleaner.timer \
          /etc/systemd/system/bootlog.service \
          /etc/systemd/system/safe-shutdown.service \
          /etc/systemd/system/bt-agent.service \
          /etc/systemd/system/bt-pan@.service \
          /etc/systemd/system/healthbeat.service \
          /etc/systemd/system/healthbeat.timer \
          /etc/systemd/system/bluetooth.service.d/override.conf
chown root:root /etc/systemd/system/pwnghost-rs.service \
                /etc/systemd/system/bettercap.service \
                /etc/systemd/system/wlan_keepalive.service \
                /etc/systemd/system/wifi-country.service \
                /etc/systemd/system/zram-log.service \
                /etc/systemd/system/zram-data.service \
                /etc/systemd/system/rsync-zram.service \
                /etc/systemd/system/rsync-zram.timer \
                /etc/systemd/system/buffer-cleaner.service \
                /etc/systemd/system/buffer-cleaner.timer \
                /etc/systemd/system/bootlog.service \
                /etc/systemd/system/safe-shutdown.service \
                /etc/systemd/system/bt-agent.service \
                /etc/systemd/system/bt-pan@.service \
                /etc/systemd/system/healthbeat.service \
                /etc/systemd/system/healthbeat.timer \
                /etc/systemd/system/bluetooth.service.d/override.conf 2>/dev/null || true
#
# --- Non-unit, non-script overlay files that root READS -------------------
# These got no explicit mode at all before, so on this pipeline they inherit
# whatever the Windows bind mount handed rsync -- potentially 0666. None of
# them is executed directly, but each is parsed by a root process that will
# happily execute a command out of it, so a world-writable copy is the same
# privilege escalation as a world-writable script:
#   - 70-wifi-powersave-off.rules is read by udevd (root) and contains two
#     RUN+= directives -- an attacker rewriting RUN+= picks what udev runs.
#     Note the KEEP_PWNAGOTCHI branch of this script already installs this
#     one correctly with install -D -m 644; the default branch that actually
#     ships did not.
#   - network/interfaces.d/usb0 is read by ifupdown (root) and iface stanzas
#     accept up/pre-up command hooks.
#   - dnsmasq.d/usb0.conf is read by dnsmasq (root) and accepts dhcp-script=.
#   - logrotate.d/pwnghost-rs: logrotate 3.18+ SKIPS group/other-writable
#     config files outright, so a bad mode here silently stops log rotation
#     on a device whose logs live in zram. Functional, not privesc.
#   - /etc/pwnghost/config.toml is the daemon config pwnghost-rs reads as
#     root; whoever controls it controls what the daemon does.
# The parent directories matter too: a world-writable /etc/pwnghost lets an
# attacker replace config.toml regardless of the mode on the file itself.
chmod 0755 /etc/pwnghost /etc/pwnghost/conf.d /etc/pwnghost/custom-faces
chmod 0644 /etc/udev/rules.d/70-wifi-powersave-off.rules \
           /etc/network/interfaces.d/usb0 \
           /etc/dnsmasq.d/usb0.conf \
           /etc/logrotate.d/pwnghost-rs \
           /etc/pwnghost/config.toml
chmod 0644 /etc/pwnghost/custom-faces/*.png 2>/dev/null || true
chown -R root:root /etc/pwnghost 2>/dev/null || true
chown root:root /etc/udev/rules.d/70-wifi-powersave-off.rules \
                /etc/network/interfaces.d/usb0 \
                /etc/dnsmasq.d/usb0.conf \
                /etc/logrotate.d/pwnghost-rs 2>/dev/null || true
# Re-verify in the build log rather than trusting the chmods silently: any
# line below whose mode is not -rw-r--r-- / -rwxr-xr-x root root is a bug.
echo "build.sh: overlay modes after hardening:"
ls -l /etc/systemd/system/pwnghost-rs.service /etc/systemd/system/bt-pan@.service \
      /etc/udev/rules.d/70-wifi-powersave-off.rules /etc/network/interfaces.d/usb0 \
      /etc/dnsmasq.d/usb0.conf /etc/logrotate.d/pwnghost-rs /etc/pwnghost/config.toml \
      /usr/local/bin/bt-pan-connect /lib/systemd/system-shutdown/safe-shutdown.sh \
      /etc/update-motd.d/01-motd /usr/bin/monstart 2>/dev/null || true
# The four units above were missing from this list while every other overlay
# unit was covered, so they kept whatever mode the Windows bind mount handed
# rsync, and a real boot logged all four:
#   Configuration file /etc/systemd/system/bt-pan@.service is marked executable
#   Configuration file /etc/systemd/system/bt-pan@.service is marked world-writable
# World-writable unit files that systemd runs as root are a local privilege
# escalation path, not just log noise -- any account able to write to them
# chooses what root executes on the next start.
# wifi-country.service (ported from the from-scratch pi-gen build overlay
# -- see pi-gen/stage5/01-runtime-overlay -- never carried over here
# originally, see README.md "Not carried over in this first pass" note)
# unblocks rfkill and sets the regulatory domain before pwnghost-rs starts.
# Its absence is a confirmed real bug, not a theoretical gap: a real-hardware
# boot of this rebased image showed wlan0mon permanently stuck in
# "Operation not possible due to RF-kill" (dhcpcd/wlan_keepalive logs),
# which is exactly what this service exists to prevent -- this base image
# never runs a wifi-country first-boot step on its own the way stock
# Raspberry Pi OS does via raspi-config.
systemctl enable pwnghost-rs.service bettercap.service wlan_keepalive.service wifi-country.service
systemctl enable zram-log.service zram-data.service rsync-zram.timer buffer-cleaner.timer bootlog.service safe-shutdown.service 2>/dev/null || true
# Mesh peers. See the strip step above for why pwngrid is kept rather than
# removed; without this unit running there is no peer source at all and the
# dashboard peer count can only ever be zero.
systemctl enable pwngrid-peer.service 2>/dev/null || true
# Diagnostic-only (see the PWNGHOST_LAB_DIAGNOSTICS gate in build.sh and the
# doc comment in healthbeat.sh): frequent boot-partition health breadcrumb for
# the active reboot-loop investigation.
# NOTE: this whole section lives inside a single-quoted chroot shell block, so
# every comment here must stay apostrophe-free (a stray quote mark closes it
# early), matching the existing convention already documented elsewhere in
# this file near the dnsmasq.service enable comment below.
systemctl enable healthbeat.timer 2>/dev/null || true
# Bump pwnghost-rs to debug logging for the active reboot-loop investigation
# (part of the same diagnostic effort as healthbeat.timer above). Revert once
# the cause is found -- debug is noisy and this doubles as a reminder that
# it is a deliberate, temporary change, not the normal default.
sed -i "s|^ExecStart=/usr/local/bin/pwnghost-rs --config /etc/pwnghost/config.toml\$|ExecStart=/usr/local/bin/pwnghost-rs --config /etc/pwnghost/config.toml --log-level debug|" /etc/systemd/system/pwnghost-rs.service
# bt-agent.service registers a NoInputNoOutput pairing agent so a phone
# can pair without a PIN prompt -- ported over from the from-scratch pi-gen build
# stage5/01-runtime-overlay (which already had this working) since this
# this pipeline overlay never carried it, meaning BT pairing/tethering
# was silently missing on every rebase-pipeline image despite the base
# jayofelony image already shipping the bt-agent/bluetoothctl binaries
# this depends on (confirmed directly by mounting the base image).
# bt-pan@.service is a template unit started per-device MAC at runtime
# (systemctl start bt-pan@AA-BB-CC-DD-EE-FF.service -- bt-pan-connect/
# disconnect expect dashes in the instance name and convert back to
# colon format internally) -- not enabled here, matching the pi-gen build;
# bt_tether.lua (crates/lua) is what actually starts/stops it once a
# phone is configured.
systemctl enable bt-agent.service 2>/dev/null || true
# usb0 DHCP-for-host so the web UI + SSH work on plug-in like the jayofelony
# image (dnsmasq leases 10.0.0.1 to the host; device is static 10.0.0.2).
# Best-effort: if dnsmasq is absent the enable is a no-op and the user can set a
# static 10.0.0.1 on the host adapter instead. (Keep this comment apostrophe-free
# -- it lives inside the single-quoted chroot -c block, where a stray
# single-quote character would close the quote and break the whole script.)
systemctl enable dnsmasq.service 2>/dev/null || true
'; then
        break
    fi
    if [ "$attempt" = "$OVERLAY_INSTALL_ATTEMPTS" ]; then
        echo "build.sh: overlay-install chroot step failed $OVERLAY_INSTALL_ATTEMPTS times in a row -- giving up (see the visibility-race comment above)" >&2
        exit 1
    fi
    echo "build.sh: overlay-install chroot step failed (attempt $attempt/$OVERLAY_INSTALL_ATTEMPTS) -- retrying after a sync+settle delay" >&2
    sync "$ROOT_MNT"
    sleep 2
done

# --- Overlay permission gate ----------------------------------------------
# Every mode bug this pipeline has had (world-writable bt-pan@.service; the
# chmod +x calls that turned an rsynced 0666 file into 0777; the udev rule,
# interfaces.d stanza, dnsmasq conf, logrotate conf and config.toml that got
# no mode at all) was found only after it had already shipped, because the
# chmod list above is hand-maintained and nothing ever checked it.
#
# Close that permanently: walk the overlay SOURCE tree, map each file to
# where it landed in the image, print the resulting mode, and fail the build
# if anything the overlay owns is group- or other-writable. Deliberately
# scoped to the overlay's own files -- the base image ships thousands of
# files this script does not own and must not gate the build on. Runs
# outside the chroot so $OVERLAY_DIR is in scope.
log "Verifying overlay file modes in the image"
OVERLAY_MODE_VIOLATIONS=0
while IFS= read -r src; do
    [ -n "$src" ] || continue
    rel="${src#"$OVERLAY_DIR"/}"
    dst="$ROOT_MNT/$rel"
    [ -e "$dst" ] || continue
    mode="$(stat -c '%a' "$dst" 2>/dev/null)" || continue
    owner="$(stat -c '%U:%G' "$dst" 2>/dev/null)" || owner="?"
    printf '  %-4s %-11s /%s\n' "$mode" "$owner" "$rel"
    # -perm /022 == any group-write or other-write bit set.
    if [ -n "$(find "$dst" -maxdepth 0 -perm /022)" ]; then
        echo "build.sh: FATAL /$rel is mode $mode -- group/other-writable, and root reads or executes it" >&2
        OVERLAY_MODE_VIOLATIONS=$((OVERLAY_MODE_VIOLATIONS + 1))
    fi
done <<OVERLAY_MODE_LIST
$(find "$OVERLAY_DIR" -type f | sort)
OVERLAY_MODE_LIST
if [ "$OVERLAY_MODE_VIOLATIONS" -ne 0 ]; then
    echo "build.sh: $OVERLAY_MODE_VIOLATIONS overlay file(s) left group/other-writable -- refusing to ship a local root privilege escalation. Add the missing path to the chmod block in the overlay-install chroot step above." >&2
    exit 1
fi
log "Overlay file modes OK (nothing the overlay owns is group/other-writable)"
fi

# --- 7. Unmount, fsck, shrink, recompress ---------------------------------
log "Unmounting for fsck"
umount "$ROOT_MNT/dev"
umount "$ROOT_MNT/sys"
umount "$ROOT_MNT/proc"
umount "$BOOT_MNT"
umount "$ROOT_MNT"

log "Filesystem check (must pass clean before this is trusted on a real SD card)"
e2fsck -f -y "$ROOT_LOOP"

log "Zeroing free blocks for better compression (best-effort, bounded)"
# zerofree only improves the xz compression ratio -- it isn't required
# for a correct image, unlike e2fsck above. It produces no output for a
# long stretch while scanning every block on a ~7GB filesystem, which hit
# a "no output for too long" kill on this environment's background-task
# runner twice in a row with nothing else running concurrently. Bound it
# with `timeout` and continue without it if it doesn't finish in time,
# rather than let a pure size optimization take down the whole pipeline.
timeout 300 zerofree "$ROOT_LOOP" || log "zerofree did not finish in time -- continuing without it (compression will be slightly larger, not incorrect)"

log "Shrinking filesystem to minimum + slack"
MIN_BLOCKS="$(resize2fs -P "$ROOT_LOOP" 2>&1 | grep -oE '[0-9]+$')"
BLOCK_SIZE="$(dumpe2fs -h "$ROOT_LOOP" 2>/dev/null | awk '/Block size/{print $3}')"
# 256MB slack so first boot's filesystem resize (raspberrypi-sys-mods'
# rpi-resize, already present in this base image) has room to expand into
# on the real SD card, and isn't starting from a filesystem sized exactly
# to its current contents with zero headroom.
SLACK_BLOCKS=$(( 256 * 1024 * 1024 / BLOCK_SIZE ))
NEW_BLOCKS=$(( MIN_BLOCKS + SLACK_BLOCKS ))
resize2fs "$ROOT_LOOP" "${NEW_BLOCKS}"
NEW_ROOT_SIZE=$(( NEW_BLOCKS * BLOCK_SIZE ))

losetup -d "$ROOT_LOOP"
losetup -d "$BOOT_LOOP"
trap - EXIT

log "Rewriting partition table + truncating image (in place -- no full-image copy)"
python3 - "$RAW_IMG" "$ROOT_OFFSET" "$NEW_ROOT_SIZE" <<'PYEOF'
import struct, sys
path, root_offset, new_root_size = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
new_root_sectors = (new_root_size + 511) // 512
new_end_byte = root_offset + new_root_sectors * 512

with open(path, 'r+b') as f:
    mbr = bytearray(f.read(512))
    # Find the 0x83 (Linux) partition entry and rewrite its sector count.
    for i in range(4):
        off = 446 + i*16
        if mbr[off+4] == 0x83:
            struct.pack_into('<I', mbr, off+12, new_root_sectors)
            break
    else:
        raise SystemExit("could not find root (0x83) partition entry")
    f.seek(0)
    f.write(mbr)
    f.truncate(new_end_byte)
print(f"truncated to {new_end_byte} bytes (root: {new_root_sectors} sectors from offset {root_offset})")
PYEOF
mv "$RAW_IMG" "$OUT_IMG"

log "Compressing"
# -v: periodic progress output, so a long silent stretch on a large file
# doesn't look identical to a hung process to anything watching for output.
# xz's own default output path (${OUT_IMG}.xz) is already exactly $OUT_XZ
# -- no rename needed (an earlier revision tried to `mv` it onto itself,
# which fails with "are the same file").
# --memlimit-compress: xz -T0's auto-thread mode otherwise self-limits to
# ~25% of detected RAM by default (confirmed live: it silently dropped
# from 6 threads to 1 on a host with plenty of free memory, turning a
# multi-core box into a single-threaded compression run). 80% is
# generous headroom while still leaving room for the rest of the system.
xz -T0 -9 -v -f -k --memlimit-compress=80% "$OUT_IMG"
rm -f "$OUT_IMG" 2>/dev/null || true

log "Done: $OUT_XZ"
ls -lh "$OUT_XZ"
