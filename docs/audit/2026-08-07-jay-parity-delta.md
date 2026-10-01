# TASK B — jayofelony/pwnagotchi ↔ PWNGHOST-RS Parity Delta

**Date:** 2026-08-07 · **Branch:** `fix-boot-hang-display-parity` · **Mode:** read-only audit (no source modified)
**Reference:** vendored `pwnagotchi/` clone + live `github.com/jayofelony/pwnagotchi` (default branch `noai`)

Every claim below is anchored to a `path:line` I opened this session. Where a
claim could not be confirmed on-disk, it is labelled **UNVERIFIED** rather than
asserted. Nothing here was taken from `GAP_MATRIX.md` on faith — §5 lists the
rows of that document that did **not** survive re-verification.

---

## 1. Method

| Step | Command / source |
|---|---|
| Vendored version | `pwnagotchi/pwnagotchi/_version.py:1`, `git describe --tags` in `pwnagotchi/` |
| Upstream HEAD | `git ls-remote --symref origin HEAD` from the vendored clone + GitHub REST (`/repos/jayofelony/pwnagotchi`) |
| Upstream delta | GitHub compare API `a15ae8fc...1d0026ea` + per-commit diffs |
| Rust side | direct reads of `crates/**` (no assumptions from prior docs) |

---

## 2. Version pin: vendored vs upstream

| | Value | Evidence |
|---|---|---|
| Vendored branch | `noai` | `git rev-parse --abbrev-ref HEAD` in `pwnagotchi/` |
| Vendored commit | `a15ae8fcf4aed9e3f02cf90b037a0224dab46b02` (2026-07-09) | `git log -1` |
| Vendored describe | `v2.9.5.4-137-ga15ae8fc` | `git describe --tags` |
| Vendored `__version__` | `2.9.5.5` | `pwnagotchi/pwnagotchi/_version.py:1` |
| Upstream default branch | **`noai`** (not `master`) | `git ls-remote --symref origin HEAD`; repo API `default_branch` |
| Upstream HEAD | `1d0026ea377835e529b001623a83bbc349e8f714` (2026-07-28) | `ls-remote refs/heads/noai` |
| Upstream `master` | `6cdc8922` — **stale since 2025-03-08**, do not use as reference | `ls-remote refs/heads/master` |

**Drift: 9 commits / 19 days behind.** `behind_by = 0`, so the vendored tree is a
clean ancestor — a fast-forward, no conflicts expected.

> ⚠️ `REPORT.md:3` cites the reference as "jayofelony clone `a15ae8fc` (v2.9.5.5)".
> That is still accurate as a description of what is vendored, but it is no
> longer upstream HEAD. Any doc that says "current jayofelony" without a commit
> hash should be read as "jayofelony as of 2026-07-09".

### 2.1 What landed upstream in those 9 commits

From the compare API and per-commit diffs:

| Upstream commit | Change | New upstream path |
|---|---|---|
| `0b87b1b4` | Extract bt-tether core logic into a reusable module | `pwnagotchi/bluetooth/__init__.py` (464 L), `agent.py` (112 L), `connection.py` (780 L) |
| `5c1d3428` | bluetooth-ui restored as a thin plugin wrapper over that module | `pwnagotchi/plugins/default/bt-tether.py` |
| `9fa32644` | Extract auto-tune core logic into a strategy module | `pwnagotchi/strategy/__init__.py`, `channels.py`, `statistics.py` |
| `b9e8d148` | Disable the `auto-tune` plugin (superseded by core strategy) | — |
| `22d35b5e` | Wire channel strategy into the agent lifecycle | `pwnagotchi/agent.py` |
| `a6e283c2` | **New config keys**: `main.extra_channels = 15`, commented `main.restrict_channels = [1, 6, 11]`; **removed** `[main.plugins.auto-tune]` | `pwnagotchi/defaults.toml` |
| `39341f65` | Move the `cache` plugin into core; **removed** `[main.plugins.cache]` | `pwnagotchi/cache/` |
| `124f52c0`, `1d0026ea` | merge + small updates | — |

**Implication for this repo:** upstream has begun *de-pluginising* auto-tune,
cache and bt-tether into core modules. PWNGHOST-RS ships all three as Lua
plugins (`crates/lua/auto_tune.lua`, `cache.lua`, `bt_tether.lua`). That is a
divergence in *architecture direction*, not (yet) in behaviour — it only matters
when the vendored tree is refreshed. It is not a field-visible gap today.

---

## 3. Concrete delta — upstream present, Rust missing or stubbed

Ordered by subsystem; ranked by field impact in §6.

### 3.1 Plugins

Upstream ships **24** Python plugins in `pwnagotchi/plugins/default/`.
PWNGHOST-RS registers **17** Lua built-ins — `crates/agent/src/plugins.rs:249-267`
— and `crates/lua/` contains exactly 17 `.lua` files (verified by `find`).

