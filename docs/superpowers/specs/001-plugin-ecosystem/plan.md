# Plugin Ecosystem Expansion — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Bring PWNGHOST-RS Lua plugin hooks to OG pwnagotchi parity (wire `on_internet_available`, `on_loaded`, mood hooks, `on_wifi_update`, `on_webhook`, peer hooks) with a centralized `agent` Lua table.

**Architecture:** A centralized `set_agent_globals()` method on `PluginManager` populates a Lua `agent` table at the start of every hook, replacing scattered per-hook globals. Three incremental phases — must-haves (Phase 1), mood hooks (Phase 2), remaining (Phase 3) — each building on the prior.

**Tech Stack:** Rust, mlua 0.10, tokio, serde_json, `ping` CLI for connectivity check

## Global Constraints

- All 210 existing tests must continue to pass
- All new hooks follow the same `set_agent_globals()` + `execute()` pattern
- Lua globals are set before `execute()` and cleaned up after (no stale globals across hooks)
- No new dependencies; use `std::process::Command` for ping
- Match OG pwnagotchi hook names exactly (`on_grateful`, not `on_gratitude`)

---

## File Structure

| File | Responsibility |
|------|---------------|
| `agent/src/plugins.rs` | All PluginManager hook methods, AgentRef struct, set_agent_globals(), on_loaded wiring |
| `agent/src/lib.rs` | Agent struct, tick() — fire mood hooks, move assoc/deauth hook calls from main.rs |
| `agent/src/mesh.rs` | MeshManager — fire peer-detected/lost hooks |
| `pwnghost-rs/src/main.rs` | Wire on_internet_available check, on_wifi_update call |
| `ui/web/src/api.rs` | Webhook catch-all route `/api/plugins/:name/webhook/:path*` |
| `config/src/schema.rs` | (optional) PluginConfig additions if needed |

## Task Overview

| Task | Phase | Description | Files |
|------|-------|-------------|-------|
| 1 | 1 | Expand `AgentRef` struct + implement `set_agent_globals()` | `agent/src/plugins.rs` |
| 2 | 1 | Wire `on_loaded` in plugin loading | `agent/src/plugins.rs` |
| 3 | 1 | Wire `on_internet_available` in main loop | `pwnghost-rs/src/main.rs` |
| 4 | 2 | Add 6 mood hook methods + wire in Agent::tick() | `agent/src/plugins.rs`, `agent/src/lib.rs` |
| 5 | 3 | Wire `on_wifi_update` | `pwnghost-rs/src/main.rs`, `agent/src/plugins.rs` |
| 6 | 3 | Move assoc/deauth hook calls from main.rs into Agent::tick() | `agent/src/lib.rs`, `pwnghost-rs/src/main.rs` |
| 7 | 3 | Wire peer-detected/lost hooks in MeshManager | `agent/src/mesh.rs`, `agent/src/plugins.rs` |
| 8 | 3 | Wire `on_webhook` route | `ui/web/src/api.rs`, `agent/src/plugins.rs` |

---

## Task Dependencies

```
Task 1 (AgentRef) ──> Task 2 (on_loaded)
                  ──> Task 3 (internet) ──> Task 4 (mood hooks)
                                         ──> Task 5 (wifi_update)
                                         ──> Task 6 (move hooks)
                                         ──> Task 7 (peer hooks)
                                         ──> Task 8 (webhook)
```

All Phase 3 tasks (5-8) are independent of each other and can run in parallel after Phase 2 completes.
