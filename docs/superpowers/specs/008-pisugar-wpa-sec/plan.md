# PiSugar S Button + wpa-sec Sync Durability — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the PiSugar S button a three-gesture input device driving e-ink info screens, and make wpa-sec uploads survive the offline-capture / online-later cycle that is a pwnagotchi's normal operating mode.

**Architecture:** Rust owns durable queue state on the SD card and exposes it to the web API, the e-ink screens, and — via two registered Lua globals — the upload plugins. Lua keeps owning HTTPS transport through `curl`, because the workspace's `ureq` is deliberately pinned without a TLS backend. Button input moves from a detached shell loop into an `rppal` interrupt handler feeding a pure, unit-testable gesture state machine.

**Tech Stack:** Rust 2021, tokio, mlua (Lua 5.4, `send` feature), rppal 0.22.1 (GPIO, already vendored), axum 0.7 (web), fontdue (e-ink text), POSIX sh (overlay scripts), Lua 5.4 (plugins).

**Source spec:** `docs/superpowers/specs/2026-08-02-pisugar-button-wpa-sec-sync-design.md`

## Global Constraints

- **No new TLS stack.** `ureq` stays `default-features = false`. All HTTPS goes through `curl` in Lua. Adding `reqwest`/`rustls` is out of scope and must not be introduced.
- **No new workspace dependency.** `rppal 0.22.1` is already in `Cargo.lock` via `fw-patcher`; it is added to `pwnghost-rs` as an *optional* dep behind the existing `linux-gpio` feature only.
- **Hardware code must compile on the Windows dev host.** Every `rppal` call site follows the established `#[cfg(feature = "linux-gpio")] mod imp` + stub pattern from `crates/fw-patcher/src/gpio.rs`. A default `cargo build` on Windows must succeed.
- **Never claim hardware verification without on-device evidence.** Tasks that can only be confirmed on a Pi are marked `[HW]` and their commits must not describe them as verified.
- **Durable state lives under `/var/lib/pwnghost/`**, never `/var/tmp/pwnghost` (10 MB zram) or `/var/log/pwnghost` (50 MB zram).
- **Atomic file replacement uses tmp+rename within the same directory.** A rename across a filesystem boundary fails with `EXDEV`; this project has already been bitten by exactly that in the capture pipeline.
- **Never swallow a load error into an empty store.** `UploadQueue::load` and `Potfile::load` already return `Ok(empty)` when the file does not exist, so the *only* errors they can return are genuine I/O failures. Writing `load(p).unwrap_or_else(|_| empty(p))` therefore adds nothing except this: a transient read error (a stale root-owned file from an overlay flash — a bug class this repo has hit before) silently discards the entire backlog, and the next `persist()` overwrites the file with just the newest row. Propagate the error instead (`?`, or `.map_err(mlua::Error::external)?` inside an mlua closure). This applies at **every** call site in Tasks 3, 4, 7, 10 and 15.
- **E-ink refreshes stay event-driven.** No timer-driven redraw. A previous per-tick animated variant flashed the panel too hard on real hardware and was reverted.
- **Commit trailers:** do **not** add `Co-Authored-By` or `Claude-Session` trailers. This repo's convention omits them.

## Sequencing rationale

Phase A (queue + persistence) lands before Phase B (button + screens) because screen 3 renders queue state. Task 1 is deliberately first and standalone: it closes a data-destruction hazard that exists right now, independent of everything else.

## File structure

### New files

| File | Responsibility |
|---|---|
| `crates/pwncore/src/upload_queue.rs` | Durable per-service upload queue: row model, TSV codec, atomic persist, claim/mark, backoff, compaction. Pure logic, no I/O policy. |
| `crates/pwncore/src/potfile.rs` | wpa-sec potfile model: parse, merge-keyed-on-(bssid,ssid), `first_seen` assignment, serialize. |
| `crates/pwnghost-rs/src/buttons/mod.rs` | Public `ButtonEvent`, `ButtonConfig`, and `spawn_watcher` returning an `mpsc::Receiver<ButtonEvent>`. |
| `crates/pwnghost-rs/src/buttons/gesture.rs` | Pure gesture state machine over `(timestamp, edge)`. No GPIO, fully unit-tested. |
| `crates/pwnghost-rs/src/buttons/gpio_rppal.rs` | rppal interrupt wiring behind `linux-gpio`, plus non-Linux stub. |
| `crates/ui/display/src/screens.rs` | Screen enum, cycling/auto-return state machine, and the text-row renderers for screens 1–3. |

