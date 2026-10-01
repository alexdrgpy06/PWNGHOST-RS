# PWNGHOST-RS ↔ Jayofelony Pwnagotchi Complete System Gap & Parity Matrix

> ⚠️ **Reliability note (2026-07-24):** Several claims in this auto-generated
> matrix did **not** survive source verification — a fabricated jay `/api/status`
> endpoint, "idle voice cycling needed", "mood hooks unwired", "missing silence
> tags", and the "peer network fallback" gap were all **REFUTED**. Treat every
> row here as a *lead to verify*, not a fact. See **`VERIFY_SWEEP.md`** and
> **`RUNTIME_PARITY_FIXES.md`** for the verified findings and what was actually
> fixed.

## Changelog

### 2026-08-07 — re-verification sweep against `docs/audit/2026-08-07-jay-parity-delta.md`

A read-only re-audit of the vendored upstream tree and `crates/**` was performed
(`docs/audit/2026-08-07-jay-parity-delta.md`, §5 lists every row of *this*
document that failed re-verification). Corrections applied here — **rows were
corrected in place, nothing verified was removed**:

| Area | Change |
|---|---|
| §1 | Reference pin made explicit: vendored `a15ae8fc` (v2.9.5.5, branch `noai`), 9 commits behind upstream HEAD `1d0026ea`. Upstream default branch is **`noai`**, not `master`. |
| A-2 | **Refuted:** support-network / `set_grateful()` is *implemented* (`personality.rs:325`). Re-scoped to the real, still-open defect: it ignores `bond_encounters_factor`. |
| B-3 | Silence gap was **0 of 13 applied**, not 7 of 13; the upstream tag list quoted here was partly fabricated. Both corrected. Now **FIXED** today. |
| B-4, B-5 | New rows: `ap_ttl`/`sta_ttl` and the upload whitelist privacy gate — both **FIXED** today. |
| D | **Refuted:** upstream is not "only `/` and `/ui`" — `handler.py:35-80` registers ~15 routes. Table rewritten around the real routes; `/shutdown` **FIXED** today, `/restart` and `/inbox` are newly-surfaced real gaps. |
| E-1, G-1 | Lua built-in count corrected **19 → 17**; `gpio_buttons.lua` and `pwncrack.lua` **do not exist**. `BUILTINS` citation corrected to `plugins.rs:249-267`. |
| E-3 | `webgpsmap`/`pwnstore_ui` are no longer phantom-configured; the "silent no-op toggle" symptom is resolved. Severity MED → LOW. |
| F-2 | Partially stale: a real peer source now exists (`pwnghost-rs/src/pwngrid.rs`). |
| G-2 | Hook denominator corrected; `on_unread_inbox` and `on_updating` added; the double-counted `on_sleep` row removed. |
| A-3 | Citation corrected: `crates/rl-agent/` (hyphen), not `crates/rl_agent/`. |

**Four P1 items from `2026-08-07-jay-parity-delta.md` §6 were implemented the
same day** and are marked **NOW FIXED (2026-08-07)** in the rows below —
implementation notes in `docs/audit/2026-08-07-p1-field-fixes-report.md`:
wpa-sec whitelist privacy gate (B-5), `bettercap.silence` emission (B-3),
`ap_ttl`/`sta_ttl` (B-4), web `/shutdown` (D).

> ⚠️ Line numbers in `crates/pwnghost-rs/src/main.rs` are being churned by an
> in-flight extraction of `bettercap_ops.rs` / `loop_arms/` / `loop_state.rs`.
> Rows touching that crate cite **function names and modules** in preference to
> line numbers.

---

## 1. Executive Overview

This matrix presents a comprehensive, module-by-module audit comparing the reference Python implementation **jayofelony/pwnagotchi** against **PWNGHOST-RS** (Rust daemon).

**Reference pin (verified 2026-08-07, `2026-08-07-jay-parity-delta.md` §2):**

| | Value |
|---|---|
| Vendored tree | `pwnagotchi/` @ `a15ae8fcf4aed9e3f02cf90b037a0224dab46b02` (2026-07-09) |
| Vendored version | `2.9.5.5` (`pwnagotchi/pwnagotchi/_version.py:1`); `git describe` → `v2.9.5.4-137-ga15ae8fc` |
| Vendored branch | **`noai`** |
| Upstream default branch | **`noai`** — **not `master`**. `master` is `6cdc8922`, stale since 2025-03-08, and must not be used as the reference. |
| Upstream HEAD | `1d0026ea377835e529b001623a83bbc349e8f714` (2026-07-28) |
| Drift | **9 commits / 19 days behind**, `behind_by = 0` — a clean fast-forward ancestor |

Anything in this document that says "current jayofelony" without a hash means
"jayofelony as of 2026-07-09". The 9 unmerged commits are upstream
*de-pluginising* `auto-tune`, `cache` and `bt-tether` into core modules — a
divergence in architecture direction, not (yet) in field behaviour.

Every finding is substantiated with precise `file:line` evidence from both codebases.

---

## 2. Deep Subsystem Audit

### Subsystem A: Brain, Mood State Machine & Decision Engine

#### 1. Inactivity & Epoch Metrics
- **Jayofelony Reference**: `pwnagotchi/epoch.py:10-92`
  - Maintains `Epoch` object tracking `inactive_for`, `active_for`, and `blind_for` counters.
  - Duration incremented dynamically via `wait_for(t)` loop pauses.
- **PWNGHOST-RS Implementation**: `crates/agent/src/epoch.rs:18-84`
  - `EpochState` mirrors `inactive_epochs`, `active_epochs`, `blind_epochs`, and epoch start timestamps.
- **Status**: **PARITY (100% Structural Equivalence)** | **[PARITY]** | **LOW**

#### 2. Mood Cascade Precedence & Support Network
- **Jayofelony Reference**: `pwnagotchi/automata.py:48-85`
  - Cascade order: `set_bored()` $\rightarrow$ `set_sad()` $\rightarrow$ `set_angry()` $\rightarrow$ `set_lonely()`.
  - For each mood, evaluates support network factor:
    $$\text{support\_factor} = \frac{\sum \text{peer.encounters}}{\text{personality.bond\_encounters\_factor}}$$
    If $\text{support\_factor} \ge 1.0$, overrides bad mood with `set_grateful()`.
- **PWNGHOST-RS Implementation**: `crates/agent/src/personality.rs:313-327`
  - ~~`set_grateful()` and support network checks are absent because peer mesh state is unpopulated~~ → **REFUTED (2026-08-07)**. The support-network override **is implemented**: the negative cascade runs first, then `if !peers.is_empty() { return Mood::Grateful; }` at `personality.rs:325`. The in-code comment at `:317-323` records that this already replaced an older bug where any peer short-circuited to `Motivated` *before* the cascade ran.
  - **The real, still-open defect is narrower:** the override is **unweighted**. `bond_encounters_factor` is read into the struct (`personality.rs:18,58`, default `20000.0` at `:89`) and **never compared against anything**; there is no `sum(peer.encounters) / bond_factor >= factor` test and no per-mood `factor` (upstream: `automata.py:37-41`, with `factor = inactive_for / bored_num_epochs` at `:58,68,77` and `1.0` for lonely at `:49`).
  - **Consequence:** *any single visible peer with zero accumulated encounters permanently converts every negative mood to `Grateful`* — Bored, Sad, Lonely and Angry never display and their mood hooks never fire. On a device whose face is the primary status channel, this silently disables most of it. Only mitigated in the field because `pwngrid` is documented as panicking on this board (`tools/rebase-jayofelony/build.sh:731-741`) — a bug, not a safeguard.
  - **Related (P4 hygiene):** a second, unused `PersonalityConfig` at `crates/pwncore/src/lib.rs:575-620` carries pre-fix defaults (`bored_num_epochs: 50`, `sad_num_epochs: 100`, `bond_encounters_factor: 1.0`). Inert today — nothing outside `pwncore` constructs it — but a loaded gun for whoever wires it up.
