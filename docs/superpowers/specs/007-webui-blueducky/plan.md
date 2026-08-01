# WebUI BlueDucky View — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A real BlueDucky control panel — target picker (scan, pick a specific nearby device instead of only the auto-picked default) and attempt history — replacing the current single enable/toggle-and-hope UI, directly answering the "proper feedback of what's happening" ask.

**Architecture:** Extends `blueducky`'s existing `forced: Option<&smart::Target>` bypass (already used for `--local`) to accept a scanned, user-picked target from the web UI. Extends the existing single-snapshot `BlueduckyState` JSON file with a capped attempt-history ring buffer. Two new API routes, one new tab.

**Tech Stack:** Rust (existing `blueducky` crate), vanilla JS (existing page conventions).

## Global Constraints

- All existing tests must continue to pass.
- `BlueduckyState`'s existing fields (`success_count`, `last_action`, `last_target_mac/name`, `last_attempt_unix`, `cycle_index`, `last_error`) are unchanged — history is purely additive, so `crates/blueducky/src/state.rs`'s existing round-trip tests keep passing unmodified.

## Grounding correction (read before starting)

This plan originally also covered a "schema-aware config editor," per the design spec's assumption that the existing config UI was a raw TOML textarea. It is not: `renderConfigForms`/`collectConfigPatch` (`crates/ui/web/templates/index.html:508-590`) already generate a fully typed, nested form by inspecting the live JSON from `/api/config` (bool/int/float/string/array, arbitrary nesting), and the server already validates before writing (confirmed by the UI's own existing copy: *"an out-of-range value... is rejected"*). There is nothing missing here. **That task is dropped from this plan entirely** — not deferred, dropped, because grounding found no real gap to fill.

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/blueducky/src/state.rs` | Add `history: VecDeque<AttemptRecord>` to `BlueduckyState`, capped |
| `crates/blueducky/src/lib.rs` | `BlueduckyCli::Inject` gains an optional `target` MAC; `inject_once` records to history |
| `crates/ui/web/src/api.rs` | `/api/blueducky/scan`; `trigger_blueducky` gains an optional target parameter |
| `crates/ui/web/src/server.rs` | Wire the new route |
| `crates/ui/web/templates/index.html` | New BlueDucky tab: scan/target-picker table + attempt history table |

## Task Overview

| Task | Description | Files |
|---|---|---|
| 1 | Attempt history ring buffer in `BlueduckyState` | `crates/blueducky/src/state.rs` |
| 2 | `Inject` CLI gains `--target`, `inject_once` records history | `crates/blueducky/src/lib.rs` |
| 3 | `/api/blueducky/scan` + targeted trigger | `crates/ui/web/src/api.rs`, `server.rs` |
| 4 | BlueDucky tab | `templates/index.html` |

---
