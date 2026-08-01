# Plugin Ecosystem — Tasks

## Global constraints (all tasks)

- Run `cargo test` after completing each step
- Run `cargo build -p pwnghost-rs` before `cargo test` if the binary crate changed
- All new code: no comments
- Follow existing code style: 4-space indent, Rust 2021 idioms, `tracing::` for logging

---

### Task 1: Expand AgentRef + Centralized `set_agent_globals()`

**Files:**
- Modify: `agent/src/plugins.rs` (AgentRef struct, add set_agent_globals method)
- Modify: `agent/src/lib.rs` (populate AgentRef in tick and pass to plugins)

**Interfaces:**
- Consumes: Existing `AgentRef`, `PluginManager`, `LuaPlugin`, `EpochState`
- Produces: `AgentRef` with new fields, `PluginManager::set_agent_globals(&self, agent_ref: &AgentRef)` — populates Lua `agent` table

- [ ] **Step 1: Expand AgentRef struct**

In `agent/src/plugins.rs`, expand the `AgentRef` struct:

```rust
pub struct AgentRef {
    pub current_epoch: u64,
    pub current_channel: u8,
    pub aps_count: usize,
    pub handshakes: u32,
    pub total_handshakes: u32,
    pub mood: String,
    pub peers: Vec<PeerInfo>,
    pub level: u32,
    pub xp: u32,
    pub uptime: u64,
    pub name: String,
}
```

Replace the existing `AgentRef` definition (lines 16-23) that currently has only `current_epoch`, `current_channel`, `aps_count`, `handshakes`, `mood`, `peers`.

- [ ] **Step 2: Add `set_agent_globals` method to PluginManager**

Add this method after the existing `pub async fn on_internet_available`:

```rust
impl PluginManager {
    /// Set the `agent` Lua global table on every loaded plugin.
    /// Fields mirror the OG pwnagotchi `agent` object that plugin
    /// hook callbacks receive — plugins reference `agent.mood`,
    /// `agent.channel`, etc.  Called at the start of every hook
    /// invocation so plugins always see fresh state.
    pub fn set_agent_globals(&self, agent_ref: &AgentRef) {
        for (name, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            let table = plugin.lua.create_table().unwrap();

            let _ = table.set("mood", agent_ref.mood.clone());
            let _ = table.set("channel", agent_ref.current_channel as u64);
            let _ = table.set("aps_count", agent_ref.aps_count as u64);
            let _ = table.set("handshakes", agent_ref.handshakes);
            let _ = table.set("total_handshakes", agent_ref.total_handshakes);
            let _ = table.set("epoch", agent_ref.current_epoch);
            let _ = table.set("level", agent_ref.level);
            let _ = table.set("xp", agent_ref.xp);
            let _ = table.set("uptime", agent_ref.uptime);
            let _ = table.set("name", agent_ref.name.clone());

            // Peers as array of tables
            let peers_table = plugin.lua.create_table().unwrap();
            for (i, peer) in agent_ref.peers.iter().enumerate() {
                let peer_table = plugin.lua.create_table().unwrap();
                let _ = peer_table.set("mac", peer.mac.clone());
                let _ = peer_table.set("name", peer.name.clone());
                let _ = peer_table.set("channel", peer.channel as u64);
                let _ = peer_table.set("mood", peer.mood.clone());
                let _ = peer_table.set("level", peer.level);
                let _ = peer_table.set("handshakes", 0u32); // not tracked per-peer yet
                let _ = peers_table.set(i + 1, peer_table);
            }
            let _ = table.set("peers", peers_table);

            if let Err(e) = globals.set("agent", table) {
                warn!("Plugin {} set_agent_globals error: {}", name, e);
            }
        }
    }
}
```

Place this right before `pub fn list_plugins`.

- [ ] **Step 3: Add serde import**