- **Status**: **LOGIC GAP (Support-Network Override Ignores `bond_encounters_factor`)** | **[LOGIC-GAP]** | **MED** *(was mis-stated as "missing entirely"; the gap is real but different)*

#### 3. Target Selection Engine: Bandit RL vs Threshold Heuristic
- **Jayofelony Reference**: `pwnagotchi/agent.py:210-280`
  - Iterates `self._access_points` returned by bettercap.
  - Filters out stale APs (`is_stale(ap)`). Selects the first available target matching minimum RSSI (`personality.min_rssi`).
- **PWNGHOST-RS Implementation**: `crates/agent/src/lib.rs:339-380` & `crates/rl-agent/src/policy.rs:25-90` *(path corrected 2026-08-07: the crate dir is `rl-agent`, hyphenated)*
  - Extracts 6-dimensional feature vector (channel density, max RSSI, active clients, epoch duration, blind count, last action).
  - Feeds features into a Multi-Armed Epsilon-Greedy Bandit policy. Selects action (`Deauth`, `Associate`, `Hop`, `Sleep`) adaptively.
- **Status**: **INTENTIONAL DIVERGENCE (Architectural Improvement)** | **[INTENTIONAL-DIVERGENCE]** | **LOW**

#### 4. Stale Target Recon Guard (`is_stale`)
- **Jayofelony Reference**: `pwnagotchi/automata.py:100-120`
  - Tracks miss history (`_history[bssid]`). If misses exceed `personality.max_misses_for_recon` (default 5), target is flagged stale and skipped for 10 epochs.
- **PWNGHOST-RS Implementation**: Missing from `crates/agent/src/lib.rs`.
  - No per-BSSID miss tracking exists. `AgentAction::Deauth` executes on the highest RSSI target regardless of prior failed association attempts.
- **Status**: **LOGIC GAP (Missing Recon Backoff)** | **[LOGIC-GAP]** | **MED**

#### 5. Configuration Default Threshold Discrepancies
- **Jayofelony Defaults**: `pwnagotchi/defaults.toml:12-40`
  - `personality.bored_num_epochs = 15`
  - `personality.sad_num_epochs = 25`
  - `main.mon_max_blind_epochs = 50`
- **PWNGHOST-RS Defaults**: `crates/config/src/schema.rs:88-150`
  - ~~`personality.bored_num_epochs = 50`~~ → **50** (see REWORK_PLAN.md Workstream G: partially fixed)
  - ~~`personality.sad_num_epochs = 100`~~ → **100** (see REWORK_PLAN.md Workstream G: partially fixed)
  - ~~`main.mon_max_blind_epochs = 5`~~ → **50** (see REWORK_PLAN.md Workstream G: fixed)
- **Status**: **LOGIC GAP (Partially Fixed, see Workstream G reconciliation below)** | **[LOGIC-GAP]** | **MED** → **LOW** (partially resolved)

---

### Subsystem B: Bettercap Client & Handshake Capture Pipeline

#### 1. Transport Protocol Asymmetry
- **Jayofelony Reference**: `pwnagotchi/bettercap.py:25-90`
  - Initializes WebSocket connection (`ws://127.0.0.1:8081/api/events`).
  - Asynchronously consumes event stream, filtering on `wifi.client.handshake`, `wifi.ap.new`, `wifi.client.new`.
- **PWNGHOST-RS Implementation**: `crates/bettercap/src/client.rs:36-110`
  - Does NOT consume WebSockets. Issues synchronous REST polling `GET /api/session/wifi` every 3 seconds via `ureq`.
  - Commands (`wifi.recon`, `wifi.deauth`, `wifi.assoc`) issued via `POST /api/session`.
- **Status**: **INTENTIONAL DIVERGENCE (REST Polling vs WebSocket Push)** | **[INTENTIONAL-DIVERGENCE]** | **LOW** (functional, pragmatic for simple event handling)

#### 2. Handshake Detection & Promotion Pipeline
- **Jayofelony Reference**: `pwnagotchi/agent.py:140-165`
  - Handshake payload received directly from WebSocket event `wifi.client.handshake`.
  - Relies on bettercap setting `set wifi.handshakes.file /root/handshakes` to write pcap files to disk.
- **PWNGHOST-RS Implementation**: `crates/agent/src/capture.rs:45-185`
  - `CaptureMonitor` scans `/var/tmp/pwnghost` staging directory every loop iteration.
  - When a `.pcap` or `.pcapng` file appears, extracts hashcat sidecar via `hcxpcapngtool`.
  - Promotes raw pcap and extracted `.22000` hashcat sidecar file to permanent storage (`/etc/pwnghost/handshakes`).
- **Status**: **PARITY / IMPROVEMENT (Automated Hashcat Sidecar Extraction)** | **[PARITY]** | **LOW**

#### 3. Event Silence Filtering
- **Jayofelony Reference**: `pwnagotchi/agent.py:69-71`
  - Issues `events.ignore <tag>` once **per tag**, each wrapped in its own `try/except` with `verbose_errors=False`.
  - ~~Tag list cited as including `ble.device.discovered`, `sys.cpu`, `net.sniff.pcap`~~ → **CORRECTED (2026-08-07): those three tags do not appear anywhere in `pwnagotchi/defaults.toml`** — the original citation was partly fabricated. The real 13 tags are: `ble.device.new`, `ble.device.lost`, `ble.device.service.discovered`, `ble.device.characteristic.discovered`, `ble.device.disconnected`, `ble.device.connected`, `ble.connection.timeout`, `wifi.client.new`, `wifi.client.lost`, `wifi.client.probe`, `wifi.ap.new`, `wifi.ap.lost`, `mod.started`.
- **PWNGHOST-RS — what the gap actually was**: ~~"Silences only 7 event tags (missing 6)" at `crates/bettercap/src/client.rs:88-105`~~ → **CORRECTED. The configured list was never short — it was never *sent*.** The default list in `crates/config/src/schema.rs:905` (mirrored at `crates/config/src/defaults.toml:108-122`, migrated at `migrate.rs:251`) is complete and correct at 13 tags, but `grep -rn "events.ignore" crates/ --include=*.rs` returned **zero hits**; `client.rs:88-105` is command-response parsing, not silence handling. **The real state was 0 of 13 applied, not 7 of 13** — the original row *understated* the gap.
- **PWNGHOST-RS — NOW FIXED (2026-08-07)**: `bettercap_ops::apply_silence(&BettercapClient, &[String])` in `crates/pwnghost-rs/src/bettercap_ops.rs:85`, issuing `events.ignore <tag>` per tag (`:88`), called from the bettercap bootstrap in `crates/pwnghost-rs/src/main.rs:688`. Design points, per `docs/audit/2026-08-07-p1-field-fixes-report.md` §2:
  - One request per tag, **not** a semicolon-chained command — bettercap answers a chained command with a single status, so one rejected tag would take the whole batch down. Rejections log at `debug` (`bettercap_ops.rs:92`), mirroring upstream's per-tag `try/except`.
  - A timeout **aborts the remaining tags** (`:96`) rather than paying the bettercap join timeout 13 times over; the main-loop watchdog budget outranks best-effort event filtering.
  - Re-applied on **every** bootstrap path — initial bootstrap, reconnect re-assert, the healer's `RestartCapture` soft reset, and `RebuildInterface` — because a bettercap restart drops its event filters, which would otherwise restore the spam for the rest of uptime.
  - Skipped on the boot path when bettercap never answered, to avoid 13 guaranteed-failing requests during startup.
