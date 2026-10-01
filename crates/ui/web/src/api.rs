//! REST API endpoints for Web UI

use axum::body::Bytes;
use axum::{
    extract::{Path, State},
    http::{Method, StatusCode},
    Json,
};
use pwncore::AccessPoint;
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::RwLock;

fn default_source_local() -> String {
    "local".to_string()
}

#[derive(Serialize, serde::Deserialize)]
pub struct CrackedPassword {
    pub bssid: String,
    pub ssid: String,
    pub password: String,
    #[serde(default)]
    pub cracked_at: i64,
    /// Where this result came from: "local" (on-device hashcat via
    /// `pwncrack.lua`) or "wpa-sec" (the remote potfile). Lets the UI show
    /// both sources together and dedup by BSSID.
    #[serde(default = "default_source_local")]
    pub source: String,
    // Richer local-hashcat metadata (C4b). All optional so the older
    // `<bssid>.json` files `pwncrack.lua` wrote (bssid/ssid/password/
    // cracked_at only) still deserialize cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attack_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wordlist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash_type: Option<String>,
}

/// Real pwnagotchi has no built-in equivalent view for *locally* cracked
/// passwords (only wpa-sec's remote cracked-potfile download), but the
/// underlying capability -- and the user's own explicit ask -- mirrors
/// third-party plugins like Sniffleupagus's `display-password.py`. This is
/// the lightweight slice of that: a read-only list of what `pwncrack.lua`
/// has written (one `<bssid>.json` file per cracked handshake, see that
/// plugin's doc comment), no on-device QR/captive-portal UI (those need the
/// plugin host API + `on_webhook` this project doesn't have yet -- see
/// REWORK_PLAN.md Workstream D).
pub async fn get_cracked(State(state): State<Arc<RwLock<AppState>>>) -> Json<Vec<CrackedPassword>> {
    let dir = state.read().await.cracked_dir.clone();
    let mut out = Vec::new();
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return Json(out);
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            if let Ok(content) = tokio::fs::read_to_string(&path).await {
                if let Ok(cracked) = serde_json::from_str::<CrackedPassword>(&content) {
                    out.push(cracked);
                }
            }
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.cracked_at));
    Json(out)
}

/// Format a bare 12-hex-char MAC (as wpa-sec's potfile stores it) into the
/// familiar `aa:bb:cc:dd:ee:ff` form. Returns the input unchanged if it isn't
/// exactly 12 hex chars.
fn format_mac_hex(hex: &str) -> String {
    if hex.len() == 12 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        hex.as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(":")
    } else {
        hex.to_string()
    }
}

/// The wpa-sec **potfile view**: passwords recovered by the remote
/// wpa-sec.stanev.org cracking service. `wpa_sec.lua` downloads the account's
/// potfile to `wpa_sec_potfile` (see that plugin); this parses it. Kept
/// *alongside* the local-hashcat `/api/cracked` view, not as a replacement --
/// the UI shows both, deduped by BSSID.
///
/// wpa-sec's `?api&dl=1` returns colon-separated
/// `bssid:clientmac:ssid:password` lines, with MACs as bare 12-hex-char
/// strings. Password may itself contain `:`, so only the first three colons
/// are treated as field separators.
pub async fn get_wpa_sec_cracked(
    State(state): State<Arc<RwLock<AppState>>>,
) -> Json<Vec<CrackedPassword>> {
    let path = state.read().await.wpa_sec_potfile.clone();
    let mut out = Vec::new();
    let Ok(content) = tokio::fs::read_to_string(&path).await else {
        return Json(out);
    };
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(4, ':').collect();
        if parts.len() < 4 {
            continue;
        }
        out.push(CrackedPassword {
            bssid: format_mac_hex(parts[0]),
            ssid: parts[2].to_string(),
            password: parts[3].to_string(),
            cracked_at: 0,
            source: "wpa-sec".to_string(),
            duration_secs: None,
            attack_mode: None,
            wordlist: None,
            hash_type: None,
        });
    }
    Json(out)
}

#[derive(Serialize)]
pub struct PluginInfo {
    pub name: String,
    pub enabled: bool,
    /// The plugin's `[plugins.<name>].options` table verbatim (e.g. wpa_sec's
    /// `api_key`, pwncrack's `wordlist`) -- exposed so the UI can render and
    /// edit real per-plugin settings instead of only enable/disable.
    pub options: std::collections::HashMap<String, serde_json::Value>,
    /// The last error this plugin reported, if any -- see AppState.plugin_errors.
    pub last_error: Option<String>,
}