| Upstream plugin | Upstream file | Rust status | Where it would belong |
|---|---|---|---|
| `pwncrack` | `plugins/default/pwncrack.py` (81 L) | **ABSENT** — no `crates/lua/pwncrack.lua`; no `pwncrack` in `BUILTINS`; `grep -rn pwncrack crates/ --include=*.rs` returns nothing but a stale doc-comment in `crates/lua/bt_tether.lua:35` referring to "pwncrack.lua's shell_quote" | `crates/lua/pwncrack.lua` + `plugins.rs:249` |
| `gpio_buttons` | `plugins/default/gpio_buttons.py` (44 L) | **NOT A PLUGIN** — no `.lua`, but the capability is reimplemented natively in `crates/pwnghost-rs/src/buttons/mod.rs` + `gesture.rs`, configured via `[buttons]` (`crates/config/src/schema.rs:64-79`). Functional parity, plugin-surface divergence. | already covered natively |
| `webgpsmap` | `plugins/default/webgpsmap.py` (404 L) + `webgpsmap.html` | **ABSENT** | `crates/lua/webgpsmap.lua` + a `/api/plugins/webgpsmap/webhook/*` handler |
| `pwnstore_ui` | `plugins/default/pwnstore_ui.py` (370 L) | **ABSENT** | `crates/lua/pwnstore_ui.lua` |
| `switcher` | `plugins/default/switcher.py` (150 L) | **ABSENT** | `crates/lua/switcher.lua` |
| `wittypi` | `plugins/default/wittypi.py` (75 L) | **ABSENT** (optional hardware) | `crates/lua/wittypi.lua` |
| `example` | `plugins/default/example.py` | **ABSENT** (reference only, not needed) | n/a |

**Corrected count: 17/24 ported as plugins, 18/24 counting `gpio_buttons`'
native reimplementation. 6 genuinely absent.**

**`webgpsmap` / `pwnstore_ui` are no longer phantom-configured.**
`default_plugins()` (`crates/config/src/schema.rs:161-236`) emits exactly 18
keys — `auto_tune`, `auto_backup`, `cache`, `fix_services`, `webcfg` enabled;
`auto_update`, `bt_tether`, `blueducky`, `gps`, `grid`, `logtail`, `memtemp`,
`ohcapi`, `pisugarx`, `session_stats`, `ups_lite`, `wigle`, `wpa_sec` disabled.
Neither `webgpsmap` nor `pwnstore_ui` appears, and neither is in
`crates/config/src/defaults.toml`. The "WebUI toggle is a silent no-op" symptom
GAP_MATRIX describes is **resolved**; only the plugins' absence remains.

**New drift found while checking this:** `crates/config/src/defaults.toml:201-202`
declares `[plugins.grid] enabled = true`, but the real source of truth
`default_plugins()` puts `grid` in the **disabled** list (`schema.rs:194`, per
commit `3c050c6`). The reference file was not updated with the schema — the exact
desync its own header comment (`defaults.toml:9-12`) warns about. Harmless today
(the file is never parsed) but actively misleading to a reader.

### 3.2 Plugin hooks

Upstream fires these (from `grep -rhoP "plugins\.on\(\s*[\"'][a-z_]+" pwnagotchi/`
plus `def on_*` across `plugins/default/`):

| Upstream hook | Consumers upstream | Rust | Evidence |
|---|---|---|---|
| `on_loaded` | 24 | ✅ | `plugins.rs:324,361` |
| `on_ready` | 9 | ✅ | `plugins.rs:394` |
| `on_epoch` | 4 | ✅ | `plugins.rs:376` |
| `on_handshake` | 5 | ✅ | `plugins.rs:414` |
| `on_association` / `on_deauthentication` | 3 / 3 | ✅ | `plugins.rs:442,462` |
| `on_channel_hop` | 2 | ✅ | `plugins.rs:483` |
| `on_internet_available` | 9 | ✅ | `plugins.rs:505` |
| `on_wifi_update` | 3 | ✅ | `plugins.rs:517` |
| `on_peer_detected` / `on_peer_lost` | 1 / 1 | ✅ | `plugins.rs:526,543` |
| `on_webhook` | 14 | ✅ | `plugins.rs:681` |
| mood hooks (`grateful`/`lonely`/`bored`/`sad`/`angry`/`excited`/`motivated`/`demotivated`/`rebooting`/`sleep`) | — | ✅ | `plugins.rs:655-666`, fired at `crates/agent/src/lib.rs:203` |
| **`on_ui_setup`** | **11 plugins** | ❌ **MISSING** | no match in `plugins.rs` |
| **`on_ui_update`** | **12 plugins** | ❌ **MISSING** | no match |
| **`on_unload`** | **13 plugins** | ❌ **MISSING** | no match |
| **`on_config_changed`** | **6 plugins** | ❌ MISSING | no match |
| **`on_unfiltered_ap_list`** | 3 | ❌ MISSING | `plugins.on("unfiltered_ap_list` upstream |
| **`on_bcap_wifi_ap_new/lost`, `on_bcap_wifi_client_new/lost`, `on_bcap_sys_log`** | 1 each (auto-tune, fix_services) | ❌ MISSING | Rust polls REST, has no raw bettercap event stream — structurally blocked, see §3.6 |
| **`on_free_channel`**, **`on_wait`**, **`on_display_setup`** | 1 each (example) | ❌ MISSING | — |
| **`on_unread_inbox`** | grid | ❌ MISSING | `plugins.on('unread_inbox'` — GAP_MATRIX does not list this hook at all |
| **`on_updating`** | auto-update | ❌ MISSING | `plugins.on('updating'` — GAP_MATRIX does not list this hook at all |

