# PWNGHOST-RS Full Revamp Tasks

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

- [ ] **Task 1: Fix Clippy Hard Errors & Remove Dead Gesture Code**
  - Fix `FULL_REFRESH_EVERY` comparison in `crates/ui/display/src/driver.rs:445`
  - Remove/clean dead `GestureMachine` in `crates/pwnghost-rs/src/buttons/gesture.rs`
  - Verify `cargo clippy -p ui-display -p pwnghost-rs`

- [ ] **Task 2: Reconcile Config & Built-in Plugin Drift**
  - Disable stub `grid` plugin by default in `crates/config/src/schema.rs`
  - Add regression test `test_grid_plugin_is_disabled_by_default`
  - Add doc comments in `crates/agent/src/plugins.rs` for `grid.lua` and `pwncrack.lua`

- [ ] **Task 3: Workspace Clippy Cleanliness Sweep**
  - Resolve all remaining clippy warnings across workspace crates
  - Verify `cargo clippy --workspace --all-targets` has 0 warnings

- [ ] **Task 4: Modularize `main.rs` — Extract `sysinfo` and `internet`**
  - Create `crates/pwnghost-rs/src/sysinfo.rs` (sysfs/procfs monitoring)
  - Create `crates/pwnghost-rs/src/internet.rs` (connectivity & internet trigger)
  - Update `main.rs` imports and verify tests pass

- [ ] **Task 5: Modularize `main.rs` — Extract `display_runner`**
  - Create `crates/pwnghost-rs/src/display_runner.rs` (info screens & animated face logic)
  - Update `main.rs` imports and verify tests pass

- [ ] **Task 6: Audit Documentation & Keep Paper-Trail Accurate**
  - Update `docs/parity/GAP_MATRIX.md` with verified statuses
  - Update `HANDOFF.md`, `SLASH_GOAL.md`, and `REWORK_PLAN.md`

- [ ] **Task 7: Full Revamp Final Verification**
  - Run `cargo test --workspace --lib --tests` (all pass)
  - Run `cargo clippy --workspace --all-targets` (0 warnings)
  - Confirm clean git status
