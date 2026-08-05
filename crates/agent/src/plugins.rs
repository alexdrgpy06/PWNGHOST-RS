//! Lua plugin system
//!
//! # Built-in Plugin Notes
//! - `grid.lua`: Stub reserved for full mesh integration; disabled by default because mesh peer discovery is a separate workstream.
//! - `pwncrack.lua`: Local hashcat cracking tool (runs local hashcat on captured handshakes rather than contacting a remote service).

use crate::epoch::EpochState;
use anyhow::Result;
use mlua::Lua;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

/// Must match `UPLOAD_QUEUE_DIR` in `crates/pwnghost-rs/src/main.rs`.
const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";

/// Plugin API exposed to Lua
pub struct PluginApi {
    pub agent: Arc<RwLock<AgentRef>>,
}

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

#[derive(Debug, Clone, serde::Serialize)]
pub struct PeerInfo {
    pub mac: String,
    pub name: String,
    pub channel: u8,
    pub mood: String,
    pub level: u32,
}

/// Lua plugin wrapper
pub struct LuaPlugin {
    name: String,
    pub(crate) lua: Lua,
}

impl LuaPlugin {
    pub fn new(name: &str, code: &str) -> Result<Self> {
        let lua = Lua::new();
        // Load the plugin source so its hook functions become globals.
        lua.load(code).exec()?;
        Ok(Self {
            name: name.to_string(),
            lua,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Expose per-epoch context to the plugin via Lua globals.
    pub fn set_context(&self, epoch: u64, status: &EpochState) -> Result<()> {
        let globals = self.lua.globals();
        globals.set("epoch", epoch)?;
        globals.set("status_json", serde_json::to_string(status)?)?;
        Ok(())
    }

    /// Call a global Lua function by name if it exists.
    pub fn execute(&self, func: &str) -> Result<()> {
        if let Ok(f) = self.lua.globals().get::<mlua::Function>(func) {
            f.call::<()>(())?;
        }
        Ok(())
    }

    /// Register the Rust-backed upload-queue API as Lua globals.
    ///
    /// Transport stays in Lua (`curl`, which has a working TLS stack on the
    /// device) while queue *state* stays in Rust, because three consumers --
    /// the web API, the e-ink screens, and the drain loop -- must read it. A
    /// Lua-authored format would force all three to reverse-engineer it.
    ///
    /// Each call reloads the queue from disk and persists it before
    /// returning. That is deliberately not the fastest design, but a drain
    /// runs at most a few times a minute and durability across a power cut at
    /// any instant matters far more than the syscalls.
    pub fn register_queue_api(&self, queue_dir: &std::path::Path) -> Result<()> {
        use pwncore::upload_queue::{queue_path, QueueStatus, UploadQueue};

        fn now_unix() -> u64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        }

        let dir = queue_dir.to_path_buf();
        let claim = self.lua.create_function(
            move |_, (service, max): (String, usize)| -> mlua::Result<Vec<String>> {
                let path = queue_path(&dir, &service);
                let mut queue = UploadQueue::load(&path).map_err(mlua::Error::external)?;
                let claimed = queue.claim(max, now_unix());
                if !claimed.is_empty() {
                    if let Err(e) = queue.persist() {
                        tracing::warn!("queue_claim persist failed for {}: {}", service, e);
                    }
                }
                Ok(claimed)
            },
        )?;
        self.lua.globals().set("queue_claim", claim)?;

        let dir = queue_dir.to_path_buf();
        let mark = self.lua.create_function(
            move |_, (service, path, status, note): (String, String, String, String)| -> mlua::Result<bool> {
                let Some(status) = QueueStatus::parse(&status) else {
                    tracing::warn!("queue_mark: unknown status {:?} for {}", status, path);
                    return Ok(false);
                };
                let qpath = queue_path(&dir, &service);
                let mut queue = UploadQueue::load(&qpath).map_err(mlua::Error::external)?;
                queue.mark(&path, status, &note);
                if let Err(e) = queue.persist() {
                    tracing::warn!("queue_mark persist failed for {}: {}", service, e);
                    return Ok(false);
                }
                Ok(true)
            },
        )?;
        self.lua.globals().set("queue_mark", mark)?;

        Ok(())
    }

    /// As [`register_queue_api`](Self::register_queue_api), plus `queue_report` and `queue_progress`.
    ///
    /// `queue_report(service, path, http_code, body)` classifies **and** marks
    /// in one call, so response classification has exactly one tested
    /// implementation. An earlier draft had Lua re-implement the
    /// classification rules locally; two copies of a rule that only one side
    /// tests drift silently, and the drift would show up as uploads
    /// mysteriously never retrying.
    ///
    /// `queue_progress` is how a drain in progress reaches the e-ink panel.
    ///
    /// A Lua global alone would not do: the plugin runs inside its own `Lua`,
    /// and the display lives in the main loop. The shared cell is the channel
    /// between them. `total == 0` clears it, so the panel returns to normal
    /// when the drain finishes.
    pub fn register_queue_api_with_progress(
        &self,
        queue_dir: &std::path::Path,
        progress: pwncore::upload_queue::SyncProgress,
    ) -> Result<()> {
        self.register_queue_api(queue_dir)?;

        let cell = progress;
        let report = self.lua.create_function(
            move |_, (service, current, total): (String, u32, u32)| -> mlua::Result<()> {
                // This cell holds only a cosmetic display string (e.g.
                // "wpa-sec (2/7)"). If some future holder of the same
                // `Arc<Mutex<_>>` -- the e-ink display code is expected to be
                // one -- ever panics while holding the lock, the poison is
                // permanent: silently skipping the update on a poisoned lock
                // would freeze a stale string on the panel forever with no
                // way to recover. Recovering the lock and proceeding is
                // strictly better than that permanent freeze.
                let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
                *guard = if total == 0 {
                    None
                } else {
                    Some(format!("{service} ({current}/{total})"))
                };
                Ok(())
            },
        )?;
        self.lua.globals().set("queue_progress", report)?;

        // queue_report: classify + mark in one call, so the classification
        // rules exist in exactly one place (and one test suite).
        let dir = queue_dir.to_path_buf();
        let report_result = self.lua.create_function(
            move |_, (service, path, http_code, body): (String, String, u16, String)| -> mlua::Result<String> {
                use pwncore::upload_queue::{
                    classify_generic_response, classify_wpa_sec_response, queue_path, UploadQueue,
                };
                // wpa-sec is the only service with a body sentinel to check;
                // everything else is classified by status code alone.
                let status = if service == "wpa-sec" {
                    classify_wpa_sec_response(http_code, &body)
                } else {
                    classify_generic_response(http_code)
                };
                let qpath = queue_path(&dir, &service);
                let mut queue = UploadQueue::load(&qpath).map_err(mlua::Error::external)?;
                queue.mark(&path, status, &body);
                if let Err(e) = queue.persist() {
                    tracing::warn!("queue_report persist failed for {}: {}", service, e);
                }
                // Returned so the plugin can count outcomes for its log line.
                Ok(status.as_str().to_string())
            },
        )?;
        self.lua.globals().set("queue_report", report_result)?;

        Ok(())
    }
}

/// Plugin manager
pub struct PluginManager {
    plugins: HashMap<String, LuaPlugin>,
    plugin_dir: std::path::PathBuf,
    /// Shared drain-progress cell, handed to every plugin's queue API so the
    /// e-ink display can read it regardless of which plugin is draining.
    sync_progress: pwncore::upload_queue::SyncProgress,
}

impl PluginManager {
    /// Create an empty plugin manager (no plugins loaded yet).
    pub fn new() -> Self {
        Self {
            plugins: HashMap::new(),
            plugin_dir: std::path::PathBuf::new(),
            sync_progress: pwncore::upload_queue::SyncProgress::default(),
        }
    }

    /// The cell the display reads to show "uploading wpa-sec (2/7)".
    pub fn sync_progress(&self) -> pwncore::upload_queue::SyncProgress {
        self.sync_progress.clone()
    }

    /// The canonical set of built-in plugins, embedded at compile time.
    /// Exposed so the web layer can enumerate every built-in (loaded or not)
    /// for the plugins page. Keep this list and `default_plugins()` in
    /// `config/src/schema.rs` in sync.
    ///
    /// Plugin behavior notes:
    /// - `grid` (`grid.lua`): Stub reserved for full mesh integration (disabled by default).
    /// - `pwncrack` (`pwncrack.lua`): Local hashcat cracking tool (runs local hashcat rather than contacting a remote service).
    pub const BUILTINS: &'static [(&'static str, &'static str)] = &[
        ("auto_tune", include_str!("../../lua/auto_tune.lua")),
        ("auto_backup", include_str!("../../lua/auto_backup.lua")),
        ("auto_update", include_str!("../../lua/auto_update.lua")),
        ("bt_tether", include_str!("../../lua/bt_tether.lua")),
        ("cache", include_str!("../../lua/cache.lua")),
        ("fix_services", include_str!("../../lua/fix_services.lua")),
        ("gps", include_str!("../../lua/gps.lua")),
        ("grid", include_str!("../../lua/grid.lua")),
        ("logtail", include_str!("../../lua/logtail.lua")),
        ("memtemp", include_str!("../../lua/memtemp.lua")),
        ("ohcapi", include_str!("../../lua/ohcapi.lua")),
        ("pisugarx", include_str!("../../lua/pisugarx.lua")),
        ("session_stats", include_str!("../../lua/session_stats.lua")),
        ("ups_lite", include_str!("../../lua/ups_lite.lua")),
        ("webcfg", include_str!("../../lua/webcfg.lua")),
        ("wigle", include_str!("../../lua/wigle.lua")),
        ("wpa_sec", include_str!("../../lua/wpa_sec.lua")),
    ];

    /// The names of every built-in plugin (see [`Self::BUILTINS`]).
    pub fn builtin_names() -> impl Iterator<Item = &'static str> {
        Self::BUILTINS.iter().map(|(n, _)| *n)
    }