**The `on_ui_setup` / `on_ui_update` / `on_unload` triad is the single largest
hook gap**: 11–13 upstream plugins each. Without it, no Lua plugin can draw
anything on the e-ink panel. Every on-screen readout in PWNGHOST-RS
(battery, temp, sync progress) is therefore hard-wired in Rust
(`crates/pwnghost-rs/src/display_runner.rs`, `crates/ui/display/src/layout.rs`)
rather than plugin-contributed. That is a deliberate-looking architecture
choice, but it means a user-dropped custom plugin in `main.custom_plugins`
can never render.

**Where it would belong:** `crates/agent/src/plugins.rs` (new `on_ui_setup`/
`on_ui_update` dispatchers, plus a Lua-callable element registry) and
`crates/ui/display/src/layout.rs` (a dynamic element list alongside the fixed
anchors).

### 3.3 Config keys present upstream, absent from the Rust schema

Schema of record: `crates/config/src/schema.rs` (`PwnConfig` at :10). The
per-field `Default` impls there are the real source of truth —
`crates/config/src/defaults.toml:1-12` explicitly states that file is
reference-only and never parsed.

| Upstream key (`pwnagotchi/defaults.toml`) | Rust | Consequence |
|---|---|---|
| `personality.ap_ttl = 120` | ❌ absent from `PersonalityConfig` (`schema.rs:424-527`) | `set wifi.ap.ttl` never issued → bettercap keeps its own (longer) TTL → stale APs stay in the session list and get targeted after they're gone |
| `personality.sta_ttl = 300` | ❌ absent | `set wifi.sta.ttl` never issued → same, for clients |
| `personality.advertise = true` | ❌ absent from schema; present **only** in the legacy-migration struct `crates/config/src/migrate.rs:37`, i.e. parsed then dropped | no way to gate mesh advertising from config |
| `personality.recon_time`, `max_inactive_scale`, `recon_inactive_multiplier` | ❌ absent | upstream's adaptive recon-window scaling has no equivalent |
| `personality.excited_num_epochs = 10` | ❌ absent | Excited threshold not configurable |
| `personality.throttle_a`, `throttle_d` | ❌ absent (Rust has a single `throttle: u32`, `schema.rs:446`) | per-action throttling collapsed to one knob |
| `ui.fps = 0.0` | ❌ absent from `UiConfig` (`schema.rs:672-680` — only `web`/`display`/`faces`) | render cadence is not user-tunable. Given `[[display-calm-event-driven]]`, event-driven is the *desired* behaviour here — but it is hard-coded, not configured |
| `ui.cursor = true` | ❌ absent | — |
| `ui.font.name`, `ui.font.size_offset` | ❌ absent (no `FontConfig`; `grep font crates/config/src/schema.rs` → no hits) | font is fixed to the embedded DejaVu; a CJK/`fonts-japanese-gothic` swap is impossible without a rebuild |
| `ui.faces.<20 kaomoji keys>` (`look_r`, `look_l`, `sleep`, `awake`, `bored`, `intense`, `cool`, `happy`, `excited`, `grateful`, `motivated`, `demotivated`, `smart`, `lonely`, `sad`, `angry`, `friend`, `broken`, `debug`, `upload`) | ❌ absent — `FacesConfig` (`schema.rs:841-864`) holds only `png`, `position_x`, `position_y`, `image_dir`, `face_paths` | face **strings** are compiled in (`crates/agent/src/faces.rs`, `pwncore::Mood::face`); only PNG substitution is configurable. Users cannot retheme text faces from `config.toml` the way upstream allows |
| `main.extra_channels = 15` (**new upstream, `a6e283c2`**) | ❌ absent | no "explore N random unscanned channels per epoch" behaviour |
| `main.restrict_channels` (**new upstream**) | ~ partially — `personality.channels` (`schema.rs:491`) narrows the hop set | naming/semantics diverge |

**Where they belong:** `crates/config/src/schema.rs` (`PersonalityConfig`,
`UiConfig`), with consumers in `crates/pwnghost-rs/src/main.rs:608` (the
bettercap bootstrap string) and `crates/ui/display/src/fonts.rs` / `faces.rs`.

### 3.4 Dead config: keys the Rust schema *has* but nothing reads