- **Severity re-rated**: not cosmetic. The log mount is a 50 MB zram (`crates/config/src/defaults.toml:127-133`) sharing RAM with the capture pipeline; per-probe/per-AP event spam competes for it.
- **Status**: **NOW FIXED (2026-08-07)** | **[LOGIC-GAP → RESOLVED]** | was **MED** (re-rated up from LOW before the fix)

#### 4. Bettercap Bootstrap: `ap_ttl` / `sta_ttl`
- **Jayofelony Reference**: `pwnagotchi/agent.py:75-82` issues `set wifi.ap.ttl <ap_ttl>` and `set wifi.sta.ttl <sta_ttl>`; defaults `120` / `300` at `pwnagotchi/defaults.toml:155-156`.
- **PWNGHOST-RS — what the gap was**: both keys were **absent from `PersonalityConfig`** entirely, so neither `set` was ever issued and bettercap kept its own longer session TTLs. The agent therefore kept selecting APs that had already left, wasting deauth/assoc budget — the same class of yield loss as the channel-12 regdomain waste.
- **PWNGHOST-RS — NOW FIXED (2026-08-07)**: `PersonalityConfig.ap_ttl` / `.sta_ttl` at `crates/config/src/schema.rs:526,535`, defaults `120`/`300` (`:607,611`), documented under `[personality]` in `crates/config/src/defaults.toml:82`. Emitted by `bettercap_ops::bootstrap_cmd` (`crates/pwnghost-rs/src/bettercap_ops.rs:44`), which now leads with `set wifi.ap.ttl {}; set wifi.sta.ttl {};`.
  - Both use `#[serde(default = "fn")]`, **not** a bare `#[serde(default)]` — a bare one yields `u32::default()` (0) for any config predating the keys, which tells bettercap to expire every AP instantly. The same landmine is documented three fields up for `deauth`/`associate`. Pinned by 3 tests (`schema.rs:1110-1129`).
  - The bootstrap string had been duplicated in three places (bootstrap + two healer paths) and had already drifted apart once; the healer copies now reuse `bootstrap_cmd`, so TTL and silence settings cannot be the ones that go missing on a heal.
- **Status**: **NOW FIXED (2026-08-07)** | **[LOGIC-GAP → RESOLVED]** | was **MED** (capture-yield impact)

#### 5. Upload Whitelist Privacy Gate
- **Jayofelony Reference**: `pwnagotchi/plugins/default/wpa-sec.py:72` — `remove_whitelisted([filename], config['main']['whitelist'])` filters **before** the handshake is queued for upload.
- **PWNGHOST-RS — what the gap was**: `main.rs` enqueued **every** capture unconditionally. `Agent::is_targetable` (`crates/agent/src/lib.rs:610-628`) gates *targeting* only, and handshakes also arrive from passive capture — so a user who whitelisted their own home SSID still had that handshake queued and shipped to `wpa-sec.stanev.org` on the next internet window. Privacy-relevant, and the highest-ranked P1 in the 2026-08-07 delta.
- **PWNGHOST-RS — NOW FIXED (2026-08-07)**: `handshake_is_uploadable(&[String], &pwncore::Handshake)` at `crates/pwnghost-rs/src/main.rs:400`, applied ahead of the enqueue loop (`crates/pwnghost-rs/src/loop_arms/bettercap_poll.rs:269`) so it covers **both** upload services (`wpa-sec` and `ohcapi`), not just wpa-sec.
  - Matching deliberately mirrors `Agent::is_targetable`: exact SSID match first, then MAC-parsing entries against the BSSID — upstream's `main.whitelist` mixes both forms in one list. A hidden-AP handshake with no SSID is still checked against the MAC entries.
  - A whitelisted handshake is still kept locally and still counts for the epoch and the panel; only the outbound queue is skipped, with an `info!` naming the network so the behaviour is visible rather than silent.
  - 6 regression tests (`main.rs:1248-1306`), including the allow-list-inversion case (a set whitelist must not silently stop *every* upload).
- **⚠️ Residual gap, NOT fixed:** the same leak exists for **wigle**. `crates/lua/wigle.lua:111`'s `on_handshake` spools a CSV row with SSID, BSSID and a live GPS fix for every capture with no whitelist check — so a whitelisted network's name, MAC and **street-level coordinates** still reach wigle.net. The Rust gate cannot cover it: wigle deliberately bypasses the upload queue because it needs the GPS fix from the moment of capture. Fix belongs in `crates/lua/wigle.lua`. `wpa_sec.lua` and `ohcapi.lua`'s `on_handshake` are bare `return true` no-ops, so for those two the Rust gate is the complete fix.
- **Status**: **FIXED for wpa-sec + ohcapi (2026-08-07); OPEN for wigle** | **[LOGIC-GAP]** | **HIGH** (privacy)

---

### Subsystem C: Display & Visual Layout

#### 1. Hardware Resolution & Logical Canvas
- **Jayofelony Reference**: `pwnagotchi/ui/hw/waveshare2in13_V4.py:15-30`
  - Canvas resolution: 250×122 1-bit monochrome format.
- **PWNGHOST-RS Implementation**: `crates/ui/display/src/driver.rs:40-80`
  - Canvas resolution: 250×122 1-bit packed byte array buffer.
- **Status**: **PARITY (100% Canvas Size Match)** | **[PARITY]** | **LOW**

#### 2. Logical Coordinates Anchor Matrix
Both implementations use exact matching anchor positions for all 8 core UI elements:

| UI Element | Jayofelony Anchor (`waveshare2in13_V4.py`) | PWNGHOST-RS Anchor (`layout.rs:23-45`) | Offset Delta |
|---|---|---|---|
| `channel` | (0, 0) | (0, 0) | **0px** |
| `aps` | (28, 0) | (28, 0) | **0px** |
| `uptime` | (185, 0) | (185, 0) | **0px** |
| `name` | (5, 20) | (5, 20) | **0px** |
| `status` | (125, 20) | (125, 20) | **0px** |
| `face` | (0, 40) | (0, 40) | **0px** |
| `friend_face` | (0, 92) | (0, 92) | **0px** |
| `friend_name` | (40, 94) | (40, 94) | **0px** |
| `shakes` / `PWND` | (0, 109) | (0, 109) | **0px** |
| `mode` | (225, 109) | (225, 109) | **0px** |

- **Status**: **PARITY (Exact 0px Offset Delta)** | **[PARITY]** | **LOW**

#### 3. Font & Kaomoji Rasterization Engine
- **Jayofelony Reference**: `pwnagotchi/ui/view.py:30-90` & `faces.py:10-80`
  - Uses Python PIL (`ImageDraw`, `ImageFont`) bitmap font rendering. Kaomoji faces drawn as string text blocks.
- **PWNGHOST-RS Implementation**: `crates/ui/display/src/ttf.rs:20-95` & `fonts.rs`
  - Uses `Fontdue` TrueType font rasterizer (DejaVuSansMono-Bold 35pt face) into 1-bit packed framebuffer.
