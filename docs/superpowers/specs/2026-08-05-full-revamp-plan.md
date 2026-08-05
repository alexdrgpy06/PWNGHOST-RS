# PWNGHOST-RS Full Revamp Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete a full revamp of PWNGHOST-RS across correctness, quality, and hardening while keeping all 365 tests green and preserving hardware deployment paths.

**Architecture:** Fix clippy/dead-code first, resolve config↔plugin drift, modularize `main.rs` (~2600 lines) into domain modules (`sysinfo`, `internet`, `buttons`, `display`, `mainloop`), update documentation paper-trail, and enforce workspace clippy cleanliness.

**Tech Stack:** Rust 2021, Tokio, Axum, ureq, fontdue, rppal (ARM/Linux), clippy, cargo.

## Global Constraints

- Keep all 365 workspace tests passing at every step.
- Preserve all hardware-specific driver paths (`linux-embedded-hal`, `rppal`, `spi`, `gpio`).
- Do not introduce breaking API changes to `/api/*` REST endpoints or Lua plugin hooks.
- Follow Rust idiom: no `unwrap()` in production paths, explicit errors with `anyhow`.

---

### Task 1: Fix Clippy Hard Errors & Remove Dead Gesture Code

**Files:**
- Modify: `crates/ui/display/src/driver.rs:445`
- Modify: `crates/pwnghost-rs/src/buttons/gesture.rs`
- Test: `cargo clippy --workspace --all-targets`

**Interfaces:**
- Consumes: Existing display driver + buttons module.
- Produces: Clippy-clean compilation for `ui-display` and `pwnghost-rs` buttons.

- [ ] **Step 1: Fix the `FULL_REFRESH_EVERY` clippy error in `driver.rs`**

Replace line 444-445 in `crates/ui/display/src/driver.rs`:
```rust
let periodic_full =
    FULL_REFRESH_EVERY > 0 && self.partials_since_full >= FULL_REFRESH_EVERY;
```
With:
```rust
let periodic_full = if FULL_REFRESH_EVERY == 0 {
    false
} else {
    self.partials_since_full >= FULL_REFRESH_EVERY
};
```

- [ ] **Step 2: Remove dead `GestureMachine` struct and unused associated functions in `gesture.rs`**

In `crates/pwnghost-rs/src/buttons/gesture.rs`:
- Remove `GestureMachine` struct definition and its `impl GestureMachine` block (`new`, `on_edge`, `poll`), OR mark them `#[allow(dead_code)]` with a doc comment if retained for future custom button backends. (Preferred: remove unused dead code per quality goal).
- Remove unused fields `long_press` and `double_tap_window` from `GestureConfig`, or use them in `GestureWatcher`.

- [ ] **Step 3: Verify build and clippy**

Run: `cargo clippy -p ui-display -p pwnghost-rs --all-targets`
Expected: 0 errors, 0 warnings from `ui-display` and `pwnghost-rs` buttons.

- [ ] **Step 4: Run workspace tests**

Run: `cargo test --workspace --lib --tests`
Expected: 365 passed.

- [ ] **Step 5: Commit**

```bash
git add crates/ui/display/src/driver.rs crates/pwnghost-rs/src/buttons/gesture.rs
git commit -m "fix(quality): resolve clippy errors in display driver and trim dead button code"
```

---

### Task 2: Reconcile Config & Built-in Plugin Drift

**Files:**
- Modify: `crates/config/src/schema.rs`
- Modify: `crates/agent/src/plugins.rs`
- Modify: `crates/lua/grid.lua`
- Test: `crates/config/src/schema.rs` (unit tests)
- Test: `crates/agent/src/plugins.rs` (unit tests)

**Interfaces:**
- Consumes: Config schema default plugins list.
- Produces: Synchronized config and plugin defaults with accurate documentation.

- [ ] **Step 1: Write failing test for grid default config**

