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
infrastructure), a full web UI revamp, and fixes to specific broken plugins
found by live audit. It does **not** cover porting any specific
community plugin by name — the sidecar is built as infrastructure for future
use, not populated with speculative ports this round.

> **Implementation note (added after this spec was turned into plans):**
> the five implementation plans (`docs/superpowers/specs/003-plugin-fixes-
> hardening/` through `007-webui-blueducky/`) are the current source of
> truth for what actually gets built and in what shape — they were written
> after reading the real code this spec's author had not yet opened when
> writing it below, and found two of this spec's "gaps" don't exist:
> - **The Mesh view described below is a no-op.** The existing Dashboard's
>   peers table already has exactly the columns proposed for it (Name, MAC,
>   Ch, Mood, Lvl, Signal, HS, Seen). There is nothing to split out.
> - **The config schema editor described below is a no-op.** The existing
>   Config tab already generates a fully typed, nested, server-validated
>   form from the live config JSON — not a raw TOML textarea, which is what
>   this spec assumed.
>
> Both were dropped from the implementation plans rather than built
> redundantly. One real gap the plans do **not** cover was found instead:
> SDIO/BT link state and per-unit systemd service status (`pwnghost-rs`/
> `bettercap`/`pwngrid-peer`) have no dedicated display anywhere in the
> existing UI — worth a small follow-up plan, not addressed here.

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

## WebUI

One page, seven views (Live, Loot, Stats, Mesh, BlueDucky, Plugins, Health),
plus a terminal and a live log tail, served from the existing Rust web
server. No new auth (see Non-goals).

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
- **Export** (new): a `/api/loot/export` endpoint that zips the handshakes
  directory, `pwncrack`'s JSON results, and the wpa-sec potfile into one
  download, plus a CSV variant of just the handshake table. No new data —
  every source file already exists; this only adds packaging.

### Stats (new view)
Handshakes-over-time, level/xp progression, and epoch history as charts,
replacing "check the live snapshot repeatedly" with an actual trend view.
Backed entirely by `EpochTracker::history` (`crates/agent/src/epoch.rs:121`),
which already retains up to 1000 `EpochState` entries — `aps_found`,
`handshakes_this_epoch`, `total_handshakes`, `deauths_sent`,
`assoc_attempts`, `mood`, `timestamp` are all already there; this is a new
`/api/stats/history` endpoint serializing that existing structure, not new
state. **Known limitation, accepted for v1:** the history is in-memory only
and resets on restart — persisting it across restarts is real additional
work (needs a place in `RecoveryState`, `crates/agent/src/recovery.rs`) and
is deliberately deferred rather than bundled in here.

### Mesh (new view, split out of Health)
Per-peer detail — handshakes shared, level, mood, channel, signal, last
seen — one row per peer from the pwngrid client's existing `Peer` list
(`crates/pwncore/src/lib.rs:651`, fields already populated by
`crates/pwnghost-rs/src/pwngrid.rs`). This was a flat count buried in Health;
now its own view since pwngrid is real. Health's summary line becomes a link
into this view instead of an inline list.

### BlueDucky (new view)
Promoted from a bare enable/disable row in Plugins to its own view, directly
answering "proper feedback of what's happening":
- **Target picker.** `inject_once` already accepts `forced: Option<&smart::Target>`
  to bypass scan-and-auto-pick for `--local` (`crates/blueducky/src/lib.rs:173`).
  New: a `/api/blueducky/scan` endpoint surfaces the same `scan_targets()`
  candidate list to the browser, and `trigger_blueducky` gains an optional
  target parameter that threads through to that same `forced` parameter —
  extending an existing bypass path, not new injection logic.
- **Attempt history.** Today `BLUEDUCKY_STATE_PATH` holds one JSON snapshot
  (`cycle_index`, `last_action`, `last_error`, `last_target_mac/name`,
  `success_count`) — no history. Add a capped ring buffer (same
  `VecDeque`-with-limit pattern already used for `EpochTracker::history` and
  the WebSocket activity replay buffer) written by the same process on every
  attempt, so the view shows a real timeline instead of only the latest
  result.