- **Status**: **INTENTIONAL VISUAL DIVERGENCE (Crisp TTF vs PIL Bitmap)** | **[VISUAL-GAP]** | **LOW** (improvement over blocky bitmap)

#### 4. Supported Display Types *(added 2026-08-07 — this subsystem did not previously mention it)*
- **Jayofelony Reference**: `pwnagotchi/ui/hw/` contains **101** driver modules; `pwnagotchi/ui/display.py:29-266+` dispatches on ~90 `is_*` predicates (waveshare 1in02→13in3k, inky, inkyv2, papirus, dfrobot v1/v2, displayhatmini, gamepi15/20, lcdhat, oledhat, minipitft, pirateaudio, spotpear, gfxhat, argonpod, whisplay, weact2in9, …).
- **PWNGHOST-RS Implementation**: **3** — `WaveshareV4`, `WaveshareV3`, `Ssd1306_128x64` (`crates/ui/display/src/driver.rs:109-125`); 4 internal `PanelKind` variants (`:162-179`).
  - Config-string naming also diverges: upstream `ui.display.type = "waveshare_4"` vs Rust `ui.display.display_type = "waveshare_v4"` (`crates/config/src/schema.rs:803`, `crates/config/src/defaults.toml:99`), and `from_config_str` (`driver.rs:118-124`) **silently falls back to `WaveshareV4` for any unrecognised string**. A user copying an upstream `config.toml` gets a silent fallback rather than an error.
- **Status**: **FEATURE GAP (3 of ~90 display types)** | **[LOGIC-GAP]** | **LOW** for the shipped hardware — the project targets the 2.13" V4 and has a hand-written driver (`crates/ui/display/src/epd_v4.rs:1`) — but it is the largest raw feature-count gap in the codebase. The silent fallback is separately **[BUG] LOW** (P4 hygiene).

---

### Subsystem D: Web UI & REST API

> ⚠️ **CORRECTED 2026-08-07.** This subsystem previously asserted *"Jayofelony
> has no REST endpoints — **only `/` and `/ui`**"*. That is **REFUTED**.
> Upstream registers its routes in `pwnagotchi/ui/web/handler.py:35-80` — **~15
> routes**, not 2. (`server.py` defines none, which is why the original sweep
> looked in the wrong file and found nothing.) The narrower claim *"upstream has
> no REST **JSON** API"* does hold, and the Rust JSON API is still correctly
> classed as additive — but the old wording **hid three real gaps**: shutdown,
> restart/mode-switch, and the entire inbox feature.

#### 1. Upstream routes and their Rust counterparts

| Upstream route (`ui/web/handler.py`) | Rust equivalent | Parity Type | Detail |
|---|---|---|---|
| `GET /` (rendered `index.html`) | ✅ `crates/ui/web/src/server.rs:85` | **PARITY** | — |
| `GET /ui` (PNG frame) | ✅ `server.rs:84` & `frame_png` | **PARITY** | Live 250×122 PNG framebuffer. |
| `POST /reboot` | ✅ `/api/reboot`, `server.rs:81` | **PARITY** | — |
| `POST /shutdown` (`handler.py:260-272`) | ✅ **NOW FIXED (2026-08-07)** — `shutdown_system()` at `crates/ui/web/src/api.rs:483`, routed at `server.rs:89-90` | **PARITY (NEW)** | See #2 below. |
| `POST /restart` (AUTO↔MANU mode switch, `handler.py:273-285`) | ❌ **MISSING** — mode is CLI-only (`crates/pwnghost-rs/src/main.rs:442`) | **[LOGIC-GAP]** MED | Newly surfaced; was hidden by the "only `/` and `/ui`" claim. |
| `GET /inbox`, `/inbox/profile`, `/inbox/peers`, `/inbox/<id>`, `/inbox/new`, `/inbox/send`, `/inbox/<id>/<mark>` (`handler.py:119-214`) | ❌ **MISSING entirely** | **[LOGIC-GAP]** LOW | The whole pwngrid messaging feature. Blocked behind Subsystem F-2 / grid work; P3 — no field consequence today. |
| `GET /css/theme.css` (server-generated accent CSS, `handler.py:305-315`) | ⚠️ different mechanism — client-side from `/api/config` (`crates/ui/web/templates/index.html:661`) | **INTENTIONAL-DIVERGENCE** | Functional parity, **not** a gap. `ui.web.theme.accent_*` is *not* dead config — checked specifically. |
| `GET /plugins/<name>/<subpath>` (`handler.py:215`) | ✅ `/api/plugins/:name/webhook/*path`, `server.rs:78` | **PARITY** | — |

#### 2. Web `/shutdown` — NOW FIXED (2026-08-07)

- **Was:** the image ships `safe-shutdown.service` plus the `/lib/systemd/system-shutdown/safe-shutdown.sh` hook to rsync the zram-backed log/data mounts to the SD card before the kernel goes down — and the only clean triggers were the physical long-press and SSH. Someone on the dashboard over the USB/BT link had no clean route, so the realistic way to end a field session was pulling power, which skips the hook entirely and loses whatever the periodic rsync timer had not flushed.
- **Now:** `shutdown_system()` (`crates/ui/web/src/api.rs:483`) runs `systemctl poweroff` — the same command the physical long-press binds to (`ButtonAction::Shutdown`), and the same indirection rationale as `reboot_system`: `systemctl` asks PID 1 over D-Bus rather than calling `reboot(2)` here, which the unit's `CapabilityBoundingSet` (no `CAP_SYS_BOOT`) would refuse.
- Registered on **both** `/api/shutdown` (matching this project's `/api/reboot`) and `/shutdown` (matching upstream's route name), inside the **`protected`** router — behind the same HTTP Basic auth as reboot, not open.
- Dashboard gets a `shutdown` button beside `reboot` with a deliberately harsher confirm ("You will need physical access to turn it back on"): a stray reboot costs a minute, a stray shutdown costs a walk to the device.

#### 3. Rust-only additive REST/WS surface

~16 endpoints with no upstream counterpart — `/api/status`, `/api/session`, `/api/config` (GET/POST), `/api/handshakes`, `/api/peers`, `/api/loot/export.{zip,csv}`, `/api/cracked`, `/api/blueducky*`, `/ws`, `/ws/terminal`, `/ws/logs` — registered at `crates/ui/web/src/server.rs:63-91`. Validated for self-consistency, not as a superset.

- **Status**: **MIXED** — additive JSON API **[INTENTIONAL-DIVERGENCE] LOW**; `/shutdown` **RESOLVED (2026-08-07)**; `/restart` **[LOGIC-GAP] MED**; `/inbox` **[LOGIC-GAP] LOW**

---

### Subsystem E: Plugin Architecture & Hardware Targets