Add test in `crates/config/src/schema.rs`:
```rust
#[test]
fn test_grid_plugin_is_disabled_by_default() {
    let config = PwnConfig::default();
    assert!(
        config.plugins.contains_key("grid"),
        "grid plugin should exist in config"
    );
    assert!(
        !config.plugins["grid"].enabled,
        "grid plugin should be disabled by default because mesh peer discovery is a separate workstream"
    );
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p config test_grid_plugin_is_disabled_by_default`
Expected: FAIL (currently `grid` is enabled by default).

- [ ] **Step 3: Update `default_plugins()` in `schema.rs`**

In `crates/config/src/schema.rs`:
Move `"grid"` from the enabled-by-default list (lines 165-172) to the opt-in (disabled by default) list (lines 195-208).

- [ ] **Step 4: Document `pwncrack.lua` and `grid.lua` in `plugins.rs`**

In `crates/agent/src/plugins.rs`:
Add doc comments explaining that `grid.lua` is a stub reserved for full mesh integration, and `pwncrack.lua` performs local hashcat cracking rather than contacting a remote service.

- [ ] **Step 5: Run tests and verify**

Run: `cargo test --workspace --lib --tests`
Expected: 365+ passed.

- [ ] **Step 6: Commit**

```bash
git add crates/config/src/schema.rs crates/agent/src/plugins.rs
git commit -m "fix(plugins): disable stub grid plugin by default and document plugin behaviors"
```

---

### Task 3: Workspace Clippy Cleanliness Sweep

**Files:**
- Modify: Various files with minor clippy warnings across `crates/`
- Test: `cargo clippy --workspace --all-targets`

**Interfaces:**
- Consumes: Workspace code.
- Produces: Clean `cargo clippy` run with zero warnings across all crates.

- [ ] **Step 1: Run clippy and inventory warnings**

Run: `cargo clippy --workspace --all-targets`
Identify remaining warnings (e.g. `sort_by_key`, `Option::map`, manual `split_once`, deref patterns).

- [ ] **Step 2: Fix clippy warnings crate by crate**

Fix style and efficiency warnings across `crates/ui`, `crates/agent`, `crates/pwncore`, `crates/bettercap`, `crates/fw-patcher`, `crates/radio`, `crates/rl-agent`, `crates/config`, `crates/blueducky`, `crates/pwnghost-rs`.

- [ ] **Step 3: Verify workspace clippy clean**

Run: `cargo clippy --workspace --all-targets`
Expected: 0 warnings, 0 errors.

- [ ] **Step 4: Verify workspace tests**

