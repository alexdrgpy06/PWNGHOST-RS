# PWNGHOST-RS — Refactor Debt Audit

**Date:** 2026-08-07
**Branch:** `fix-boot-hang-display-parity` @ `89bcd59`
**Scope:** Task D — refactor debt (module size, duplication, dead code, error handling, test coverage).
**Nature:** Read-only audit. No source file was modified. The only write is this document.

---

## 0. Method & limits

| Check | How it was run | Result |
|---|---|---|
| Line counts | `wc -l` over 77 `.rs` files under `crates/` | 25,864 LOC |
| Function lengths | Brace-balance scan (script, scratchpad) | 1,117 fns; 17 over 80 lines; 2 over 150 |
| Unused deps | **`cargo machete` and `cargo udeps` are NOT installed** (`error: no such command`). Fell back to a per-crate manifest-vs-source identifier scan, then verified every hit by grep. | 13 confirmed unused deps |
| Compiler warnings | `cargo check --workspace --all-targets` into a **fresh** `CARGO_TARGET_DIR` (so nothing was served from cache) | **Zero warnings.** The workspace is genuinely lint-clean on the host feature set. |
| Unused `pub` items | Cross-file identifier reference scan over all `crates/**/*.rs` | 188 `pub` items with zero out-of-file references; 57 with zero non-test references anywhere |
| Feature-gated code | Static analysis only | See limitation below |

**Limitation that matters for Finding C1:** this audit ran on Windows. `cargo check --features linux-gpio` cannot complete here — `rppal` does not build for `x86_64-pc-windows-msvc`, and the `armv7-unknown-linux-gnueabihf` cross-check dies earlier still, in `mlua-sys`'s build script (`failed to find tool "arm-linux-gnueabihf-gcc"`). Finding C1 is therefore established from source + git history, not from a compiler run. The evidence is stated inline so it can be re-checked in the Docker builder in one command.

---

## 1. Inventory

### 1.1 Largest files

| LOC | File | Notes |
|---:|---|---|
| 2,096 | `crates/pwnghost-rs/src/main.rs` | 1,695 of them are one `fn main` |
| 1,368 | `crates/ui/web/src/api.rs` | handlers + `AppState` + 424 lines of tests |
| 1,344 | `crates/agent/src/lib.rs` | `impl Agent` spans lines 118–833 (38 methods) |
| 1,275 | `crates/ui/display/src/layout.rs` | `LayoutEngine` + 8 free draw helpers + 16 tests |
| 1,152 | `crates/agent/src/plugins.rs` | `PluginManager` spans 226–752 (26 methods) |
| 1,141 | `crates/config/src/schema.rs` | 57 `default_*` fns + 13 config structs |
| 833 | `crates/pwncore/src/lib.rs` | 12 domain types in one file |
| 798 | `crates/ui/display/src/driver.rs` | backend enum + `DisplayDriver` |
| 657 | `crates/pwncore/src/upload_queue.rs` | |
| 583 | `crates/agent/src/personality.rs` | |

### 1.2 Functions over ~80 lines (17 total; test fns excluded from commentary)

| Lines | Location | |
|---:|---|---|
| **1,695** | `crates/pwnghost-rs/src/main.rs:374` `fn main` | the dominant single problem |
| 206 | `crates/ui/display/src/layout.rs:215` `draw_pwnagotchi_frame` | 17 positional params |
| 132 | `crates/config/src/migrate.rs:137` `migrate_config` | |
| 131 | `crates/agent/src/mesh.rs:164` `parse_mesh_ie` | |
| 129 | `crates/ui/web/src/api.rs:796` `get_loot_export_zip` | |
| 119 | `crates/ui/display/src/hardware.rs:247` `push_frame` | feature-gated, untested |
| 114 | `crates/agent/src/lib.rs:166` `tick` | |
| 104 | `crates/ui/web/src/terminal.rs:17` `handle_terminal` | untested |
| 93 | `crates/ui/display/src/driver.rs:425` `update` | |
| 91 | `crates/agent/src/personality.rs:262` `compute_mood` | |
| 89 | `crates/fw-patcher/src/recovery.rs:109` `rebuild_monitor_interface` | |
| 89 | `crates/blueducky/src/lib.rs:184` `inject_once` | untested file |
| 86 | `crates/agent/src/plugins.rs:564` `set_agent_globals` | |
| 85 | `crates/pwncore/src/lib.rs:451` `voice_lines` | data table, fine as-is |
| 84 | `crates/pwnghost-rs/src/buttons/gpio_rppal.rs:22` `spawn` | feature-gated, untested |
| 80 | `crates/fw-patcher/src/monitor.rs:214` `sdio_read` | |
| 80 | `crates/blueducky/src/lib.rs:58` `run_cli` | untested file |

---

## 2. Findings

### A. Module size and extraction seams

The `main.rs` split already landed (`ab470ac`, `532122a`) moved `display_runner`, `sysinfo`, `internet` out. That direction is right and every proposal below continues it. `main.rs` is still 2,096 lines because the split extracted *helpers*, not the *loop body*.

#### A1 — `fn main` is 1,695 lines (`crates/pwnghost-rs/src/main.rs:374–2068`)

Structure today: ~530 lines of sequential startup (config → logging → panic hook → bootcfg → identity → fw monitor → capture manager → bettercap bootstrap → radio → display → web → agent → channels → plugins → RL → recovery → mesh → buttons), then a `loop { tick; select! { 6 arms } }` at 1077–2031, then ~35 lines of shutdown.