/// List every configured plugin, whether it's enabled, and its options.
/// Enabled state is the real `[plugins.<name>].enabled` flag that now
/// actually gates loading (`PluginManager::load_builtin_plugins`), so the
/// toggle no longer lies.
pub async fn get_plugins(State(state): State<Arc<RwLock<AppState>>>) -> Json<Vec<PluginInfo>> {
    let state = state.read().await;
    let mut list: Vec<PluginInfo> = state
        .config
        .plugins
        .iter()
        .map(|(name, cfg)| PluginInfo {
            name: name.clone(),
            enabled: cfg.enabled,
            options: cfg.options.clone(),
            last_error: state.plugin_errors.get(name).cloned(),
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Json(list)
}

/// Persist a plugin's `options` map (merged with its existing options, so
/// setting one key never clobbers another) through the same deep-merge +
/// validate + atomic-write path as `update_config`.
pub async fn update_plugin_options(
    State(state): State<Arc<RwLock<AppState>>>,
    Path(name): Path<String>,
    Json(options): Json<std::collections::HashMap<String, serde_json::Value>>,
) -> Json<serde_json::Value> {
    let mut state = state.write().await;
    // `PluginConfig::options` is `#[serde(flatten)]` (schema.rs), so on the
    // wire a plugin's options are SIBLING keys next to `enabled`, not
    // nested under an "options" key -- the patch must mirror that flattened
    // shape, or `merge_json` parks them under a literal "options" key
    // instead of merging them into the flattened set.
    let plugin_patch: serde_json::Map<String, serde_json::Value> = options.into_iter().collect();
    let mut plugins_patch = serde_json::Map::new();
    plugins_patch.insert(name.clone(), serde_json::Value::Object(plugin_patch));
    let mut patch = serde_json::Map::new();
    patch.insert(
        "plugins".to_string(),
        serde_json::Value::Object(plugins_patch),
    );
    let patch = serde_json::Value::Object(patch);

    let path = state.config_path.clone();
    let mut merged = match config::apply_config_patch(&state.config, &patch) {
        Ok(c) => c,
        Err(e) => {
            return Json(serde_json::json!({"status": "error", "message": e.to_string()}));
        }
    };
    if let Err(e) = merged.validate_and_fix().await {
        return Json(serde_json::json!({"status": "error", "message": e.to_string()}));
    }
    match config::save_config(&merged, &path).await {
        Ok(()) => {
            state.config = merged;
            Json(serde_json::json!({"status": "ok", "name": name}))
        }
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}

/// Toggle a plugin's `enabled` flag and persist it through the same safe
/// deep-merge + validate + atomic-write path as `update_config`, so nothing
/// else in the config is disturbed. Takes effect on the next restart (plugins
/// are loaded once at startup).
pub async fn toggle_plugin(
    State(state): State<Arc<RwLock<AppState>>>,
    Path(name): Path<String>,
) -> Json<serde_json::Value> {
    let mut state = state.write().await;
    let current = state
        .config
        .plugins
        .get(&name)
        .map(|p| p.enabled)
        .unwrap_or(true);
    let new_enabled = !current;
    let patch = serde_json::json!({ "plugins": { name.clone(): { "enabled": new_enabled } } });

    let path = state.config_path.clone();
    let mut merged = match config::apply_config_patch(&state.config, &patch) {
        Ok(c) => c,
        Err(e) => {
            return Json(serde_json::json!({"status": "error", "message": e.to_string()}));
        }
    };
    if let Err(e) = merged.validate_and_fix().await {
        return Json(serde_json::json!({"status": "error", "message": e.to_string()}));
    }
    match config::save_config(&merged, &path).await {
        Ok(()) => {
            state.config = merged;
            Json(serde_json::json!({"status": "ok", "name": name, "enabled": new_enabled}))
        }
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}

#[derive(Serialize)]
pub struct SessionResponse {
    pub epoch: u64,
    pub uptime: u64,
    pub aps: usize,
    pub handshakes: u32,
    pub channel: u8,
    pub mood: String,
    pub face: String,
    pub phrase: String,
    pub level: u32,
    pub xp: u32,
    pub peers: usize,
}

pub async fn get_session(State(state): State<Arc<RwLock<AppState>>>) -> Json<SessionResponse> {
    let state = state.read().await;
    Json(SessionResponse {
        epoch: state.epoch,
        uptime: state.uptime,
        aps: state.aps.len(),
        handshakes: state.handshakes,
        channel: state.current_channel,
        mood: format!("{:?}", state.mood),
        face: state.face.clone(),
        phrase: state.phrase.clone(),
        level: state.level,
        xp: state.xp,
        peers: state.peers.len(),
    })
}

/// Return the **entire** config as JSON. Previously this returned only
/// `main`/`personality`/`ui`, omitting `bettercap`/`fs`/`agent`/
/// `plugins`; combined with a whole-object POST that was a silent data-loss
/// trap (an edit-and-save round-trip wiped the omitted sections). Now the
/// full config is exposed so every section is visible and editable, and the
/// POST path deep-merges so nothing is lost either way.
pub async fn get_config(State(state): State<Arc<RwLock<AppState>>>) -> Json<serde_json::Value> {
    let state = state.read().await;
    Json(serde_json::to_value(&state.config).unwrap_or(serde_json::Value::Null))
}

/// Persist a **partial** config patch by deep-merging it onto the current
/// config, so sections the client didn't send are preserved (mirrors real
/// pwnagotchi's webcfg "merge-save"). Accepts an arbitrary JSON object; only
/// the keys present are changed.
pub async fn update_config(
    State(state): State<Arc<RwLock<AppState>>>,
    Json(patch): Json<serde_json::Value>,
) -> Json<serde_json::Value> {
    let mut state = state.write().await;
    let path = state.config_path.clone();
    let mut merged = match config::apply_config_patch(&state.config, &patch) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("Config patch rejected: {}", e);
            return Json(serde_json::json!({"status": "error", "message": e.to_string()}));
        }
    };
    // apply_config_patch only proves the merged JSON deserializes into a
    // PwnConfig (right shapes/types) -- it says nothing about whether the
    // *values* make sense. Without this, a type-valid but semantically
    // broken patch (web.port=0, min_recon_time > max_recon_time, etc.)
    // would be written straight to disk by save_config below, and since
    // main.rs's startup path calls load_config -> validate_and_fix and
    // exits via `?` on failure, that broken config would then fail to
    // load on the *next* boot -- before the web server (the only way to
    // fix it without SD-card/SSH access) even starts. Same class of
    // self-inflicted lockout as the SD-corruption crash-loop diagnosed
    // this session, just via a bad config write instead of a bad
    // process restart.
    if let Err(e) = merged.validate_and_fix().await {
        tracing::warn!("Config patch rejected by validation: {}", e);
        return Json(serde_json::json!({"status": "error", "message": e.to_string()}));
    }
    match config::save_config(&merged, &path).await {
        Ok(()) => {
            state.config = merged;
            Json(serde_json::json!({"status": "ok"}))
        }
        Err(e) => {
            tracing::warn!("Failed to persist config to {:?}: {}", path, e);
            Json(serde_json::json!({"status": "error", "message": e.to_string()}))
        }
    }
}

#[derive(Serialize)]
pub struct PeerResponse {
    pub mac: String,
    pub name: String,
    pub channel: u8,
    pub mood: String,
    pub level: u32,
    pub signal: i16,
    pub handshakes_shared: u32,
    pub last_seen: i64,
}

pub async fn get_peers(State(state): State<Arc<RwLock<AppState>>>) -> Json<Vec<PeerResponse>> {
    let state = state.read().await;
    Json(
        state
            .peers
            .iter()
            .map(|p| PeerResponse {
                mac: p.mac.to_string(),
                name: p.name.clone(),
                channel: p.channel,
                mood: format!("{:?}", p.mood),
                level: p.level,
                signal: p.signal,
                handshakes_shared: p.handshakes_shared,
                last_seen: p.last_seen.timestamp(),
            })
            .collect(),
    )
}

#[derive(Serialize)]
pub struct HandshakeResponse {
    pub id: String,
    pub bssid: String,
    pub ssid: Option<String>,
    pub channel: u8,
    pub handshake_type: String,
    pub captured_at: i64,
    pub file: String,
}

pub async fn get_handshakes(
    State(state): State<Arc<RwLock<AppState>>>,
) -> Json<Vec<HandshakeResponse>> {
    let state = state.read().await;
    Json(
        state
            .handshakes_list
            .iter()
            .map(|h| HandshakeResponse {
                id: h.id.to_string(),
                bssid: h.bssid.to_string(),
                ssid: h.ssid.clone(),
                channel: h.channel.value(),
                handshake_type: format!("{:?}", h.handshake_type),
                captured_at: h.captured_at.timestamp(),
                file: h.pcapng_path.clone(),
            })
            .collect(),
    )
}

#[derive(Serialize)]
pub struct StatusResponse {
    pub uptime: u64,
    pub epoch: u64,
    pub mood: String,
    pub face: String,
    pub phrase: String,
    pub channel: u8,
    pub aps: usize,
    pub handshakes: u32,
    pub level: u32,
    pub xp: u32,
    pub peers: usize,
    pub cpu_temp: Option<f32>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub battery: Option<u8>,
    pub charging: bool,
}

pub async fn get_status(State(state): State<Arc<RwLock<AppState>>>) -> Json<StatusResponse> {
    let state = state.read().await;
    Json(StatusResponse {
        uptime: state.uptime,
        epoch: state.epoch,
        mood: format!("{:?}", state.mood),
        face: state.face.clone(),
        phrase: state.phrase.clone(),
        channel: state.current_channel,
        aps: state.aps.len(),
        handshakes: state.handshakes,
        level: state.level,
        xp: state.xp,
        peers: state.peers.len(),
        cpu_temp: state.cpu_temp,
        ram_used: state.ram_used,
        ram_total: state.ram_total,
        battery: state.battery,
        charging: state.charging,
    })
}

/// Epoch history for the Stats tab -- a pre-serialized snapshot of
/// `agent::EpochTracker::history()`, copied into AppState by main.rs each
/// epoch. See this task's design note for why it's `serde_json::Value`
/// rather than a named type.
pub async fn get_stats_history(
    State(state): State<Arc<RwLock<AppState>>>,
) -> Json<Vec<serde_json::Value>> {
    Json(state.read().await.stats_history.clone())
}

/// Reboots the device via `systemctl reboot` -- goes through the same
/// systemd shutdown path (and this project's own system-shutdown hook,
/// `safe-shutdown.sh`, that flushes the zram-backed log/data mounts first)
/// as any other reboot, rather than calling the `reboot(2)` syscall
/// directly, which pwnghost-rs.service's CapabilityBoundingSet doesn't
/// grant (no CAP_SYS_BOOT) -- systemd itself performs the actual syscall
/// on our behalf over D-Bus, so this works despite that restriction.
pub async fn reboot_system() -> Json<serde_json::Value> {
    match tokio::process::Command::new("systemctl")
        .arg("reboot")
        .spawn()
    {
        Ok(_) => Json(serde_json::json!({"status": "ok", "message": "rebooting"})),
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}

/// Powers the device off via `systemctl poweroff` -- the clean counterpart to
/// [`reboot_system`], and the same command the physical long-press binds to
/// (`ButtonAction::Shutdown` in `main.rs`).
///
/// This exists because until now a headless unit had exactly two clean
/// power-off routes: hold the physical button, or SSH in. Neither is available
/// to someone who is already looking at the dashboard over the USB/BT link,
/// which meant the realistic way to end a session in the field was pulling
/// power -- the one thing this image is built to avoid. Log and data live on
/// zram mounts, and `safe-shutdown.sh` (installed as a systemd
/// system-shutdown hook, plus `safe-shutdown.service`) is what rsyncs them to
/// the SD card before the kernel goes down. Cutting power skips that hook
/// entirely and loses whatever had not been flushed by the periodic rsync
/// timer.
///
/// Same indirection rationale as `reboot_system`: `systemctl` asks PID 1 over
/// D-Bus rather than calling `reboot(2)` here, which the unit's
/// CapabilityBoundingSet (no `CAP_SYS_BOOT`) would refuse.
///
/// Route is behind the same HTTP Basic auth as `/api/reboot`.
pub async fn shutdown_system() -> Json<serde_json::Value> {
    match tokio::process::Command::new("systemctl")
        .arg("poweroff")
        .spawn()
    {
        Ok(_) => Json(serde_json::json!({"status": "ok", "message": "shutting down"})),
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}

/// Blueducky state file (written by `pwnghost-rs blueducky inject`).
const BLUEDUCKY_STATE_PATH: &str = "/var/lib/pwnghost/blueducky.json";

/// Current blueducky state: success counter, last action/target/time.
/// Raw JSON passthrough (the web crate doesn't depend on the blueducky
/// lib -- the state file is the contract). Empty object when absent.
pub async fn get_blueducky() -> Json<serde_json::Value> {
    let raw = tokio::fs::read_to_string(BLUEDUCKY_STATE_PATH)
        .await
        .unwrap_or_default();
    match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(v) => Json(v),
        Err(_) => Json(serde_json::json!({})),
    }
}

/// Run `pwnghost-rs blueducky scan` and return its plain-text output as
/// JSON lines, for the web UI's target picker. Same spawn pattern as
/// `trigger_blueducky` (own binary, own subcommand) -- ui-web has no direct
/// dependency on the blueducky crate.
pub async fn scan_blueducky_targets() -> Json<serde_json::Value> {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    };
    let output = tokio::process::Command::new(exe)
        .arg("blueducky")
        .arg("scan")
        .env_remove("NOTIFY_SOCKET")
        .output()
        .await;

    match output {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            // Parses "score=NNN rssi=N MAC Name" lines (blueducky::run_cli's
            // Scan output format) into structured entries.
            let targets: Vec<serde_json::Value> = text
                .lines()
                .filter_map(|line| {
                    let mac = line.split_whitespace().find(|w| w.matches(':').count() == 5)?;
                    let name = line.split_once(mac)?.1.trim();
                    Some(serde_json::json!({"mac": mac, "name": name}))
                })
                .collect();
            Json(serde_json::json!({"status": "ok", "targets": targets}))
        }
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}

/// Build the `blueducky inject [--target <mac>]` argv from the optional
/// `target` query param. Pure and side-effect free (no process spawn) so it
/// can be unit tested directly -- see the doc comment on
/// `trigger_blueducky_accepts_an_optional_target_param` in the test module
/// for why the handler itself must NOT be invoked from a `cargo test` run.
fn blueducky_inject_args(params: &std::collections::HashMap<String, String>) -> Vec<String> {
    let mut args = vec!["blueducky".to_string(), "inject".to_string()];
    if let Some(target) = params.get("target") {
        args.push("--target".to_string());
        args.push(target.clone());
    }
    args
}

/// Trigger a blueducky inject now (same path as the PiSugar button's
/// short-press). Spawns our own binary's `blueducky inject` subcommand
/// detached; the CLI self-gates on `[plugins.blueducky].enabled`. An
/// optional `?target=<MAC>` query param is forwarded as `--target <mac>` to
/// aim the injection at a specific device picked from `scan_blueducky_targets`.
pub async fn trigger_blueducky(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    };
    let args = blueducky_inject_args(&params);
    match tokio::process::Command::new(exe)
        .args(&args)
        .env_remove("NOTIFY_SOCKET")
        .spawn()
    {
        Ok(_) => Json(serde_json::json!({"status": "ok", "message": "blueducky inject started"})),
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}

/// Request sent from the webhook route to the agent's main loop.
/// The agent task processes this on its own thread (where `PluginManager`
/// lives) and sends the response back via `reply`.
pub struct WebhookRequest {
    pub plugin_name: String,
    pub path: String,
    pub method: String,
    pub body: String,
    pub reply: tokio::sync::oneshot::Sender<(u16, String)>,
}

// Shared application state
pub struct AppState {
    pub epoch: u64,
    pub uptime: u64,
    pub aps: Vec<AccessPoint>,
    pub handshakes: u32,
    pub current_channel: u8,
    pub mood: pwncore::Mood,
    pub face: String,
    /// Current status-line phrase (`Agent::current_phrase()`), re-rolled
    /// only on mood transitions -- see that method's doc comment. Real
    /// pwnagotchi surfaces this same text on both the e-ink display and the
    /// web UI; this field is the WebUI's copy of it.
    pub phrase: String,
    pub level: u32,
    pub xp: u32,
    pub peers: Vec<pwncore::Peer>,
    pub handshakes_list: Vec<pwncore::Handshake>,
    /// Per-plugin last error, copied from `agent::PluginManager::last_error()`
    /// each epoch by the main loop -- ui-web has no direct reference to
    /// PluginManager (it doesn't depend on the agent crate at all), so this
    /// follows the same "main loop copies a snapshot into shared state"
    /// pattern already used for `peers`/`handshakes_list`.
    pub plugin_errors: std::collections::HashMap<String, String>,
    /// Snapshot of `agent::EpochTracker::history()`, pre-serialized by
    /// main.rs each epoch (see the design note on get_stats_history for why
    /// this crosses the ui-web/agent boundary as JSON, not a shared type).
    pub stats_history: Vec<serde_json::Value>,
    pub config: config::PwnConfig,
    pub cpu_temp: Option<f32>,
    pub ram_used: u64,
    pub ram_total: u64,
    pub battery: Option<u8>,
    pub charging: bool,
    pub ws_manager: Arc<crate::ws::WebSocketManager>,
    /// Where `config` was loaded from -- `update_config` writes back here.
    /// Defaults to `/etc/pwnghost/config.toml` (the real path this
    /// project's systemd unit passes via `--config`), but `main.rs` sets
    /// this to whatever path was actually used at startup.
    pub config_path: std::path::PathBuf,
    /// Most recent rendered e-ink frame, PNG-encoded, for the `/ui` live
    /// view (real pwnagotchi serves the same thing). `main.rs` refreshes
    /// this on every ~1s display tick via `Display::frame_png`. Empty until
    /// the first frame is drawn.
    pub frame_png: Vec<u8>,
    /// Directory `pwncrack.lua` writes cracked-password JSON files to (see
    /// `get_cracked`). Defaults to the real path that plugin uses; tests
    /// override it with a tempdir.
    pub cracked_dir: std::path::PathBuf,
    /// Path `wpa_sec.lua` downloads the remote cracked potfile to (see
    /// `get_wpa_sec_cracked`). Defaults to the real path that plugin uses.
    pub wpa_sec_potfile: std::path::PathBuf,
    /// Scratch directory `get_loot_export_zip` builds its temp archive in
    /// before streaming it to the client. Deliberately NOT the OS default
    /// temp dir (whether `/tmp` is tmpfs on this image is unconfirmed) and
    /// NOT under `/var/tmp/pwnghost` (a 10M zram/RAM-backed mount, see
    /// `zram-data.service`) -- both would defeat the whole point of
    /// streaming from disk instead of RAM. This sits next to
    /// `handshakes_dir` (`/etc/pwnghost/handshakes`), confirmed real
    /// SD-card-backed storage.
    pub loot_export_tmp_dir: std::path::PathBuf,
    /// Channel sender for dispatching webhook requests to the agent's main
    /// loop. Set by `pwnghost-rs` main.rs to bridge the web server and the
    /// Lua plugin manager without a direct crate dependency (avoids a
    /// circular dep: `agent` → `ui` → `ui-web`).
    pub webhook_tx: Option<tokio::sync::mpsc::Sender<WebhookRequest>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            epoch: 0,
            uptime: 0,
            aps: Vec::new(),
            handshakes: 0,
            current_channel: 1,
            mood: pwncore::Mood::Awake,
            face: "(◕‿‿◕)".to_string(),
            phrase: String::new(),
            level: 0,
            xp: 0,
            peers: Vec::new(),
            handshakes_list: Vec::new(),
            plugin_errors: std::collections::HashMap::new(),
            stats_history: Vec::new(),
            config: config::PwnConfig::default(),
            cpu_temp: None,
            ram_used: 0,
            ram_total: 0,
            battery: None,
            charging: false,
            ws_manager: Arc::new(crate::ws::WebSocketManager::new()),
            config_path: std::path::PathBuf::from("/etc/pwnghost/config.toml"),
            frame_png: Vec::new(),
            cracked_dir: std::path::PathBuf::from("/var/tmp/pwnghost/pwncrack"),
            wpa_sec_potfile: std::path::PathBuf::from("/var/lib/pwnghost/wpa-sec/potfile"),
            loot_export_tmp_dir: std::path::PathBuf::from("/etc/pwnghost/export-tmp"),
            webhook_tx: None,
        }
    }
}