### Plugins
List of all plugins (Lua + sidecar), enable/disable toggle (existing
`/api/plugins/:name/toggle`), per-plugin options editor (existing
`/api/plugins/:name/options`), and — new — a `last_error` field per plugin,
added to the existing `PluginInfo` struct (`crates/ui/web/src/api.rs:130`)
and updated whenever any hook invocation fails. This is what turns the
gpio_buttons class of silent failure into something visible in the UI
instead of only `journalctl`. BlueDucky keeps only its enable/disable +
options row here; its live control panel lives in the new BlueDucky view
above.

### Health
Temp/RAM/CPU/uptime (data already collected), SDIO/BT link state, a summary
link into the new Mesh view (peer detail moved there), systemd service
status for `pwnghost-rs`/`bettercap`/`pwngrid-peer`, reboot (existing
`/api/reboot`).

**Config editor upgrade:** replaces the raw TOML textarea with a schema-aware
form — real input types, validated ranges, no way to save a config that
doesn't parse. Requires exposing `config::schema` (`crates/config/src/
schema.rs`) as a structure the frontend can render fields from (a generated
JSON Schema, or a small hand-written field-list endpoint); this is the one
addition in this round that's genuine new backend surface rather than
repackaging existing data, and should be scoped as its own implementation
task rather than folded into a "just add a field" estimate.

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
- `/api/loot/export` (new) — zips existing handshake/crack/potfile files on
  request; no new state.
- `/api/stats/history` (new) — serializes the existing `EpochTracker::
  history` VecDeque; in-memory, resets on restart (see Stats view).
- `/api/blueducky/scan` (new) — surfaces `scan_targets()`'s existing
  candidate list for the target picker.
- `/api/blueducky` (extended) — `trigger_blueducky` gains an optional
  target parameter threaded into the existing `forced` bypass parameter.
- `/api/config/schema` (new) — structured field list/JSON Schema for the
  config editor upgrade; the one genuinely new backend surface in this
  round (see Health).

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
- Stats history serialization (pure function over `EpochTracker::history`,
  no I/O).
- Loot export packaging (given a set of fixture files, zip/CSV output is
  fully deterministic).
- Config schema field generation (given the schema types, output is
  deterministic — the risk here is missing/mistyped fields, exactly what a
  test catches).

**Requires hardware — flash-verify checklist:**
- Terminal opens a real shell over the browser; commands run; session
  closes cleanly on tab close.
- gpio_buttons: button press produces either a real blueducky trigger or a
  visible, specific error in the Plugins view — never silence.
- hashcat cracks a known test handshake+wordlist pair within the configured
  timeout, without affecting `pwnghost-rs.service`'s own memory (verify via
  `systemd-cgtop` or `/sys/fs/cgroup` during the run).
- pwngrid peers populate on a two-device test, and appear correctly in the
  new Mesh view (peer data already shipped; the view is new).
- BlueDucky target picker: scanning surfaces real nearby devices, picking
  one actually targets it (not the auto-picked default), and a failed
  attempt shows up in the history view with a real error, not silence.

## Suggested implementation phasing

(Detailed task breakdown belongs to the implementation plan, not this spec —
this is a suggested order, not a commitment.)

1. Small, independently-verifiable fixes first, so there's a visibly-working
   device before the larger build: blueducky parser, gpio_buttons I2C check,
   pwncrack + hashcat + scope isolation, auto_update removal.
2. Sidecar infrastructure: process, socket protocol, hook subset, proxy
   route — with zero plugins installed, just proving the plumbing.
3. WebUI core: Live, Loot (+ export), Plugins error surface, Mesh, Stats —
   all built against data that already exists (handshakes/peers were
   already fixed same-day; stats reads the existing epoch history; mesh
   reads the existing pwngrid client; export just packages existing files).
4. Terminal + log streaming.
5. BlueDucky view: target picker + attempt history — extends an existing
   `forced` bypass and an existing state-file convention, but is real new
   surface, not repackaging.
6. Config schema editor: the one item here needing genuinely new backend
   work (schema introspection endpoint) rather than exposing something
   that already exists — sequenced last for that reason.
7. Auto-tune closed-loop hook.
