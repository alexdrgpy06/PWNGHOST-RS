#!/bin/bash
# rsync-zram.sh - Periodically sync zram mounts to persistent storage, so a
# power loss (no clean shutdown, e.g. this device has no power button) only
# loses whatever changed since the last run of this timer.
#
# SAFETY: this uses `rsync --delete`, which makes the destination an exact
# mirror of the source. zram-setup.sh restores the mount from the persistent
# copy at boot, so in the normal case that is correct. But if zram-data.service
# ever fails (module load, mkfs, or mount failure), the source is empty or
# missing -- and mirroring that over the destination permanently destroys the
# only surviving copy of cracked credentials, queued uploads and logs.
# `sync_dir` therefore refuses to run when the source is missing, is not a
# mountpoint, or is empty while the destination is not.

set -uo pipefail

LOG_DIR="/var/log/pwnghost"
DATA_DIR="/var/tmp/pwnghost"
PERSISTENT_LOG="/var/lib/pwnghost/log"
PERSISTENT_DATA="/var/lib/pwnghost/data"

# Returns 0 (true) when the directory contains no entries at all.
dir_is_empty() {
    [ -z "$(ls -A "$1" 2>/dev/null)" ]
}

# sync_dir <source> <destination>
# Mirrors source onto destination, refusing every case where doing so would
# destroy data rather than preserve it.
sync_dir() {
    src="$1"
    dst="$2"

    if [ ! -d "$src" ]; then
        logger -t rsync-zram "REFUSING sync: source $src does not exist" 2>/dev/null
        echo "rsync-zram: refusing sync, source $src does not exist" >&2
        return 1
    fi

    # A live zram mount is always a mountpoint. If it is not one, the tmpfs
    # failed to mount and we are looking at the bare underlying directory.
    if command -v mountpoint >/dev/null 2>&1; then
        if ! mountpoint -q "$src"; then
            logger -t rsync-zram "REFUSING sync: $src is not a mountpoint" 2>/dev/null
            echo "rsync-zram: refusing sync, $src is not a mountpoint" >&2
            return 1
        fi
    fi

    if dir_is_empty "$src" && [ -d "$dst" ] && ! dir_is_empty "$dst"; then
        logger -t rsync-zram "REFUSING sync: $src empty but $dst is not" 2>/dev/null
        echo "rsync-zram: refusing sync, $src empty but $dst is not" >&2
        return 1
    fi

    mkdir -p "$dst"
    rsync -a --delete "$src/" "$dst/" 2>/dev/null || true
    return 0
}

main() {
    mkdir -p "$PERSISTENT_LOG" "$PERSISTENT_DATA"
    rc=0
    sync_dir "$LOG_DIR" "$PERSISTENT_LOG" || rc=1
    sync_dir "$DATA_DIR" "$PERSISTENT_DATA" || rc=1
    exit "$rc"
}

# Sourced by the test suite to unit-test sync_dir without performing a real
# sync. An environment variable, not a positional argument: passing arguments
# to `.` is a bash extension that dash (the default /bin/sh on Debian, Ubuntu
# and Raspberry Pi OS) silently ignores, which would let main() run for real
# and write to /var/lib/pwnghost during a test.
if [ "${RSYNC_ZRAM_SOURCE_ONLY:-}" != "1" ]; then
    main
fi