These are worse than missing keys — a user setting them gets silent no-ops.

| Key | Declared at | Consumer | Status |
|---|---|---|---|
| `bettercap.silence` (13 tags, correct list) | `schema.rs:905`; default list mirrored at `defaults.toml:108-122`; migrated at `migrate.rs:251` | **NONE.** `grep -rn "events.ignore" crates/ --include=*.rs` → **zero hits** | ❌ **never applied.** Upstream issues `events.ignore <tag>` per tag at `pwnagotchi/agent.py:69-71` |
| `main.lang` | `schema.rs:246` | **NONE.** `grep -rn "\.lang\b" crates/ --include=*.rs` (excl. `migrate.rs`) → zero hits | ❌ dead. Upstream ships **186** locale dirs under `pwnagotchi/locale/` with gettext-translated voice lines; Rust voice lines are English-only and compiled in |
| `personality.bond_encounters_factor` | `schema.rs:440`; stored at `crates/agent/src/personality.rs:18,58` | **stored, never compared** — see §3.5 | ❌ dead |

`ui.web.theme.accent_*` is **not** dead — it is consumed client-side at
`crates/ui/web/templates/index.html:661`. (Checked specifically; no finding.)

### 3.5 Mood cascade: support-network override is materially more permissive

Upstream `pwnagotchi/automata.py:37-41`:

```
bond_factor      = config['personality']['bond_encounters_factor']   # default 20000
total_encounters = sum(peer.encounters for _, peer in self._peers.items())
support_factor   = total_encounters / bond_factor
return support_factor >= factor
```

…and `factor` is *proportional to how bored/sad the unit already is*
(`automata.py:58,68,77`: `inactive_for / bored_num_epochs`, etc.). Lonely uses
`factor = 1.0` (`automata.py:49`).

PWNGHOST-RS `crates/agent/src/personality.rs:317-327`:

```rust
if !peers.is_empty() {
    return Mood::Grateful;
}
```

**Any single visible peer, with zero accumulated encounters, permanently
converts every negative mood to `Grateful`.** `bond_encounters_factor` is read
into the struct (`personality.rs:18,58`, default `20000.0` at `:89`) and never
compared against anything. With `pwngrid-peer.service` enabled in the shipped
image (`tools/rebase-jayofelony/build.sh:877`) and one other unit in range, the
device would never show Bored/Sad/Lonely/Angry and would never fire those mood
hooks. The in-code comment at `personality.rs:318-323` claims this *replaces* an
older short-circuit bug — it narrows it (the negative cascade now runs first)
but does not restore the encounter-weighted gate.

**Related:** `crates/pwncore/src/lib.rs:575-620` defines a **second, unused**
`PersonalityConfig` carrying the pre-fix stale defaults
(`bored_num_epochs: 50`, `sad_num_epochs: 100`, `bond_encounters_factor: 1.0`,
`max_interactions: 10`). Nothing outside `pwncore` constructs it (checked), so
it is inert today — but it is a loaded gun for whoever wires it up next.

### 3.6 Bettercap bootstrap

| Upstream (`pwnagotchi/agent.py:75-82`) | Rust (`crates/pwnghost-rs/src/main.rs:606-611`) |
|---|---|
| `set wifi.interface <iface>` | ❌ not issued |
| `set wifi.ap.ttl <ap_ttl>` | ❌ not issued (key absent, §3.3) |
| `set wifi.sta.ttl <sta_ttl>` | ❌ not issued (key absent) |
| `set wifi.rssi.min <min_rssi>` | ✅ issued |
| `set wifi.handshakes.file <dir>` | ✅ issued |
| `set wifi.handshakes.aggregate false` | ✅ issued |
| `events.ignore <tag>` ×13 (`agent.py:69-71`) | ❌ not issued (§3.4) |
| — | ✅ `wifi.recon on` (Rust-only; upstream turns recon on elsewhere) |

Transport also differs: upstream consumes the WebSocket event stream
(`pwnagotchi/bettercap.py`); Rust polls `GET /api/session/wifi`
(`crates/bettercap/src/client.rs:96-113`). That is a defensible intentional
divergence, but it is *why* the five `on_bcap_*` hooks in §3.2 cannot be
implemented without new plumbing.

### 3.7 Grid / opwngrid