    /// Whether a plugin should be loaded, per its `[plugins.<name>].enabled`
    /// flag. Unlisted plugins default to enabled (matches `PluginConfig`'s
    /// own default), but every built-in is listed in `defaults.toml`, so in
    /// practice this reads the real per-plugin flag.
    fn plugin_enabled(
        plugins_cfg: &HashMap<String, config::schema::PluginConfig>,
        name: &str,
    ) -> bool {
        plugins_cfg.get(name).map(|p| p.enabled).unwrap_or(true)
    }

    /// Create a plugin manager and load plugins described by `config`.
    pub async fn load(config: &config::PwnConfig) -> Result<Self> {
        let mut mgr = Self {
            plugins: HashMap::new(),
            plugin_dir: std::path::PathBuf::from(&config.main.custom_plugins),
            sync_progress: pwncore::upload_queue::SyncProgress::default(),
        };

        mgr.load_plugins(&config.plugins).await?;
        Ok(mgr)
    }

    async fn load_plugins(
        &mut self,
        plugins_cfg: &HashMap<String, config::schema::PluginConfig>,
    ) -> Result<()> {
        // Load user plugins from disk if the directory exists, gated by their
        // `[plugins.<name>].enabled` flag (the plugin's key is its filename
        // without the `.lua` extension).
        if self.plugin_dir.exists() {
            let mut entries = tokio::fs::read_dir(&self.plugin_dir).await?;
            while let Some(entry) = entries.next_entry().await? {
                if entry.path().extension().is_some_and(|e| e == "lua") {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let key = name.strip_suffix(".lua").unwrap_or(&name);
                    if !Self::plugin_enabled(plugins_cfg, key) {
                        info!("Skipping disabled plugin: {}", key);
                        continue;
                    }
                    let code = tokio::fs::read_to_string(entry.path()).await?;

                    match LuaPlugin::new(key, &code) {
                        Ok(plugin) => {
                            if let Err(e) = plugin.register_queue_api_with_progress(
                                std::path::Path::new(UPLOAD_QUEUE_DIR),
                                self.sync_progress.clone(),
                            ) {
                                warn!("Plugin {} queue API registration failed: {}", key, e);
                            }
                            if let Err(e) = plugin.execute("on_loaded") {
                                warn!("Plugin {} on_loaded error: {}", key, e);
                            }
                            self.plugins.insert(key.to_string(), plugin);
                            info!("Loaded plugin: {}", key);
                        }
                        Err(e) => {
                            warn!("Failed to load plugin {}: {}", key, e);
                        }
                    }
                }
            }
        }

        // Load built-in plugins, each gated by its enabled flag so the config
        // toggle actually controls what runs (previously every built-in loaded
        // unconditionally and the flag did nothing).
        self.load_builtin_plugins(plugins_cfg);
        Ok(())
    }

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
                    if let Err(e) = plugin.register_queue_api_with_progress(
                        std::path::Path::new(UPLOAD_QUEUE_DIR),
                        self.sync_progress.clone(),
                    ) {
                        warn!("Plugin {} queue API registration failed: {}", name, e);
                    }
                    if let Err(e) = plugin.execute("on_loaded") {
                        warn!("Plugin {} on_loaded error: {}", name, e);
                    }
                    self.plugins.entry(name.to_string()).or_insert(plugin);
                }
                Err(e) => warn!("Failed to load builtin plugin {}: {}", name, e),
            }
        }
    }

    pub fn get_plugin(&self, name: &str) -> Option<&LuaPlugin> {
        self.plugins.get(name)
    }

    /// Invoke the `on_epoch` hook of every loaded plugin.
    pub async fn on_epoch(&self, epoch: u64, status: &EpochState) -> Result<()> {
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin
                .set_context(epoch, status)
                .and_then(|_| plugin.execute("on_epoch"))
            {
                warn!("Plugin {} on_epoch error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_ready` hook of every loaded plugin, once, after the
    /// agent/display/web/AngryOxide are all up. Matches real pwnagotchi's
    /// `on_starting`/plugin `on_ready` convention -- plugins that need
    /// one-time setup (e.g. `grid` announcing this unit, `webcfg` priming
    /// its own state) previously had no hook fired at startup at all,
    /// only per-epoch.
    pub async fn on_ready(&self) -> Result<()> {
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin.execute("on_ready") {
                warn!("Plugin {} on_ready error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_handshake` hook of every loaded plugin with the
    /// real captured BSSID/SSID/file paths as Lua globals -- previously
    /// plugins had no way to react to an actual handshake capture at
    /// all (`wpa_sec`/`wigle`/`grid`/`pwncrack` all need this to upload
    /// or log the real file, not just observe the epoch counter go up).
    ///
    /// `hashcat_path` is the validated `.hc22000` hash file; `pcap_path` is
    /// the raw `.pcapng` capture. Both are exposed as globals
    /// (`handshake_path` / `handshake_pcap_path`) because different services
    /// want different formats -- wpa-sec/OnlineHashCrack want the raw pcap,
    /// local hashcat wants the `.hc22000`.
    pub async fn on_handshake(
        &self,
        bssid: &str,
        ssid: &str,
        hashcat_path: &str,
        pcap_path: &str,
    ) -> Result<()> {
        for (name, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("handshake_bssid", bssid)
                .and_then(|_| globals.set("handshake_ssid", ssid))
                .and_then(|_| globals.set("handshake_path", hashcat_path))
                .and_then(|_| globals.set("handshake_pcap_path", pcap_path))
            {
                warn!("Plugin {} on_handshake context error: {}", name, e);
                continue;
            }
            if let Err(e) = plugin.execute("on_handshake") {
                warn!("Plugin {} on_handshake error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_association` hook of every loaded plugin.
    /// Sets `assoc_bssid` and `assoc_ssid` Lua globals before calling.
    /// Matches real pwnagotchi's plugin hook of the same name.
    pub async fn on_association(&self, bssid: &str, ssid: &str) -> Result<()> {
        for (name, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("assoc_bssid", bssid)
                .and_then(|_| globals.set("assoc_ssid", ssid))
            {
                warn!("Plugin {} on_association context error: {}", name, e);
                continue;
            }
            if let Err(e) = plugin.execute("on_association") {
                warn!("Plugin {} on_association error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_deauthentication` hook of every loaded plugin.
    /// Sets `deauth_bssid`, `deauth_ssid`, and `deauth_sta` Lua globals.
    /// Matches real pwnagotchi's plugin hook of the same name.
    pub async fn on_deauthentication(&self, bssid: &str, ssid: &str, sta: &str) -> Result<()> {
        for (name, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("deauth_bssid", bssid)
                .and_then(|_| globals.set("deauth_ssid", ssid))
                .and_then(|_| globals.set("deauth_sta", sta))
            {
                warn!("Plugin {} on_deauthentication context error: {}", name, e);
                continue;
            }
            if let Err(e) = plugin.execute("on_deauthentication") {
                warn!("Plugin {} on_deauthentication error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_channel_hop` hook of every loaded plugin.
    /// Sets `old_channel` and `new_channel` Lua globals.
    /// Matches real pwnagotchi's plugin hook of the same name.
    pub async fn on_channel_hop(&self, old_ch: u8, new_ch: u8) -> Result<()> {
        for (name, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("old_channel", old_ch)
                .and_then(|_| globals.set("new_channel", new_ch))
            {
                warn!("Plugin {} on_channel_hop context error: {}", name, e);
                continue;
            }
            if let Err(e) = plugin.execute("on_channel_hop") {
                warn!("Plugin {} on_channel_hop error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_internet_available` hook of every loaded plugin.
    /// No additional Lua globals are set (the plugin can use the existing
    /// `epoch`/`status_json` context). Matches real pwnagotchi's plugin
    /// hook of the same name, used by `bt_tether` to know when it can
    /// sync, and by `grid` to announce via the web API.
    pub async fn on_internet_available(&self) -> Result<()> {
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin.execute("on_internet_available") {
                warn!("Plugin {} on_internet_available error: {}", name, e);
            }
        }
        Ok(())
    }

    /// Invoke the `on_wifi_update` hook of every loaded plugin.
    /// Called after a refreshed AP list is received from bettercap.
    /// Sets agent globals so plugins see the latest state.
    pub fn on_wifi_update(&self, agent_ref: &AgentRef) {
        self.set_agent_globals(agent_ref);
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin.execute("on_wifi_update") {
                warn!("Plugin {} on_wifi_update error: {}", name, e);
            }
        }
    }

    pub fn on_peer_detected(&self, mac: &str, name: &str, channel: u8) {
        for (pname, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("peer_mac", mac)
                .and_then(|_| globals.set("peer_name", name))
                .and_then(|_| globals.set("peer_channel", channel as u64))
            {
                warn!("Plugin {} on_peer_detected context error: {}", pname, e);
                continue;
            }
            if let Err(e) = plugin.execute("on_peer_detected") {
                warn!("Plugin {} on_peer_detected error: {}", pname, e);
            }
        }
    }

    pub fn on_peer_lost(&self, mac: &str, name: &str) {
        for (pname, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            if let Err(e) = globals
                .set("peer_mac", mac)
                .and_then(|_| globals.set("peer_name", name))
            {
                warn!("Plugin {} on_peer_lost context error: {}", pname, e);
                continue;
            }
            if let Err(e) = plugin.execute("on_peer_lost") {
                warn!("Plugin {} on_peer_lost error: {}", pname, e);
            }
        }
    }

    /// Set the `agent` Lua global table on every loaded plugin.
    /// Fields mirror the OG pwnagotchi `agent` object that plugin
    /// hook callbacks receive — plugins reference `agent.mood`,
    /// `agent.channel`, etc.  Called at the start of every hook
    /// invocation so plugins always see fresh state.
    pub fn set_agent_globals(&self, agent_ref: &AgentRef) {
        for (name, plugin) in &self.plugins {
            let globals = plugin.lua.globals();
            let table = match plugin.lua.create_table() {
                Ok(t) => t,
                Err(e) => {
                    warn!("Plugin {} create_table error: {}", name, e);
                    continue;
                }
            };

            if let Err(e) = table.set("mood", agent_ref.mood.clone()) {
                warn!("Plugin {} set agent.mood error: {}", name, e);
            }
            if let Err(e) = table.set("channel", agent_ref.current_channel as u64) {
                warn!("Plugin {} set agent.channel error: {}", name, e);
            }
            if let Err(e) = table.set("aps_count", agent_ref.aps_count as u64) {
                warn!("Plugin {} set agent.aps_count error: {}", name, e);
            }
            if let Err(e) = table.set("handshakes", agent_ref.handshakes) {
                warn!("Plugin {} set agent.handshakes error: {}", name, e);
            }
            if let Err(e) = table.set("total_handshakes", agent_ref.total_handshakes) {
                warn!("Plugin {} set agent.total_handshakes error: {}", name, e);
            }
            if let Err(e) = table.set("epoch", agent_ref.current_epoch) {
                warn!("Plugin {} set agent.epoch error: {}", name, e);
            }
            if let Err(e) = table.set("level", agent_ref.level) {
                warn!("Plugin {} set agent.level error: {}", name, e);
            }
            if let Err(e) = table.set("xp", agent_ref.xp) {
                warn!("Plugin {} set agent.xp error: {}", name, e);
            }
            if let Err(e) = table.set("uptime", agent_ref.uptime) {
                warn!("Plugin {} set agent.uptime error: {}", name, e);
            }
            if let Err(e) = table.set("name", agent_ref.name.clone()) {
                warn!("Plugin {} set agent.name error: {}", name, e);
            }

            // Peers as array of tables
            let peers_table = match plugin.lua.create_table() {
                Ok(t) => t,
                Err(e) => {
                    warn!("Plugin {} create peers_table error: {}", name, e);
                    continue;
                }
            };
            for (i, peer) in agent_ref.peers.iter().enumerate() {
                let peer_table = match plugin.lua.create_table() {
                    Ok(t) => t,
                    Err(e) => {
                        warn!("Plugin {} create peer_table error: {}", name, e);
                        continue;
                    }
                };
                if let Err(e) = peer_table.set("mac", peer.mac.clone()) {
                    warn!("Plugin {} set peer.mac error: {}", name, e);
                }
                if let Err(e) = peer_table.set("name", peer.name.clone()) {
                    warn!("Plugin {} set peer.name error: {}", name, e);
                }
                if let Err(e) = peer_table.set("channel", peer.channel as u64) {
                    warn!("Plugin {} set peer.channel error: {}", name, e);
                }
                if let Err(e) = peer_table.set("mood", peer.mood.clone()) {
                    warn!("Plugin {} set peer.mood error: {}", name, e);
                }
                if let Err(e) = peer_table.set("level", peer.level) {
                    warn!("Plugin {} set peer.level error: {}", name, e);
                }
                if let Err(e) = peers_table.set(i + 1, peer_table) {
                    warn!("Plugin {} set peers[{}] error: {}", name, i + 1, e);
                }
            }
            if let Err(e) = table.set("peers", peers_table) {
                warn!("Plugin {} set agent.peers error: {}", name, e);
            }

            if let Err(e) = globals.set("agent", table) {
                warn!("Plugin {} set_agent_globals error: {}", name, e);
            }
        }
    }

    /// Invoke a mood-transition hook on every loaded plugin.
    /// Maps each `Mood` variant to its corresponding Lua hook name
    /// (e.g. `on_grateful`, `on_lonely`) and calls it with fresh
    /// `agent` globals.  Unknown/unmapped moods are silently ignored.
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
            _ => return,
        };

        self.set_agent_globals(agent_ref);
        for (name, plugin) in &self.plugins {
            if let Err(e) = plugin.execute(hook) {
                warn!("Plugin {} {} error: {}", name, hook, e);
            }
        }
    }

    /// Invoke the `on_webhook` hook of a single named plugin.
    /// Sets `webhook_path`, `webhook_method`, and `webhook_body` Lua globals,
    /// then reads back `webhook_status` and `webhook_response` after the call.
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
        // Clear output globals first to prevent stale values from leaking
        let _ = globals.set("webhook_status", Option::<u16>::None);
        let _ = globals.set("webhook_response", Option::<String>::None);
        if let Err(e) = globals
            .set("webhook_path", path)
            .and_then(|_| globals.set("webhook_method", method))
            .and_then(|_| globals.set("webhook_body", body))
        {
            return (500, format!("Failed to set webhook globals: {}", e));
        }
        if let Err(e) = plugin.execute("on_webhook") {
            return (
                500,
                format!("Plugin {} on_webhook error: {}", plugin_name, e),
            );
        }
        let status = globals.get::<u16>("webhook_status").unwrap_or(200);
        let response = globals
            .get::<String>("webhook_response")
            .unwrap_or_else(|_| "OK".to_string());
        (status, response)
    }

    pub fn list_plugins(&self) -> Vec<String> {
        self.plugins.keys().cloned().collect()
    }

    /// Read the `plugin_last_error` global a plugin may have set on itself.
    /// Mirrors the `on_webhook`/tune-request global-readback convention already
    /// used elsewhere in this file, but deliberately STICKY -- never
    /// auto-cleared before a hook call, since this answers "what's the last
    /// thing that went wrong with this plugin", not "what did this specific
    /// call return". A plugin that wants to clear it sets
    /// `plugin_last_error = nil` itself.
    pub fn last_error(&self, plugin_name: &str) -> Option<String> {
        let plugin = self.plugins.get(plugin_name)?;
        plugin
            .lua
            .globals()
            .get::<Option<String>>("plugin_last_error")
            .ok()
            .flatten()
    }

    /// Read every loaded plugin's current tuning suggestion (see
    /// [`read_tune_request`]). `self.plugins` is a `HashMap`, so iteration
    /// order here is unspecified and effectively randomized per process --
    /// it has no relationship to plugin load/insertion order. If two
    /// plugins set conflicting `tune_*` globals in the same epoch, which
    /// one wins downstream is arbitrary; plugin authors should not rely on
    /// load order for precedence.
    pub fn tune_requests(&self) -> Vec<(String, TuneRequest)> {
        self.plugins
            .iter()
            .filter_map(|(name, plugin)| read_tune_request(plugin).map(|r| (name.clone(), r)))
            .collect()
    }
}

impl Default for PluginManager {
    fn default() -> Self {
        Self::new()
    }
}

/// A tuning suggestion read back from a plugin's `on_epoch` globals.
/// `None` fields mean the plugin didn't request a change for that value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TuneRequest {
    pub hop_recon_time: Option<u64>,
    pub min_recon_time: Option<u64>,
    pub max_recon_time: Option<u64>,
}

/// Read the optional `tune_hop_recon_time`/`tune_min_recon_time`/
/// `tune_max_recon_time` globals a plugin's `on_epoch` may have set.
/// Returns `None` if none of the three were set. Does not clear the
/// globals -- a plugin that wants a one-shot adjustment should set them
/// back to `nil` itself; one that wants a standing adjustment can simply
/// leave them set every epoch.
fn read_tune_request(plugin: &LuaPlugin) -> Option<TuneRequest> {
    let globals = plugin.lua.globals();
    let hop = globals
        .get::<Option<u64>>("tune_hop_recon_time")
        .ok()
        .flatten();
    let min = globals
        .get::<Option<u64>>("tune_min_recon_time")
        .ok()
        .flatten();
    let max = globals
        .get::<Option<u64>>("tune_max_recon_time")
        .ok()
        .flatten();
    if hop.is_none() && min.is_none() && max.is_none() {
        return None;
    }
    Some(TuneRequest {
        hop_recon_time: hop,
        min_recon_time: min,
        max_recon_time: max,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_plugin_manager() {
        let config = config::PwnConfig::default();
        let mgr = PluginManager::load(&config).await.unwrap();
        assert!(!mgr.list_plugins().is_empty());
    }

    #[test]
    fn read_tune_request_returns_none_when_plugin_sets_nothing() {
        // (constructed empty; a real test loads a trivial Lua plugin string)
        let lua = LuaPlugin::new("t", "function on_epoch() end").unwrap();
        let request = read_tune_request(&lua);
        assert!(request.is_none());
    }

    #[test]
    fn read_tune_request_reads_globals_set_by_the_plugin() {
        let lua = LuaPlugin::new(
            "t",
            "function on_epoch() tune_hop_recon_time = 7 tune_min_recon_time = 3 end",
        )
        .unwrap();
        lua.execute("on_epoch").unwrap();
        let request = read_tune_request(&lua).expect("should have a request");
        assert_eq!(request.hop_recon_time, Some(7));
        assert_eq!(request.min_recon_time, Some(3));
        assert_eq!(request.max_recon_time, None);
    }

    #[test]
    fn last_error_reads_nothing_when_unset() {
        let mut mgr = PluginManager::new();
        let plugin = LuaPlugin::new("t", "function on_ready() end").unwrap();
        mgr.plugins.insert("t".to_string(), plugin);
        assert_eq!(mgr.last_error("t"), None);
    }

    #[test]
    fn last_error_reads_what_the_plugin_set() {
        let mut mgr = PluginManager::new();
        let plugin = LuaPlugin::new("t", "plugin_last_error = 'boom'").unwrap();
        mgr.plugins.insert("t".to_string(), plugin);
        assert_eq!(mgr.last_error("t"), Some("boom".to_string()));
    }

    #[test]
    fn last_error_returns_none_for_unknown_plugin() {
        let mgr = PluginManager::new();
        assert_eq!(mgr.last_error("nope"), None);
    }

    #[test]
    fn lua_can_claim_and_mark_through_the_registered_globals() {
        let dir = tempfile::tempdir().unwrap();
        let queue_dir = dir.path().to_path_buf();

        // Seed a queue the way the capture path would.
        pwncore::upload_queue::enqueue_for_services(&queue_dir, &["wpa-sec"], "/a/one.pcapng")
            .unwrap();

        let plugin = LuaPlugin::new(
            "t",
            r#"
            function drain()
              local claimed = queue_claim("wpa-sec", 10)
              claimed_count = #claimed
              first_path = claimed[1]
              queue_mark("wpa-sec", claimed[1], "done", "hcxpcapngtool ok")
            end
            "#,
        )
        .unwrap();
        plugin.register_queue_api(&queue_dir).unwrap();
        plugin.execute("drain").unwrap();

        let count: i64 = plugin.lua.globals().get("claimed_count").unwrap();
        assert_eq!(count, 1);
        let path: String = plugin.lua.globals().get("first_path").unwrap();
        assert_eq!(path, "/a/one.pcapng");

        let q = pwncore::upload_queue::UploadQueue::load(&queue_dir.join("wpa-sec.tsv")).unwrap();
        assert_eq!(q.counts().done, 1);
        assert_eq!(q.counts().pending, 0);
    }

    #[test]
    fn lua_queue_mark_with_an_unknown_status_string_is_rejected_not_silently_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let queue_dir = dir.path().to_path_buf();
        pwncore::upload_queue::enqueue_for_services(&queue_dir, &["wpa-sec"], "/a/one.pcapng")
            .unwrap();

        let plugin = LuaPlugin::new(
            "t",
            r#"
            function bad()
              ok = queue_mark("wpa-sec", "/a/one.pcapng", "banana", "")
            end
            "#,
        )
        .unwrap();
        plugin.register_queue_api(&queue_dir).unwrap();
        plugin.execute("bad").unwrap();

        let ok: bool = plugin.lua.globals().get("ok").unwrap();
        assert!(!ok);

        let q = pwncore::upload_queue::UploadQueue::load(&queue_dir.join("wpa-sec.tsv")).unwrap();
        assert_eq!(q.counts().pending, 1);
    }

    #[test]
    fn lua_reports_drain_progress_into_the_shared_cell_the_display_reads() {
        let dir = tempfile::tempdir().unwrap();
        let progress: pwncore::upload_queue::SyncProgress = Default::default();

        let plugin = LuaPlugin::new(
            "t",
            r#"
            function report()
              queue_progress("wpa-sec", 2, 7)
            end
            function finish()
              queue_progress("wpa-sec", 0, 0)
            end
            "#,
        )
        .unwrap();
        plugin
            .register_queue_api_with_progress(dir.path(), progress.clone())
            .unwrap();

        plugin.execute("report").unwrap();
        assert_eq!(
            progress.lock().unwrap().as_deref(),
            Some("wpa-sec (2/7)"),
            "the e-ink drain status comes from here"
        );

        // total == 0 clears the cell, so the panel returns to normal.
        plugin.execute("finish").unwrap();
        assert!(progress.lock().unwrap().is_none());
    }

    #[test]
    fn queue_report_classifies_in_rust_so_lua_never_reimplements_the_rules() {
        let dir = tempfile::tempdir().unwrap();
        pwncore::upload_queue::enqueue_for_services(dir.path(), &["wpa-sec"], "/a/one.pcapng")
            .unwrap();

        let plugin = LuaPlugin::new(
            "t",
            r#"
            function good()
              verdict = queue_report("wpa-sec", "/a/one.pcapng", 200,
                                     "hcxpcapngtool 6.3.1 reading one.pcapng")
            end
            "#,
        )
        .unwrap();
        plugin
            .register_queue_api_with_progress(dir.path(), Default::default())
            .unwrap();
        plugin.execute("good").unwrap();

        let verdict: String = plugin.lua.globals().get("verdict").unwrap();
        assert_eq!(verdict, "done");

        let q = pwncore::upload_queue::UploadQueue::load(&dir.path().join("wpa-sec.tsv")).unwrap();
        assert_eq!(q.counts().done, 1);
    }

    #[test]
    fn queue_report_rejects_a_200_whose_body_lacks_the_wpa_sec_sentinel() {
        let dir = tempfile::tempdir().unwrap();
        pwncore::upload_queue::enqueue_for_services(dir.path(), &["wpa-sec"], "/a/one.pcapng")
            .unwrap();

        let plugin = LuaPlugin::new(
            "t",
            r#"
            function bad()
              verdict = queue_report("wpa-sec", "/a/one.pcapng", 200, "no valid handshakes")
            end
            "#,
        )
        .unwrap();
        plugin
            .register_queue_api_with_progress(dir.path(), Default::default())
            .unwrap();
        plugin.execute("bad").unwrap();

        let verdict: String = plugin.lua.globals().get("verdict").unwrap();
        assert_eq!(verdict, "rejected", "HTTP 200 alone is not success for wpa-sec");
    }

    #[test]
    fn queue_report_uses_code_only_classification_for_non_wpa_sec_services() {
        let dir = tempfile::tempdir().unwrap();
        pwncore::upload_queue::enqueue_for_services(dir.path(), &["wigle"], "/a/one.pcapng")
            .unwrap();

        let plugin = LuaPlugin::new(
            "t",
            r#"
            function go()
              verdict = queue_report("wigle", "/a/one.pcapng", 200, "irrelevant body")
            end
            "#,
        )
        .unwrap();
        plugin
            .register_queue_api_with_progress(dir.path(), Default::default())
            .unwrap();
        plugin.execute("go").unwrap();

        let verdict: String = plugin.lua.globals().get("verdict").unwrap();
        assert_eq!(verdict, "done");
    }

    #[tokio::test]
    async fn queue_api_is_wired_through_both_real_insertion_sites() {
        // Regression test for: `register_queue_api_with_progress` must be
        // called at BOTH places a plugin is inserted into `self.plugins` --
        // the disk-loading branch of `load_plugins`, and
        // `load_builtin_plugins`. Every other queue-API test in this file
        // constructs a `LuaPlugin` directly and wires the queue API by hand,
        // bypassing both real insertion sites entirely; none of them would
        // notice if a future edit dropped or reordered the
        // `register_queue_api_with_progress` call at either site. This test
        // goes through the real `PluginManager::load` production path
        // instead, so it actually exercises both.
        let dir = tempfile::tempdir().unwrap();
        let plugin_path = dir.path().join("queue_probe.lua");
        tokio::fs::write(
            &plugin_path,
            r#"
            function probe()
              local claimed = queue_claim("wpa-sec", 1)
              probe_claimed_len = #claimed
              assert(type(queue_report) == "function", "queue_report missing")
              assert(type(queue_mark) == "function", "queue_mark missing")
              assert(type(queue_progress) == "function", "queue_progress missing")
              probe_ok = true
            end
            "#,
        )
        .await
        .unwrap();

        let mut config = config::PwnConfig::default();
        config.main.custom_plugins = dir.path().to_string_lossy().to_string();

        // Loads `queue_probe` from `dir` via `load_plugins`' disk branch,
        // then loads every built-in (including `wpa_sec`) via
        // `load_builtin_plugins` -- both real production insertion sites,
        // in one call.
        let mgr = PluginManager::load(&config).await.unwrap();

        // Site 1: a plugin loaded from disk via `load_plugins`.
        let disk_plugin = mgr
            .get_plugin("queue_probe")
            .expect("queue_probe.lua should have loaded from the custom_plugins dir");
        disk_plugin.execute("probe").expect(
            "queue_claim/queue_report/queue_mark/queue_progress must be registered on \
             a plugin loaded via load_plugins, or its upload drain fails at runtime \
             with \"attempt to call a nil value\"",
        );
        let ok: bool = disk_plugin.lua.globals().get("probe_ok").unwrap();
        assert!(ok, "probe() must run to completion for the queue API to count as wired");

        // Site 2: a built-in plugin loaded via `load_builtin_plugins`. Its
        // real source doesn't define `probe`, so load a tiny probe function
        // into the *same* Lua state the plugin already runs in and call
        // that -- this checks the exact globals `load_builtin_plugins`
        // registered on this plugin, not a fresh unrelated Lua instance.
        // `cache` is one of the safe-by-default built-ins (see
        // `config::schema::default_plugins`), so it is enabled without any
        // extra config here.
        let builtin_plugin = mgr
            .get_plugin("cache")
            .expect("cache builtin should be enabled by default");
        builtin_plugin
            .lua
            .load(
                r#"
                function __probe()
                  local claimed = queue_claim("wpa-sec", 1)
                  __probe_claimed_len = #claimed
                  assert(type(queue_report) == "function", "queue_report missing")
                  assert(type(queue_mark) == "function", "queue_mark missing")
                  assert(type(queue_progress) == "function", "queue_progress missing")
                  __probe_ok = true
                end
                "#,
            )
            .exec()
            .unwrap();
        builtin_plugin.execute("__probe").expect(
            "queue_claim/queue_report/queue_mark/queue_progress must be registered on \
             a plugin loaded via load_builtin_plugins, or its upload drain fails at \
             runtime with \"attempt to call a nil value\"",
        );
        let builtin_ok: bool = builtin_plugin.lua.globals().get("__probe_ok").unwrap();
        assert!(
            builtin_ok,
            "__probe() must run to completion for the queue API to count as wired"
        );
    }

    /// Every built-in plugin must at least parse.
    ///
    /// There is no `lua`/`luac` binary on the Windows dev host, so a syntax
    /// error in a `.lua` file would otherwise go unnoticed until the plugin
    /// failed to load on the device -- where the only symptom is a plugin
    /// that silently never runs. `LuaPlugin::new` executes the chunk, which
    /// is exactly the parse the device would do.
    #[test]
    fn every_builtin_plugin_parses() {
        let mut failures = Vec::new();
        for &(name, code) in PluginManager::BUILTINS {
            if let Err(e) = LuaPlugin::new(name, code) {
                failures.push(format!("{name}: {e}"));
            }
        }
        assert!(
            failures.is_empty(),
            "built-in plugins failed to parse: {}",
            failures.join("; ")
        );
    }

    /// The plugins that drain the upload queue must define the hook that
    /// drains it. Uploading from `on_handshake` is the bug this whole feature
    /// exists to fix, so a plugin losing `on_internet_available` would
    /// silently stop uploading entirely.
    #[test]
    fn upload_plugins_define_on_internet_available() {
        for name in ["wpa_sec"] {
            let (_, code) = PluginManager::BUILTINS
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("{name} missing from BUILTINS"));
            let plugin = LuaPlugin::new(name, code).expect("must parse");
            let hook: Option<mlua::Function> =
                plugin.lua.globals().get("on_internet_available").ok();
            assert!(
                hook.is_some(),
                "{name} must define on_internet_available -- it is the only \
                 moment the link is known to be up"
            );
        }
    }
}