#### 1. Embedded Plugin Ecosystem
- **Jayofelony Reference**: 24 standard Python plugins (enumerated in Subsystem G below).
- **PWNGHOST-RS Implementation**: ~~19 Lua plugins in `crates/agent/src/plugins.rs:96-116`~~ → **CORRECTED (2026-08-07): 17 Lua plugins**, registered in `PluginManager::BUILTINS` at **`crates/agent/src/plugins.rs:249-267`** (the old `:96-116` citation was stale). Verified two ways: `BUILTINS` has 17 entries, and `crates/lua/` contains exactly 17 `.lua` files. The old count of 19 double-counted `gpio_buttons.lua` and `pwncrack.lua`, **neither of which exists** — see Subsystem G-1.
- **Status**: **PARTIAL GAP (17/24 ported as plugins; 18/24 counting `gpio_buttons`' native reimplementation; 6 genuinely absent)** | **[PARITY]** | **LOW** (see Subsystem G for detailed enumeration)

#### 2. `ups_lite` I2C Hardware Address Bug
- **Jayofelony Reference**: `pwnagotchi/plugins/default/ups_lite.py:15`
  - Targets the **CW2015** fuel gauge chip at I2C bus address `0x62`.
- **PWNGHOST-RS Implementation**: `crates/lua/ups_lite.lua:48`
  - ~~Targeted **MAX17040** chip at I2C address `0x36`~~ → **Fixed (2026-07-20)** to address `0x62` (CW2015, see REWORK_PLAN.md Workstream G).
- **Status**: **FIXED** | **[BUG]** | **HIGH** (now resolved; was causing permanent battery read failures)

#### 3. Unimplemented Plugins (`webgpsmap`, `pwnstore_ui`)
- **Jayofelony Reference**: `plugins/default/webgpsmap.py` (404 L) + `webgpsmap.html`; `plugins/default/pwnstore_ui.py` (370 L).
- **PWNGHOST-RS Implementation**: ~~Configured in `crates/config/src/schema.rs` but lack `.lua` files in `PluginManager::BUILTINS` (lines 96-116); WebUI toggle is a silent no-op~~ → **CORRECTED (2026-08-07). The "silent no-op toggle" symptom is RESOLVED.** `default_plugins()` (`crates/config/src/schema.rs:161-236`) emits exactly 18 keys and **neither plugin appears**, nor does either appear in `crates/config/src/defaults.toml`. There is no toggle left to be a no-op. The `.lua` files are still absent — that is all that remains.
  - `BUILTINS` citation corrected to `crates/agent/src/plugins.rs:249-267`.
- **Status**: **FEATURE GAP (plugin absent, no phantom config)** | **[LOGIC-GAP]** | ~~**MED**~~ → **LOW** (severity downgraded 2026-08-07: the misconfiguration that justified MED no longer exists)

#### 4. Reference-file drift: `[plugins.grid]` *(found 2026-08-07)*
- `crates/config/src/defaults.toml:201-202` declares `[plugins.grid] enabled = true`, but the real source of truth `default_plugins()` puts `grid` in the **disabled** list (`crates/config/src/schema.rs:194`, per commit `3c050c6`). The reference file was not updated alongside the schema — the exact desync its own header comment (`defaults.toml:9-12`) warns about.
- Harmless at runtime (that file is never parsed) but actively misleading to a reader.
- **Status**: **DOC DRIFT** | **[BUG]** | **LOW** (P4 hygiene)

---

### Subsystem F: Config, Security, Mesh & Serde Schema

#### 1. WebUI Basic Authentication & CSRF
- **Jayofelony Reference**: `pwnagotchi/ui/web/server.py:25-50`
  - Enforces HTTP Basic Auth credentials when `ui.web.auth = true`. Wraps endpoints with `CSRFProtect`.
- **PWNGHOST-RS Implementation**: `crates/ui/web/src/server.rs:30-90`
  - WebUI Auth is **FIXED** (basic_auth middleware in `crates/ui/web/src/server.rs`). HTTP Basic Auth enforced when configured.
- **Status**: **PARITY (FIXED)** | **[PARITY]** | **LOW**

#### 2. Peer Mesh Network Transport
- **Jayofelony Reference**: `pwnagotchi/mesh/` & `identity.py`
  - Utilizes Go `pwngrid-peer` daemon for RSA key generation, JWT enrollment, and 802.11 beacon vendor IE broadcasting.
- **PWNGHOST-RS Implementation**: `crates/agent/src/mesh.rs`
  - Still true of `MeshManager` itself: `build_mesh_ie()` and `update_peer()` have **0 callers**, and the radio TX/RX path never transmits or parses mesh IEs.
  - **PARTIALLY STALE (corrected 2026-08-07):** a **real peer source now exists**. `crates/pwnghost-rs/src/pwngrid.rs:1-18` polls the local `pwngrid-peer` daemon and `crates/pwnghost-rs/src/main.rs:1430` calls `agent.update_peers(...)`. Peer count is **no longer structurally pinned at zero** — which is precisely what makes the unweighted Grateful override in Subsystem A-2 reachable.
  - **UNVERIFIED:** whether `pwngrid-peer` actually runs on this board. `tools/rebase-jayofelony/build.sh:731-741` records that it **panics on startup**, and `build.sh:877` still enables `pwngrid-peer.service` for the pwnghost-rs image (the `systemctl mask` at `build.sh:763` is inside the `KEEP_PWNAGOTCHI` branch only — not a contradiction; both blocks were read). Also **UNVERIFIED**: whether `crates/agent/src/identity.rs` produces a pwngrid-compatible identity.
  - Separately, `crates/lua/grid.lua:10` POSTs directly to `https://api.opwngrid.com/api/v1/report` — upstream's host is `opwngrid.**xyz**` (`pwnagotchi/grid.py:15`) reached via the local daemon, so this endpoint is both unauthenticated *and* on a domain upstream never uses. No `/report/ap`, so the unit never appears on the public map. `grid.lua:71` also fires on `on_epoch` + modulo rather than upstream's `on_internet_available`.
- **Status**: **LOGIC GAP (Mesh IE path inactive; peer source exists via pwngrid daemon; grid reporting points at the wrong host)** | **[LOGIC-GAP]** | **LOW** (architectural, flagged for Workstream E decision)

#### 3. Serde Struct Defaults vs Field Defaults
- **Jayofelony Reference**: Python dictionary merging against `defaults.toml`.
- **PWNGHOST-RS Implementation**: `crates/config/src/schema.rs`
  - Serde Schema audit is **VERIFIED CLEAN** (all non-zero defaults use explicit `#[serde(default = "fn_name")]`).
- **Status**: **PARITY (VERIFIED CLEAN)** | **[PARITY]** | **LOW**

---

### Subsystem G: Plugin Architecture & Hook Dispatch Coverage

#### 1. Built-in Plugin Enumeration

**Jayofelony Default Plugins (24 total):** `pwnagotchi/pwnagotchi/plugins/default/*.py`

| Plugin Name | Jay File | PWNGHOST-RS Equivalent | Status | Severity | Notes |
|---|---|---|---|---|---|
| `auto-tune` | auto-tune.py | auto_tune.lua | **PRESENT** | **[PARITY]** LOW | Lua port; adapts scan intensity based on channel density |
| `auto-update` | auto-update.py | auto_update.lua | **PRESENT** | **[PARITY]** LOW | Checks for Rust daemon updates; downloads & installs |
| `auto-backup` | auto_backup.py | auto_backup.lua | **PRESENT** | **[PARITY]** LOW | Full Lua port; backs up config & handshakes |
| `bt-tether` | bt-tether.py | bt_tether.lua | **PRESENT** | **[PARITY]** LOW | Bluetooth tethering; uses `on_internet_available` hook |
| `cache` | cache.py | cache.lua | **PRESENT** | **[PARITY]** LOW | Session metadata cache; simplified but functional |
| `example` | example.py | **N/A** | **MISSING** | **[LOGIC-GAP]** LOW | Reference plugin; not essential for production |
| `fix_services` | fix_services.py | fix_services.lua | **PRESENT** | **[PARITY]** LOW | Remedies systemd service failures; Lua port |
| `gpio_buttons` | gpio_buttons.py (44 L) | **N/A (native)** | **NOT A PLUGIN** | **[INTENTIONAL-DIVERGENCE]** LOW | **CORRECTED 2026-08-07:** ~~`gpio_buttons.lua` PRESENT~~ — **no such file**. The capability is reimplemented natively in `crates/pwnghost-rs/src/buttons/mod.rs` + `gesture.rs`, configured via `[buttons]` (`crates/config/src/schema.rs:64-79`), and rewired 2026-07-20 for the PiSugar S button (GPIO3). Functional parity, plugin-surface divergence. |
| `gps` | gps.py | gps.lua | **PRESENT** | **[PARITY]** LOW | GPS location logging; full Lua port |
| `grid` | grid.py | grid.lua | **DISABLED BY DEFAULT** | **[LOGIC-GAP]** LOW | `grid.lua` plugin is **DISABLED BY DEFAULT** pending full mesh peer discovery workstream |
| `logtail` | logtail.py | logtail.lua | **PRESENT** | **[PARITY]** LOW | Tails systemd journal; simplified but working |
| `memtemp` | memtemp.py | memtemp.lua | **PRESENT** | **[PARITY]** LOW | CPU temp & memory reporting; full port |
| `ohcapi` | ohcapi.py | ohcapi.lua | **PRESENT** | **[PARITY]** LOW | Submits to OnlineHashCrack API; full Lua port |
| `pisugarx` | pisugarx.py | pisugarx.lua | **PRESENT** | **[PARITY]** LOW | Battery monitoring for PiSugar3; formula differs slightly from upstream |
| `pwncrack` | pwncrack.py (81 L) | **N/A** | **MISSING** | **[LOGIC-GAP]** LOW | **CORRECTED 2026-08-07:** ~~PRESENT — local hashcat vs remote pwncrack.org~~ — **entirely absent**. No `crates/lua/pwncrack.lua`, no `pwncrack` in `BUILTINS`, and `grep -rn pwncrack crates/ --include=*.rs` returns nothing. The only trace is a **dangling doc-comment** at `crates/lua/bt_tether.lua:35` referring to "pwncrack.lua's shell_quote" — which is what the old row was almost certainly mistaken for. |
| `pwnstore_ui` | pwnstore_ui.py (370 L) | **N/A** | **MISSING** | **[LOGIC-GAP]** ~~MED~~ LOW | `.lua` absent. **Corrected 2026-08-07:** no longer phantom-configured — absent from `default_plugins()` and `defaults.toml`, so there is no silent no-op toggle. |
| `session-stats` | session-stats.py | session_stats.lua | **PRESENT** | **[PARITY]** LOW | Epoch-by-epoch stats logging; full Lua port |
| `switcher` | switcher.py | **N/A** | **MISSING** | **[LOGIC-GAP]** LOW | Mode switching (unclear upstream purpose); not ported |
| `ups_lite` | ups_lite.py | ups_lite.lua | **PRESENT** (FIXED) | **[PARITY]** LOW | ~~MAX17040@0x36~~ → **CW2015@0x62** (fixed 2026-07-20, see REWORK_PLAN.md G) |
| `webcfg` | webcfg.py | webcfg.lua | **PRESENT** | **[PARITY]** LOW | WebUI config editor backend; full Lua port |
| `webgpsmap` | webgpsmap.py (404 L) + `.html` | **N/A** | **MISSING** | **[LOGIC-GAP]** ~~MED~~ LOW | `.lua` absent; would also need a `/api/plugins/webgpsmap/webhook/*` handler. **Corrected 2026-08-07:** no longer phantom-configured — no silent no-op toggle. |
| `wigle` | wigle.py | wigle.lua | **PRESENT** | **[BUG]** HIGH | Submits AP data to Wigle.net; full Lua port. **⚠️ Privacy gap (2026-08-07):** `wigle.lua:111`'s `on_handshake` spools SSID + BSSID + a live GPS fix for **every** capture with no whitelist check. The Rust-side gate (Subsystem B-5) does not cover it — wigle bypasses the upload queue by design. **OPEN.** |
| `wittypi` | wittypi.py | **N/A** | **MISSING** | **[LOGIC-GAP]** LOW | WittyPi board control; not ported (optional hardware) |
| `wpa-sec` | wpa-sec.py | wpa_sec.lua | **PRESENT** (ENHANCED) | **[PARITY]** LOW | Uploads to wpa-sec.stanev.org; enqueue-at-capture / drain-when-online (`wpa_sec.lua:1-17` + `crates/pwncore/src/upload_queue.rs`) — retry semantics **ahead of** upstream's `skip_until_reload` set. Whitelist gate **FIXED 2026-08-07** (Subsystem B-5). Still absent: `single_files` (`.pcap.cracked` sidecars), `show_pwd` panel readout (blocked by the missing `on_ui_setup`/`on_ui_update` hooks), `on_webhook` login form; `download_interval` is hard-coded at `wpa_sec.lua:31`. |

**Counts (corrected 2026-08-07 — verified against `BUILTINS` at `plugins.rs:249-267` *and* a file listing of `crates/lua/`, which agree at 17):**
- **PRESENT as Lua plugins** (17/24): auto-tune, auto-update, auto-backup, bt-tether, cache, fix_services, gps, grid (stub), logtail, memtemp, ohcapi, pisugarx, session-stats, ups_lite, webcfg, wigle, wpa-sec
- **PRESENT natively, not as a plugin** (1): `gpio_buttons` → `crates/pwnghost-rs/src/buttons/`
- **PARTIAL** (1, counted inside the 17): grid (stub only, disabled by default; Workstream E decision pending)
- **MISSING** (6): example, **pwncrack**, pwnstore_ui, switcher, webgpsmap, wittypi
- **Total Coverage**: **17/24 (~71%) as plugins; 18/24 (~75%) counting the native `gpio_buttons`**
- ~~19/24, ~79%, 5 missing~~ → the old figures double-counted `gpio_buttons.lua` and `pwncrack.lua` (neither file exists) and omitted `pwncrack` from the missing list.

#### 2. Plugin Hook Dispatch Coverage

**Jayofelony Exposes ~29 Hooks** (discovered via ast sweep of all default plugins):

| Hook Name | Jay Usage Count | PWNGHOST-RS Implementation | Status | Notes |
|---|---|---|---|---|
| `on_loaded` | 24/24 plugins | `plugins.rs:166-200` ✓ | **PRESENT** | Called once at plugin initialization |
| `on_ready` | 10/24 plugins | `plugins.rs:230-237` ✓ | **PRESENT** | Fired once at startup after all subsystems online |
| `on_epoch` | 6/24 plugins | `plugins.rs:212-222` ✓ | **PRESENT** | Fired every epoch cycle with epoch state |
| `on_handshake` | 7/24 plugins | `plugins.rs:250-273` ✓ | **PRESENT** | Fired on successful handshake capture; passes BSSID/SSID/paths |
| `on_association` | 2/24 plugins | `plugins.rs:278-293` ✓ | **PRESENT** | Fired after successful association; passes BSSID/SSID |
| `on_deauthentication` | 2/24 plugins | `plugins.rs:298-319` ✓ | **PRESENT** | Fired after deauth; passes BSSID/SSID/STA |
| `on_channel_hop` | 2/24 plugins | `plugins.rs:324-339` ✓ | **PRESENT** | Fired when hopping channels; passes old/new channel |
| `on_internet_available` | 6/24 plugins | `plugins.rs:346-353` ✓ | **PRESENT** | Fired when online connectivity detected |
| `on_wifi_update` | 3/24 plugins | `plugins.rs:358-365` ✓ | **PRESENT** | Fired after bettercap AP list refresh |
| `on_peer_detected` | 1/24 plugins | `plugins.rs:367-382` ✓ | **PRESENT** | Fired when mesh peer appears; passes MAC/name/channel |
| `on_peer_lost` | 1/24 plugins | `plugins.rs:384-398` ✓ | **PRESENT** | Fired when mesh peer disappears; passes MAC/name |
| `on_webhook` | 8/24 plugins | `plugins.rs:522-551` ✓ | **PRESENT** | Fired when plugin-specific HTTP endpoint hit |
| `on_grateful` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_lonely` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_bored` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_sad` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_angry` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_excited` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_motivated` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_demotivated` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_rebooting` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_sleep` | **Impl. exists** (`fire_mood_hook`) | `plugins.rs:496-517` ✓ **WIRED** | **PRESENT** | Mood Hooks are **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`) |
| `on_config_changed` | 5/24 plugins | **N/A** | **MISSING** | No callback when config reloaded; affect: cache/webcfg/logtail/wigle/pwncrack |
| `on_ui_setup` | 10/24 plugins | **N/A** | **MISSING** | Display initialization hook; affect: bt-tether, fix_services, gps, memtemp, pisugarx, ups_lite, wigle, wpa-sec, and many others |
| `on_ui_update` | 10/24 plugins | **N/A** | **MISSING** | Per-frame UI update hook; affect: cache, fix_services, gps, memtemp, pisugarx, ups_lite, wigle, wpa-sec |
| `on_unload` | 10/24 plugins | **N/A** | **MISSING** | Plugin shutdown hook; affects all UI-rendering plugins |
| `on_bcap_wifi_ap_new` | 1/24 plugins | **N/A** | **MISSING** | Bettercap raw event hook (auto-tune only) |
| `on_bcap_wifi_ap_lost` | 1/24 plugins | **N/A** | **MISSING** | Bettercap raw event hook (auto-tune only) |
| `on_bcap_wifi_client_new` | 1/24 plugins | **N/A** | **MISSING** | Bettercap raw event hook (auto-tune only) |
| `on_bcap_wifi_client_lost` | 1/24 plugins | **N/A** | **MISSING** | Bettercap raw event hook (auto-tune only) |
| `on_bcap_sys_log` | 1/24 plugins | **N/A** | **MISSING** | Bettercap system log hook (fix_services only) |
| `on_unfiltered_ap_list` | 3 plugins | **N/A** | **MISSING** | Raw AP list before filtering (cache, example) |
| `on_free_channel` | 1/24 plugins | **N/A** | **MISSING** | Channel selection hook (example only) |
| `on_wait` | 1/24 plugins | **N/A** | **MISSING** | Sleep/wait hook (example only) |
| `on_display_setup` | 1/24 plugins | **N/A** | **MISSING** | Display initialization (example only) |
| `on_unread_inbox` | grid | **N/A** | **MISSING** | **Added 2026-08-07** — upstream fires `plugins.on('unread_inbox'` (`plugins/default/grid.py:82-91`; `ui/view.py:368` renders the indicator). This table omitted it entirely. No unread-message indicator on the panel. |
| `on_updating` | auto-update | **N/A** | **MISSING** | **Added 2026-08-07** — upstream fires `plugins.on('updating'`. This table omitted it entirely. |
| ~~`on_sleep` (duplicate row)~~ | — | — | — | **Removed 2026-08-07** — `on_sleep` was listed twice (once among the mood hooks, once here), inflating the wired count. |