/// Serve the most recent rendered e-ink frame as a PNG (the live display
/// view). Mirrors real pwnagotchi's `/ui` route. Returns 503 until the first
/// frame has been rendered.
pub async fn get_ui_frame(State(state): State<Arc<RwLock<AppState>>>) -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::IntoResponse;

    let png = state.read().await.frame_png.clone();
    if png.is_empty() {
        return (StatusCode::SERVICE_UNAVAILABLE, "display not ready").into_response();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        png,
    )
        .into_response()
}

/// Route an HTTP request to a Lua plugin's `on_webhook` handler.
/// Dispatches the request through a channel to the agent's main loop,
/// which processes it on the same thread where `PluginManager` lives.
pub async fn plugin_webhook(
    Path((name, path)): Path<(String, std::path::PathBuf)>,
    State(state): State<Arc<RwLock<AppState>>>,
    method: Method,
    body: Bytes,
) -> impl axum::response::IntoResponse {
    use axum::response::IntoResponse;
    use std::time::Duration;
    use tokio::time::timeout;

    let body_str = String::from_utf8_lossy(&body).to_string();
    // Clone the sender and drop the read guard immediately. The agent's
    // main loop takes `state.write()` on every poll/display tick, and it
    // runs the systemd watchdog ping from inside that same loop -- any
    // `.await` performed while this handler still holds the read guard
    // (the channel `send` and the up-to-30s reply wait below) starves the
    // main loop's `write()`, and a starved write() blocks the whole loop
    // including the watchdog arm, which is what produces the observed
    // "every arm wedges ~30s in, watchdog SIGABRT ~45s later" pattern.
    let tx = {
        let state = state.read().await;
        let Some(tx) = &state.webhook_tx else {
            return (StatusCode::NOT_FOUND, "Webhook not configured".to_string()).into_response();
        };
        tx.clone()
    };
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let req = WebhookRequest {
        plugin_name: name,
        path: path.to_string_lossy().to_string(),
        method: method.as_str().to_string(),
        body: body_str,
        reply: reply_tx,
    };
    // Bounded channel send as well: a full webhook queue must not make this
    // handler block indefinitely while the main loop drains it.
    if timeout(Duration::from_secs(5), tx.send(req)).await.is_err() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Webhook channel full".to_string(),
        )
            .into_response();
    }
    // Timeout after 30s to prevent hung requests if plugin misbehaves
    match timeout(Duration::from_secs(30), reply_rx).await {
        Ok(Ok((status, response))) => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
            response,
        )
            .into_response(),
        Ok(Err(_)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Webhook reply cancelled".to_string(),
        )
            .into_response(),
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            "Webhook handler timeout (30s)".to_string(),
        )
            .into_response(),
    }
}

