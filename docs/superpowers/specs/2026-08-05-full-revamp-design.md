# Full Revamp Design — 2026-08-05

## Status & Purpose

Prepare PWNGHOST-RS for continued real-hardware use and make it better overall.
Order: **correctness/gaps first, then quality, then hardening** (user decision).
Guardrails: all 365 tests stay green; hardware paths must not break; docs updated to match code.

## Verified state (2026-08-05)

Build is healthy: `cargo check --workspace --all-targets` passes; `cargo test --workspace --lib --tests` = 365 passed. Real debt:

- Clippy: 2 hard errors in `crates/ui/display/src/driver.rs:445` (always-true/false comparison) plus dozens of warnings across the workspace.
- Dead code: `GestureMachine` in `crates/pwnghost-rs/src/buttons/gesture.rs` is never constructed (5 dead-code warnings).
- `main.rs` is a ~2600-line monolith with a large untested `select!` loop.
- Config schema has 32 bare `#[serde(default)]` fields (the documented "serde landmine": non-`Option` numeric/string fields silently zero/empty instead of their intended default).

### Documented gaps re-verified against current code

| Documented gap | Status today |
|---|---|
| Web UI auth unwired | **FIXED** (`crates/ui/web/src/server.rs` basic_auth middleware + tests) |
| Mood hooks never fire | **FIXED** (`crates/agent/src/lib.rs:203` calls `fire_mood_hook`) |
| bettercap silence tags missing | **MOOT** — WS event consumer removed; REST polling only |
| Missing `pwnstore_ui`/`webgpsmap`/`switcher`/`wittypi` plugins | **RESOLVED** — removed from config schema (grep-clean) |
| Serde schema landmine | **OPEN** — audit needed |
| Config↔plugin drift | **OPEN** — `grid` enabled by default but `grid.lua` is a stub; `blueducky` is in `default_plugins()` but has no Lua builtin (binary subcommand); `pwncrack.lua` is local hashcat, mislabeled vs upstream pwncrack.org |

## Phase 1 — Correctness/gaps

1. Fix the 2 clippy hard errors in `driver.rs:445`.
2. Audit the serde schema landmine: find every bare `#[serde(default)]` on a non-`Option` numeric/string field whose intended default is not zero/empty; convert to `#[serde(default = "fn")]` with a regression test.
3. Resolve config↔plugin drift:
   - `grid.lua` (stub): remove it from the enabled-by-default list; real mesh peer discovery is a separate, not-yet-decided workstream and must not ship as an enabled no-op. Keep the stub file so the plugin entry still loads if a user enables it.
   - `blueducky`: keep the plugin-config entry (it carries the payload/scan options the binary subcommand reads) but reconcile any name/behavior mismatch with the binary CLI so the config is accurate.
   - `pwncrack.lua`: keep the local-hashcat implementation but relabel it to reflect what it does (local cracking), and do not claim upstream pwncrack.org parity in docs.
4. Wire any genuinely-unwired feature surfaced by the re-verification.
5. Add regression tests for every fix.

## Phase 2 — Quality

1. Clippy-clean the whole workspace; enforce `-D warnings` for the workspace build.
2. Delete or wire the dead `GestureMachine`.
3. Split `main.rs` into focused modules (`sysinfo`, `internet`, `buttons`, `display`, `mainloop`), keeping `main()` a thin orchestrator; unit-test the pure logic that splits out.
4. Tidy docs to match code: `GAP_MATRIX.md` statuses, `HANDOFF.md`, `SLASH_GOAL.md`, `REWORK_PLAN.md` completed workstreams.

## Phase 3 — Hardening

1. Review hardware paths that must not break: display SPI init fallback, button GPIO watcher, bettercap bootstrap/reconnect, systemd watchdog/liveness bounds.
2. Review power-cut persistence: upload queue, potfile, recovery saves, atomic writes.
3. Review startup ordering and error propagation so one subsystem's failure never silently strands another.

## Guardrails

- All 365 tests stay green after every step.
- Hardware-specific modules edited carefully; behavior preserved unless a bug is the point.
- Each phase ends verifiable: green `cargo test`, clean `cargo clippy`, updated docs.