| Upstream capability | Upstream evidence | Rust | Notes |
|---|---|---|---|
| All grid traffic goes through the local `pwngrid-peer` daemon | `pwnagotchi/grid.py:9` — `API_ADDRESS = "http://127.0.0.1:8666/api/v1"` | ❌ | `crates/lua/grid.lua:10` POSTs **directly** to `https://api.opwngrid.com/api/v1/report` — note upstream's host is `opwngrid.**xyz**` (`grid.py:15`, `plugins/default/grid.py:74`), so this endpoint is both unauthenticated *and* on a domain upstream never uses. The plugin's own header comment (`grid.lua:33-40`) admits the shape is unconfirmed |
| RSA identity + JWT-signed enrollment | `pwnagotchi/identity.py` | ❌ | `crates/agent/src/identity.rs` exists — **UNVERIFIED** whether it produces a pwngrid-compatible identity; not read this session |
| `POST /data` — uname, version, plugin list, language, bettercap+pwngrid versions, full last-session stats | `grid.py:64-101` | ❌ absent | `crates/lua/grid.lua:83-86` sends only `{name, epoch, total_epochs, total_handshakes, aps_seen, mood}` |
| `POST /report/ap` — per-network AP reporting with dedup via `/root/.api-report.json` | `grid.py:103`, `plugins/default/grid.py:93-129` | ❌ absent | no pwned-network reporting at all → the unit never appears on the public map |
| Whitelist exclusion before reporting | `plugins/default/grid.py:60-70` | ❌ absent | moot while §above is absent, but must land with it |
| Inbox: `/inbox`, `/inbox/<id>`, mark, send | `grid.py:116-130` | ❌ absent | see §3.9 |
| `on_unread_inbox` hook + `view.on_unread_messages()` | `plugins/default/grid.py:82-91`; `ui/view.py:368` | ❌ absent | no unread-message indicator on the panel |
| Trigger: `on_internet_available` | `plugins/default/grid.py:131` | ⚠️ diverges | `grid.lua:71` fires on `on_epoch` with a modulo — reports are attempted whether or not the link is up |
| `on_webhook` → 302 to opwngrid.xyz | `plugins/default/grid.py:72-75` | ❌ absent | — |

**Field reality check:** `tools/rebase-jayofelony/build.sh:731-741` records that
`pwngrid` **panics on startup on this board**, and `build.sh:877` still enables
`pwngrid-peer.service` for the pwnghost-rs image (the `systemctl mask` at
`build.sh:763` is inside the `KEEP_PWNAGOTCHI` branch only — **not** a
contradiction; verified by reading both blocks). `crates/pwnghost-rs/src/pwngrid.rs:1-18`
is the only real peer source, and it is a client of that same daemon. So the
peer count — and therefore the Grateful override in §3.5 — depends on a daemon
documented as crashing. **UNVERIFIED** on current hardware.

**Where grid work belongs:** `crates/lua/grid.lua` (payload + endpoint),
`crates/pwnghost-rs/src/pwngrid.rs` (add `/data`, `/report/ap`, `/inbox`),
`crates/agent/src/identity.rs` (identity compatibility).

### 3.8 wpa-sec

The Rust side is genuinely **ahead** of upstream on the thing that mattered:
`crates/lua/wpa_sec.lua:1-17` documents the enqueue-at-capture / drain-when-online
design, backed by `crates/pwncore/src/upload_queue.rs`, versus upstream's
upload-inside-`on_handshake` (`plugins/default/wpa-sec.py:70-83` writes to a
SQLite queue, drained at `:85-152` — so upstream *does* queue too, but into
SQLite rather than a TSV, and its `skip_until_reload` set drops a handshake for
the rest of the process on any `RequestException`). Rust's retry semantics are
better. Remaining gaps:

| Upstream capability | Upstream evidence | Rust |
|---|---|---|
| **Whitelist filter before enqueue** | `plugins/default/wpa-sec.py:72` — `remove_whitelisted([filename], config['main']['whitelist'])` | ❌ **MISSING.** `crates/pwnghost-rs/src/main.rs:1327` enqueues unconditionally; `Agent::is_targetable` (`crates/agent/src/lib.rs:610-628`) gates *targeting* only. A handshake passively captured from a whitelisted (e.g. the user's own home) network **will be uploaded to wpa-sec.stanev.org**. Privacy-relevant |
| `single_files` — write `<SSID>_<BSSID>.pcap.cracked` next to each pcap | `wpa-sec.py:210-232` | ❌ absent (potfile merge only, `wpa_sec.lua:189-225`) |
| `show_pwd` — last cracked SSID+password rendered on the e-ink panel | `wpa-sec.py:252-259` (`on_ui_setup`), `:265-285` (`on_ui_update`) | ❌ absent — blocked by the missing `on_ui_setup`/`on_ui_update` hooks (§3.2) |
| `on_webhook` — auto-submitting form that logs the browser into wpa-sec | `wpa-sec.py:234-250` | ❌ absent |
| `download_interval` as a config key | `wpa-sec.py:159` | ⚠️ hard-coded `DOWNLOAD_INTERVAL = 3600` at `wpa_sec.lua:31` |

### 3.9 Web UI

Upstream registers its routes in `pwnagotchi/ui/web/handler.py:35-80` (not
`server.py`, which defines none — that part of `REPORT.md:39-40` is correct).

| Upstream route | Rust equivalent |
|---|---|
| `GET /` (rendered `index.html`) | ✅ `crates/ui/web/src/server.rs:85` |
| `GET /ui` (PNG frame) | ✅ `server.rs:84` |
| `POST /reboot` | ✅ `server.rs:81` — `/api/reboot` |
| **`POST /shutdown`** (`handler.py:260-272`) | ❌ **MISSING.** `grep -rn "shutdown" crates/ui/web/src/*.rs` → only a doc-comment at `api.rs:447`. A field unit has no web-triggered clean shutdown, despite the image shipping `safe-shutdown.service` to flush zram mounts |
| **`POST /restart`** (AUTO↔MANU mode switch, `handler.py:273-285`) | ❌ MISSING — mode is CLI-only (`crates/pwnghost-rs/src/main.rs:442`) |
| **`GET /inbox`, `/inbox/profile`, `/inbox/peers`, `/inbox/<id>`, `/inbox/new`, `/inbox/send`, `/inbox/<id>/<mark>`** (`handler.py:119-214`) | ❌ MISSING entirely — the whole pwngrid messaging feature |
| `GET /css/theme.css` (server-generated accent CSS, `handler.py:305-315`) | ⚠️ different mechanism — Rust does it client-side from `/api/config` (`templates/index.html:661`). Functional parity, not a gap |
| `GET /plugins/<name>/<subpath>` (`handler.py:215`) | ✅ `/api/plugins/:name/webhook/*path`, `server.rs:78` |

Rust adds ~16 endpoints upstream has no counterpart for (`/api/status`,
`/api/session`, `/api/handshakes`, `/api/loot/export.{zip,csv}`,
`/api/blueducky*`, `/ws`, `/ws/terminal`, `/ws/logs` …) — `server.rs:63-91`.
Additive, not a parity gap.

### 3.10 Display types

Upstream `pwnagotchi/ui/hw/` contains **101** driver modules;
`pwnagotchi/ui/display.py:29-266+` dispatches on ~90 `is_*` predicates
(waveshare 1in02→13in3k, inky, inkyv2, papirus, dfrobot v1/v2, displayhatmini,
gamepi15/20, lcdhat, oledhat, minipitft, pirateaudio, spotpear, gfxhat,
argonpod, whisplay, weact2in9, …).

PWNGHOST-RS exposes **3**: `crates/ui/display/src/driver.rs:109-125` —
`WaveshareV4`, `WaveshareV3`, `Ssd1306_128x64`, with `from_config_str`
(`:118-124`) silently falling back to `WaveshareV4` for **any** unrecognised
string. Internally there are 4 panel kinds (`PanelKind`, `driver.rs:162-179`).

Config-string naming also diverges: upstream `ui.display.type = "waveshare_4"`;
Rust `ui.display.display_type = "waveshare_v4"` (`schema.rs:803`,
`crates/config/src/defaults.toml:99`). A user copying an upstream `config.toml`
gets a *silent* fallback rather than an error.

For the shipped hardware this is a non-issue (the project targets the 2.13" V4
and has a hand-written driver for it, `crates/ui/display/src/epd_v4.rs:1`), but
it is the largest raw feature-count gap in the codebase and GAP_MATRIX's
Subsystem C does not mention it at all.

### 3.11 Localisation

`pwnagotchi/locale/` — **186** language directories with gettext catalogues for
every voice line. PWNGHOST-RS: `main.lang` is dead (§3.4), voice lines are
compiled-in English (`crates/pwncore/src/lib.rs`, `Mood::voice_line_with_context`
called at `crates/agent/src/lib.rs:216`). Complete absence, flagged for
completeness; near-zero impact for this deployment.

---

## 4. Where the Rust side is ahead

Recorded so the delta isn't read as one-directional:

- **Upload durability** — enqueue-at-capture + drain-on-connectivity with a
  Rust-owned queue and server-response classification
  (`crates/lua/wpa_sec.lua:127-183`, `crates/pwncore/src/upload_queue.rs`).
- **Loot export** — `/api/loot/export.{zip,csv}`, `/api/cracked` (`server.rs:69-72`).
- **Live web terminal + log stream** — `/ws/terminal`, `/ws/logs` (`server.rs:90-91`).
- **BlueDucky HID injection** — `crates/blueducky/`, `/api/blueducky*`; no upstream analogue.
- **Native button gestures** — `crates/pwnghost-rs/src/buttons/gesture.rs` (single/double/long press) vs upstream's simpler `gpio_buttons.py`.
- **Boot-partition switches** — `tools/rebase-jayofelony/bootfiles/pwnghost.conf`; no upstream analogue.

---

## 5. STALE rows in `docs/parity/GAP_MATRIX.md`

The document's own header (`GAP_MATRIX.md:3-9`) already warns it is a lead list.
These specific rows are now demonstrably wrong:

| # | GAP_MATRIX claim | Line | Reality | Verdict |
|---|---|---|---|---|
| 1 | "`gpio_buttons` → `gpio_buttons.lua` **PRESENT**" | `:212` | No such file. `crates/lua/` has 17 files; `BUILTINS` (`plugins.rs:249-267`) has 17 entries, none named `gpio_buttons`. Capability exists natively in `crates/pwnghost-rs/src/buttons/`. | **STALE** (claimed done, plugin absent) |
| 2 | "`pwncrack` → `pwncrack.lua` **PRESENT** … implements local hashcat" | `:219`, `:302` | No such file; no `pwncrack` in `BUILTINS`; `grep -rn pwncrack crates/ --include=*.rs` → nothing. Only a dangling reference in `crates/lua/bt_tether.lua:35`. | **STALE** (claimed done, entirely absent) |
| 3 | "**PRESENT** (19/24) … Total Coverage ~79%" | `:231-234`, `:156-157` | 17 Lua built-ins. Correct figures: 17/24 as plugins, 18/24 counting native `gpio_buttons`; 6 absent (not 5 — the list omits `pwncrack`). | **STALE** |
| 4 | "`PluginManager::BUILTINS` (lines 96-116)" | `:156`, `:168` | `BUILTINS` is at `plugins.rs:249-267`. | **STALE citation** |
| 5 | "Mood cascade … `set_grateful()` and support network checks are **absent**" | `:37-40` | Implemented at `crates/agent/src/personality.rs:317-327`. | **STALE — claimed missing, actually implemented** (but implemented *incorrectly*, see §3.5 — the `bond_encounters_factor` gate is missing, which is a different and still-open defect) |
| 6 | "Silences only **7** event tags (missing 6 from upstream list)" at `crates/bettercap/src/client.rs:88-105` | `:95-97` | The default silence list is **complete and correct** (13 tags, `schema.rs:905` / `defaults.toml:108-122`) but is **never sent to bettercap** — `grep -rn "events.ignore" crates/ --include=*.rs` returns zero hits, and `client.rs:88-105` is command-response parsing, not silence handling. The real state is 0/13 applied, not 7/13. | **STALE — understates the gap** |
| 7 | Upstream silence tag list cited as including `ble.device.discovered`, `sys.cpu`, `net.sniff.pcap` | `:94` | None of those three are in `pwnagotchi/defaults.toml`. The real list is `ble.device.new`, `ble.device.lost`, `ble.device.service.discovered`, `ble.device.characteristic.discovered`, `ble.device.disconnected`, `ble.device.connected`, `ble.connection.timeout`, `wifi.client.new`, `wifi.client.lost`, `wifi.client.probe`, `wifi.ap.new`, `wifi.ap.lost`, `mod.started`. | **STALE / fabricated citation** |
| 8 | "Jayofelony has no REST endpoints — **only `/` and `/ui`**" | `:142` | `pwnagotchi/ui/web/handler.py:35-80` registers ~15 routes: `/`, `/ui`, `/css/theme.css`, `/shutdown`, `/reboot`, `/restart`, `/inbox`, `/inbox/profile`, `/inbox/peers`, `/inbox/<id>`, `/inbox/new`, `/inbox/send`, `/inbox/<id>/<mark>`, `/plugins/<name>/<subpath>`. The narrower claim "no REST **JSON** API" holds; "only `/` and `/ui`" does not, and it hides three real gaps (shutdown, restart/mode-switch, inbox). | **STALE** |
| 9 | "Mesh Peer Discovery Inactive … `build_mesh_ie()`/`update_peer()` have 0 callers" | `:186-187` | Still true of `MeshManager`, but a real peer source now exists: `crates/pwnghost-rs/src/pwngrid.rs` polls the pwngrid daemon and `crates/pwnghost-rs/src/main.rs:1430` calls `agent.update_peers(...)`. Peer count is no longer structurally pinned at zero. | **PARTIALLY STALE** |
| 10 | "`crates/rl_agent/src/policy.rs`" | `:46` | Path is `crates/rl-agent/src/policy.rs` (hyphen). | **STALE citation** (cosmetic) |
| 11 | Hook table omits `on_unread_inbox` and `on_updating`; counts "29 total / 21 wired / 72%" | `:238-283` | Both hooks are fired upstream (`plugins.on('unread_inbox'`, `plugins.on('updating'`). The denominator is wrong; the table also double-counts `on_sleep` (`:263` and `:276`). | **STALE** |
| 12 | "`webgpsmap`/`pwnstore_ui` … Configured in `schema.rs` but lack `.lua` … WebUI toggle is a silent no-op" | `:166-169`, `:220`, `:225` | The `.lua` files are indeed absent, but neither plugin is emitted by `default_plugins()` (`crates/config/src/schema.rs:161-236`) nor listed in `crates/config/src/defaults.toml`. There is no toggle to be a no-op. | **STALE — the "MED" severity no longer applies; downgrade to "plugin absent", LOW** |
| 14 | (not a GAP_MATRIX row — found while verifying #12) | — | `crates/config/src/defaults.toml:201-202` says `[plugins.grid] enabled = true`; `default_plugins()` (`schema.rs:194`) disables it, per commit `3c050c6`. Reference file desynced from the schema. | **DOC DRIFT** |
| 13 | Reference described as "jayofelony (v2.9.5.5 clone / v2.8.9 release image)" with no commit and no branch | `:13` | Upstream default branch is `noai`, HEAD `1d0026ea` (2026-07-28); vendored is `a15ae8fc` (2026-07-09). `master` is 16 months stale and must not be used as the reference. | **STALE / under-specified** |

---

## 6. Ranked by user-visible impact on a Pi Zero 2W field device

**P1 — affects capture yield, privacy, or recoverability**

1. **Whitelisted networks are uploaded to wpa-sec** (§3.8). `main.rs:1327`
   enqueues every capture; upstream filters at `wpa-sec.py:72`. A user who
   whitelisted their own SSID still ships its handshake to a public cracking
   service. *Fix location:* `crates/pwnghost-rs/src/main.rs:1327`, using the
   existing `Agent::is_targetable` logic.
2. **`bettercap.silence` never applied** (§3.4, §3.6). 13 configured tags, zero
   `events.ignore` calls. On a device whose log mount is a 50 MB zram
   (`defaults.toml:127-133`), per-client/per-AP event spam is not cosmetic — it
   competes for the same RAM the capture pipeline uses. Cheap fix: one loop in
   the bettercap bootstrap at `main.rs:606-611`.
3. **`ap_ttl` / `sta_ttl` never set** (§3.3, §3.6). bettercap's own defaults
   outlive pwnagotchi's 120 s/300 s, so the agent keeps selecting APs that have
   left. Directly wastes deauth/assoc budget — the same class of yield loss as
   `[[channel-12-disabled-us-regdomain]]`.
4. **No web `/shutdown`** (§3.9). The image ships `safe-shutdown.service` to
   flush zram-backed log/data mounts before power-off, and the only clean
   triggers are the physical long-press and SSH. Losing that on a headless field
   unit is exactly the failure mode `[[healthbeat-boot-partition-evidence]]`
   was written about.

**P2 — visible behaviour divergence**

5. **Grateful override ignores `bond_encounters_factor`** (§3.5). One peer in
   range ⇒ permanently Grateful, no Bored/Sad/Lonely/Angry, no mood hooks. The
   face is the primary status channel on this device; this silently disables
   most of it. Mitigated in practice only because pwngrid is documented as
   crashing on this board — which is itself a bug, not a safeguard.
6. **`on_ui_setup` / `on_ui_update` / `on_unload` missing** (§3.2). 11–13
   upstream plugins depend on them; no Lua plugin can render on the panel. This
   is what blocks wpa-sec `show_pwd`, memtemp/pisugarx/ups_lite readouts as
   *plugins*, and every third-party plugin a user might drop in.
7. **Grid reports nothing useful and points at the wrong host** (§3.7).
   `grid.lua:10` targets `api.opwngrid.**com**` unauthenticated; upstream is
   `opwngrid.**xyz**` via the local daemon. No `/report/ap`, so the unit never
   appears on the public map — the entire user-facing point of the plugin.

**P3 — feature gaps, no field consequence today**

8. `pwncrack`, `webgpsmap`, `pwnstore_ui`, `switcher`, `wittypi` absent (§3.1).
9. Inbox / peer messaging absent (§3.7, §3.9).
10. `ui.faces.*` kaomoji strings and `ui.font.*` not configurable (§3.3).
11. `on_config_changed`, `on_unfiltered_ap_list`, `on_free_channel`, `on_wait`,
    `on_updating`, `on_unread_inbox` missing (§3.2).
12. 3 display types vs ~90 (§3.10); 0 vs 186 locales (§3.11).
13. `on_bcap_*` hooks structurally blocked by REST-polling (§3.6).

**P4 — hygiene**

14. Dead duplicate `PersonalityConfig` with pre-fix defaults at
    `crates/pwncore/src/lib.rs:575-620` (§3.5).
15. `crates/lua/bt_tether.lua:35` references a `pwncrack.lua` that does not exist.
16. `ui.display.display_type` vs upstream `ui.display.type`, with a silent
    fallback for unknown values (`driver.rs:118-124`) (§3.10).
17. `crates/config/src/defaults.toml:201-202` claims `[plugins.grid] enabled = true`
    while `schema.rs:194` disables it — reference doc desynced from the real
    default (§3.1).
18. Vendored tree 9 commits behind; upstream is de-pluginising auto-tune/cache/
    bt-tether into core modules (§2.1). Refresh before the next parity pass.

---

## 7. Explicitly UNVERIFIED

Stated so nothing here is over-claimed:

- Whether `crates/agent/src/identity.rs` produces a pwngrid-compatible identity (§3.7).
- Whether `pwngrid-peer` actually runs on current hardware, and therefore whether
  the §3.5 Grateful path is reachable in the field (§3.7).
- Runtime behaviour of anything above: this was a static audit. No build, no
  test run, no hardware.