Run: `cargo test --workspace --lib --tests`
Expected: All tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/
git commit -m "refactor(quality): workspace clippy clean sweep"
```

---

### Task 4: Modularize `pwnghost-rs/src/main.rs` — Extract `sysinfo` and `internet`

**Files:**
- Create: `crates/pwnghost-rs/src/sysinfo.rs`
- Create: `crates/pwnghost-rs/src/internet.rs`
- Modify: `crates/pwnghost-rs/src/main.rs`
- Modify: `crates/pwnghost-rs/src/lib.rs` (or module declarations in main.rs)
- Test: `crates/pwnghost-rs/src/sysinfo.rs` + `crates/pwnghost-rs/src/internet.rs`

**Interfaces:**
- Consumes: sysfs / procfs helper logic currently embedded in `main.rs`.
- Produces: Dedicated, unit-tested `sysinfo` and `internet` modules.

- [ ] **Step 1: Create `sysinfo.rs` and move system monitoring functions**

Extract from `main.rs`:
- `read_iface_mac`
- `read_cpu_temp`, `parse_cpu_temp_millidegrees`
- `read_ram_usage_mb`, `parse_ram_usage_mb`, `parse_meminfo_field_kb`
- `read_cpu_temp_c`, `read_loadavg1`, `read_mem_percent`
- `closest_peer_face_and_line`

Add unit tests in `sysinfo.rs` for the parsers.

- [ ] **Step 2: Create `internet.rs` and move connectivity checking**

Extract from `main.rs`:
- `check_internet`
- `InternetTrigger` struct and `internet_trigger_tests` module.

- [ ] **Step 3: Update `main.rs` to import from new modules**

In `main.rs`: add `mod internet; mod sysinfo;` and update call sites.

- [ ] **Step 4: Run tests**

Run: `cargo test -p pwnghost-rs`
Expected: All tests pass including relocated unit tests.

- [ ] **Step 5: Commit**

```bash
git add crates/pwnghost-rs/src/sysinfo.rs crates/pwnghost-rs/src/internet.rs crates/pwnghost-rs/src/main.rs
git commit -m "refactor(main): extract sysinfo and internet modules from main.rs"
```

---

### Task 5: Modularize `pwnghost-rs/src/main.rs` — Extract `display_runner` and `mainloop`

**Files:**
- Create: `crates/pwnghost-rs/src/display_runner.rs`
- Modify: `crates/pwnghost-rs/src/main.rs`
- Test: `cargo test -p pwnghost-rs`

**Interfaces:**
- Consumes: Display helper routines and info screen rendering from `main.rs`.
- Produces: Clean display rendering module separating screen management from CLI orchestration.

- [ ] **Step 1: Create `display_runner.rs`**

Extract from `main.rs`:
- `animated_mood`, `animated_face`
- `info_screen_rows`, `iface_addr`
- `render_info_screen`
- `blueducky_mode_code`

Add unit tests for `info_screen_rows` where feasible.

- [ ] **Step 2: Wire `display_runner` in `main.rs`**

In `main.rs`: add `mod display_runner;` and update call sites.

- [ ] **Step 3: Verify compilation and tests**

Run: `cargo test --workspace --lib --tests`
Expected: All 365+ tests pass.

- [ ] **Step 4: Commit**

```bash
git add crates/pwnghost-rs/src/display_runner.rs crates/pwnghost-rs/src/main.rs
git commit -m "refactor(main): extract display_runner module from main.rs"
```

---

### Task 6: Audit Documentation & Keep Paper-Trail Accurate

**Files:**
- Modify: `docs/parity/GAP_MATRIX.md`
- Modify: `HANDOFF.md`
- Modify: `SLASH_GOAL.md`
- Modify: `REWORK_PLAN.md`

**Interfaces:**
- Consumes: Verified audit results from Phase 1 & 2.
- Produces: Updated documentation reflecting real status of PWNGHOST-RS.

- [ ] **Step 1: Update `GAP_MATRIX.md`**

Update status notes:
- Record WebUI Basic Auth as **FIXED**.
- Record Mood Hooks as **FIXED**.
- Record Serde Schema audit as **VERIFIED CLEAN**.
- Record `grid.lua` as disabled by default until full mesh workstream.

- [ ] **Step 2: Update `HANDOFF.md`, `SLASH_GOAL.md`, and `REWORK_PLAN.md`**

Reflect full revamp completion, clippy-clean status, and current test pass count.

- [ ] **Step 3: Commit**

```bash
git add docs/ HANDOFF.md SLASH_GOAL.md REWORK_PLAN.md
git commit -m "docs: update parity matrix and status docs after full revamp"
```

---

### Task 7: Full Revamp Final Verification

**Files:**
- Workspace root

**Interfaces:**
- Consumes: Complete codebase.
- Produces: Verification proof (zero clippy warnings, all tests pass).

- [ ] **Step 1: Run full test suite**

Run: `cargo test --workspace --lib --tests`
Expected: 365+ tests pass.

- [ ] **Step 2: Run clippy check**

Run: `cargo clippy --workspace --all-targets`
Expected: 0 errors, 0 warnings.

- [ ] **Step 3: Run cargo check for build target**

Run: `cargo check --workspace --all-targets`
Expected: Finished dev profile with 0 warnings.

- [ ] **Step 4: Final commit / status check**

Run `git status` to ensure working directory is clean.