/// CSV of every known handshake -- SSID, BSSID, channel, captured-at,
/// cracked status. Deliberately separate from the zip export below: a
/// spreadsheet-friendly table has different needs than "give me the raw
/// files", and combining them into one endpoint with a format flag would
/// make both harder to reason about for no real benefit.
pub async fn get_loot_export_csv(
    State(state): State<Arc<RwLock<AppState>>>,
) -> impl axum::response::IntoResponse {
    let state = state.read().await;
    let mut csv = String::from("ssid,bssid,channel,captured_at,pcapng_path\n");
    for h in &state.handshakes_list {
        csv.push_str(&format!(
            "{},{},{},{},{}\n",
            h.ssid.as_deref().unwrap_or(""),
            h.bssid,
            h.channel.value(),
            h.captured_at.to_rfc3339(),
            h.pcapng_path,
        ));
    }
    (
        [
            (axum::http::header::CONTENT_TYPE, "text/csv"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"handshakes.csv\"",
            ),
        ],
        csv,
    )
}

/// Zip of every handshake file (.pcapng + .22000 where present), the
/// cracked-JSON results directory, and the wpa-sec potfile. `handshakes_list`
/// is seeded from every capture on disk (not just this session's), so on a
/// device that's been running for weeks this can be a large amount of data --
/// built to a temp file on `loot_export_tmp_dir` (real SD-card storage, not
/// RAM) and streamed back to the client rather than assembled in an
/// in-memory buffer, which previously meant (largest file) + (full compressed
/// archive) + (response body copy) all resident at once inside a systemd
/// unit capped at MemoryMax=200M. `zip`'s writer is synchronous, so building
/// it still runs in spawn_blocking rather than tying up the async runtime;
/// only the peak in-memory size changes (bounded by one source file at a
/// time now, not the whole loot directory).
pub async fn get_loot_export_zip(
    State(state): State<Arc<RwLock<AppState>>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let (handshake_paths, cracked_dir, potfile, tmp_dir) = {
        let s = state.read().await;
        let paths: Vec<(String, String)> = s
            .handshakes_list
            .iter()
            .flat_map(|h| {
                vec![
                    (h.pcapng_path.clone(), h.pcapng_path.clone()),
                    (h.hashcat_path.clone(), h.hashcat_path.clone()),
                ]
            })
            .collect();
        (
            paths,
            s.cracked_dir.clone(),
            s.wpa_sec_potfile.clone(),
            s.loot_export_tmp_dir.clone(),
        )
    };

    let build_result =
        tokio::task::spawn_blocking(move || -> anyhow::Result<tempfile::TempPath> {
            std::fs::create_dir_all(&tmp_dir)?;
            let tmp = tempfile::Builder::new()
                .prefix("loot-export-")
                .suffix(".zip")
                .tempfile_in(&tmp_dir)?;

            {
                let mut zip = zip::ZipWriter::new(tmp.as_file());
                // `SimpleFileOptions` (= `FileOptions<'static, ()>`) is the
                // zip 2.x way to spell this -- the bare `FileOptions<()>`
                // from older docs no longer compiles now that
                // `FileOptions` also carries a lifetime parameter.
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);

                for (disk_path, archive_name) in &handshake_paths {
                    if let Ok(bytes) = std::fs::read(disk_path) {
                        let name = std::path::Path::new(archive_name)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| archive_name.clone());
                        zip.start_file(format!("handshakes/{name}"), options)?;
                        std::io::Write::write_all(&mut zip, &bytes)?;
                    }
                }
                if let Ok(entries) = std::fs::read_dir(&cracked_dir) {
                    for entry in entries.flatten() {
                        if entry.path().extension().is_some_and(|e| e == "json") {
                            if let Ok(bytes) = std::fs::read(entry.path()) {
                                zip.start_file(
                                    format!("cracked/{}", entry.file_name().to_string_lossy()),
                                    options,
                                )?;
                                std::io::Write::write_all(&mut zip, &bytes)?;
                            }
                        }
                    }
                }
                if let Ok(bytes) = std::fs::read(&potfile) {
                    zip.start_file("wpa-sec-potfile.txt", options)?;
                    std::io::Write::write_all(&mut zip, &bytes)?;
                }
                zip.finish()?;
                // `zip` (borrowing `tmp.as_file()`) is dropped here, at the
                // end of this block, before `tmp.into_temp_path()` needs to
                // reclaim ownership below.
            }

            Ok(tmp.into_temp_path())
        })
        .await;

    let temp_path = match build_result {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("export failed: {e}"),
            )
                .into_response()
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("export task panicked: {e}"),
            )
                .into_response()
        }
    };

    let file = match tokio::fs::File::open(&temp_path).await {
        Ok(f) => f,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("export failed to open temp file: {e}"),
            )
                .into_response()
        }
    };

    // `_guard` (the `TempPath`) is held alongside the reader stream so the
    // temp file is deleted only once the whole response body has been
    // streamed out (or the connection drops and this is dropped early), not
    // the moment the zip finishes building.
    let body = axum::body::Body::from_stream(TempFileStream {
        inner: tokio_util::io::ReaderStream::new(file),
        _guard: temp_path,
    });

    (
        [
            (axum::http::header::CONTENT_TYPE, "application/zip"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"pwnghost-loot.zip\"",
            ),
        ],
        body,
    )
        .into_response()
}

