#!/bin/bash
# healthbeat.sh -- diagnostic-only. Writes a frequent (every ~5s), ring-buffer
# runtime health line to the FAT BOOT partition (/boot or /boot/firmware),
# fsynced immediately. This is deliberately independent of BOTH the Python
# pwnagotchi stack and pwnghost-rs -- it runs whether the daemon is up, mid-
# crash, or not started at all -- so it survives exactly the failure mode
# bootstage.txt/bootlog.txt were built for (a hard hang or reset with no
# clean shutdown), but at a much finer time resolution: bootstage.txt only
# has ~9 one-time startup milestones, nothing about ongoing runtime health.
#
# The critical field is `vcgencmd get_throttled`: the Pi SoC's own hardware
# undervoltage/thermal-throttle status register. This turns "is it a power
# supply problem" from a guess into a directly-observable fact -- if the
# under-voltage bits are set, that is the SoC itself reporting a brownout,
# independent of anything pwnagotchi/pwnghost-rs did.
#
# Diagnostic-only: writes to the boot partition every ~5s forever, which is
# real wear on the SD card's FAT allocation tables. Not meant to ship in a
# normal build -- installed here for an active lab debugging session (see
# build.sh's HEALTHBEAT gate).

if mountpoint -q /boot/firmware; then
    OUT=/boot/firmware/healthbeat.txt
elif mountpoint -q /boot; then
    OUT=/boot/healthbeat.txt
else
    exit 0
fi

MAX_LINES=60

decode_throttled() {
    local hex="$1"
    local val=$((hex))
    local flags=""
    [ $((val & 0x1)) -ne 0 ] && flags="$flags UNDERVOLTAGE_NOW"
    [ $((val & 0x2)) -ne 0 ] && flags="$flags FREQ_CAPPED_NOW"
    [ $((val & 0x4)) -ne 0 ] && flags="$flags THROTTLED_NOW"
    [ $((val & 0x8)) -ne 0 ] && flags="$flags SOFT_TEMP_LIMIT_NOW"
    [ $((val & 0x10000)) -ne 0 ] && flags="$flags UNDERVOLTAGE_OCCURRED"
    [ $((val & 0x20000)) -ne 0 ] && flags="$flags FREQ_CAPPED_OCCURRED"
    [ $((val & 0x40000)) -ne 0 ] && flags="$flags THROTTLED_OCCURRED"
    [ $((val & 0x80000)) -ne 0 ] && flags="$flags SOFT_TEMP_LIMIT_OCCURRED"
    [ -z "$flags" ] && flags=" ok"
    echo "$flags"
}

THROTTLED_RAW=$(vcgencmd get_throttled 2>/dev/null | sed 's/throttled=//')
THROTTLED_FLAGS=$(decode_throttled "${THROTTLED_RAW:-0x0}")
UPTIME=$(cut -d' ' -f1 /proc/uptime 2>/dev/null)
TEMP=$(vcgencmd measure_temp 2>/dev/null | sed 's/temp=//')
MEM=$(free -m 2>/dev/null | awk '/^Mem:/ {print $3"/"$2"MB"}')
LOADAVG=$(cut -d' ' -f1-3 /proc/loadavg 2>/dev/null)
# Match the daemon by how it is ACTUALLY invoked, not by a bare basename.
# The Rust cmdline is `/usr/local/bin/pwnghost-rs --config /etc/pwnghost/
# config.toml --log-level debug`, which does not end in `pwnghost-rs`, so the
# previous `pwnghost-rs$|pwnagotchi$' pattern matched nothing on every Rust
# flash and this line silently read `proc[none]` -- losing the one field that
# would have shown the wedge. Anchor on "name followed by a space or EOL"
# instead. Do NOT loosen this to a bare `pwnagotchi` substring: bettercap runs
# as `bettercap ... -caplet pwnagotchi-auto` and would match first.
PWNGHOST_PID=$(pgrep -f 'pwnghost-rs( |$)|pwnagotchi( |$)' | head -1)
PROC_INFO="none"
if [ -n "$PWNGHOST_PID" ]; then
    # `stat` is the diagnostic that matters for the watchdog wedge: D
    # (uninterruptible sleep) means blocked in the kernel on I/O -- a stuck
    # SPI/BUSY line, a wedged SDIO socket -- whereas R/S with the process
    # alive means a userspace stall (a `select!` arm overrunning the systemd
    # WatchdogSec budget). Those two have completely different fixes, and
    # without this column they look identical from outside.
    PROC_INFO=$(ps -o pid,stat,etimes,rss,%cpu -p "$PWNGHOST_PID" --no-headers 2>/dev/null | awk '{print "pid="$1" stat="$2" up="$3"s rss="$4"KB cpu="$5"%"}')
fi

LINE="$(date '+%Y-%m-%d %H:%M:%S') up=${UPTIME}s temp=${TEMP} mem=${MEM} load=${LOADAVG} throttled=${THROTTLED_RAW:-?}[${THROTTLED_FLAGS# }] proc[${PROC_INFO}]"

{ [ -f "$OUT" ] && tail -n "$((MAX_LINES - 1))" "$OUT"; echo "$LINE"; } > "${OUT}.tmp" 2>/dev/null
mv -f "${OUT}.tmp" "$OUT" 2>/dev/null
sync "$OUT" 2>/dev/null || sync

exit 0