The six `select!` arms are the seam, and they are already labelled by the code itself — `liveness::Arm` (`main.rs:110–117`) enumerates exactly `BettercapPoll | Epoch | Display | RecoverySave | Webhook | Idle`. The arms have these sizes:

| Arm | Lines | Body |
|---|---:|---|
| button | `1080–1089` | 10 — already delegates to `handle_button_event` |
| `bettercap_poll` | `1090–1384` | **295** |
| `epoch` | `1385–1747` | **363** |
| `display` | `1748–2002` | **255** |
| `recovery_save` | `2008–2014` | 7 |
| `webhook` | `2015–2025` | 11 |

**Proposed seams** (each arm body becomes one `async fn` in its own module, mirroring the existing `display_runner`/`sysinfo`/`internet` pattern):

- `src/loop/bettercap_poll.rs` — poll + recon re-assert + `process_new` + upload-queue enqueue + WS broadcasts.
- `src/loop/epoch.rs` — tick, pwngrid peers, peer diff + hooks, plugin epoch/tune, web-state push, action dispatch, healer dispatch.
- `src/loop/display_tick.rs` — connectivity check, screen state, frame build, dirty-tracking, timed draw/update. `DisplaySnap` (declared inline at `main.rs:942–965`) moves here as a real type.
- `src/startup.rs` — everything from `main.rs:408` to `main.rs:1075`, returning a `Runtime` struct holding the ~20 locals the loop threads through.
- `src/liveness.rs` and `src/sd_notify.rs` — currently inline modules at `main.rs:41–73` and `main.rs:95–172`; they are self-contained and only need to be moved.

Blocker to be honest about: each arm closes over ~20 locals (`agent`, `bc`, `web_state`, `config`, `capture_manager`, `recovery_manager`, `heartbeat`, `bootstrap_cmd`, `staging_dir`, `radio`, `screen_state`, `latest_face`, `latest_peers`, `display_force`, `last_display`, `display_tick`, `bettercap_reachable`, `bettercap_ever_reachable`, `previous_peers`, `was_online`, `internet_trigger`, `manual`). They must be gathered into a `LoopState` struct before the arms can move, or every extracted fn takes 20 parameters. **That struct is step 1 of the plan and is independently landable and mechanically verifiable.**

#### A2 — `impl Agent` is 715 lines / 38 methods (`crates/agent/src/lib.rs:118–833`)

Cohesive sub-groups, each already private-by-default and self-contained:
- **Action selection** (`select_action:366`, `select_action_rl:387`, `build_features:416`, `is_bssid_throttled:446`, `select_action_heuristic:463`, `find_target:536`, `interactions_remaining:574`, `record_interaction:581`, `is_targetable:610`, `observe_rl_reward:823`) → `agent::policy`.
- **Channel management** (`set_channels:642`, `channels:663`, `nearest_allowed_channel:670`, `next_channel:681`, `set_channel:745`, `current_channel:752`) → `agent::channels`.
- **AP state** (`update_aps:728`, `add_or_update_ap:782`, `aps:766`, `aps_count:761`, `ap_ssid:771`, `mark_handshake_captured:797`) → `agent::world`.
- **Healing pass-through** (`report_crash:282`, `report_alive:287`, `check_healing:292`, `reset_healer:329`, `set_healing_config:152`) — these are 5 one-line delegations to `healing::Healer`; they can stay, they are cheap.

#### A3 — `LayoutEngine::draw_pwnagotchi_frame` takes 17 positional params and is threaded verbatim through two layers

- `crates/ui/display/src/lib.rs:80` — `Display::draw_pwnagotchi_frame`, 14 params, `#[allow(clippy::too_many_arguments)]`, body is `fb.fill(0)` + forward all 14.
- `crates/ui/display/src/layout.rs:215` — `LayoutEngine::draw_pwnagotchi_frame`, 17 params, `#[allow(clippy::too_many_arguments)]`, 206 lines.
- `crates/pwnghost-rs/src/main.rs:1937–1954` — the call site builds all 14 args, and `main.rs:942–965` separately declares `DisplaySnap` with 11 of the *same* fields purely to `PartialEq` them for dirty-tracking.

Seam: one `pub struct FrameState` in `ui-display` deriving `Clone + PartialEq`. `main.rs` builds it once; the dirty check becomes `frame != last_frame`; `DisplaySnap` disappears; both `#[allow(clippy::too_many_arguments)]` disappear. This removes a whole struct, ~30 lines of field-copying in `main.rs`, and 31 parameter declarations.

#### A4 — `config/src/schema.rs` is 57 `default_*` free functions