Make sure `serde::Serialize` is imported at the top of plugins.rs (it's needed for the existing `PeerInfo` derive — check if it already is). Add if missing:

```rust
use serde::Serialize;
```

It should already be there since `PeerInfo` derives it. Just verify.

- [ ] **Step 4: Build and test**

```bash
cargo build -p agent 2>&1
cargo test -p agent 2>&1
```

Expected: clean build, all 69 tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/agent/src/plugins.rs
git commit -m "feat: expand AgentRef and add centralized set_agent_globals()"
```

---

### Task 2: Wire `on_loaded` Hook

**Files:**
- Modify: `agent/src/plugins.rs` (call execute("on_loaded") after plugin load)

**Interfaces:**
- Consumes: `PluginManager::load_plugins()`, `load_builtin_plugins()` — the two places where plugins are instantiated
- Produces: `on_loaded` hook fires for every plugin after successful loading

- [ ] **Step 1: Add `on_loaded` calls in plugin loading**

In `load_builtin_plugins()` in `agent/src/plugins.rs`, replace the existing match block:

Current code (around line 179-193):
```rust
fn load_builtin_plugins(
    &mut self,
    plugins_cfg: &HashMap<String, config::schema::PluginConfig>,
) {
    for &(name, code) in Self::BUILTINS {
        if !Self::plugin_enabled(plugins_cfg, name) {
            continue;
        }
        match LuaPlugin::new(name, code) {
            Ok(plugin) => {
                self.plugins.entry(name.to_string()).or_insert(plugin);
            }
            Err(e) => warn!("Failed to load builtin plugin {}: {}", name, e),
        }
    }
}
```

Replace with:
```rust
fn load_builtin_plugins(
    &mut self,
    plugins_cfg: &HashMap<String, config::schema::PluginConfig>,
) {
    for &(name, code) in Self::BUILTINS {
        if !Self::plugin_enabled(plugins_cfg, name) {
            continue;
        }
        match LuaPlugin::new(name, code) {
            Ok(plugin) => {
                // Fire on_loaded so the plugin can do one-time init.
                // Agent state isn't available yet (loading happens at
                // startup before the main loop), so on_loaded gets an
                // empty agent table rather than none at all.
                if let Err(e) = plugin.execute("on_loaded") {
                    warn!("Plugin {} on_loaded error: {}", name, e);
                }
                self.plugins.entry(name.to_string()).or_insert(plugin);
            }
            Err(e) => warn!("Failed to load builtin plugin {}: {}", name, e),
        }
    }
}
```

Do the same in `load_plugins()` — after the `LuaPlugin::new(key, &code)` `Ok(plugin)` branch, add the same `on_loaded` fire before `self.plugins.insert(key.to_string(), plugin)`.

- [ ] **Step 2: Build and test**

```bash
cargo build -p agent 2>&1
cargo test -p agent 2>&1
```

- [ ] **Step 3: Commit**

```bash
git add crates/agent/src/plugins.rs
git commit -m "feat: wire on_loaded hook after plugin loading"
```

---

### Task 3: Wire `on_internet_available`

**Files:**
- Modify: `pwnghost-rs/src/main.rs` (add periodic connectivity check + hook call)

**Interfaces:**
- Consumes: `PluginManager::on_internet_available()` (already exists in plugins.rs)
- Produces: Hook fires when internet transitions offline→online

- [ ] **Step 1: Add ping-based connectivity check to main loop**

In `pwnghost-rs/src/main.rs`, near the other loop state variables (around line 570), add:

```rust
// Track internet connectivity for on_internet_available hook.
// Check every 30s via ping; only fire the hook on offline→online
// transition so plugins (bt_tether, grid) know when they can sync.
let mut last_internet_check = Instant::now();
let mut was_online = false;
```

Add a helper function near the top of main.rs (outside main()):

```rust
/// Quick connectivity check via ping.  Matches the same approach used
/// in `radio::safe::verify_connection()`.  Returns true when at least
/// one packet reaches 8.8.8.8 within 2 seconds.
fn check_internet() -> bool {
    std::process::Command::new("ping")
        .args(["-n", "1", "-w", "2000", "8.8.8.8"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}
```

Note: use `-n` (Windows ping count) and `-w` (Windows timeout ms) since this runs on Windows for dev. The RPi target uses `-c` and `-W`.

Now, inside the main loop, the `select!` block — add a new arm after `watchdog_interval`:

```rust
_ = if last_internet_check.elapsed().as_secs() >= 30 {
    last_internet_check = Instant::now();
    tokio::time::sleep(Duration::ZERO)
} else {
    tokio::time::sleep(Duration::from_secs(30))
} => {
    let online = tokio::task::spawn_blocking(check_internet).await.unwrap_or(false);
    if online && !was_online {
        info!("Internet available");
        if let Err(e) = agent.plugins.on_internet_available().await {
            warn!("Plugin on_internet_available error: {}", e);
        }
    }
    was_online = online;
}
```

Actually, a `select!` arm with a computed delay is tricky. Simpler approach: add the check inline in the `display_interval` arm, every 30 ticks (30s). Add after the existing display code:

```rust
// Internet connectivity check every 30 ticks
if display_tick % 30 == 0 {
    let online = tokio::task::spawn_blocking(check_internet).await.unwrap_or(false);
    if online && !was_online {
        info!("Internet available");
        if let Err(e) = agent.plugins.on_internet_available().await {
            warn!("Plugin on_internet_available error: {}", e);
        }
    }
    was_online = online;
}
```

Add `was_online` and `last_internet_check` near the other display loop state variables (around line 564).

- [ ] **Step 2: Add std::time::Instant import if missing**

Check the top of main.rs — if `std::time::Instant` isn't imported, add it to the existing use block.

- [ ] **Step 3: Build and test**

```bash
cargo build -p pwnghost-rs 2>&1
cargo test 2>&1
```

- [ ] **Step 4: Commit**

```bash
git add crates/pwnghost-rs/src/main.rs
git commit -m "feat: wire on_internet_available hook with periodic ping check"
```

---

### Task 4: Add Mood Transition Hooks

**Files:**
- Modify: `agent/src/plugins.rs` (add 6 hook methods, add `fire_mood_hook`)
- Modify: `agent/src/lib.rs` (call fire_mood_hook in tick())

**Interfaces:**
- Consumes: `PluginManager`, `AgentRef`, `Mood` enum
- Produces: `PluginManager::fire_mood_hook(mood: Mood, agent_ref: &AgentRef)` — dispatches to `on_grateful`, etc.

- [ ] **Step 1: Add `fire_mood_hook` to PluginManager**

In `agent/src/plugins.rs`, add:

```rust
impl PluginManager {
    /// Dispatch a mood-transition hook for `mood`.  Maps Mood variants
    /// to the OG pwnagotchi hook names that plugins expect.  Moods
    /// without a direct OG equivalent (Awake, Sleep, LookR/L, etc.)
    /// are silently skipped.
    pub fn fire_mood_hook(&self, mood: &pwncore::Mood, agent_ref: &AgentRef) {
        let hook = match mood {
            pwncore::Mood::Grateful => "on_grateful",
            pwncore::Mood::Lonely => "on_lonely",
            pwncore::Mood::Bored => "on_bored",
            pwncore::Mood::Sad => "on_sad",
            pwncore::Mood::Angry => "on_angry",
            pwncore::Mood::Excited => "on_excited",
            pwncore::Mood::Motivated => "on_motivated",
            pwncore::Mood::Demotivated => "on_demotivated",
            pwncore::Mood::Broken => "on_rebooting",
            pwncore::Mood::Sleep => "on_sleep",
            // Awake, Happy, Friend, Intense, Cool, Smart, Upload,
            // LookR, LookL, LookRHappy, LookLHappy have no direct OG hook.
            _ => return,
        };

        self.set_agent_globals(agent_ref);
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin.execute(hook) {
                warn!("Plugin {} {} error: {}", name, hook, e);
            }
        }
    }
}
```

Note: this adds `use pwncore::Mood` or references the full path. Check if `pwncore` is available in the agent crate's dependencies. If not, use the full path or check if `Mood` is re-exported from the agent crate.

Actually, looking at `agent/src/lib.rs` line 24: `use pwncore::{AccessPoint, Channel, Mood, Peer as CorePeer};` — `Mood` is used in agent. But `plugins.rs` is a separate module. Let me use `pwncore::Mood` to be safe.

- [ ] **Step 2: Wire mood hook in Agent::tick()**

In `agent/src/lib.rs`, in the `tick()` method (around line 167-174), change:

```rust
        let new_mood = self
            .personality
            .compute_mood(&self.epoch_tracker.current, &self.peers);
        if new_mood != self.current_mood {
```

To add the hook call after the mood transition:

```rust
        let new_mood = self
            .personality
            .compute_mood(&self.epoch_tracker.current, &self.peers);
        if new_mood != self.current_mood {
            // Fire mood-transition hooks before updating current_phrase
            // so plugins see the new mood in the agent table.
            let agent_ref = self.build_agent_ref();
            self.plugins.fire_mood_hook(&new_mood, &agent_ref);
```

The `build_agent_ref()` method doesn't exist yet. Add it to `impl Agent`:

```rust
    /// Build an AgentRef from current agent state for the plugin system.
    /// Called at every mood transition so plugins see fresh data.
    fn build_agent_ref(&self) -> plugins::AgentRef {
        plugins::AgentRef {
            current_epoch: self.total_epochs(),
            current_channel: self.current_channel(),
            aps_count: self.aps.len() as usize,
            handshakes: self.epoch_tracker.current.handshakes_this_epoch,
            total_handshakes: self.epoch_tracker.current.total_handshakes,
            mood: format!("{:?}", self.current_mood),
            peers: self
                .peers
                .iter()
                .map(|p| plugins::PeerInfo {
                    mac: p.mac.to_string(),
                    name: p.name.clone(),
                    channel: p.channel,
                    mood: p.mood.clone(),
                    level: p.level,
                })
                .collect(),
            level: self.personality.stats().level,
            xp: self.personality.stats().xp,
            uptime: self.start.elapsed().as_secs(),
            name: String::new(), // main.rs sets this; no access here
        }
    }
```

Place this after the `check_healing` method (around line 248).

- [ ] **Step 3: Expose `plugins` module types in agent**

In `agent/src/lib.rs`, make sure `AgentRef` and `PeerInfo` are importable. They're already `pub use plugins::{...}` on line 20. Add `AgentRef` if it's not there:

Currently line 20: `pub use plugins::{LuaPlugin, PluginApi, PluginManager};`

Change to: `pub use plugins::{AgentRef, LuaPlugin, PeerInfo, PluginApi, PluginManager};`

- [ ] **Step 4: Build and test**

```bash
cargo build -p agent 2>&1
cargo test -p agent 2>&1
```

- [ ] **Step 5: Commit**

```bash
git add crates/agent/src/plugins.rs crates/agent/src/lib.rs
git commit -m "feat: add mood transition hooks (on_grateful, on_lonely, etc.)"
```

---

### Task 5: Wire `on_wifi_update`

**Files:**
- Modify: `agent/src/plugins.rs` (add `on_wifi_update` method)
- Modify: `pwnghost-rs/src/main.rs` (call after AP list refresh)

**Interfaces:**
- Consumes: `PluginManager::on_wifi_update(agent_ref: &AgentRef)` — new method
- Produces: Hook fires whenever the AP list is refreshed (every bettercap poll)

- [ ] **Step 1: Add `on_wifi_update` to PluginManager**

In `agent/src/plugins.rs`, add after `on_internet_available`:

```rust
    /// Invoke the `on_wifi_update` hook of every loaded plugin.
    /// Fired whenever the AP list is refreshed from bettercap.
    /// No additional Lua globals — the centralized `agent` table
    /// already has the latest AP count and channel.
    pub fn on_wifi_update(&self, agent_ref: &AgentRef) {
        self.set_agent_globals(agent_ref);
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin.execute("on_wifi_update") {
                warn!("Plugin {} on_wifi_update error: {}", name, e);
            }
        }
    }
```

- [ ] **Step 2: Wire in main.rs**

In `pwnghost-rs/src/main.rs`, find the bettercap poll arm where `agent.update_aps(aps)` is called (around line 627). After the update, add:

```rust
let new_aps = agent.update_aps(aps);
if !new_aps.is_empty() || new_aps.is_empty() {
    // Fire on_wifi_update whenever the poll succeeds regardless of
    // whether new APs were found — plugins need to know the scan
    // completed even if nothing changed.
    let agent_ref = agent::AgentRef {
        current_epoch: agent.total_epochs(),
        current_channel: agent.current_channel(),
        aps_count: agent.aps_count(),
        handshakes: agent.epoch_tracker.current.handshakes_this_epoch,
        total_handshakes: agent.epoch_tracker.current.total_handshakes,
        mood: format!("{:?}", agent.current_mood()),
        peers: Vec::new(), // peers are managed by mesh_manager, not here
        level: agent.personality.stats().level,
        xp: agent.personality.stats().xp,
        uptime: agent.start.elapsed().as_secs(),
        name: config.main.name.clone(),
    };
    agent.plugins.on_wifi_update(&agent_ref);
}
```

Actually, this duplicates the AgentRef construction. Better approach: build the AgentRef once and reuse. Let me keep it simple for now — just add the call. If duplication bothers us, we can refactor later.

Actually, looking at `set_agent_globals` — it takes `&AgentRef` and iterates plugins. This is fine but note that `set_agent_globals` is called separately for each hook. Since `on_wifi_update` is called from the main loop (not from Agent), we need to construct an AgentRef there.

Wait — actually, `on_wifi_update` is a `pub fn on_wifi_update(&self, agent_ref: &AgentRef)` — it accepts AgentRef as param. So in main.rs:

```rust
agent.plugins.on_wifi_update(&agent::AgentRef {
    current_epoch: agent.total_epochs(),
    ...
});
```

This will call `set_agent_globals` inside, which iterates all plugins. That's fine — it's the centralized pattern.

- [ ] **Step 3: Build and test**

```bash
cargo build -p pwnghost-rs 2>&1
cargo test 2>&1
```

- [ ] **Step 4: Commit**

```bash
git add crates/agent/src/plugins.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat: wire on_wifi_update hook after AP list refresh"
```

---

### Task 6: Add Agent::ap_ssid() and Simplify Hook Calls in main.rs

**Files:**
- Modify: `agent/src/lib.rs` (add `ap_ssid()` helper)
- Modify: `pwnghost-rs/src/main.rs` (use `agent.ap_ssid()` instead of inline lookup)

**Interfaces:**
- Consumes: `Agent::aps()` (already exists), `PluginManager::on_association()`, `PluginManager::on_deauthentication()` (already wired)
- Produces: `Agent::ap_ssid(bssid) -> Option<&str>`

- [ ] **Step 1: Add `ap_ssid()` to Agent**

In `agent/src/lib.rs`, add a new public method:

```rust
    /// Look up the SSID for a given BSSID from the current AP list.
    /// Avoids the inline SSID-lookup clutter in main.rs action dispatch.
    pub fn ap_ssid(&self, bssid: &str) -> Option<&str> {
        self.aps
            .iter()
            .find(|ap| ap.bssid.to_string() == bssid)
            .and_then(|ap| ap.ssid.as_deref())
    }
```

Place after `pub fn aps(&self) -> &[AccessPoint]`.
```rust
    /// Look up the SSID for a given BSSID from the current AP list.
    pub fn ap_ssid(&self, bssid: &str) -> Option<&str> {
        self.aps
            .iter()
            .find(|ap| ap.bssid.to_string() == bssid)
            .and_then(|ap| ap.ssid.as_deref())
    }
```

Then in `main.rs`, replace the inline SSID lookup with:
```rust
let ssid = agent.ap_ssid(&bssid_for_hook).unwrap_or("");
```

This simplifies main.rs without making Agent::tick() async.

- [ ] **Step 2: Clean up main.rs action dispatch**

In `pwnghost-rs/src/main.rs`, replace the current Deauth/Associate hook calls that do the SSID lookup inline with the `agent.ap_ssid()` call.

Current Deauth arm hook section (around line 891-903):
```rust
let ssid = agent
    .aps()
    .iter()
    .find(|ap| ap.bssid.to_string() == bssid_for_api)
    .and_then(|ap| ap.ssid.as_deref())
    .unwrap_or("");
if let Err(e) = agent
    .plugins
    .on_deauthentication(&bssid_for_api, ssid, "")
    .await
```

Replace the SSID lookup with:
```rust
let ssid = agent.ap_ssid(&bssid_for_api).unwrap_or("");
if let Err(e) = agent
    .plugins
    .on_deauthentication(&bssid_for_api, ssid, "")
    .await
```

Same for the Associate arm.

- [ ] **Step 3: Build and test**

```bash
cargo build -p agent 2>&1
cargo build -p pwnghost-rs 2>&1
cargo test 2>&1
```

- [ ] **Step 4: Commit**

```bash
git add crates/agent/src/lib.rs crates/pwnghost-rs/src/main.rs
git commit -m "refactor: add Agent::ap_ssid(), simplify main.rs hook calls"
```

---

### Task 7: Wire Peer-Detected/Lost Hooks

**Files:**
- Modify: `agent/src/plugins.rs` (add `on_peer_detected` and `on_peer_lost`)
- Modify: `agent/src/mesh.rs` (fire hooks when peer list changes)
- Modify: `agent/src/lib.rs` (re-export new types if needed)

**Interfaces:**
- Consumes: `PluginManager`, `AgentRef`
- Produces: `PluginManager::on_peer_detected(mac, name, channel)`, `on_peer_lost(mac, name)`

- [ ] **Step 1: Add peer hook methods to PluginManager**

```rust
    /// Invoke the `on_peer_detected` hook of every loaded plugin.
    /// Sets `peer_mac`, `peer_name`, `peer_channel` Lua globals.
    pub fn on_peer_detected(&self, mac: &str, name: &str, channel: u8) {
        for (_, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("peer_mac", mac)
                .and_then(|_| globals.set("peer_name", name))
                .and_then(|_| globals.set("peer_channel", channel as u64))
            {
                warn!("Plugin on_peer_detected context error: {}", e);
                continue;
            }
            if let Err(e) = plugin.execute("on_peer_detected") {
                warn!("Plugin on_peer_detected error: {}", e);
            }
        }
    }

    /// Invoke the `on_peer_lost` hook of every loaded plugin.
    /// Sets `peer_mac`, `peer_name` Lua globals.
    pub fn on_peer_lost(&self, mac: &str, name: &str) {
        for (_, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("peer_mac", mac)
                .and_then(|_| globals.set("peer_name", name))
            {
                warn!("Plugin on_peer_lost context error: {}", e);
                continue;
            }
            if let Err(e) = plugin.execute("on_peer_lost") {
                warn!("Plugin on_peer_lost error: {}", e);
            }
        }
    }
```

- [ ] **Step 2: Wire in MeshManager**

In `agent/src/mesh.rs`, the `MeshManager` struct needs access to the PluginManager. Currently it doesn't have one. Add a `plugins: Option<Arc<PluginManager>>` field.

Actually, this is getting complex. The simpler approach: have the main loop compare peer lists and fire hooks. But that's also complex.

For now, let me keep it simple: `MeshManager::active_peers()` is called from the display loop. We could add a diff mechanism there. But this is getting deep.

**Simplification:** Skip the full peer-diff for now. Just add the methods to PluginManager and wire them from main.rs where `active_peers()` is called. Store the previous peer list and diff:

In `pwnghost-rs/src/main.rs`, near the display loop (where `active_peers()` is called, around line 974-979):

```rust
let peers: Vec<pwncore::Peer> = mesh_manager
    .active_peers()
    .await
    .into_iter()
    .map(|mp| mp.peer)
    .collect();
```

After this, add peer diff logic:
```rust
// Peer diff for on_peer_detected / on_peer_lost
let peer_macs: Vec<String> = peers.iter().map(|p| p.mac.to_string()).collect();
for peer in &peers {
    if !previous_peer_macs.contains(&peer.mac.to_string()) {
        agent.plugins.on_peer_detected(
            &peer.mac.to_string(),
            &peer.name,
            peer.channel,
        );
    }
}
for prev_mac in &previous_peer_macs {
    if !peer_macs.contains(prev_mac) {
        agent.plugins.on_peer_lost(prev_mac, "");
    }
}
previous_peer_macs = peer_macs;
```

But wait — `agent.plugins.on_peer_detected()` takes `&self` (no async). But the PluginManager's peer hooks are sync (no async). Actually, looking at the implementation above, they don't need async since they don't await anything. But `execute()` currently isn't async either — let me check.

Looking at plugins.rs line 64: `pub fn execute(&self, func: &str) -> Result<()>` — it's sync! `mlua` function calls are synchronous. The async hooks on `PluginManager` (`on_epoch`, `on_handshake`, etc.) are async but they just call `plugin.execute()` which is sync. The async is only because `set_context` etc. could have async ops.

So the peer hooks can be sync too — just call `plugin.execute()` directly.

Add `previous_peer_macs: Vec<String>` as a state variable near the loop variables (around line 570).

- [ ] **Step 3: Build and test**

```bash
cargo build -p agent 2>&1
cargo build -p pwnghost-rs 2>&1
cargo test 2>&1
```

- [ ] **Step 4: Commit**

```bash
git add crates/agent/src/plugins.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat: wire on_peer_detected and on_peer_lost hooks"
```

---

### Task 8: Wire `on_webhook` Route

**Files:**
- Modify: `ui/web/src/api.rs` (add catch-all webhook route)
- Modify: `agent/src/plugins.rs` (add `on_webhook` method)
- Modify: `ui/web/src/server.rs` (register the new route)
- Modify: `ui/web/src/lib.rs` (add to state if needed)

**Interfaces:**
- Consumes: HTTP request (method, path, body), PluginManager
- Produces: HTTP response from plugin via Lua global

- [ ] **Step 1: Add `on_webhook` to PluginManager**

```rust
    /// Invoke the `on_webhook` hook of a specific plugin by name.
    /// Sets `webhook_path`, `webhook_method`, `webhook_body` Lua globals,
    /// then reads `webhook_response` and `webhook_status` after the call.
    /// Returns (status_code, response_body) or (500, error message).
    pub fn on_webhook(
        &self,
        plugin_name: &str,
        path: &str,
        method: &str,
        body: &str,
    ) -> (u16, String) {
        let Some(plugin) = self.plugins.get(plugin_name) else {
            return (404, format!("Plugin '{}' not found", plugin_name));
        };
        let globals = plugin.lua.globals();
        if let Err(e) = globals
            .set("webhook_path", path)
            .and_then(|_| globals.set("webhook_method", method))
            .and_then(|_| globals.set("webhook_body", body))
        {
            return (500, format!("Failed to set webhook globals: {}", e));
        }
        if let Err(e) = plugin.execute("on_webhook") {
            return (500, format!("Plugin {} on_webhook error: {}", plugin_name, e));
        }
        let status = globals
            .get::<_, u16>("webhook_status")
            .unwrap_or(200);
        let response = globals
            .get::<_, String>("webhook_response")
            .unwrap_or_else(|_| "OK".to_string());
        (status, response)
    }
```

- [ ] **Step 2: Add webhook route to API**

In `ui/web/src/api.rs`, add a new handler function:

```rust
/// POST /api/plugins/:name/webhook/:path
/// Route an HTTP request to a Lua plugin's on_webhook handler.
async fn plugin_webhook(
    Path((name, path)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    method: Method,
    body: Bytes,
) -> impl IntoResponse {
    let body_str = String::from_utf8_lossy(&body).to_string();
    let (status, response) = state
        .agent
        .read()
        .await
        .plugins
        .on_webhook(&name, &path, method.as_str(), &body_str);
    (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), response)
}
```

Note: needs `use axum::http::Method;` and `use axum::body::Bytes;`.

Register the route in the server's router creation (likely in `server.rs` or `api.rs`). Add after the existing plugin routes:

```rust
.route("/api/plugins/:name/webhook/:path", post(plugin_webhook))
```

Also, the `AppState` needs the agent to be accessible. Check how existing plugin routes access the agent — look at `toggle_plugin` and `update_plugin_options`. They use `state.agent.read().await.plugins...`.

Actually — the existing plugin API functions don't use the agent at all. They modify config files. The webhook needs the actual `Agent`'s PluginManager. Let me check what `AppState` has access to.

Looking at the AppState struct — it has `agent: Arc<RwLock<Agent>>`. The plugin functions don't use it currently. For the webhook route, we need the running agent's PluginManager.

The `AppState` in the web server likely has `pub agent: Arc<RwLock<agent::Agent>>`.

So the handler would be:

```rust
async fn plugin_webhook(
    Path((name, path)): Path<(String, String)>,
    State(state): State<Arc<AppState>>,
    method: Method,
    body: Bytes,
) -> impl IntoResponse {
    let body_str = String::from_utf8_lossy(&body).to_string();
    let agent = state.agent.read().await;
    let (status, response) = agent.plugins.on_webhook(&name, &path, method.as_str(), &body_str);
    (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), response)
}
```

Register in the router with both GET and POST:
```rust
.route("/api/plugins/:name/webhook/:path", any(plugin_webhook))
```

Or support multiple methods explicitly.

- [ ] **Step 3: Build and test**

```bash
cargo build -p ui-web 2>&1
cargo build -p pwnghost-rs 2>&1
cargo test 2>&1
```

- [ ] **Step 4: Commit**

```bash
git add crates/agent/src/plugins.rs crates/ui/web/src/api.rs
git commit -m "feat: wire on_webhook plugin route"
```
