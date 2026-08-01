# Plugin Ecosystem Expansion

## Overview

Expand PWNGHOST-RS's Lua plugin system from the current 7 hooks to full OG pwnagotchi parity, wire `on_internet_available` (exists but never called), add missing hooks (`on_loaded`, mood transitions, `on_wifi_update`, `on_webhook`, peer hooks), and expose a centralized `agent` Lua table so plugins can access runtime state without per-hook globals.

## Motivation

- `bt_tether.lua` needs `on_internet_available` to sync on connectivity
- 11 of 19 built-in plugins define `on_loaded` — it never fires
- Plugins reference `agent.*` fields in their Lua code but no such table exists
- Mood transition hooks are how plugins react to agent state changes

## Architecture

### Centralized Agent Table

A single Lua global table `agent` with fields populated by `PluginManager::set_agent_globals()`, called at the start of every hook. Fields:

| Lua field | Source | Type |
|-----------|--------|------|
| `agent.mood` | `AgentRef.mood` | string |
| `agent.channel` | `AgentRef.current_channel` | number |
| `agent.aps_count` | `AgentRef.aps_count` | number |
| `agent.handshakes` | `AgentRef.handshakes` (epoch) | number |
| `agent.total_handshakes` | `AgentRef.total_handshakes` | number |
| `agent.epoch` | `AgentRef.current_epoch` | number |
| `agent.peers` | `AgentRef.peers` | table of {mac, name, channel, mood, level} |
| `agent.level` | `AgentRef.level` | number |
| `agent.xp` | `AgentRef.xp` | number |
| `agent.uptime` | `AgentRef.uptime` | number |
| `agent.name` | `AgentRef.name` | string |
| `agent.status_json` | EpochState as JSON | string |

### `AgentRef` Expansion

Add to the existing struct: `total_handshakes: u32`, `level: u32`, `xp: u32`, `uptime: u64`, `name: String`.

## Implementation Plan

### Phase 1 — Must-haves (3 items)

**1a. Wire `on_internet_available`**
- File: `pwnghost-rs/src/main.rs`
- Add `last_internet_check: Instant` + `was_online: bool` to main loop
- Every 30s, run `ping -c 1 -W 2 8.8.8.8`
- On offline→online transition, call `agent.plugins.on_internet_available().await`
- No PluginManager changes needed (method exists)

**1b. Wire `on_loaded`**
- File: `agent/src/plugins.rs`
- In `load_plugins()` and `load_builtin_plugins()`, after successful `LuaPlugin::new()`, call `plugin.execute("on_loaded")` + `set_agent_globals()` before inserting into map
- Need to populate agent state early — use defaults for fields not available yet

**1c. Centralized `set_agent_globals()`**
- File: `agent/src/plugins.rs`
- New method signature:
  ```rust
  pub fn set_agent_globals(&self, agent_ref: &AgentRef)
  ```
- Builds Lua table with all fields from `AgentRef`
- Called at start of every hook: `on_epoch`, `on_ready`, `on_handshake`, `on_association`, `on_deauthentication`, `on_channel_hop`, `on_internet_available`, `on_loaded`
- Expand `AgentRef` struct with missing fields

### Phase 2 — Mood Hooks (6 new hooks)

- File: `agent/src/plugins.rs`
- Add 6 methods: `on_grateful`, `on_lonely`, `on_bored`, `on_sad`, `on_angry`, `on_excited`
- Each calls `set_agent_globals()` then iterates plugins calling `execute("on_X")`
- File: `agent/src/lib.rs`
- In `tick()`, when `new_mood != self.current_mood`, call `self.plugins.fire_mood_hook(new_mood, &agent_ref).await`
- Hook name map: Grateful→"on_grateful", Lonely→"on_lonely", etc.
- Moods without OG hooks (Awake, Sleep, LookR/L, etc.) are skipped

### Phase 3 — Remaining Hooks

**3a. `on_wifi_update`**
- File: `pwnghost-rs/src/main.rs`
- Fire after `agent.update_aps(aps)` in bettercap poll loop
- File: `agent/src/plugins.rs` — add method, calls `set_agent_globals()` then `execute("on_wifi_update")`

**3b. `on_webhook`**
- File: `ui/web/src/api.rs` — add catch-all route `/api/plugins/:name/webhook/:path*`
- Set Lua globals `webhook_path`, `webhook_body`, `webhook_method`
- Read response from Lua global `webhook_response`
- File: `agent/src/plugins.rs` — add `on_webhook(path, method, body)` method

**3c. Peer hooks**
- File: `agent/src/plugins.rs` — add `on_peer_detected(mac, name, channel)` and `on_peer_lost(mac, name)`
- File: `agent/src/mesh.rs` — fire from `active_peers()` or new comparison logic

**3d. De-clutter main.rs**
- Move SSID lookup + `on_association`/`on_deauthentication` calls from `main.rs` action dispatch into `Agent::tick()`
- Agent already has `self.aps`, so it can look up SSID inline

## Files Affected

| File | Phase | Changes |
|------|-------|---------|
| `agent/src/plugins.rs` | 1,2,3 | Add `set_agent_globals()`, expand `AgentRef`, add 9+ new hook methods, wire on_loaded |
| `agent/src/lib.rs` | 2,3 | Fire mood hooks in `tick()`, move assoc/deauth hooks from main.rs |
| `agent/src/mesh.rs` | 3 | Fire peer-detected/lost hooks |
| `pwnghost-rs/src/main.rs` | 1,3 | Wire internet check, wifi_update hook |
| `ui/web/src/api.rs` | 3 | Webhook route |
| `config/src/schema.rs` | 1 | (maybe) PluginConfig additions |

## Testing

- Each new hook method has a unit test verifying the Lua function is called with correct globals
- `on_loaded` tested by loading a test plugin that sets a global in `on_loaded`
- `on_internet_available` tested by mocking the ping check
- Mood hooks tested by triggering mood transitions in agent tests
- `on_webhook` tested via HTTP integration test

## Deferred

- `bcap_*` dynamic bettercap event hooks — too tightly coupled to bettercap internals
- `on_config_changed` — complex, requires config-watch infrastructure
- UI hooks (`on_ui_setup`, `on_ui_update`, `on_display_setup`) — display architecture differs significantly from OG