**Hook Coverage Summary** *(recounted 2026-08-07 from `docs/audit/2026-08-07-jay-parity-delta.md` §3.2):*
- **Wired & Firing** (22): on_loaded, on_ready, on_epoch, on_handshake, on_association, on_deauthentication, on_channel_hop, on_internet_available, on_wifi_update, on_peer_detected, on_peer_lost, on_webhook (12), plus the 10 mood hooks — on_grateful, on_lonely, on_bored, on_sad, on_angry, on_excited, on_motivated, on_demotivated, on_rebooting, on_sleep — all wired via `fire_mood_hook` (`plugins.rs:655-666`, fired at `crates/agent/src/lib.rs:203`)
- **Not Implemented** (15): on_ui_setup, on_ui_update, on_unload, on_config_changed, on_unfiltered_ap_list, on_bcap_wifi_ap_new, on_bcap_wifi_ap_lost, on_bcap_wifi_client_new, on_bcap_wifi_client_lost, on_bcap_sys_log, on_free_channel, on_wait, on_display_setup, on_unread_inbox, on_updating

**Hook Dispatch Status:** **`22 wired / 37 total ≈ 59% firing coverage`**
~~`21 wired / 29 total = 72%`~~ — the old denominator omitted `on_unread_inbox` and `on_updating` and the numerator double-counted `on_sleep`.