### Modified files

| File | Change |
|---|---|
| `tools/rebase-jayofelony/overlay/usr/local/bin/rsync-zram.sh` | Guard against mirroring an empty/unmounted source over the persistent copy. |
| `crates/pwncore/src/lib.rs` | `pub mod upload_queue; pub mod potfile;` |
| `crates/pwnghost-rs/src/main.rs` | Enqueue at capture; fix `on_internet_available` cadence and move it out of the display block; own the button receiver and screen index. |
| `crates/agent/src/plugins.rs` | Register `queue_claim` / `queue_mark` Lua globals; drop `gpio_buttons` from `BUILTINS`. |
| `crates/config/src/schema.rs` | Add `ButtonsConfig` + `PwnConfig::buttons`; drop `gpio_buttons` from `default_plugins()`; replace its test. |
| `crates/config/src/defaults.toml` | Add `[buttons]`; remove `[plugins.gpio_buttons]`. |
| `crates/pwnghost-rs/src/bootcfg.rs` | Add the `buttons` boot-partition kill switch. |
| `crates/lua/wpa_sec.lua` | Queue-driven drain, response-body validation, persistent merged potfile. |
| `crates/lua/wigle.lua`, `crates/lua/ohcapi.lua` | Adopt the shared queue. |
| `crates/lua/pisugarx.lua` | One-shot board detect, then permanent no-op. |
| `crates/lua/auto_backup.lua`, `cache.lua`, `gps.lua` | Move durable paths to `/var/lib/pwnghost/`. |
| `crates/blueducky/src/lib.rs`, `crates/ui/web/src/api.rs` | Move `blueducky.json` (both references, same commit). |
| `crates/ui/web/src/server.rs`, `api.rs` | `/api/uploads/:service`, `POST /api/wpa-sec/sync`, real `first_seen`. |
| `crates/ui/web/static/` | wpa-sec panel. |
| `tools/rebase-jayofelony/overlay/etc/pwnghost/config.toml` | Mirror config changes. |

### Deleted files

| File | Reason |
|---|---|
| `crates/lua/gpio_buttons.lua` | Superseded by the Rust watcher; button handling is no longer a plugin. |

## Interface contracts

These names are fixed across tasks. Later tasks depend on them exactly as written.