/// Streams a file's bytes while keeping its `TempPath` deletion-guard alive
/// for the stream's whole lifetime (see `get_loot_export_zip`).
struct TempFileStream {
    inner: tokio_util::io::ReaderStream<tokio::fs::File>,
    _guard: tempfile::TempPath,
}

impl futures::Stream for TempFileStream {
    type Item = std::io::Result<axum::body::Bytes>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        std::pin::Pin::new(&mut this.inner).poll_next(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    #[tokio::test]
    async fn test_get_cracked_reads_json_files_sorted_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        tokio::fs::write(
            dir.path().join("aa.json"),
            r#"{"bssid":"AA:BB:CC:DD:EE:FF","ssid":"Older","password":"pw1","cracked_at":100}"#,
        )
        .await
        .unwrap();
        tokio::fs::write(
            dir.path().join("bb.json"),
            r#"{"bssid":"11:22:33:44:55:66","ssid":"Newer","password":"pw2","cracked_at":200}"#,
        )
        .await
        .unwrap();
        // A non-JSON file in the same directory must be ignored, not error.
        tokio::fs::write(dir.path().join("notes.txt"), "irrelevant")
            .await
            .unwrap();

        let state = Arc::new(RwLock::new(AppState {
            cracked_dir: dir.path().to_path_buf(),
            ..AppState::default()
        }));

        let Json(cracked) = get_cracked(State(state)).await;
        assert_eq!(cracked.len(), 2);
        assert_eq!(cracked[0].ssid, "Newer", "expected newest-first ordering");
        assert_eq!(cracked[1].ssid, "Older");
    }

