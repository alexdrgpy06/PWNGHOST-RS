# Plugin Fixes & Hardening — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix five specific, live-audit-confirmed plugin defects (blueducky's MAC parser, gpio_buttons' silent I2C conflict, pwncrack's missing/unsafe hashcat, auto_update's dead weight, auto_tune's no-op tuning) with no new architecture.

**Architecture:** Five independent bug fixes against existing code. No new processes, no new IPC, no new crates except one native `hashcat` package addition to the image. Each task is independently testable and independently shippable — none blocks any other.

**Tech Stack:** Rust (existing crates: `radio`, `lua` built-ins via `mlua`, `agent`, `pwnghost-rs`), Bash (`build.sh`), systemd (`systemd-run` transient scopes).

## Global Constraints

- All existing tests must continue to pass (`cargo test --workspace`).
- No new warnings from `cargo check --workspace` (this codebase is currently warning-clean; keep it that way).
- Every new code path that shells out or touches a subprocess follows the existing project convention: bounded timeout, `kill_on_drop`/explicit reap, and the existing `shell_quote`/`json_escape` Lua helpers for anything crossing into a shell command.
- `crates/fw-patcher/src/recovery.rs`'s lesson applies everywhere in this plan: Windows `cargo check` compiles out `#[cfg(target_os = "linux")]` blocks, so anything Linux-only must be verified against the armv7 cross-compile container before being called done, not just the host check. See `tools/rebase-jayofelony/README.md` for the cross-compile command.
- No behavior change beyond what's specified per task — in particular, Task 5 (auto_tune) is scoped to *only* wiring the already-existing `hop_recon_time`/`min_recon_time`/`max_recon_time` config values into a real decision path plus letting a plugin adjust them; it must not change any other agent behavior.

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/radio/src/bluetooth.rs` | Fix `scan_devices()`'s line parser (the actual blueducky bug) |
| `crates/lua/gpio_buttons.lua` | Add I2C1-active check before claiming GPIO3 |
| `crates/lua/pwncrack.lua` | Isolate hashcat in its own `systemd-run` scope |
| `tools/rebase-jayofelony/build.sh` | Add `hashcat` to the package install list |
| `crates/agent/src/plugins.rs` | Built-in plugin default-enabled list (remove `auto_update`); new `tune_epoch` readback method |
| `crates/lua/auto_update.lua` | No code change — file stays, just removed from the default-loaded set |
| `crates/lua/auto_tune.lua` | Set `tune_hop_recon_time`/`tune_min_recon_time`/`tune_max_recon_time` globals instead of only logging |
| `crates/agent/src/personality.rs` | `calc_recon_time`/`calc_hop_time` — wire into real decision path (currently dead code); add clamped runtime-adjustment method |
| `crates/agent/src/lib.rs` | `select_action_heuristic` — consult hop/recon timing, not just `blind_epochs` |
| `crates/pwnghost-rs/src/main.rs` | Call the new tune-readback after `on_epoch`, apply via `Personality::config_mut()` |

## Task Overview

| Task | Description | Files |
|---|---|---|
| 1 | Fix blueducky's `bluetoothctl` line parser | `crates/radio/src/bluetooth.rs` |
| 2 | gpio_buttons: detect I2C1 conflict before claiming GPIO3 | `crates/lua/gpio_buttons.lua` |
| 3 | pwncrack: add hashcat to the image, isolate it in its own scope | `build.sh`, `crates/lua/pwncrack.lua` |
| 4 | Remove `auto_update` from the default-enabled set | `crates/agent/src/plugins.rs` (or `config/src/defaults.toml`) |
| 5a | Wire `hop_recon_time`/`min`/`max_recon_time` into a real decision path (currently dead code) | `crates/agent/src/personality.rs`, `crates/agent/src/lib.rs` |
| 5b | auto_tune: real closed-loop tuning via a new plugin readback hook, clamped | `crates/lua/auto_tune.lua`, `crates/agent/src/plugins.rs`, `crates/pwnghost-rs/src/main.rs` |

## Important discovery from grounding (read before starting Task 5)

`Personality::calc_recon_time()`/`calc_hop_time()` (`crates/agent/src/personality.rs:322-338`) are **not called anywhere** outside their own unit tests. The agent's actual hop decision (`select_action_heuristic`, `crates/agent/src/lib.rs:463-468`) only checks `epoch.blind_epochs >= 2` — it has no time-based dwell control at all today, despite `hop_recon_time`/`min_recon_time`/`max_recon_time` existing in config and being fully mutable via `Personality::config_mut()` (`personality.rs:143`, already exists, already `&mut`).

This means the spec's assumption that auto_tune could be wired "via the existing bettercap command path" was wrong — there is no such path; hop timing is a purely internal Rust-side value, and today it does nothing. Task 5a wires it into the real decision path first (using the logic `calc_hop_time` already implements: elapsed epoch duration vs `hop_recon_time`); Task 5b then makes auto_tune's suggestions have a real, clamped effect on it. If you don't want this behavior change (the agent's hop timing going from purely blind-epoch-triggered to also time-based), stop before Task 5a and flag it — everything else in this plan is unaffected by that decision.

---