```rust
// crates/pwncore/src/upload_queue.rs
pub enum QueueStatus { Pending, Done, Rejected, Gone }
pub struct QueueRow {
    pub status: QueueStatus,
    pub attempts: u32,
    pub last_attempt: u64,   // unix seconds, 0 = never
    pub path: String,
    pub note: String,
}
pub struct UploadQueue { /* private */ }
impl UploadQueue {
    pub fn empty(path: &Path) -> Self;
    pub fn load(path: &Path) -> Result<Self>;                 // missing file => empty, not Err
    pub fn enqueue(&mut self, path: &str) -> bool;            // false if already present
    pub fn claim(&mut self, max: usize, now: u64) -> Vec<String>;
    pub fn mark(&mut self, path: &str, status: QueueStatus, note: &str);
    pub fn row(&self, path: &str) -> Option<&QueueRow>;
    pub fn rows(&self) -> &[QueueRow];
    pub fn counts(&self) -> QueueCounts;
    pub fn persist(&self) -> Result<()>;                      // path is stored, not passed
    pub fn compact(&mut self, now: u64, retain_secs: u64);
}
pub struct QueueCounts { pub pending: usize, pub done: usize, pub rejected: usize, pub gone: usize }
pub fn backoff_secs(attempts: u32) -> u64;
pub fn queue_path(dir: &Path, service: &str) -> PathBuf;
pub fn enqueue_for_services(dir: &Path, services: &[&str], capture_path: &str) -> Result<()>;
pub fn classify_wpa_sec_response(http_code: u16, body: &str) -> QueueStatus;
pub fn classify_generic_response(http_code: u16) -> QueueStatus;

// crates/pwncore/src/potfile.rs
pub struct PotEntry { pub bssid: String, pub station: String, pub ssid: String, pub password: String, pub first_seen: u64 }
pub struct Potfile { /* private */ }
impl Potfile {
    pub fn empty(path: &Path) -> Self;
    pub fn load(path: &Path) -> Result<Self>;                 // missing file => empty, not Err
    pub fn merge_raw(&mut self, raw: &str, now: u64) -> usize;  // returns count of newly added
    pub fn entries(&self) -> &[PotEntry];
    pub fn latest(&self) -> Option<&PotEntry>;
    pub fn to_wpa_sec_format(&self) -> String;                // native colon layout, for export
    pub fn persist(&self) -> Result<()>;                      // path is stored, not passed
}

// crates/pwnghost-rs/src/buttons/gesture.rs
pub enum Edge { Press, Release }
pub enum Gesture { SingleTap, DoubleTap, LongHold }
pub struct GestureConfig { pub long_press: Duration, pub double_tap_window: Duration }
pub struct GestureMachine { /* private */ }
impl GestureMachine {
    pub fn new(cfg: GestureConfig) -> Self;
    pub fn on_edge(&mut self, ts: Duration, edge: Edge) -> Option<Gesture>;
    pub fn poll(&mut self, now: Duration) -> Option<Gesture>;
}

// crates/pwnghost-rs/src/buttons/mod.rs
pub enum ButtonEvent { SingleTap, DoubleTap, LongHold }
pub fn spawn_watcher(cfg: &ButtonsConfig) -> Result<tokio::sync::mpsc::Receiver<ButtonEvent>>;

// crates/ui/display/src/screens.rs
// Time is `Duration` (monotonic since process start), not `Instant`, so the
// auto-return timeout is testable without sleeping -- same reasoning as
// GestureMachine above. Both take time as a parameter for that reason.
pub enum Screen { Face, Session, Network, WpaSec }
pub struct ScreenState { /* private */ }
impl ScreenState {
    pub fn new(wpa_sec_enabled: bool) -> Self;
    pub fn advance(&mut self, now: Duration) -> Screen;
    pub fn poll_auto_return(&mut self, now: Duration) -> Option<Screen>;
    pub fn current(&self) -> Screen;
}

// Sync progress, set from Lua during a drain and rendered on the e-ink panel.
// crates/agent/src/plugins.rs registers the setter; main.rs reads the cell.
pub type SyncProgress = std::sync::Arc<std::sync::Mutex<Option<String>>>;
// Lua global: queue_progress(service: string, current: int, total: int)
```

## Canonical paths

```
/var/lib/pwnghost/uploads/wpa-sec.tsv     queue, wpa-sec
/var/lib/pwnghost/uploads/wigle.tsv       queue, wigle
/var/lib/pwnghost/uploads/ohcapi.tsv      queue, ohcapi
/var/lib/pwnghost/wpa-sec/potfile         merged cracked credentials
/var/lib/pwnghost/backups/                auto_backup tarballs
/var/lib/pwnghost/cache/plugin_cache.txt  plugin cache
/var/lib/pwnghost/gps_fix.json            last GPS fix
/var/lib/pwnghost/blueducky.json          blueducky attempt history
```

## Testing strategy

Unit-testable on the Windows dev host, and required by TDD in each task: queue semantics and codec, backoff, compaction, potfile merge and `first_seen`, response classification, gesture machine, screen cycling. The gesture machine takes timestamps as arguments precisely so it needs no clock and no GPIO.

`[HW]`-marked items — real edge capture, e-ink rendering of screens 1–3, live wpa-sec drain, `dtparam=i2c_arm=off` freeing the line — are confirmed only on a Pi and must not be described as verified in commit messages.

## Rollback

Every behavioural change is gated: `[buttons] enabled`, the `buttons` flag in `pwnghost.conf` on the FAT boot partition, and per-plugin `enabled` flags. Path moves are the only irreversible-ish step; Task 9 copies rather than moves pre-existing data so a downgrade still finds it.
