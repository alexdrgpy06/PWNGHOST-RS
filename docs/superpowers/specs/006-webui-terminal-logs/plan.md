# WebUI Terminal + Logs — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A real interactive terminal (PTY over WebSocket) and a live log tail, both reachable from the web UI, per the user's explicit "keep it open, no auth" decision.

**Architecture:** Two new WebSocket routes on the existing axum server — `/ws/terminal` (bidirectional PTY bytes via `portable-pty`) and `/ws/logs` (one-directional `journalctl -f` tail) — both served by axum's own task pool, structurally outside `pwnghost-rs`'s main `select!` loop, so neither can stall the watchdog. The browser side uses xterm.js (vendored, not npm-built) for real terminal rendering.

**Tech Stack:** Rust (`portable-pty` — new dependency), xterm.js (vendored static JS/CSS — new frontend dependency, explicitly called out below).

## Global Constraints

- **Explicit accepted risk, not an oversight:** per the user's own decision, this ships with no authentication. A terminal reachable from the BT tether or the USB/RNDIS link is an unauthenticated root shell to anyone who can reach port 8080. The existing Basic Auth middleware stays wired and config-driven (currently default-off) so turning it on later is a one-line config change, not a rebuild — this plan does not weaken or bypass that mechanism, it just doesn't turn it on.
- Two new dependencies, both deliberate: `portable-pty` (Rust, PTY spawning — no realistic hand-rolled alternative) and xterm.js (vendored static files, not an npm dependency — this project has no JS build step and this plan does not introduce one).
- Every process spawned by these two routes (the shell, `journalctl -f`) must be killed on WebSocket disconnect — never orphaned.
- All existing tests must continue to pass.

## Grounding correction (read before starting)

Earlier this session, `/static/app.js`/`/static/style.css` were confirmed returning `404` on a live device: `ServeDir::new("static")` (`crates/ui/web/src/server.rs`) is a path relative to the process's **current working directory**, and `pwnghost-rs.service`'s actual CWD is `/` (confirmed via `/proc/<pid>/cwd -> /` on the flashed device), not wherever the binary lives. This bug already existed and was diagnosed, not fixed, before this plan. It matters here specifically because **this is the first plan that actually needs `/static` to serve real files** (xterm.js's JS/CSS) — shipping the terminal without fixing this means it 404s on first use. Task 1 fixes it.

---

## File Structure

| File | Responsibility |
|---|---|
| `crates/ui/web/src/server.rs` | Fix the `ServeDir` path (Task 1); wire `/ws/terminal`, `/ws/logs` |
| `crates/ui/web/Cargo.toml` | Add `portable-pty` |
| `crates/ui/web/src/terminal.rs` | PTY spawn + WebSocket bridge, kill-on-disconnect |
| `crates/ui/web/src/logstream.rs` | `journalctl -f` spawn + WebSocket bridge, kill-on-disconnect |
| `tools/rebase-jayofelony/build.sh` | Install the `static/` directory alongside the binary (needed by Task 1's fix) |
| `crates/ui/web/static/vendor/xterm/` | Vendored xterm.js release (JS + CSS), checked into the repo |
| `crates/ui/web/templates/index.html` | New Terminal and Logs tabs |

## Task Overview

| Task | Description | Files |
|---|---|---|
| 1 | Fix `/static` (path relative to the binary, not CWD) + install step | `server.rs`, `build.sh` |
| 2 | Vendor xterm.js | `static/vendor/xterm/` |
| 3 | PTY spawn + WebSocket bridge | `terminal.rs`, `Cargo.toml`, `server.rs` |
| 4 | Log tail spawn + WebSocket bridge | `logstream.rs`, `server.rs` |
| 5 | Terminal tab (xterm.js wiring) | `templates/index.html` |
| 6 | Logs tab | `templates/index.html` |

---
