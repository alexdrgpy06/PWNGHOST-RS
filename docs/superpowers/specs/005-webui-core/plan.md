# WebUI Core Additions — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the three genuine gaps in the existing web UI — per-plugin error visibility, a stats/history view, and loot export — without rebuilding anything that already works.

**Architecture:** `crates/ui/web/templates/index.html` is a single 807-line static page (inline CSS + vanilla JS, no framework, no build step), already serving a real Dashboard/Config/Plugins/Cracked UI. New tabs and JS functions follow its existing `data-tab`/`.tab-panel` pattern exactly.

**Tech Stack:** Rust (axum handlers, existing patterns), vanilla JS/inline SVG (no new frontend dependency — matches the page's existing "one file, no build step" convention).

## Global Constraints

- All existing tests must continue to pass (`cargo test --workspace`).
- No new frontend dependency (no Chart.js, no npm, no build step) — the existing page has none and stays that way.
- Every new JS function follows the file's existing naming (`loadX`/`renderX`) and error-swallowing (`try { ... } catch (e) {}`) conventions exactly, so the page degrades the same way on a flaky connection as everything else on it already does.

## Grounding correction (read before starting)

The design spec (`docs/superpowers/specs/2026-08-01-webui-plugin-hybrid-revamp-design.md`) was written before this plan's author actually read `templates/index.html`, and its "seven views" framing does not match reality:

- **"Health" as a separate tab does not exist.** There is a single "Dashboard" tab that already shows channel/APs/handshakes/level/XP/peer-count/uptime/epoch/CPU-temp/RAM/battery/rickroll-count, a live activity log, a peers table, and a handshakes table.
- **The spec's "Mesh (new view, split out of Health)" is a no-op.** The existing peers table already has exactly the columns proposed for it: Name, MAC, Ch, Mood, Lvl, Signal, HS, Seen. There is nothing to split out and nothing to build.
- **Config editing already exists** as its own tab, with deep-merge patch semantics, validation, a raw-JSON fallback, and revert — considerably more built out than the spec assumed when it proposed a "schema-aware config editor" as new work. Plan `007` reassesses that item against this reality rather than this plan.
- **A "Loot" view already exists**, named "Cracked" — SSID/BSSID/password/source-pills/attack-metadata/relative-time, deduped across local (`pwncrack`) and remote (`wpa-sec`) sources. Export (zip/CSV) is the one real gap in it.
- **Plugins already has a full list/toggle/per-plugin-options UI.** The one real gap is error visibility.

This plan is scoped to the three items that are genuinely missing, not a rebuild of what already works well:

1. Per-plugin `last_error`, both backend capture and a small UI indicator.
2. A new Stats tab (epoch/handshake/level history — nothing like this exists today).
3. Loot export (zip + CSV) on the existing Cracked tab.

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/agent/src/plugins.rs` | New `plugin_last_error` global read-back (mirrors the existing `on_webhook`/`tune_*` global patterns); `PluginManager::last_error(name)` |
| `crates/pwnghost-rs/src/main.rs` | Copy `PluginManager::last_error()` into shared `AppState` each epoch — **required**: `ui-web`'s `AppState` has no reference to `agent::PluginManager` at all (`get_plugins` today builds `PluginInfo` purely from `state.config.plugins`; `ui-web`'s `Cargo.toml` doesn't even depend on the `agent` crate), so this follows the same "main loop copies agent state into the shared lock" pattern already used for `state.peers`/`state.handshakes_list` |
| `crates/ui/web/src/api.rs` | `AppState.plugin_errors: HashMap<String, String>`; `PluginInfo.last_error` field; new `get_stats_history`, `get_loot_export` handlers |
| `crates/ui/web/src/server.rs` | Wire `/api/stats/history`, `/api/loot/export` routes |
| `crates/ui/web/Cargo.toml` | Add `zip` crate (new dependency, for `/api/loot/export`) |
| `crates/lua/gpio_buttons.lua` | Set `plugin_last_error` on the I2C conflict path fixed in plan `003` (small follow-up so that fix is actually visible in the new UI) |
| `crates/ui/web/templates/index.html` | New Stats tab; `last_error` badge in `renderPlugins`; Export button in the Cracked tab |

## Task Overview

| Task | Description | Files |
|---|---|---|
| 1 | `plugin_last_error` capture (Rust readback + Lua convention) | `crates/agent/src/plugins.rs` |
| 2 | Copy plugin errors into shared `AppState` each epoch | `crates/pwnghost-rs/src/main.rs`, `crates/ui/web/src/api.rs` |
| 3 | Wire `last_error` into `gpio_buttons.lua` (proves Tasks 1-2 against a real case from plan 003) | `crates/lua/gpio_buttons.lua` |
| 4 | `PluginInfo.last_error` + `/api/plugins` | `crates/ui/web/src/api.rs` |
| 5 | Plugins tab: error badge in `renderPlugins` | `templates/index.html` |
| 6 | `/api/stats/history` | `crates/ui/web/src/api.rs`, `server.rs` |
| 7 | Stats tab: new tab + inline-SVG sparkline charts | `templates/index.html` |
| 8 | `/api/loot/export` (zip + CSV) | `crates/ui/web/src/api.rs`, `server.rs`, `Cargo.toml` |
| 9 | Cracked tab: Export button | `templates/index.html` |

---