`crates/config/src/schema.rs:82–1032`. This is unavoidable serde boilerplate given the `#[serde(default = "fn")]` requirement (and `main.rs`'s comment at `schema.rs:498–506` documents exactly why the bare `#[serde(default)]` form was rejected). The only worthwhile change is splitting the file by section — `schema/main.rs`, `schema/personality.rs`, `schema/ui.rs`, `schema/plugins.rs` — keeping each struct next to its own defaults. Low value, low risk; sequence it last.

---

### B. Duplication that should be hoisted

#### B1 — Three `PersonalityConfig` types, one of them dead and silently divergent

| Type | Location | `bored` | `bond_factor` | `max_interactions` | `deauth` | `min_rssi` |
|---|---|---:|---:|---:|---|---:|
| `pwncore::PersonalityConfig` | `crates/pwncore/src/lib.rs:576` | 50 | 1.0 | 10 | `false` | −80 |
| `config::PersonalityConfig` | `crates/config/src/schema.rs:424` | 15 | 20000.0 | 3 | `true` | −200 |
| `agent::personality::PersonalityConfig` | `crates/agent/src/personality.rs` (Default at `:81`) | 15 | 20000.0 | 3 | `true` | −200 |

`crates/agent/src/personality.rs:51` is a 23-field hand-written `From<config::PersonalityConfig>` that exists solely to move between #2 and #3, which are field-identical.

**`pwncore::PersonalityConfig` is completely dead** — grep finds zero references anywhere in the workspace, including inside `pwncore` itself. It also carries the *pre-parity* defaults (deauth off, `min_rssi` −80), i.e. exactly the values `schema.rs:579–585` documents as the bug that was fixed. Leaving it in the shared crate is a live trap: the next person who reaches for "the core personality type" gets the wrong numbers.

**Fix:** delete `pwncore::PersonalityConfig` (lines 576–631). Then make `agent::personality::PersonalityConfig` a re-export of `config::PersonalityConfig` and delete the `From` impl — or, if `agent` must not depend on `config`'s serde surface, keep the type but add a test asserting the two `Default`s agree field-for-field.

#### B2 — The bettercap bootstrap command string is written three times

- `crates/pwnghost-rs/src/main.rs:607`
- `crates/pwnghost-rs/src/main.rs:1705` (healer `RestartCapture`)
- `crates/pwnghost-rs/src/main.rs:1730` (healer `RebuildInterface`)

All three are the identical `"set wifi.handshakes.file {}; set wifi.handshakes.aggregate false; set wifi.rssi.min {}; wifi.recon on"` with the same two substitutions. The first is even hoisted into a `bootstrap_cmd` local *specifically* so it could be reused (comment at `main.rs:597–605`) and then the healer arms don't use it. Belongs as `BettercapClient::bootstrap(staging: &Path, min_rssi: i16)` in `crates/bettercap`.

#### B3 — `spawn_blocking` + timeout + `JoinError` handling is re-derived at every bettercap call site

`.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))` appears at `main.rs:1599, 1618, 1657, 1711, 2044`, and the fuller `timeout(→ match Ok(Ok)/Ok(Err)/Err)` ladder at `main.rs:1109–1116`, `main.rs:1144–1159`, `main.rs:1406–1428`, `main.rs:1245–1249`. Every one is bounding a blocking call so it cannot starve the `select!` past the watchdog. Hoist to one helper — `async fn blocking_bounded<T>(dur, f) -> anyhow::Result<T>` — in `pwnghost-rs` (not `pwncore`; it is tokio-specific and binary-local). Removes ~60 lines and makes the timeout policy auditable in one place.

#### B4 — `UPLOAD_QUEUE_DIR` is defined twice with the same value

- `crates/agent/src/plugins.rs:16` — `const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";`
- `crates/pwnghost-rs/src/lib.rs:9` — `pub const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";`

Two crates independently hardcoding the queue root that `pwncore::upload_queue` owns. Given the `wpa-sec-offline-capture-queue` history (uploads silently never draining), a divergence here is a silent data-loss bug. Move to `pwncore::upload_queue::DEFAULT_QUEUE_DIR`.

#### B5 — Blueducky state path defined twice

- `crates/blueducky/src/lib.rs:26` — `default_state_path()` → `/var/lib/pwnghost/blueducky.json`
- `crates/ui/web/src/api.rs:464` — `const BLUEDUCKY_STATE_PATH: &str = "/var/lib/pwnghost/blueducky.json"`

The doc comment at `api.rs:466–468` justifies this ("the web crate doesn't depend on the blueducky lib — the state file is the contract"). That is a defensible boundary, but the *path* is the contract and should live in `pwncore` so both sides read one constant. Same for `WPA_SEC_POTFILE` (`pwnghost-rs/src/lib.rs:11` vs `api.rs:657`).

#### B6 — "is this plugin enabled?" is written four times, with **two different answers**

| Site | Default when the plugin is absent from config |
|---|---|
| `crates/agent/src/plugins.rs:282` (`PluginManager::plugin_enabled`) | **`true`** |
| `crates/ui/web/src/api.rs:214–219` (`toggle_plugin`) | **`true`** |
| `crates/pwnghost-rs/src/main.rs:1052–1056` (wpa_sec screen gate) | **`false`** |
| `crates/pwnghost-rs/src/main.rs:1312–1318` (upload-queue enqueue gate) | **`false`** |
| `crates/blueducky/src/lib.rs:166–170` | **`false`** |

Same five-line expression, two different answers, split 2–3. Only `plugin_enabled` has a doc comment explaining its choice (`plugins.rs:274–277`: unlisted plugins default to enabled, matching `PluginConfig::default()`), which makes the three `false` sites the ones diverging from the documented contract. Hoist a single `PwnConfig::plugin_enabled(&self, name: &str) -> bool` onto `config` and pick one answer deliberately. The enqueue site at `main.rs:1312` is the one where a wrong default costs captured handshakes; `api.rs:214`'s `true` means toggling an unlisted plugin from the web UI turns it *off* first.

#### B7 — Self-exe respawn duplicated, with a behavioural divergence

- `crates/pwnghost-rs/src/main.rs:353–361` — `current_exe()` → `Command::new(exe).args(["blueducky","inject"])`
- `crates/ui/web/src/api.rs:483–493` and `:536–544` — same, **plus `.env_remove("NOTIFY_SOCKET")`**

The `env_remove` is correct and `main.rs` lacks it: a child that inherits `NOTIFY_SOCKET` can send `sd_notify` datagrams that systemd attributes to the parent unit. Given `main.rs:995–1038` builds the whole watchdog story on that socket, this is worth a single `spawn_self(args) -> io::Result<Child>` helper rather than three copies.

#### B8 — `crates/pwnghost-rs/src/sysinfo.rs` duplicates itself

| Pair | Lines |
|---|---|
| `read_cpu_temp()` and `read_cpu_temp_c()` | `:18–22` and `:88–92` — byte-for-byte the same sysfs read and `/1000.0` |
| `read_ram_usage_mb()`/`parse_ram_usage_mb()` and `read_mem_percent()` | `:33–51` and `:102–119` — two independent `MemTotal:`/`MemAvailable:` parsers |

The first pair should collapse to one function outright. The second pair should share one `fn meminfo_totals(raw: &str) -> Option<(u64, u64)>` with the two presentations layered on top; only `parse_ram_usage_mb` is currently tested (`sysinfo.rs:180`), so the untested `read_mem_percent` parser inherits coverage for free.

#### B9 — Process spawning has no shared shape (54 `Command::new` sites)

`crates/radio/src/wifi.rs` (9), `crates/radio/src/bluetooth.rs` (9), `crates/fw-patcher/src/keepalive.rs` (7), `crates/radio/src/safe.rs` (6), `crates/fw-patcher/src/recovery.rs` (5), `crates/fw-patcher/src/detect.rs` (3), plus singles across `agent/capture.rs`, `pwnghost-rs/{main,internet,display_runner}.rs`, `ui/web/{api,logstream}.rs`, `radio/patchram.rs`.

Only a handful set `kill_on_drop(true)` or a timeout. The `check_internet` incident (`crates/pwnghost-rs/src/internet.rs:1–30`) was precisely an unbounded child in the watchdog path, and the fix was applied to *that one call site*. Every other `Command::new` in the tree still has the same shape. A `pwncore::proc::run_bounded(cmd, args, timeout) -> Result<Output>` that always sets `kill_on_drop` and a deadline would close the class, not the instance. **This is the single highest-leverage duplication fix in the audit** — it is also the one most likely to change behaviour, so it must land incrementally, one crate at a time.

---

### C. Dead code, unused deps, stale features

#### C1 — `GestureMachine` does not exist, and `--features linux-gpio` is the shipping build

**Evidence:**
- `crates/pwnghost-rs/src/buttons/gpio_rppal.rs:27` — `use super::gesture::{Edge, GestureMachine};` (inside `#[cfg(feature = "linux-gpio")]`)
- `crates/pwnghost-rs/src/buttons/gpio_rppal.rs:71` — `let mut machine = GestureMachine::new(cfg);`
- `crates/pwnghost-rs/src/buttons/gesture.rs` is 38 lines and defines only `Edge`, `Gesture`, `GestureConfig`. **No `GestureMachine`.**
- Workspace-wide grep for `GestureMachine` returns only that import, that call, two stale comments (`buttons/mod.rs:12–13`), and the original spec (`docs/superpowers/specs/008-pisugar-wpa-sec/plan.md:119`, `tasks.md:2585`).
- Git history: `67e2762` added `gesture.rs` at 222 lines containing `GestureMachine`; `b5c36a8` ("fix(quality): resolve clippy errors in display driver **and trim dead button code**") cut it to 38 lines and removed `GestureMachine` — it looked dead because the default host build never compiles `gpio_rppal.rs`'s real branch.
- `Dockerfile.builder:128` builds the shipped binary with `--features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio`.

**Consequence:** on the evidence above, `cargo build --features linux-gpio` cannot resolve that import (E0432), so the PiSugar button is either non-functional or the image build is failing. **Not compiler-verified here** — see §0. First action for whoever picks this up: run `cargo check -p pwnghost-rs --features linux-gpio` inside `Dockerfile.builder` and confirm.

This finding also sets the rule for every other item in section C: **`cargo check` on the host cannot see feature-gated code, so "unused" must never be concluded from a host build alone.**

#### C2 — Code that no host build ever compiles

| Lines | File | Gate |
|---:|---|---|
| 419 | `crates/ui/display/src/hardware.rs` | `#[cfg(feature = "hardware")]`, 0 tests |
| 369 | `crates/ui/display/src/epd_v4.rs` | `#[cfg(feature = "hardware")]`, 1 test |
| ~85 | `crates/pwnghost-rs/src/buttons/gpio_rppal.rs:18–105` | `#[cfg(feature = "linux-gpio")]`, 0 tests |
| ~50 | `crates/fw-patcher/src/gpio.rs:51+` | `#[cfg(feature = "linux-gpio")]` |

~920 lines that `cargo check --workspace --all-targets` reports zero warnings about because it never sees them. Also matches the known `display-v4-driver-and-invert` history (the real V4 driver sat unwired precisely because nothing on the host exercises this path).

#### C3 — `crates/agent/src/agent.rs` is an orphan file

10 lines defining `pub enum AgentAction`. `crates/agent/src/lib.rs:3–11` declares `capture, epoch, faces, healing, identity, mesh, personality, plugins, recovery` — **not `agent`**. The real `AgentAction` lives at `crates/agent/src/lib.rs:834`. The file is never compiled. Delete.

#### C4 — Modules that are entirely unreferenced

| Module | LOC | Evidence |
|---|---:|---|
| `crates/rl-agent/src/checkpoint.rs` | 190 | `CheckpointManager` is re-exported at `rl-agent/src/lib.rs:12` and referenced **nowhere else in the workspace**. `save_checkpoint:26`, `load_latest:40`, `load_checkpoint:72`, `save_best_model:112` all have zero callers. There is no training pipeline (`rl-agent/src/lib.rs:63–72` says as much). |
| `crates/fw-patcher/src/keepalive.rs` public API | 270 | `enable_keepalive:188`, `disable_keepalive:208`, `is_keepalive_active:225`, `is_keepalive_enabled:235`, `KEEPALIVE_C_SOURCE:94` — all referenced only by the file's own tests. The crate docs (`fw-patcher/src/lib.rs:30–33`) call keepalive "the actual mechanism that prevents Firmware has halted crashes", so this is a **wiring gap, not surplus** — do not delete it, wire it. |
| `crates/ui/web/src/ws.rs` broadcasters | ~30 | `broadcast_peer:235`, `broadcast_peer_lost:245`, `broadcast_channel_change:249`, `broadcast_status:257` — zero callers. `main.rs` calls only `broadcast_activity`/`broadcast_handshake`/`broadcast_session`/`broadcast_mood_change`. The peer-diff loop at `main.rs:1437–1448` calls plugin hooks but never these. |

#### C5 — Other unused `pub` items with zero non-test references

`crates/pwncore/src/lib.rs:58 NON_OVERLAPPING`, `:633 SessionStats`, `:685 Peer::update_seen`; `crates/agent/src/epoch.rs:195 current_mut`; `crates/agent/src/mesh.rs:{56 active_peers, 68 peer_count, 89 get_peer, 164 parse_mesh_ie}`; `crates/agent/src/recovery.rs:130 state_mut`; `crates/config/src/lib.rs:112 default_config`; `crates/config/src/migrate.rs:271 load_and_migrate`; `crates/fw-patcher/src/{detect.rs:204 get_chip_info, monitor.rs:118 reset_counters}`; `crates/radio/src/{safe.rs:92 get_wifi_status, wifi.rs:93 is_monitor_mode, wifi.rs:109 scan_channels}`; `crates/rl-agent/src/{agent.rs:46 policy_name, buffer.rs:78 get_transitions}`; `crates/ui/display/src/{driver.rs:539 is_awake, fonts.rs:{69,84,147,152,157}, layout.rs:469 draw_text_centered}`.

`mesh::parse_mesh_ie` (131 lines) is the notable one — `main.rs:863–874` documents that nothing ever feeds `MeshManager` real data, so the whole decoder is speculative. Keep it (it is tested and the mesh workstream is open), but it should be marked as such, not left to look live.

#### C6 — Unused dependencies (13, all grep-verified)

| Crate | Dependency | Note |
|---|---|---|
| `pwncore` | `thiserror`, `serde_json`, `proptest` (dev) | `thiserror` is in `[workspace.dependencies]` and used by **zero** crates — see D1 |
| `rl-agent` | `thiserror`, `tokio`, `pwncore` | |
| `radio` | `pwncore`, `zbus`, `zbus_xmlgen`, `dbus` | |
| `bettercap` | `tracing`, `tempfile` (dev) | `tracing` declared, zero `tracing::` calls |
| `blueducky` | `tracing` | same |
| `config` | `tempfile` (dev) | |
| `ui-display` | `tempfile` (dev) | |

`bettercap` and `blueducky` declaring `tracing` and never logging is worth noting on its own: `bettercap` is the capture backend and `blueducky` is the BLE injector, and neither emits a single structured log line.

#### C7 — Stale feature flags

**`radio/bluetooth`** (`crates/radio/Cargo.toml:20–22`) gates `zbus + zbus_xmlgen + dbus`. `crates/radio/src/lib.rs:3` declares `pub mod bluetooth;` **unconditionally**, and `crates/radio/src/bluetooth.rs` shells out to `bluetoothctl` and `dbus-send` (`:24, :86`) — the only `dbus` tokens in the crate are a comment and a process name. The feature enables three dependencies that no line of code uses, and gates nothing. Delete the feature and the three deps.

**`fw-patcher/legacy-binary-patch`** (`crates/fw-patcher/Cargo.toml:33`, gating `patch.rs` 553 LOC + `manifest.rs` 191 LOC) is correctly documented and correctly off-by-default (`fw-patcher/src/lib.rs:4–22`). This is the model the other flags should follow. No action beyond deciding whether ~744 lines of an engine with no data to operate on should stay in-tree at all.

#### C8 — `#[allow(dead_code)]` attributes that are false

`crates/pwnghost-rs/src/display_runner.rs` carries `#[allow(dead_code)]` on five items that are all live:

| Item | Real caller |
|---|---|
| `animated_mood:7` | `main.rs:1848` |
| `animated_face:13` | `main.rs:1836` |
| `format_uptime:24` | `main.rs:1804` |
| `iface_addr:33` | `display_runner.rs:77–78` |
| `info_screen_rows:50` | `display_runner.rs:121` |

Every one of these suppressions is unnecessary today and will silently hide the *next* real deadening — which is exactly the failure mode of C1. Similarly `crates/pwnghost-rs/src/buttons/gesture.rs:13,22,33,36` claims "Used by linux-gpio feature backend", which is the correct pattern but attached to types whose companion `GestureMachine` no longer exists.

Related: `animated_mood` and `animated_face` are identity functions ignoring `_tick` and `_good_mood` (a deliberate revert — the calm/event-driven display decision). But `main.rs:1834–1841` still computes `good_mood` from peers and per-epoch handshakes and threads `display_tick` in, purely to be discarded. That computation and the two identity hops should collapse at the call site; the revert decision itself stays.

---

### D. Error handling consistency

#### D1 — `thiserror` is declared and used by nobody; the workspace is 100% `anyhow`

`thiserror = "1.0"` sits in `[workspace.dependencies]` (`Cargo.toml:19`) and is pulled in by `pwncore` and `rl-agent`. **A grep for `thiserror`, `#[derive(Error)]`, or `#[error(...)]` across all 77 `.rs` files returns zero hits.** There is not one typed error in the workspace.

That is a defensible position for a single-binary daemon, but it is currently an accident rather than a decision. The one place it costs something is `pwncore`: it is the shared domain crate, and callers that need to distinguish "file missing" from "file corrupt" (`potfile::load`, `upload_queue::load`) cannot. Either declare "anyhow everywhere" in `CONTRIBUTING`/`SPEC.md` and drop the dep, or give `pwncore` typed errors. Do not leave it as-is.

#### D2 — Context density varies ~20× across crates

| Crate | `.context`/`.with_context` | `anyhow!` | `map_err` |
|---|---:|---:|---:|
| `fw-patcher` | 45 | 14 | 0 |
| `agent` | 12 | 1 | 4 |
| `blueducky` | 9 | 3 | 2 |
| `pwncore` | 9 | 0 | 0 |
| `radio` | 8 | 9 | 1 |
| `config` | 7 | 0 | 0 |
| `rl-agent` | 7 | 0 | 0 |
| `ui-display` | 7 | 35 | 33 |
| `pwnghost-rs` | 5 | 8 | 2 |
| `bettercap` | 4 | 0 | 0 |
| **`ui-web`** | **0** | **0** | **0** |

`fw-patcher` is the model. `ui-display` is the inverse: 35 `anyhow!` and 33 `map_err` against 7 `context` — it constructs fresh string errors instead of adding context to propagating ones, so an SPI/GPIO failure loses its cause chain. Given `display-v4-driver-and-invert` and the boot-hang history, the display stack is the *worst* place to lose an error's origin.

#### D3 — `ui-web` has no error type and no `Result` boundary

Zero `context`, zero `map_err`, zero `anyhow!` in handler code. Instead, 20 sites return **HTTP 200 with a `{"status":"error","message":...}` body**: `api.rs:190, 194, 201, 227, 231, 238, 299, 316, 325, 459, 486, 510, 538, 547` and more. Meanwhile `get_ui_frame:667`, `plugin_webhook:689`, and `get_loot_export_zip:796` *do* use real `StatusCode`s. Two conventions in one 1,368-line file; a browser cannot tell success from failure on the first set. Fix: one `ApiError` implementing `IntoResponse`, and let the handlers return `Result<Json<T>, ApiError>`.

#### D4 — Stringly-typed errors on the tokio boundary

`main.rs:1599, 1618, 1657, 1711, 2044` all do `.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))`, converting a `JoinError` (which distinguishes panic from cancellation) into a bare string. `main.rs:1112` does the same for a timeout. This is B3's helper again — solving B3 fixes D4.

#### D5 — Where context is lost, concretely

- `crates/agent/src/capture.rs:91 extract_handshake` — spawns `hcxpcapngtool` with no timeout of its own; `main.rs:1243–1244` bounds it *externally* at 30s and reports only `"Capture processing timed out"`, so the log never names which pcap wedged.
- `crates/pwnghost-rs/src/main.rs:794` — `warn!("Failed to load plugins, continuing without them: {}", e)` uses `{}`, printing only the outermost `anyhow` layer. `{:#}` (used correctly at `main.rs:1069`) would print the whole chain. Same pattern at `main.rs:536, 744, 838, 858, 1045`.

---

### E. Test coverage

374 test functions across the workspace. Raw density:

| Crate | Tests | LOC | per 100 LOC | Files with tests |
|---|---:|---:|---:|---|
| `rl-agent` | 32 | 1,433 | 2.23 | 7/7 |
| `pwncore` | 40 | 1,811 | 2.21 | 3/3 |
| `radio` | 21 | 1,070 | 1.96 | 5/5 |
| `blueducky` | 25 | 1,310 | 1.91 | 4/6 |
| `agent` | 102 | 5,470 | 1.86 | 10/12 |
| `bettercap` | 7 | 453 | 1.55 | 2/3 |
| `fw-patcher` | 29 | 2,353 | 1.23 | 8/8 |
| `ui-display` | 53 | 4,640 | 1.14 | 8/13 |
| `ui-web` | 23 | 2,244 | 1.02 | 4/6 |
| **`pwnghost-rs`** | **29** | **3,364** | **0.86** | 7/10 |
| **`config`** | **13** | **1,711** | **0.76** | 3/3 |

Density is a poor proxy here; what matters is *which* paths are uncovered.

#### Highest-value untested code paths, ranked

1. **`fn main`'s six `select!` arms** — `main.rs:1077–2031`, 941 lines, **0 tests**. The two tests in `main.rs` (`:2075`, `:2085`) cover `action_for`, a 9-line match. Every production incident in this project's memory lived in this loop: the watchdog-budget kill, the recon-never-re-asserted path (`main.rs:1136–1160`), the in-progress-pcap deletion, the internet-check hang. None of it is reachable from a test today. **This is the coverage argument for A1** — the arms cannot be tested until they are functions.

2. **`crates/pwnghost-rs/src/buttons/gpio_rppal.rs`** — 117 lines, 0 tests, and it depends on a type that does not exist (C1). The gesture state machine it needs *was* specced with unit tests (`docs/superpowers/specs/008-pisugar-wpa-sec/tasks.md:2603`) and both machine and tests were deleted in `b5c36a8`. Restoring `GestureMachine` in `gesture.rs` restores a pure, clock-injected, fully testable state machine — the doc comment at `gesture.rs:3–5` still promises exactly that.

3. **`crates/ui/display/src/hardware.rs`** — 419 lines, 0 tests, never compiled on any host. `push_frame:247` is 119 lines and `open:136` is 76. This is the code that talks to the panel, and the ghosting/invert history says it is not right yet.

4. **`crates/blueducky/src/lib.rs`** — 379 lines, 0 tests. `inject_once:184` (89 lines), `run_cli:58` (80), `inject_local:305` (61). The rest of the crate is well covered (`hid.rs`, `addr.rs`, `state.rs`, `smart.rs` = 25 tests) — the orchestration layer is the gap. The `blueducky-linux-l2cap` history (never compiled for Linux at all) says this layer earns tests.

5. **`crates/config/src/schema.rs`** — 1,141 lines, and `config` has 13 tests total. `PwnConfig::validate_and_fix` and the 57 `default_*` values are the contract that `main.rs` boots against, and the comment at `schema.rs:498–506` describes a real shipped bug caused by a wrong default. There should be one test asserting the full `PwnConfig::default()` round-trips through TOML unchanged, and one asserting each `default_*` matches upstream pwnagotchi. Cheap, high value.

6. **`crates/ui/web/src/terminal.rs`** (120 lines, 0 tests) and **`logstream.rs`** (79, 0 tests) — both spawn processes (`portable-pty`, `journalctl`) and are reachable over HTTP. `handle_terminal:17` is 104 lines. At minimum, test that both are behind the auth layer that `server.rs:258 test_protected_route_requires_auth` covers for other routes.

7. **`crates/bettercap`** — 7 tests, and they are good ones (`session.rs:262 test_unparseable_mac_is_skipped_not_fabricated`, `:277 test_out_of_range_channel_clamps_to_one`). What is missing is `client.rs`'s HTTP error handling: only `test_client_builds_expected_urls:139` exists, so a 401/500/timeout from bettercap has no test — and `main.rs`'s entire healer escalation keys off exactly that distinction.

8. **`crates/agent/src/capture.rs:167 process_new`** — has tests (`:450 process_new_keeps_captures_that_have_no_handshake_yet` directly encodes the `capture-deleted-inprogress-pcaps` regression, good), but `extract_handshake:91` has no test for the `hcxpcapngtool`-absent or `hcxpcapngtool`-hangs cases, which is the timeout path `main.rs:1378` reports blind.

---

## 3. Prioritized, sequenced refactor plan

Each step is independently landable, independently revertible, and stated with its own verification. Steps within a phase are order-independent unless noted.

### Phase 0 — Stop the bleeding (do first; small, high certainty)

| # | Step | Files | Verify |
|---|---|---|---|
| **0.1** | **Restore `GestureMachine` in `gesture.rs`** (from `git show 67e2762:crates/pwnghost-rs/src/buttons/gesture.rs`), with its unit tests. | `crates/pwnghost-rs/src/buttons/gesture.rs` | `cargo check -p pwnghost-rs --features linux-gpio` inside `Dockerfile.builder` |
| 0.2 | Add a **feature-matrix check** to the build: `cargo check --workspace --all-targets`, then `--features pwnghost-rs/hardware`, then `--features pwnghost-rs/linux-gpio`, then both. Without it, C1 recurs. | `Makefile`, CI | The command from 0.1 runs on every build |
| 0.3 | Delete the five false `#[allow(dead_code)]` in `display_runner.rs:6,12,23,32,49`. | 1 file | `cargo check --workspace` still zero-warning |
| 0.4 | Delete `crates/agent/src/agent.rs` (orphan, never compiled). | 1 file | `cargo check` unchanged |
| 0.5 | Delete `pwncore::PersonalityConfig` (`pwncore/src/lib.rs:576–631`) — dead, and carries pre-parity defaults. | 1 file | `cargo check --workspace` |

*Rationale for ordering:* 0.1 is a possible production defect; 0.2 is what makes 0.3–0.5 (and all of Phase 3) safe to do at all.

### Phase 1 — Constants and one-line duplication (mechanical, zero behaviour change)

| # | Step | Removes |
|---|---|---|
| 1.1 | Move `UPLOAD_QUEUE_DIR`, `WPA_SEC_POTFILE`, blueducky state path into `pwncore` as the single source. Update `agent/src/plugins.rs:16`, `pwnghost-rs/src/lib.rs:9,11`, `ui/web/src/api.rs:464,657`. | B4, B5 |
| 1.2 | Add `BettercapClient::bootstrap(staging, min_rssi)`; replace `main.rs:607, 1705, 1730`. | B2 |
| 1.3 | Add `PwnConfig::plugin_enabled(name)`; replace the five call sites. **Decide the absent-plugin default explicitly** and document it. | B6 |
| 1.4 | Collapse `sysinfo.rs`'s `read_cpu_temp`/`read_cpu_temp_c`, and factor one `meminfo_totals` under `read_ram_usage_mb` + `read_mem_percent`. | B8 |
| 1.5 | Add `spawn_self(args)` in `pwnghost-rs`, always `env_remove("NOTIFY_SOCKET")`; replace `main.rs:353`, `api.rs:488, 541`. | B7 |

### Phase 2 — Dependency and feature hygiene (mechanical, needs Phase 0.2)

| # | Step |
|---|---|
| 2.1 | Remove the 13 unused deps (C6). Keep `thiserror` in `[workspace.dependencies]` only if D1 is resolved toward typed errors. |
| 2.2 | Delete the `radio/bluetooth` feature and its three deps — it gates nothing (C7). |
| 2.3 | Decide `rl-agent/checkpoint.rs` (190 lines, no callers, no training pipeline): delete, or move behind an off-by-default `training` feature following the `legacy-binary-patch` model. |
| 2.4 | Decide `fw-patcher/keepalive.rs`: **wire it** (the crate docs call it the actual crash fix) or gate it. Do not delete. |
| 2.5 | Prune the remaining C5 items; mark `mesh::parse_mesh_ie` as a documented open workstream rather than leaving it looking live. |
| 2.6 | Add `tracing` calls to `bettercap` and `blueducky`, or drop the declared dep. Prefer adding — these are the two least observable subsystems. |

### Phase 3 — The `main.rs` split (the main event; strictly sequenced)

| # | Step | Result |
|---|---|---|
| **3.1** | Introduce `struct LoopState` in `pwnghost-rs` holding the ~22 locals the `select!` arms close over. `main` builds it; the loop borrows it. **No arm bodies move yet.** | Enables everything after; verifiable by `cargo check` alone |
| 3.2 | Move `mod sd_notify` (`main.rs:41–73`) and `mod liveness` (`main.rs:95–172`) to `src/sd_notify.rs`, `src/liveness.rs`. Pure file move. | −130 lines from `main.rs` |
| 3.3 | Extract the display arm (`main.rs:1748–2002`) to `src/loop/display_tick.rs`. Take `DisplaySnap` (`:942–965`) with it. Smallest of the three, and `display_runner` already sits beside it. | −255 |
| 3.4 | Extract the bettercap-poll arm (`main.rs:1090–1384`) to `src/loop/bettercap_poll.rs`. | −295 |
| 3.5 | Extract the epoch arm (`main.rs:1385–1747`) to `src/loop/epoch.rs`. Largest and most entangled; do last. | −363 |
| 3.6 | Extract startup (`main.rs:408–1075`) to `src/startup.rs` returning `LoopState`. | −660 |
| 3.7 | **Now** add the tests that E1 says are missing — each arm is a callable `async fn` over `LoopState`. | Coverage on the paths that caused every past incident |

Projected `main.rs` after 3.6: ~300 lines (arg parsing, `LoopState` construction, the `select!` dispatch table, shutdown).

### Phase 4 — Signature and API cleanup (after Phase 3; touches the same call sites)

| # | Step |
|---|---|
| 4.1 | Introduce `ui_display::FrameState` (A3). Collapses 31 parameter declarations, deletes `DisplaySnap`, removes two `#[allow(clippy::too_many_arguments)]`. Depends on 3.3. |
| 4.2 | Add `blocking_bounded<T>(dur, f)` (B3/D4); replace the five `unwrap_or_else(|e| Err(anyhow!("{e}")))` and four timeout ladders. Depends on 3.4/3.5. |
| 4.3 | Split `impl Agent` into `agent::{policy, channels, world}` (A2). Independent of Phase 3. |
| 4.4 | Add `ApiError: IntoResponse` in `ui-web`; convert the 20 HTTP-200-with-error-body handlers (D3). Independent. |

### Phase 5 — Error-handling policy and the process-spawn sweep (highest risk; last)

| # | Step |
|---|---|
| 5.1 | Write down the error policy (D1): anyhow-everywhere, or typed errors in `pwncore`. Land the `thiserror` decision from 2.1 with it. |
| 5.2 | Change `{}` to `{:#}` in the anyhow `warn!`/`error!` sites at `main.rs:536, 744, 794, 838, 858, 1045` (D5). One-line change, immediately better field logs. |
| 5.3 | Raise `ui-display`'s context density: replace bare `anyhow!` + `map_err` with `.with_context` on the SPI/GPIO paths so a panel failure keeps its cause chain (D2). |
| 5.4 | **Introduce `pwncore::proc::run_bounded` and migrate the 54 `Command::new` sites one crate at a time** (B9), in this order: `radio` (24 sites, mostly already `.status()`-only), `fw-patcher` (15), `ui-web` (4), `pwnghost-rs` (3), `agent` (1 — `hcxpcapngtool`, which is the one E8 wants bounded internally). Each crate is its own PR. |

---

## 4. Summary of what to fix first

If only three things get done:

1. **`GestureMachine` (C1)** — a `#[cfg(feature)]`-gated import with no definition, in the feature the shipping Docker build enables. Verify in the builder container before anything else.
2. **`LoopState` + the three arm extractions (3.1–3.5)** — 941 lines of the most incident-prone code in the project currently have zero tests because they are not addressable. Nothing else in this report unlocks as much.
3. **`pwncore::PersonalityConfig` (B1)** — a dead type in the shared crate holding the exact defaults a past bug fixed. Five lines to delete, and it stops the next person walking into it.
