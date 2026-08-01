# WebUI + Plugin Hybrid Revamp

## Overview

The agent is now stable (see `docs/parity/HANDOFF-2026-07-30-stability-and-rust-parity.md`
and the 2026-08-01 watchdog/capture fixes): 22+ min uptime, `NRestarts=0`,
capturing real handshakes, lighter than the Python reference (29MB RSS vs
44MB). What's broken now is entirely above that layer: the web UI shows almost
nothing useful, several built-in plugins are non-functional or silently
broken, and there's no path for community (Python) pwnagotchi plugins to run
at all.

This spec covers a hybrid architecture (Rust core + a Python plugin sidecar as
infrastructure), a full web UI revamp, fixes to specific broken plugins found
by live audit, and one new plugin. It does **not** cover porting any specific
community plugin by name — the sidecar is built as infrastructure for future
use, not populated with speculative ports this round.

## Motivation (findings from live device audit, 2026-08-01)

All verified via SSH against the running device (`pi@10.0.0.2`) and source
inspection, not assumed:

- `AppState.handshakes_list` was declared, read by `/api/handshakes`, and
  **never assigned anywhere in the codebase** — the endpoint could only ever
  return `[]`. Fixed same-day; not part of this spec, noted for continuity.
- `peers` was structurally pinned at 0: `build.sh` deleted pwngrid's binary
  and unit, and `agent::MeshManager` (a complete IE codec) had nothing
  feeding it real data (`main.rs`'s own comment: *"NOTE: nothing calls
  `update_peer()` with real data"*). Also fixed same-day.
- `blueducky` reports `"last_error":"HID control channel: bad MAC octet:
  invalid digit found in string"` on every attempt. Root cause: the
  `bluetoothctl devices` output parser takes the literal word `Device` as
  the MAC address instead of the field after it.
- `gpio_buttons` (PiSugar S button → blueducky trigger) never fires, not
  even the error case. The plugin's own header documents the likely cause:
  BCM GPIO3 is shared with I2C1 SCL; if `i2c_arm` is on, the kernel owns
  the line and `gpiomon` cannot claim it. Needs on-device confirmation.
- `auto_update` has no real update channel on any real deployment (no
  installer convention creates a git checkout on-device) — it is a
  permanent no-op that only ever logs once.
- `auto_tune` only logs a busy/quiet heuristic to stderr; it changes no
  agent behavior. Its own comments admit this.
- `pwncrack` (local hashcat cracking) is correctly implemented and
  correctly wired to `/api/cracked` — it is disabled only because hashcat
  isn't installed on the image (`build.sh` never adds it).
- `wpa-sec` is correctly implemented — empty only because the device has
  no working route out (BT tether dead, `usb0` not NAT'd). Diagnosed and
  partially fixed same-day (route priority); host-side ICS is still
  required for it to actually work end-to-end.
- The web UI's only substantive control is deletion; there is no loot view,
  no plugin status/error surface, no terminal, no log viewer.

## Non-goals

- Porting specific named community plugins. The sidecar is built as
  infrastructure; population is future work, scoped when a real plugin is
  named.
- OTA / self-update. `auto_update` is cut, not replaced with a fake
  capability — see "auto_update" below for what does ship instead.
- Full pwnagotchi Python API compatibility (`pwnagotchi.ui.components`
  custom e-ink widgets, arbitrary `agent` method surface). The sidecar
  implements a defined hook subset (see Architecture); anything outside it
  fails to load with a clear "unsupported: uses X" error, not a crash.
- Authentication. Explicit user decision: web UI (including the new
  terminal) stays unauthenticated. The existing Basic Auth middleware is
  kept wired and config-driven (empty username = off, matching current
  behavior) so enabling it later is a one-line config change, not a
  rebuild. **Accepted risk, recorded once here:** anyone who can reach port
  8080 — over the BT tether or the USB/RNDIS link — can read captured
  handshakes and cracked passwords in plaintext, edit config, reboot the
  device, and (new in this spec) get an interactive root shell via the
  terminal. This is the user's explicit choice for this device's threat
  model, not an oversight.

## Architecture

### Process topology

Three processes, one externally-visible port (8080):

- **`pwnghost-rs`** (Rust, existing) — bettercap control, capture pipeline,
  e-ink, systemd watchdog, main `select!` loop, web server. Gains: PTY
  terminal, log streaming, per-plugin error tracking, the auto-tune
  feedback hook.
- **`pwnghost-plugind`** (Python 3.9, new, its own systemd unit,
  `Restart=always`) — hosts community-style plugins implementing a defined
  hook subset. Python 3.9.2 + pip is already present on the base image
  (confirmed live: `python3 -m pip --version` succeeds, 319MB RAM free, 48GB
  disk free). Plugins live in `/etc/pwnghost/plugins/`.
- **The 19 existing Lua plugins are unchanged in mechanism** — still run
  in-process via `mlua`, still the right place for built-ins. Lua is for
  built-ins; the sidecar is for the ecosystem.

### IPC contract

Unix socket `/run/pwnghost/plugind.sock`, newline-delimited JSON.
Agent→sidecar events are **fire-and-forget through a bounded `mpsc` queue**:
if the sidecar is dead, restarting, or slow, the agent drops the event (after
logging once) rather than blocking. No code path from the main `select!` loop
may `.await` a socket round-trip to the sidecar directly — this is
non-negotiable given the ping/webhook lock incidents already fixed this
session. A background task owns the actual socket I/O and is the only thing
that talks to it.

### Plugin API surface (sidecar)

Implemented, matching real pwnagotchi's most-used hook set:

| Hook | When |
|---|---|
| `on_loaded` | Plugin loaded |
| `on_ready` | Startup, after agent init |
| `on_internet_available` | Offline→online transition |
| `on_handshake` | Handshake captured |
| `on_epoch` | Epoch boundary |
| `on_webhook` | HTTP request to `/plugins/<name>/*` |
| `on_ui_update` | Status tick (throttled, not every loop iteration) |

Not implemented: `on_ui_setup`/custom e-ink drawing (our display layout is
Rust-owned and fixed-position — letting arbitrary plugins draw on it is a
separate design problem), and the full `pwnagotchi.*` module surface beyond
what these hooks need. A plugin using unsupported surface fails to load with
`unsupported: uses <thing>` at load time, not a runtime crash.

### Web proxying

The Rust server proxies `/plugins/<name>/*` to the sidecar's HTTP listener
(loopback-only), so a sidecar plugin shipping its own page renders inside the
one UI on the one port, same as the existing Lua `on_webhook` route pattern
(`crates/ui/web/src/api.rs::plugin_webhook`, `server.rs:48`).

## Plugin fixes

### `auto_update` — cut

Removed from the default-enabled plugin set (file kept for reference/dev use,
not loaded by default). There is no honest "checking for an update" story
without a packaged install path; running it every epoch is dead weight,
matching the user's own assessment.

### `auto_tune` — real closed-loop tuning

New mechanism, following the existing `on_webhook` global-readback pattern
(`crates/agent/src/plugins.rs`): after `on_epoch` executes, `PluginManager`
reads back optional Lua globals `tune_hop_recon_time`, `tune_min_recon_time`,
`tune_max_recon_time`. If set, the main loop's epoch arm applies them for
subsequent epochs via the existing bettercap `wifi.recon` command channel
(`crates/pwnghost-rs/src/main.rs`, same call site as the existing recon
re-assert).

**Clamping is mandatory and non-configurable-by-plugin:** all three tuned
values are clamped into `[min_recon_time, max_recon_time]`
(`crates/config/src/schema.rs:420-426`) — a deliberate reuse of those existing
bounds as the sane-dwell-time envelope, not an existing invariant of the
schema (`hop_recon_time` is not otherwise constrained to sit between them; it
governs per-channel dwell, while `min_recon_time`/`max_recon_time` bound total
recon duration — this spec repurposes them as tuning guardrails specifically
to avoid adding new config keys). No new config keys, and a misbehaving
plugin cannot push the agent into a pathological (near-zero or unbounded)
dwell time. A plugin that doesn't set these globals leaves timing unchanged
(current behavior preserved by default).

### `pwncrack` — complete it, safely

1. Add `hashcat` to `build.sh`'s package install list.
2. Change the invocation from a plain child of `pwnghost-rs.service` to
   `systemd-run --scope -p MemoryMax=256M -- hashcat ...`. This is the load-
   bearing fix: today hashcat runs as a child inside the agent's own
   `MemoryMax=200M` cgroup, so a large wordlist (rockyou-scale) risks an
   OOM-kill of the *entire agent process*, not just the cracking job — the
   exact failure class eliminated earlier this session. A separate
   transient scope means a wordlist that's too big kills only itself.
3. No change to the existing 60s timeout, JSON output format, or
   `/api/cracked` wiring — all already correct.

### `gpio_buttons` — diagnose and report, don't fail silently

`on_ready` checks whether I2C1 is active (`dtparam=i2c_arm` in
`/boot/config.txt`) before attempting to claim GPIO3 via `gpiomon`. If
active, log a clear, actionable warning (which pin/switch to change) via the
new per-plugin `last_error` surface (see WebUI: Plugins) instead of the
current silent nothing. If `gpiomon` itself is missing (`libgpiod-utils` not
installed), same treatment.

### `blueducky` — fix the parser

`bluetoothctl devices` output is `Device <MAC> <name>`. The parser currently
takes the literal token `Device` as the MAC. Fix: skip the leading `Device`
token, parse field 2 as the MAC, remainder as name. Unit-testable as a pure
string-parsing function independent of any Bluetooth hardware.

### New: `notify`

Webhook/ntfy/Telegram notification on real events (handshake captured,
password cracked, level up), config-selected transport. Implemented in Lua
using the exact same `io.popen("curl ...")` pattern already proven in
`wpa_sec.lua` — no new native hooks, no sidecar dependency, ~40 lines.

## WebUI

One page, four views, plus a terminal and a live log tail, served from the
existing Rust web server. No new auth (see Non-goals).

### Live
Current channel, AP list with signal/client counts, current attack target,
mood/face, epoch counter, and the activity feed (already fixed this session
via the WebSocket replay buffer — this section documents the consuming UI,
not that fix).

### Loot
- Handshake table: SSID, BSSID, captured-at, cracked status. Backed by the
  now-populated `handshakes_list` / `/api/handshakes`.
- Local crack results (`pwncrack`): password, wordlist name, attack mode,
  duration — all fields the plugin already writes to its JSON output but
  the UI never showed.
- wpa-sec results: `/api/wpa-sec/cracked`, already correctly implemented.
- Download links for `.pcapng`/`.22000`.

### Plugins
List of all plugins (Lua + sidecar), enable/disable toggle (existing
`/api/plugins/:name/toggle`), per-plugin options editor (existing
`/api/plugins/:name/options`), and — new — a `last_error` field per plugin,
added to the existing `PluginInfo` struct (`crates/ui/web/src/api.rs:130`)
and updated whenever any hook invocation fails. This is what turns the
blueducky/gpio_buttons class of silent failure into something visible in the
UI instead of only `journalctl`.

### Health
Temp/RAM/CPU/uptime (data already collected), SDIO/BT link state, mesh peer
list (already fixed this session via the pwngrid client), systemd service
status for `pwnghost-rs`/`bettercap`/`pwngrid-peer`, `config.toml` editor
(existing `/api/config`), reboot (existing `/api/reboot`).

### Terminal
Real PTY (`portable-pty` crate, new dependency) running `bash`, streamed over
a new `/ws/terminal` WebSocket route to an xterm.js front end. Served by
axum's own task pool — structurally outside the agent's `select!` loop, so a
terminal session cannot stall the watchdog.

### Logs
Live tail of `journalctl -f -u pwnghost-rs -u bettercap -u pwngrid-peer -o
short-iso`, spawned as a `tokio::process::Command` with piped stdout, streamed
over a new `/ws/logs` route, killed on client disconnect. Same isolation
rationale as Terminal.

## Data flow summary

- `/ws` (existing) — session/status/activity broadcast, now with replay
  buffer (already shipped).
- `/ws/terminal` (new) — bidirectional PTY bytes.
- `/ws/logs` (new) — one-directional journalctl tail.
- `/plugins/:name/*` (new) — reverse-proxied to the sidecar's loopback HTTP
  listener.
- Agent → sidecar: bounded `mpsc` → background task → Unix socket,
  fire-and-forget from the main loop's perspective.
- Auto-tune: Lua globals read back after `on_epoch`, clamped, applied via
  existing bettercap command path.

## Error handling

- hashcat isolated in its own `systemd-run` scope (see `pwncrack` above) —
  cannot OOM the agent.
- Per-plugin `last_error` captured on every hook failure (Lua and, later,
  sidecar), surfaced in `/api/plugins` and the Plugins UI view.
- Sidecar unreachable/crashed: events silently drop after one log line;
  `Restart=always` brings it back; the agent never blocks waiting for it.
- Terminal/log child processes: killed on WebSocket disconnect, never
  orphaned.
- Auto-tune values always clamped to existing config bounds; absent globals
  = no behavior change (safe default).

## Testing

**Unit-testable off-device (no hardware needed):**
- Auto-tune clamp logic (pure function: input suggestion + config bounds →
  clamped value).
- Per-plugin `last_error` capture path.
- blueducky's `bluetoothctl devices` line parser (pure string function,
  extractable and testable independent of any Bluetooth hardware).

**Requires hardware — flash-verify checklist:**
- Terminal opens a real shell over the browser; commands run; session
  closes cleanly on tab close.
- gpio_buttons: button press produces either a real blueducky trigger or a
  visible, specific error in the Plugins view — never silence.
- hashcat cracks a known test handshake+wordlist pair within the configured
  timeout, without affecting `pwnghost-rs.service`'s own memory (verify via
  `systemd-cgtop` or `/sys/fs/cgroup` during the run).
- `notify` plugin fires a real webhook on a test handshake.
- pwngrid peers populate on a two-device test (already-shipped code, not
  new to this spec, but worth including in the same verification pass).

## Suggested implementation phasing

(Detailed task breakdown belongs to the implementation plan, not this spec —
this is a suggested order, not a commitment.)

1. Small, independently-verifiable fixes first, so there's a visibly-working
   device before the larger build: blueducky parser, gpio_buttons I2C check,
   pwncrack + hashcat + scope isolation, auto_update removal.
2. Sidecar infrastructure: process, socket protocol, hook subset, proxy
   route — with zero plugins installed, just proving the plumbing.
3. WebUI revamp: four views + Plugins error surface, built against data
   that already exists (handshakes/peers were already fixed same-day).
4. Terminal + log streaming.
5. Auto-tune closed-loop hook + `notify` plugin.