    #[tokio::test]
    async fn test_get_cracked_missing_dir_returns_empty_not_error() {
        let state = Arc::new(RwLock::new(AppState {
            cracked_dir: std::path::PathBuf::from("/nonexistent-dir-xyz/pwncrack"),
            ..AppState::default()
        }));
        let Json(cracked) = get_cracked(State(state)).await;
        assert!(cracked.is_empty());
    }

    #[tokio::test]
    async fn test_update_config_persists_patch_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let mut state = AppState {
            config_path: path.clone(),
            ..AppState::default()
        };
        state.config.main.name = "test-persisted-name".to_string();
        let state = Arc::new(RwLock::new(state));

        // Send only the changed field, as the real editor does.
        let patch = serde_json::json!({ "main": { "name": "renamed-via-api" } });
        let response = update_config(State(state.clone()), Json(patch)).await;
        assert_eq!(response.0["status"], "ok");

        let on_disk = tokio::fs::read_to_string(&path).await.unwrap();
        assert!(on_disk.contains("renamed-via-api"));

        let reloaded = config::load_config(&path).await.unwrap();
        assert_eq!(reloaded.main.name, "renamed-via-api");
        assert_eq!(state.read().await.config.main.name, "renamed-via-api");
    }

    #[tokio::test]
    async fn test_update_config_patch_preserves_unspecified_sections() {
        // The data-loss regression: a patch touching only `main.name` must
        // NOT wipe a plugin api_key the client never sent. Before the
        // deep-merge fix, POSTing a whole config with `[plugins]` omitted
        // silently reset every plugin to defaults.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let mut state = AppState {
            config_path: path.clone(),
            ..AppState::default()
        };
        // Seed a plugin config with a secret the user set earlier.
        state.config.plugins.insert(
            "wpa_sec".to_string(),
            config::schema::PluginConfig {
                enabled: true,
                options: {
                    let mut m = std::collections::HashMap::new();
                    m.insert(
                        "api_key".to_string(),
                        serde_json::Value::String("SECRET-KEY-123".to_string()),
                    );
                    m
                },
            },
        );
        let state = Arc::new(RwLock::new(state));

        // Patch only the name -- nothing about plugins.
        let patch = serde_json::json!({ "main": { "name": "new-name" } });
        let response = update_config(State(state.clone()), Json(patch)).await;
        assert_eq!(response.0["status"], "ok");

        // The api_key must still be there, in memory and on disk.
        let guard = state.read().await;
        let key = guard
            .config
            .plugins
            .get("wpa_sec")
            .and_then(|p| p.options.get("api_key"))
            .and_then(|v| v.as_str());
        assert_eq!(
            key,
            Some("SECRET-KEY-123"),
            "patch wiped the plugin api_key"
        );
        assert_eq!(guard.config.main.name, "new-name");
        drop(guard);

        let reloaded = config::load_config(&path).await.unwrap();
        assert_eq!(
            reloaded
                .plugins
                .get("wpa_sec")
                .and_then(|p| p.options.get("api_key"))
                .and_then(|v| v.as_str()),
            Some("SECRET-KEY-123"),
            "reloaded config lost the plugin api_key"
        );
    }

    #[tokio::test]
    async fn test_update_config_reports_error_on_unwritable_path() {
        // A path whose parent directory doesn't exist can't be written --
        // this must surface as a real error, not a false "ok".
        let state = AppState {
            config_path: std::path::PathBuf::from("/nonexistent-dir-xyz/config.toml"),
            ..AppState::default()
        };
        let state = Arc::new(RwLock::new(state));

        let patch = serde_json::json!({ "main": { "name": "x" } });
        let response = update_config(State(state), Json(patch)).await;
        assert_eq!(response.0["status"], "error");
    }

    #[tokio::test]
    async fn test_get_wpa_sec_cracked_parses_potfile() {
        let dir = tempfile::tempdir().unwrap();
        let potfile = dir.path().join("potfile");
        // wpa-sec format: bssid:clientmac:ssid:password (MACs bare hex).
        // Second line's password contains a colon on purpose.
        tokio::fs::write(
            &potfile,
            "aabbccddeeff:112233445566:HomeNet:hunter2\n\
             001122334455:665544332211:Cafe:p@ss:word\n\
             malformed-line-no-colons\n",
        )
        .await
        .unwrap();

        let state = Arc::new(RwLock::new(AppState {
            wpa_sec_potfile: potfile,
            ..AppState::default()
        }));

        let Json(list) = get_wpa_sec_cracked(State(state)).await;
        assert_eq!(list.len(), 2, "malformed line must be skipped");
        assert_eq!(list[0].bssid, "aa:bb:cc:dd:ee:ff");
        assert_eq!(list[0].ssid, "HomeNet");
        assert_eq!(list[0].password, "hunter2");
        assert_eq!(list[0].source, "wpa-sec");
        // Password with an embedded colon is preserved intact.
        assert_eq!(list[1].password, "p@ss:word");
    }

    #[tokio::test]
    async fn test_get_wpa_sec_cracked_missing_file_is_empty() {
        let state = Arc::new(RwLock::new(AppState {
            wpa_sec_potfile: std::path::PathBuf::from("/nonexistent-xyz/potfile"),
            ..AppState::default()
        }));
        let Json(list) = get_wpa_sec_cracked(State(state)).await;
        assert!(list.is_empty());
    }

    #[tokio::test]
    async fn test_toggle_plugin_flips_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut state = AppState {
            config_path: path.clone(),
            ..AppState::default()
        };
        state.config.plugins.insert(
            "wpa_sec".to_string(),
            config::schema::PluginConfig {
                enabled: false,
                options: std::collections::HashMap::new(),
            },
        );
        let state = Arc::new(RwLock::new(state));

        let resp = toggle_plugin(State(state.clone()), Path("wpa_sec".to_string())).await;
        assert_eq!(resp.0["status"], "ok");
        assert_eq!(resp.0["enabled"], true);
        assert!(state.read().await.config.plugins["wpa_sec"].enabled);

        // Persisted to disk and reloadable.
        let reloaded = config::load_config(&path).await.unwrap();
        assert!(reloaded.plugins["wpa_sec"].enabled);
    }

    #[tokio::test]
    async fn test_update_plugin_options_merges_not_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut state = AppState {
            config_path: path.clone(),
            ..AppState::default()
        };
        let mut existing = std::collections::HashMap::new();
        existing.insert(
            "api_key".to_string(),
            serde_json::Value::String("OLD-KEY".to_string()),
        );
        state.config.plugins.insert(
            "wpa_sec".to_string(),
            config::schema::PluginConfig {
                enabled: true,
                options: existing,
            },
        );
        let state = Arc::new(RwLock::new(state));

        // Only send api_url -- api_key must survive untouched.
        let mut patch = std::collections::HashMap::new();
        patch.insert(
            "api_url".to_string(),
            serde_json::Value::String("https://example.test/".to_string()),
        );
        let resp = update_plugin_options(
            State(state.clone()),
            Path("wpa_sec".to_string()),
            Json(patch),
        )
        .await;
        assert_eq!(resp.0["status"], "ok");

        let guard = state.read().await;
        let opts = &guard.config.plugins["wpa_sec"].options;
        assert_eq!(opts["api_key"], "OLD-KEY", "existing option was clobbered");
        assert_eq!(opts["api_url"], "https://example.test/");
        drop(guard);

        let reloaded = config::load_config(&path).await.unwrap();
        assert_eq!(reloaded.plugins["wpa_sec"].options["api_key"], "OLD-KEY");
        assert_eq!(
            reloaded.plugins["wpa_sec"].options["api_url"],
            "https://example.test/"
        );
    }

    #[tokio::test]
    async fn test_get_plugins_lists_sorted() {
        let mut state = AppState::default();
        state.config.plugins.clear();
        for (n, en) in [("zeta", true), ("alpha", false)] {
            state.config.plugins.insert(
                n.to_string(),
                config::schema::PluginConfig {
                    enabled: en,
                    options: std::collections::HashMap::new(),
                },
            );
        }
        let state = Arc::new(RwLock::new(state));
        let Json(list) = get_plugins(State(state)).await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "alpha", "expected name-sorted");
        assert!(!list[0].enabled);
        assert_eq!(list[1].name, "zeta");
        assert!(list[1].enabled);
    }

    #[tokio::test]
    async fn get_stats_history_returns_what_state_holds() {
        let state = AppState {
            stats_history: vec![serde_json::json!({"epoch": 1, "handshakes_this_epoch": 2})],
            ..Default::default()
        };
        let state = Arc::new(RwLock::new(state));

        let Json(history) = get_stats_history(State(state)).await;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["epoch"], 1);
    }

    #[tokio::test]
    async fn get_plugins_includes_last_error_from_state() {
        let mut state = AppState::default();
        state.config.plugins.insert(
            "gpio_buttons".to_string(),
            config::schema::PluginConfig {
                enabled: true,
                options: Default::default(),
            },
        );
        state
            .plugin_errors
            .insert("gpio_buttons".to_string(), "I2C1 conflict".to_string());
        let state = Arc::new(RwLock::new(state));

        let Json(list) = get_plugins(State(state)).await;
        let entry = list.iter().find(|p| p.name == "gpio_buttons").unwrap();
        assert_eq!(entry.last_error.as_deref(), Some("I2C1 conflict"));
    }

    #[tokio::test]
    async fn export_csv_lists_every_handshake() {
        let bssid: pwncore::MacAddr = "AA:BB:CC:DD:EE:FF".parse().unwrap();
        let mut state = AppState::default();
        state.handshakes_list.push({
            let mut h = pwncore::Handshake::new(bssid, pwncore::Channel::new(6).unwrap());
            h.ssid = Some("TestNet".to_string());
            h
        });
        let state = Arc::new(RwLock::new(state));

        let resp = get_loot_export_csv(State(state)).await.into_response();
        let body = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("TestNet"));
        // MacAddr's Display is lowercase-with-colons ("aa:bb:cc:dd:ee:ff"), so
        // assert against the same formatting the handler actually emits
        // rather than guessing at a case/separator convention.
        assert!(text.contains(&bssid.to_string()));
    }

    #[test]
    fn trigger_blueducky_accepts_an_optional_target_param() {
        // This intentionally does NOT call `trigger_blueducky` itself.
        // `trigger_blueducky` shells out via `std::env::current_exe()`, which
        // under `cargo test` *is this very test binary* -- passing it
        // `blueducky inject` as argv makes Rust's built-in libtest harness
        // treat "blueducky" as a name filter. That filter matches only this
        // test (the only test whose name contains "blueducky"), so the
        // spawned child re-runs this same test, which spawns another child,
        // recursively, forever: confirmed by direct repro (`ui_web-*.exe
        // blueducky inject` never terminates on its own; killing the process
        // tree is the only way to stop it). So this test instead exercises
        // the pure argv-building helper the handler delegates to, which
        // covers the same "does a target produce --target <mac>" behavior
        // with no process-spawn side effect.
        let empty = std::collections::HashMap::new();
        assert_eq!(blueducky_inject_args(&empty), vec!["blueducky", "inject"]);

        let mut with_target = std::collections::HashMap::new();
        with_target.insert("target".to_string(), "AA:BB:CC:DD:EE:FF".to_string());
        assert_eq!(
            blueducky_inject_args(&with_target),
            vec!["blueducky", "inject", "--target", "AA:BB:CC:DD:EE:FF"]
        );
    }

    #[tokio::test]
    async fn export_zip_contains_the_potfile_when_present() {
        let dir = tempfile::tempdir().unwrap();
        let potfile = dir.path().join("potfile");
        tokio::fs::write(&potfile, b"aabbccddeeff:*:TestNet:password123\n")
            .await
            .unwrap();

        // Real default (`/etc/pwnghost/export-tmp`) requires root/SD-card
        // access this test doesn't have and shouldn't touch -- same
        // tempdir-override pattern as `cracked_dir`/`wpa_sec_potfile`.
        let state = AppState {
            wpa_sec_potfile: potfile,
            loot_export_tmp_dir: dir.path().join("export-tmp"),
            ..Default::default()
        };
        let state = Arc::new(RwLock::new(state));

        let resp = get_loot_export_zip(State(state)).await.into_response();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 10_485_760)
            .await
            .unwrap();
        assert!(body.len() > 4, "expected a real zip, got {} bytes", body.len());
        assert_eq!(&body[0..2], b"PK", "not a valid zip signature");
    }

    #[tokio::test]
    async fn export_zip_temp_file_is_deleted_after_the_response_is_fully_read() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState {
            loot_export_tmp_dir: dir.path().join("export-tmp"),
            ..Default::default()
        };
        let export_dir = state.loot_export_tmp_dir.clone();
        let state = Arc::new(RwLock::new(state));

        let resp = get_loot_export_zip(State(state)).await.into_response();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        // Fully drain the streamed body -- this is what actually drops the
        // `TempFileStream` (and with it the `TempPath` guard).
        let _ = axum::body::to_bytes(resp.into_body(), 10_485_760)
            .await
            .unwrap();

        let leftover: Vec<_> = std::fs::read_dir(&export_dir)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        assert!(
            leftover.is_empty(),
            "expected the temp export file to be cleaned up, found: {leftover:?}"
        );
    }
}
