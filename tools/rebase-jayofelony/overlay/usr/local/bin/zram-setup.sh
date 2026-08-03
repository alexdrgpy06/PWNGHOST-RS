#!/bin/bash
# zram-setup.sh - Set up a zram device for RAM-backed storage.
# Usage: zram-setup.sh <name> <size> <mountpoint>
#
# name is either "log" (-> /var/log/pwnghost) or "data" (-> /var/tmp/pwnghost),
# matching pwnghost-rs's config.toml [fs.mounts.log]/[fs.mounts.data].

set -euo pipefail

NAME="$1"
SIZE="$2"
MOUNTPOINT="$3"

if [[ -z "$NAME" || -z "$SIZE" || -z "$MOUNTPOINT" ]]; then
    echo "Usage: $0 <name> <size> <mountpoint>"
    echo "Example: $0 log 50M /var/log/pwnghost"
    exit 1
fi

# Determine zram device number
if [[ "$NAME" == "log" ]]; then
    ZRAM_NUM=0
elif [[ "$NAME" == "data" ]]; then
    ZRAM_NUM=1
else
    echo "Unknown zram name: $NAME"
    exit 1
fi

ZRAM_DEV="/dev/zram$ZRAM_NUM"
PERSISTENT_DIR="/var/lib/pwnghost/$NAME"

echo "Setting up zram$ZRAM_NUM ($NAME, $SIZE) at $MOUNTPOINT"

# Load zram module if not loaded
modprobe zram num_devices=2

# Reset device
echo 1 > "/sys/block/zram$ZRAM_NUM/reset" 2>/dev/null || true

# Set compression algorithm
echo zstd > "/sys/block/zram$ZRAM_NUM/comp_algorithm"

# Set size
echo "$SIZE" > "/sys/block/zram$ZRAM_NUM/disksize"

# Format as ext4
mkfs.ext4 -F -L "pwnghost-$NAME" "$ZRAM_DEV" >/dev/null 2>&1

# Mount with noatime to reduce writes
mkdir -p "$MOUNTPOINT"
mount -o noatime,nodiratime,discard "$ZRAM_DEV" "$MOUNTPOINT"

# Restore whatever was synced out to persistent storage at the last clean
# shutdown / periodic rsync-zram.sh run, so logs/data survive a reboot
# instead of starting empty every time the zram fs is recreated from scratch.
if [[ -d "$PERSISTENT_DIR" ]]; then
    rsync -a "$PERSISTENT_DIR/" "$MOUNTPOINT/" 2>/dev/null || true
fi

# One-time migration: earlier builds kept durable state on the zram mounts,
# where it was only as safe as the periodic rsync mirror. Copy (never move) so
# a rollback to an older build still finds the old location. Only runs for the
# "data" device, since these all lived under the data mount's mirror.
if [[ "$NAME" == "data" ]]; then
    for pair in \
        "/var/lib/pwnghost/data/blueducky.json:/var/lib/pwnghost/blueducky.json" \
        "/var/lib/pwnghost/data/gps_fix.json:/var/lib/pwnghost/gps_fix.json" \
        "/var/lib/pwnghost/data/plugin_cache.txt:/var/lib/pwnghost/cache/plugin_cache.txt" \
        "/var/lib/pwnghost/data/wpa-sec/potfile:/var/lib/pwnghost/wpa-sec/potfile"; do
        src="${pair%%:*}"
        dst="${pair##*:}"
        if [[ -f "$src" && ! -f "$dst" ]]; then
            mkdir -p "$(dirname "$dst")"
            cp -a "$src" "$dst" 2>/dev/null || true
            echo "migrated $src -> $dst"
        fi
    done
    # auto_backup tarballs moved off the 50MB zram LOG mount.
    if [[ -d /var/lib/pwnghost/log/backups && ! -d /var/lib/pwnghost/backups ]]; then
        mkdir -p /var/lib/pwnghost/backups
        cp -a /var/lib/pwnghost/log/backups/. /var/lib/pwnghost/backups/ 2>/dev/null || true
        echo "migrated /var/lib/pwnghost/log/backups -> /var/lib/pwnghost/backups"
    fi
fi

# Set permissions
chmod 755 "$MOUNTPOINT"

echo "zram$ZRAM_NUM mounted at $MOUNTPOINT"