> **The `on_ui_setup` / `on_ui_update` / `on_unload` triad is the single largest
> hook gap** (11 / 12 / 13 upstream plugins respectively). Without it **no Lua
> plugin can draw anything on the e-ink panel** — which is why every on-screen
> readout here (battery, temp, sync progress) is hard-wired in Rust
> (`crates/pwnghost-rs/src/display_runner.rs`, `crates/ui/display/src/layout.rs`)
> rather than plugin-contributed, and why a user-dropped plugin in
> `main.custom_plugins` can never render. It is also what blocks wpa-sec's
> `show_pwd`. *Where it belongs:* new dispatchers in `crates/agent/src/plugins.rs`
> plus a dynamic element list in `crates/ui/display/src/layout.rs`.
>
> The five `on_bcap_*` hooks are **structurally blocked** by the REST-polling
> transport (Subsystem B-1): there is no raw bettercap event stream to hang them
> off. They need new plumbing, not just a dispatcher.

---

## 4. Reconciliation with REWORK_PLAN.md Workstream G

**Workstream G (Comprehensive Real-Hardware Validation Audit, 2026-07-21)** identified and fixed numerous gaps in parallel with this matrix. Many findings overlap; the matrix above now cross-references specific Workstream G discoveries and their fix status:

- **Configuration Defaults (Subsystem A-5)**: `min_rssi`/`mon_max_blind_epochs` defaults **FIXED** (see REWORK_PLAN.md Workstream G priority #4). Mood epoch thresholds (`bored_num_epochs`/`sad_num_epochs`) remain at 50/100 vs upstream 15/25 (MED priority, left for future session).

- **ups_lite I2C Bug (Subsystem E-2)**: **FIXED** (2026-07-20) to address 0x62 (CW2015). See REWORK_PLAN.md Workstream G priority #3.

- **Whitelist Filtering (Subsystem A-3)**: `Agent::is_target` now properly called in `find_target()` (was unwired, discovered as instance #4 of the "config exists, never wired" pattern). See REWORK_PLAN.md Workstream G.

- **Serde Schema Audit (Subsystem F-3)**: **VERIFIED CLEAN** (all non-zero defaults use explicit `#[serde(default = "fn_name")]`).

- **Plugins (Subsystem G)**: Table reflects all 24 jay plugins and their ported status. Notable findings:
  - Mood hooks: **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`).
  - `grid.lua` is **DISABLED BY DEFAULT** pending full mesh peer discovery workstream.
  - ~~`pwncrack.lua` implements local hashcat, not remote pwncrack.org (useful feature, mislabeled).~~ → **RETRACTED 2026-08-07: `pwncrack.lua` does not exist.** See Subsystem G-1.
  - `wpa_sec.lua` enhanced (2026-07-20) to upload `.pcapng` + download potfile (exceeds upstream).

- **WebUI Auth (Subsystem F-1)**: **FIXED** (`basic_auth` middleware in `crates/ui/web/src/server.rs`).

- **Mood Hooks (Subsystem G-2)**: **FIXED** (`fire_mood_hook` called in `crates/agent/src/lib.rs:203`).

---

## 4b. Reconciliation with the 2026-08-07 P1 fix pass

Four P1 items from `docs/audit/2026-08-07-jay-parity-delta.md` §6 were implemented
the same day on branch `fix-boot-hang-display-parity`. Implementation notes:
`docs/audit/2026-08-07-p1-field-fixes-report.md`. **These are DONE — do not
re-file them as open gaps.**

| # | Item | Subsystem row | Landed in |
|---|---|---|---|
| P1-1 | wpa-sec/ohcapi **whitelist privacy gate** | B-5 | `crates/pwnghost-rs/src/main.rs:400` (`handshake_is_uploadable`), applied at `loop_arms/bettercap_poll.rs:269` |
| P1-2 | **`bettercap.silence` actually emitted** | B-3 | `crates/pwnghost-rs/src/bettercap_ops.rs:85` (`apply_silence`), called from `main.rs:688` |
| P1-3 | **`ap_ttl` / `sta_ttl`** added and sent | B-4 | `crates/config/src/schema.rs:526,535` + `bettercap_ops.rs:44` (`bootstrap_cmd`) |
| P1-4 | Web **`/shutdown`** endpoint | D-2 | `crates/ui/web/src/api.rs:483`, routed `crates/ui/web/src/server.rs:89-90` |

Verification recorded in that report: `cargo check --workspace` clean,
`cargo test --workspace` all green (9 new tests), `cargo clippy --workspace
--all-targets` zero warnings. **Not run again by this documentation pass** — the
claim above is inherited from the implementation report, not independently
re-verified here.

**Explicitly still open** after that pass, so nothing reads as fixed-by-adjacency:
the **wigle** whitelist leak (Subsystem G-1, `crates/lua/wigle.lua:111`), and
`kill_on_drop(true)` on the child processes in `crates/radio/src/safe.rs`
(nmcli/wpa_supplicant/dhclient) and `crates/agent/src/capture.rs:96-101`
(`hcxpcapngtool`) — the SAFE-mode heal is now bounded by a 30 s timeout, but a
timeout bounds the *await*, it does not reap the child.

---

## 5. Actionable Remediations (Priority Order)

**Closed:**

1. ~~**Fix `mon_max_blind_epochs` default**~~ **✓ DONE** (REWORK_PLAN.md Workstream G #4): Updated to 50.
2. ~~**Fix `ups_lite.lua` I2C target**~~ **✓ DONE** (Workstream G #3): Changed to 0x62 (CW2015).
3. ~~**Wire WebUI Auth Middleware**~~ **✓ DONE**: Basic Auth middleware in `crates/ui/web/src/server.rs`.
4. ~~**Implement Recon Stale Guard**~~ **✓ DONE** (Workstream G): `Agent::is_target` wired into `find_target()`.
5. ~~**Add Event Silence Tags**~~ → **superseded and ✓ DONE (2026-08-07).** The remediation as written was wrong: the tag list was never short, it was never *sent* (0/13 applied, not 7/13), and the target file was wrong — the fix belonged in the bettercap bootstrap, not `crates/bettercap/src/client.rs`. Landed as `bettercap_ops::apply_silence`.
6. ~~**Wire Mood Hooks**~~ **✓ DONE**: `fire_mood_hook()` called in `crates/agent/src/lib.rs:203`.
7. ~~**Add wpa-sec whitelist gate**~~ **✓ DONE (2026-08-07)** — for wpa-sec and ohcapi. **Wigle still open**, see below.
8. ~~**Set `ap_ttl` / `sta_ttl`**~~ **✓ DONE (2026-08-07)**.
9. ~~**Add web `/shutdown`**~~ **✓ DONE (2026-08-07)**.

**Open, highest field impact first:**

10. **Close the wigle whitelist leak** — `crates/lua/wigle.lua:111`. SSID + BSSID + street-level GPS for whitelisted networks still reach wigle.net. **HIGH (privacy).**
11. **Gate the Grateful override on `bond_encounters_factor`** (Subsystem A-2) — `crates/agent/src/personality.rs:325`. One peer currently suppresses Bored/Sad/Lonely/Angry permanently, disabling most of the face as a status channel. **MED.**
12. **Add `kill_on_drop(true)`** to the spawned children in `crates/radio/src/safe.rs` and `crates/agent/src/capture.rs:96-101` — abandoned `nmcli`/`dhclient`/`hcxpcapngtool` accumulate in the cgroup across repeated heals. **MED.**
13. **Implement the `on_ui_setup` / `on_ui_update` / `on_unload` triad** (Subsystem G-2) — the single largest hook gap; blocks *all* plugin-contributed panel rendering. **MED.**
14. **Add `POST /restart`** (AUTO↔MANU mode switch) to the web UI (Subsystem D-1) — mode is CLI-only today. **MED.**
15. **Fix `crates/lua/grid.lua`** — points at `api.opwngrid.**com**` unauthenticated instead of upstream's `opwngrid.xyz` via the local daemon, and never calls `/report/ap`, so the unit never appears on the public map. **MED.**
16. **Resync `crates/config/src/defaults.toml:201-202`** with `schema.rs:194` re `[plugins.grid] enabled`. **LOW (doc drift).**
17. **Implement or drop `pwncrack`, `webgpsmap`, `pwnstore_ui`, `switcher`, `wittypi`**; remove the dangling `pwncrack.lua` reference at `crates/lua/bt_tether.lua:35`. **LOW.**
18. **Delete the dead duplicate `PersonalityConfig`** at `crates/pwncore/src/lib.rs:575-620` (pre-fix defaults, inert but a loaded gun). **LOW.**
19. **Consider `on_config_changed`**: if config hot-reload is added, fire it so cache/webcfg/wigle can react (Workstream D expansion). **LOW.**
20. **Refresh the vendored `pwnagotchi/` tree** past `a15ae8fc` (9 commits behind) before the next parity pass — upstream is de-pluginising auto-tune/cache/bt-tether into core modules, which this repo ships as Lua plugins. **LOW today, rising.**

---

## 6. UNVERIFIED in this pass

Recorded so nothing above is over-claimed:

- Whether `crates/agent/src/identity.rs` produces a pwngrid-compatible identity.
- Whether `pwngrid-peer` actually runs on current hardware — and therefore whether the Subsystem A-2 Grateful path is reachable in the field. `build.sh:731-741` documents it panicking on startup.
- **Runtime** behaviour of everything in this document. The 2026-08-07 sweep behind these corrections was a **static** audit: no build, no hardware. The `cargo check`/`test`/`clippy` results cited in §4b come from the P1 implementation report and were not re-run here.
- The pre-2026-08-07 rows not listed in the changelog at the top of this file were **not** re-verified in this pass and retain their original status — the reliability note above still applies to them.
