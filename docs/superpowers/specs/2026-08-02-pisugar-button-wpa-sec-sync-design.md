# PiSugar S button input + wpa-sec sync durability

**Date:** 2026-08-02
**Status:** Design approved, pending implementation plan
**Hardware target:** Raspberry Pi Zero 2W + PiSugar S / S Plus + Waveshare 2.13" V4 e-ink

## Problem statement

Three defects, one shared root cause: state that must outlive a power cut is
being kept somewhere that does not, and work that must happen when the device
regains connectivity is being triggered at a moment when it never has any.

1. **The PiSugar S button is nearly useless.** Its only bound action that does
   anything is a long-press shutdown. The short-press action fires
   `blueducky inject`, a plugin disabled by default, so on a stock unit the
   button has exactly one function.
2. **Handshakes captured offline are never uploaded to wpa-sec.** The plugin
   uploads once, at capture time. A pwnagotchi is offline while capturing by
   definition, so in normal use the upload always fails and is never retried.
3. **Battery telemetry is impossible on this board and the code does not know
   it.** `pisugarx.lua` polls a PiSugar 3 I2C address every epoch on hardware
   that has no I2C at all, logging a failure line each time into a RAM-backed
   log mount.

## Hardware constraints (non-negotiable)

Per PiSugar's own documentation for the S series
(<https://docs.pisugar.com/docs/product-wiki/battery/pisugar-s-series>):

- **The S series does not support data communication.** There is no I2C
  address, no fuel-gauge chip, no `pisugar-server` telemetry. Battery
  percentage is not obtainable in software. Any design that reports battery
  level on this board is reporting a fabrication.
- **The button is wired to SCL (BCM GPIO3)** and works by pulling that line
  low.
- **The board's auto-power-on switch must be physically OFF.** With it ON, SCL
  is held low while charging. This is a hardware switch; no software change can
  compensate for it. It is documented for the operator, not handled in code.

Because GPIO3 is also I2C1 SCL, and because nothing else in this stack uses
I2C (the panel is SPI; `memtemp` and `ups_lite` are disabled), the build
disables I2C1 (`dtparam=i2c_arm=off`) so the kernel does not own the line.

## Non-goals

- Battery percentage, charge state, or low-battery shutdown. Physically
  impossible on the S series (see above).
- Adding a TLS-capable HTTP client to the Rust workspace. `ureq` is
  deliberately pinned `default-features = false` (no TLS) to keep ARMv6
  cross-compilation free of native dependencies, consistent with the
  fontdue-over-FreeType and ed25519-dalek-over-OpenSSL choices already made.
  HTTPS stays in `curl`, on-device.
- Rewriting the Lua plugin system. Plugins keep owning transport.
- Any change to the capture pipeline itself.

## Architecture

**Rust owns queue state; Lua owns transport.**

The queue is a first-class Rust-owned artifact because three separate
consumers must read it (e-ink screen, web UI, and the drain loop). A
Lua-authored format would force all three to reverse-engineer it. Conversely,
HTTPS stays in Lua because `curl` on the device already has a working TLS
stack and Rust does not.

```
capture ──► Rust: upload_queue.enqueue(service, pcap_path)
                        │
                        ├──► /var/lib/pwnghost/uploads/<service>.tsv  (SD card)
                        │
    online ──► on_internet_available ──► Lua plugin
                        │                  queue_claim(service, N)
                        │                  curl upload (TLS)
                        │                  queue_mark(service, path, status)
                        │
            web UI ◄────┴────► e-ink screen 3
```

---

## Component 1: Button input

### Ownership move: shell script to Rust task

`gpio_buttons.lua` spawns a detached `nohup sh` loop that measures hold
duration with `sleep 1`. That design cannot be stopped or reconfigured after
start, has one-second resolution, has no debounce, and — decisively — a
detached shell process has no channel through which to tell the in-process
e-ink display to change screens.

The watcher becomes a `tokio` task in `crates/pwnghost-rs`, claiming the line
via `linux-embedded-hal`'s `gpio_cdev` feature. **This feature is already
enabled in the workspace manifest; no new dependency is introduced.**

### Gesture classification

Blocks on falling edges (near-zero idle CPU on a Zero 2W), then classifies
with millisecond resolution:

| Gesture | Condition | Action |
|---|---|---|
| `SingleTap` | release < 400 ms, no second edge within 400 ms | advance e-ink screen |
| `DoubleTap` | second falling edge within 400 ms of the first release | spawn `pwnghost-rs blueducky inject` |
| `LongHold` | line still low at `long_press_secs` (default 3) | safe shutdown, fired on threshold, not on release |

- Debounce: a 30 ms ignore window after each edge. The current shell version
  has none, so one mechanical press can register as several.
- Events are delivered over an `mpsc` channel to the main loop, which already
  owns both the display and the agent.
- `DoubleTap` continues to self-gate: the `blueducky inject` CLI checks
  `[plugins.blueducky].enabled` itself, so the gate lives in exactly one
  place and a disabled plugin makes the gesture a fast no-op. Moving BLE
  injection from single to double tap also removes the risk of a stray tap
  triggering it.

### Configuration

`gpio_buttons.lua` is deleted; this is no longer a plugin. Its keys move to a
top-level `[buttons]` section:

```toml
[buttons]
enabled = false        # opt-in: requires the physical board
pin = 3                # BCM GPIO3, the PiSugar S button line
long_press_secs = 3
double_tap_ms = 400
debounce_ms = 30
```

Removing `gpio_buttons` from `PluginManager::BUILTINS` requires the matching
removal from `default_plugins()` in `crates/config/src/schema.rs`; those two
lists are documented as needing to stay in sync. The existing test
`test_default_gpio_buttons_targets_pisugar_s_button` is replaced by an
equivalent assertion against `[buttons]`.

A `buttons = on|off` flag is added to `pwnghost.conf` on the FAT boot
partition, matching the existing kill-switch idiom in `bootcfg.rs`, so a
misbehaving watcher can be disabled by editing a text file on any PC without
reflashing.

### I2C1 conflict: resolved, not warned about

The build sets `dtparam=i2c_arm=off`. The runtime check that
`gpio_buttons.lua:106` performs is kept, but as a real diagnostic: if the line
cannot be claimed at startup, that surfaces as a logged startup error and a
visible UI error state, instead of the silent nothing it produced before this
project added the warning.

### Verification honesty

`gpiomon` flag syntax in the current shell watcher was never confirmed on
hardware. The Rust rewrite removes the dependency on `gpiomon`/`gpioget`
entirely by using the cdev interface directly, which eliminates the
libgpiod-1.6-vs-2.x flag ambiguity. Gesture timing thresholds still require
on-device confirmation before being described as verified, per this project's
standing rule against claiming hardware verification without on-device
evidence.

---

## Component 2: E-ink info screens

Screen index lives in agent state. A `SingleTap` advances it modulo the screen
count and triggers exactly one refresh. After 30 s with no tap the index
returns to 0, so the panel is never left parked on a data screen.

| # | Screen | Contents |
|---|---|---|
| 0 | Face | Current behaviour, unchanged |
| 1 | Session | Uptime, epoch count, APs seen, handshakes this session, CPU/MEM/temp |
| 2 | Network | wlan0 and usb0 addresses, SSH reachability, current channel, bettercap state |
| 3 | wpa-sec | Queue depth, last sync time, total cracked, latest cracked SSID + password |

Screen 3 is present in the cycle only when `[plugins.wpa_sec].enabled` is
true; with the plugin off the cycle is three screens, not four, so a tap never
lands on a permanently empty panel.

Refreshes occur on tap and on sync-state change only, never on a timer. This
preserves the event-driven (`ui.fps=0`) behaviour that on-hardware testing
established: a previous per-tick animated variant flashed the panel too
aggressively and was reverted.

Screens 1–3 render as plain labelled text rows reusing the existing
`layout.rs` TTF helpers. No new font assets.

---

## Component 3: Upload queue

### Store

`crates/pwncore/src/upload_queue.rs`. One file per service:

```
/var/lib/pwnghost/uploads/wpa-sec.tsv
/var/lib/pwnghost/uploads/wigle.tsv
/var/lib/pwnghost/uploads/ohcapi.tsv
```

SD card, never the zram mount. Line-oriented, tab-separated:

```
status <TAB> attempts <TAB> last_attempt_unix <TAB> path <TAB> note
```

| Status | Meaning | Retried? |
|---|---|---|
| `pending` | queued, not yet accepted | yes |
| `done` | server accepted it | no |
| `rejected` | server parsed it and found it unusable | no |
| `gone` | source file no longer exists | no |

Rewrites use tmp+rename **within the same directory**, so the rename never
crosses a filesystem boundary. (A cross-device rename is the exact failure
this project already hit once in the capture pipeline; the constraint is
recorded here so the implementation does not rediscover it.)

Compaction runs on load: `done` and `gone` rows older than a retention window
(default 30 days) are dropped, bounding file growth.

Concurrency: the queue is held behind an `Arc<Mutex<..>>` shared with the Lua
host. `mlua` is built with the `send` feature, so Rust-backed functions
capturing it can be registered as Lua globals.

### Enqueue

Rust enqueues at capture time, at the same site that dispatches
`on_handshake`. This is the core fix: a handshake is queued **whether or not
the plugin ran, and whether or not the device was online.** Enqueue is
idempotent on `path`, so a replayed capture does not duplicate a row.

### Drain

Two Rust-backed Lua globals, shared by all three upload plugins:

- `queue_claim(service, max)` — returns up to `max` rows that are `pending`
  *and* past their backoff deadline, stamping `attempts` and
  `last_attempt_unix` on each before returning.
- `queue_mark(service, path, status, note)` — records the outcome.

Plugins call these from `on_internet_available`.

There is deliberately **no `claimed` status**. A row stays `pending` until it
is explicitly marked, so a crash or power cut mid-drain strands nothing — the
row is simply picked up again on the next trigger. What prevents an immediate
re-claim is the `last_attempt_unix` stamp written at claim time: retry uses
exponential backoff derived from `attempts` (capped at ~1 h), so a
persistently unreachable service does not hammer the link on every trigger,
and a claim that never reports back is naturally retried one backoff interval
later. The cost of this simplicity is that a genuinely successful upload whose
`queue_mark` was lost to a power cut will be uploaded once more; wpa-sec
deduplicates server-side, so a repeat submission is harmless.

---

## Component 4: Three bugs blocking any sync at all

### 4.1 The drain trigger effectively never fires

`crates/pwnghost-rs/src/main.rs:1796` places the connectivity check *inside*
`if let Some(ref d) = display`, and calls the hook only on the rising edge
(`online && !was_online`). Two consequences:

- A headless unit (display disabled, or `display = off` in `pwnghost.conf`)
  never fires `on_internet_available` at all.
- A unit that boots online and stays online fires it exactly once per session.
  Handshakes captured after that moment are never drained.

**Fix:** move the check out of the display block into the main loop, and fire
the hook on a fixed cadence (default 60 s) whenever online, rather than only
on the transition. Rising-edge logging is kept for the human-readable
"Internet available" line; the *hook* is decoupled from it.

### 4.2 HTTP 200 is treated as success

wpa-sec returns HTTP 200 with an error body when a capture is unusable.
`wpa_sec.lua:115` passes `-o /dev/null`, discarding the body, so an unusable
capture is recorded as uploaded. Upstream
(`pwnagotchi/plugins/default/wpa-sec.py`) checks that the first line of the
response begins with `hcxpcapngtool`.

**Fix:** capture the response body, check the first line, and mark
non-conforming responses `rejected` rather than `done` — which both stops the
false "uploaded" reporting and stops infinite retries of a file the server
will never accept.

### 4.3 The potfile is overwritten, and has no timestamps

Two separate problems:

- `wpa_sec.lua:76` renames the freshly downloaded file over the previous one.
  Any credential no longer present in the account response disappears locally.
- `crates/ui/web/src/api.rs:118` hardcodes `cracked_at: 0` for every wpa-sec
  row, so the UI cannot order them and "latest cracked password" is
  unanswerable.

**Fix:** the store moves to `/var/lib/pwnghost/wpa-sec/potfile` and downloads
are **merged**, keyed on `(bssid, ssid)`, with a locally recorded `first_seen`
timestamp for rows not previously present. Merging is what makes "bring all
the previous cracked credentials" true: entries persist locally even after
they drop off the remote account. `first_seen` is what makes screen 3's
"latest password" well-defined.

Download cadence moves off `epoch % 60` — which fires blind to connectivity
and discards the result on failure — onto `on_internet_available`, with a
minimum interval (default 1 h, matching upstream's `download_interval`).

---

## Component 5: Visibility

### E-ink

A transient status line, `uploading wpa-sec (2/7)`, is shown while a drain is
in progress and cleared when it finishes. This is a real event, so it does not
violate the event-driven refresh rule.

### Web UI

A wpa-sec panel served from the existing API plumbing:

- `GET /api/uploads/<service>` — pending / done / rejected / gone counts, last
  sync timestamp, last error string.
- `GET /api/wpa-sec/cracked` — extended with the real `first_seen` timestamp
  now that one exists.
- `POST /api/wpa-sec/sync` — manual drain trigger, backing a "Sync now" button.

The panel shows counts, last sync, last error, the latest cracked credential,
and the full cracked table.

### Screen 3

Queue depth, last sync, total cracked count, latest cracked SSID and password.

---

## Component 6: pisugarx.lua

Currently probes I2C `0x57` every epoch and, on failure, writes a line to
stderr **every epoch** — unbounded log growth into a 50 MB RAM-backed log
mount, on hardware that can never answer.

Rewritten as a one-shot board detect at startup:

1. Probe `0x57` (PiSugar 3) and `0x75` (PiSugar 2).
2. If one answers, read battery from that board's register map and report
   normally each epoch.
3. If neither answers, log **once** — `"PiSugar S series or no board detected:
   no battery telemetry available"` — and become a permanent no-op for the
   rest of the process lifetime.

No per-epoch I2C traffic and no log spam on the S series, while remaining
correct if the operator later swaps in a PiSugar 2 or 3. Note the plugin will
not detect an S board specifically — the S is indistinguishable from "no board
attached" over I2C, because it has no I2C. The message says so honestly rather
than claiming a detection it cannot make.

---

## Component 7: Persistence sweep

Audit of every plugin writing to a zram-backed mount.

| Path | Verdict | Reason |
|---|---|---|
| `auto_backup` → `/var/log/pwnghost/backups` | **Move** to `/var/lib/pwnghost/backups` | That is the 50 MB zram *log* mount. Tarballs in a RAM disk will exhaust the budget, and a backup that does not survive power loss is not a backup. |
| `cache` → `/var/tmp/pwnghost/plugin_cache.txt` | **Move** to `/var/lib/pwnghost/cache/` | Competes with bettercap pcap staging for the same 10 MB. |
| `blueducky.json` attempt history | **Move** to `/var/lib/pwnghost/` | Attempt history should outlive a reboot. `BLUEDUCKY_STATE_PATH` in `api.rs:464` and the path in `crates/blueducky/src/lib.rs:26` must move together. |
| `gps` last fix | **Move** to `/var/lib/pwnghost/` | Last-known-fix is useful across boots. |
| `wigle` upload CSV | **Leave** | Written, uploaded, deleted within one call. Genuinely scratch. |
| `ohcapi` payload | **Leave** | Same. |
| `logtail` snapshot | **Leave** | Regenerated from the live log each epoch. |
| `session_stats` | **Leave** | Per-session by definition; volatile is correct. |

### The `rsync --delete` hazard

`tools/rebase-jayofelony/overlay/usr/local/bin/rsync-zram.sh` runs

```sh
rsync -a --delete "$DATA_DIR/" "$PERSISTENT_DATA/"
```

every 10 seconds. `zram-setup.sh` restores the mount from `$PERSISTENT_DATA`
at boot, so in the normal case data survives. But if `zram-data.service` ever
fails — module load failure, `mkfs` failure, mount failure, or `rsync` absent
during restore — the mount is empty or missing, and the next 10-second tick
mirrors that emptiness over the only persistent copy, destroying it
permanently.

**Fix:** guard each sync. Refuse to run when the source is not a mountpoint
(`mountpoint -q`) or is empty while the destination is not. Log loudly and
exit non-zero instead of deleting.

This guard matters independently of the path moves above, because it protects
everything still legitimately living on those mounts.

---

## Testing

Unit-testable on the Windows dev host (no hardware required):

- Queue: enqueue idempotency, status transitions, stale-claim recovery,
  compaction retention, atomic-rewrite durability, backoff schedule.
- Potfile merge: new rows get `first_seen`; existing rows keep theirs; rows
  absent from a later download survive; malformed lines are skipped, not fatal.
- wpa-sec response classification: `hcxpcapngtool…` → `done`; any other 200
  body → `rejected`; transport failure → stays `pending`.
- Gesture classifier: driven by a synthetic edge-timestamp sequence, with no
  GPIO involved. Covers debounce, single/double discrimination at the 400 ms
  boundary, and long-hold firing on threshold rather than release.
- Screen cycling: index advance, wraparound, 30 s auto-return.
- `rsync-zram.sh` guard: shell-level test against an empty and a
  non-mountpoint source.

Requires hardware, and must not be described as verified until run on-device:

- Real GPIO3 edge capture and gesture timing with the physical button.
- E-ink rendering of screens 1–3.
- End-to-end drain against the live wpa-sec service.
- Confirmation that `dtparam=i2c_arm=off` frees the line as expected.

## Operator documentation

The auto-power-on switch requirement is a physical prerequisite with no
software fallback. It must be stated in the config comments for `[buttons]`
and in the build's README, because a unit with that switch ON will hold SCL
low while charging and the button will appear broken with no diagnosable
software cause.

## Open risks

- Gesture thresholds (400 ms double-tap, 30 ms debounce) are starting values
  chosen from convention, not measurement. They are config-exposed so they can
  be tuned on-device without a rebuild.
- Disabling I2C1 is safe for this stack today, but forecloses adding an I2C
  peripheral later without revisiting the button pin.
- Moving `blueducky.json` changes a path referenced from two crates; both
  references must move in the same commit or the web UI silently reads a stale
  location.
