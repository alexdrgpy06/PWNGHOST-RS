//! Configuration schema for PWNGHOST-RS

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Main configuration structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PwnConfig {
    #[serde(default)]
    pub main: MainConfig,

    #[serde(default)]
    pub personality: PersonalityConfig,

    #[serde(default)]
    pub ui: UiConfig,

    #[serde(default)]
    pub bettercap: BettercapConfig,

    #[serde(default)]
    pub fs: FsConfig,

    #[serde(default)]
    pub agent: AgentConfig,

    #[serde(default)]
    pub plugins: HashMap<String, PluginConfig>,

    #[serde(default)]
    pub buttons: ButtonsConfig,
}

impl Default for PwnConfig {
    fn default() -> Self {
        Self {
            main: MainConfig::default(),
            personality: PersonalityConfig::default(),
            ui: UiConfig::default(),
            bettercap: BettercapConfig::default(),
            fs: FsConfig::default(),
            agent: AgentConfig::default(),
            plugins: default_plugins(),
            buttons: ButtonsConfig::default(),
        }
    }
}

/// Physical button input (the PiSugar S battery module's button, or any
/// momentary active-low button on a spare GPIO).
///
/// This is a top-level section rather than a plugin because the Rust watcher
/// owns it now: a gesture has to reach the display and the agent in-process,
/// which the previous detached shell loop could never do.
///
/// # Hardware prerequisite with no software fallback
/// On a PiSugar S the button shares BCM GPIO3 with I2C1 SCL, and the board's
/// physical **auto power-on switch must be OFF**. With it ON, SCL is held low
/// while charging and the button will appear broken with no diagnosable
/// software cause. That is a switch on the board; nothing here can compensate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ButtonsConfig {
    /// Off by default: requires hardware most units do not have.
    #[serde(default)]
    pub enabled: bool,
    /// BCM pin. 3 is the PiSugar S button line.
    #[serde(default = "default_button_pin")]
    pub pin: u8,
    /// Hold at least this long to trigger shutdown.
    #[serde(default = "default_long_press_secs")]
    pub long_press_secs: u64,
    /// A second press within this many ms is a double tap.
    #[serde(default = "default_double_tap_ms")]
    pub double_tap_ms: u64,
    /// Hardware debounce window handed to rppal.
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

fn default_button_pin() -> u8 {
    3
}
fn default_long_press_secs() -> u64 {
    3
}
fn default_double_tap_ms() -> u64 {
    400
}
fn default_debounce_ms() -> u64 {
    30
}

impl Default for ButtonsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            pin: default_button_pin(),
            long_press_secs: default_long_press_secs(),
            double_tap_ms: default_double_tap_ms(),
            debounce_ms: default_debounce_ms(),
        }
    }
}

/// Runtime/loop tuning for the agent -- this is **our own** config section,
/// not related to the sibling `oxigotchi` Rust project (studied only as
/// prior-art reference, never integrated; see `REWORK_PLAN.md`). It was
/// previously misnamed `OxigotchiConfig`/`[oxigotchi]`, which read as
/// leftover config from a project this codebase doesn't use -- renamed for
/// clarity, no behavior change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Duration of one agent epoch, in seconds.
    #[serde(default = "default_epoch_duration")]
    pub epoch_duration: u64,
}

fn default_epoch_duration() -> u64 {
    15
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            epoch_duration: default_epoch_duration(),
        }
    }
}

impl PwnConfig {
    /// Validate and fix up configuration
    pub async fn validate_and_fix(&mut self) -> Result<()> {
        // Ensure required directories exist
        let dirs = vec![
            self.main.handshakes_dir(),
            self.main.log_dir(),
            self.main.backup_dir(),
            self.main.sessions_dir(),
        ];

        for dir in &dirs {
            if let Err(e) = tokio::fs::create_dir_all(dir).await {
                if e.kind() != std::io::ErrorKind::PermissionDenied {
                    return Err(e.into());
                }
            }
        }

        // Validate personality config
        self.personality.validate()?;

        // Validate UI config
        self.ui.validate()?;

        Ok(())
    }
}

fn default_plugins() -> HashMap<String, PluginConfig> {
    let mut plugins = HashMap::new();
    // Safe-by-default, no external accounts/credentials or optional
    // hardware required: on out of the box.
    for name in [
        "auto_tune",
        "auto_backup",
        "cache",
        "fix_services",
        "webcfg",
    ] {
        plugins.insert(
            name.to_string(),
            PluginConfig {
                enabled: true,
                options: HashMap::new(),
            },
        );
    }
    // Opt-in: either uploads to a third-party service and needs a
    // credential the user hasn't set yet (wpa_sec, wigle, ohcapi), or
    // depends on optional hardware/tooling not every install has
    // (bt_tether, gps, memtemp, pisugarx, ups_lite), or is
    // otherwise not something every user wants running
    // by default (logtail, session_stats). **Previously this
    // whole function set every plugin to `enabled: true` unconditionally,
    // silently shipping upload plugins active with no credential set and
    // every optional-hardware plugin polling for hardware that usually
    // isn't there -- this list is what `defaults.toml` already documented
    // as the intended defaults, which this function had drifted out of
    // sync with (that file itself is reference documentation only; it is
    // never parsed at runtime -- `PwnConfig::default()` here is the real
    // source of truth).**
    for name in [
        "auto_update",
        "bt_tether",
        "blueducky",
        "gps",
        "grid",
        "logtail",
        "memtemp",
        "ohcapi",
        "pisugarx",
        "session_stats",
        "ups_lite",
        "wigle",
        "wpa_sec",
    ] {
        plugins.insert(
            name.to_string(),
            PluginConfig {
                enabled: false,
                options: HashMap::new(),
            },
        );
    }
    // blueducky: opt-in (BLE HID keystroke injection, button/WebUI
    // triggered). Default payload opens YouTube (the rickroll).
    let mut blueducky_options = HashMap::new();
    blueducky_options.insert(
        "payload".to_string(),
        serde_json::Value::String(
            "GUI\nDELAY 500\nSTRING https://www.youtube.com/watch?v=dQw4w9WgXcQ\nENTER".to_string(),
        ),
    );
    blueducky_options.insert("scan_seconds".to_string(), serde_json::Value::from(8));
    blueducky_options.insert("cooldown_secs".to_string(), serde_json::Value::from(60));
    blueducky_options.insert("max_targets".to_string(), serde_json::Value::from(10));
    plugins.insert(
        "blueducky".to_string(),
        PluginConfig {
            enabled: false,
            options: blueducky_options,
        },
    );
    plugins
}

/// Main configuration section
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MainConfig {
    #[serde(default = "default_name")]
    pub name: String,

    #[serde(default = "default_lang")]
    pub lang: String,

    #[serde(default = "default_iface")]
    pub iface: String,

    #[serde(default = "default_mon_start_cmd")]
    pub mon_start_cmd: String,

    #[serde(default = "default_mon_stop_cmd")]
    pub mon_stop_cmd: String,

    #[serde(default = "default_max_blind_epochs")]
    pub mon_max_blind_epochs: u32,

    #[serde(default)]
    pub no_restart: bool,

    #[serde(default)]
    pub whitelist: Vec<String>,

    #[serde(default = "default_confd")]
    pub confd: String,

    #[serde(default)]
    pub custom_plugin_repos: Vec<String>,

    #[serde(default = "default_custom_plugins")]
    pub custom_plugins: String,

    #[serde(default)]
    pub plugins: HashMap<String, PluginConfig>,

    #[serde(default)]
    pub log: LogConfig,

    /// Manual mode: disables active attacks (deauth/associate) but keeps
    /// passive scanning and data sync via USB RNDIS/BT tethering.
    /// Can be toggled at runtime via Web UI.
    #[serde(default)]
    pub manual: bool,
}

fn default_name() -> String {
    "pwnghost".to_string()
}
fn default_lang() -> String {
    "en".to_string()
}
fn default_iface() -> String {
    // bettercap (Phase 1) needs the real nexmon monitor-mode interface,
    // brought up by `monstart` (mon_start_cmd) -- matches real pwnagotchi's
    // own default (`pwnagotchi/defaults.toml`: `iface = "wlan0mon"`).
    "wlan0mon".to_string()
}
fn default_mon_start_cmd() -> String {
    "/usr/bin/monstart".to_string()
}
fn default_mon_stop_cmd() -> String {
    "/usr/bin/monstop".to_string()
}
fn default_max_blind_epochs() -> u32 {
    // Real pwnagotchi's own default is 50 -- this schema's previous
    // default of 5 was 10x more trigger-happy, real restart-loop risk in
    // an ordinary dead wifi zone.
    50
}
fn default_confd() -> String {
    "/etc/pwnghost/conf.d/".to_string()
}
fn default_custom_plugins() -> String {
    "/usr/local/share/pwnghost/custom-plugins/".to_string()
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            name: default_name(),
            lang: default_lang(),
            iface: default_iface(),
            mon_start_cmd: default_mon_start_cmd(),
            mon_stop_cmd: default_mon_stop_cmd(),
            mon_max_blind_epochs: default_max_blind_epochs(),
            no_restart: false,
            whitelist: vec![],
            confd: default_confd(),
            custom_plugin_repos: vec![],
            custom_plugins: default_custom_plugins(),
            plugins: HashMap::new(),
            log: LogConfig::default(),
            manual: false,
        }
    }
}

impl MainConfig {
    pub fn handshakes_dir(&self) -> PathBuf {
        PathBuf::from("/etc/pwnghost/handshakes")
    }
    pub fn log_dir(&self) -> PathBuf {
        PathBuf::from("/etc/pwnghost/log")
    }
    pub fn backup_dir(&self) -> PathBuf {
        PathBuf::from("/etc/pwnghost/backups")
    }
    pub fn sessions_dir(&self) -> PathBuf {
        PathBuf::from("/etc/pwnghost/sessions")
    }
}

/// Plugin configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PluginConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    #[serde(flatten)]
    pub options: HashMap<String, serde_json::Value>,
}

fn default_true() -> bool {
    true
}

/// Logging configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogConfig {
    #[serde(default = "default_log_path")]
    pub path: String,

    #[serde(default = "default_log_debug_path")]
    pub path_debug: String,

    #[serde(default)]
    pub rotation: LogRotationConfig,
}

fn default_log_path() -> String {
    "/etc/pwnghost/log/pwnghost.log".to_string()
}
fn default_log_debug_path() -> String {
    "/etc/pwnghost/log/pwnghost-debug.log".to_string()
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            path: default_log_path(),
            path_debug: default_log_debug_path(),
            rotation: LogRotationConfig::default(),
        }
    }
}

/// Log rotation configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogRotationConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    #[serde(default = "default_log_size")]
    pub size: String,
}

fn default_log_size() -> String {
    "10M".to_string()
}

impl Default for LogRotationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            size: default_log_size(),
        }
    }
}

/// Personality configuration (matches pwnagotchi personality.toml)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonalityConfig {
    // Mood thresholds
    #[serde(default = "default_bored_epochs")]
    pub bored_num_epochs: u64,

    #[serde(default = "default_sad_epochs")]
    pub sad_num_epochs: u64,

    #[serde(default = "default_angry_epochs")]
    pub angry_num_epochs: u64,

    #[serde(default = "default_lonely_epochs")]
    pub lonely_num_epochs: u64,

    // Activity factors
    #[serde(default = "default_bond_factor")]
    pub bond_encounters_factor: f32,

    #[serde(default = "default_max_interactions")]
    pub max_interactions: u32,

    #[serde(default = "default_throttle")]
    pub throttle: u32,

    // Rewards
    #[serde(default = "default_reward_handshake")]
    pub reward_handshake: i32,

    #[serde(default = "default_reward_new_ap")]
    pub reward_new_ap: i32,

    #[serde(default = "default_reward_assoc")]
    pub reward_association: i32,

    #[serde(default = "default_penalty_missed")]
    pub penalty_missed: i32,

    #[serde(default = "default_penalty_reboot")]
    pub penalty_reboot: i32,

    // Behavior
    #[serde(default = "default_min_recon")]
    pub min_recon_time: u64,

    #[serde(default = "default_max_recon")]
    pub max_recon_time: u64,

    #[serde(default = "default_hop_recon")]
    pub hop_recon_time: u64,

    /// 2.4 GHz channels the agent is allowed to hop across. **Empty (the
    /// default) means "ask the adapter"** -- the supported, non-disabled
    /// channels are detected once at startup and used as-is.
    ///
    /// This exists because the hop set used to be hardcoded 1-13, and a real
    /// flashed card (`REGDOMAIN=US`, where 12/13 are not permitted) logged 195
    /// failed hops in one short run:
    /// `wifi error while hopping to channel 12: kernel reports: Channel is
    /// disabled`. Every one of those burned a full `hop_recon_time` on a
    /// channel the kernel would never allow, which is straightforwardly less
    /// pwning per minute. Upstream pwnagotchi never hardcodes a range -- it
    /// hops what the interface reports -- and this restores that behavior.
    ///
    /// Set explicitly only to *narrow* the set further; entries the adapter
    /// rejects are dropped either way, so this can't be used to transmit on a
    /// channel the regulatory domain forbids.
    #[serde(default)]
    pub channels: Vec<u8>,
    /// pwnagotchi's `max_misses_for_recon` (default 5): after this many epochs
    /// of seeing APs but failing to engage, the agent goes lonely (angry at 2x).
    #[serde(default = "default_max_misses")]
    pub max_misses_for_recon: u32,

    // Attack settings
    //
    // These three fields previously used a bare `#[serde(default)]`, which
    // calls the *field type's* `Default` (false/false/0) when a config
    // omits the key -- not this struct's own `Default` impl (true/true/34).
    // That mismatch is exactly what produced a real bug: the deployed
    // overlay config.toml had `deauth = false`/`associate = false` (caught
    // and fixed by hand), but the underlying landmine was still live for
    // any future config that omits these keys entirely. Explicit
    // `default = "fn"` closes it at the type level instead.
    #[serde(default = "default_deauth")]
    pub deauth: bool,

    #[serde(default = "default_associate")]
    pub associate: bool,

    #[serde(default = "default_min_rssi")]
    pub min_rssi: i16,

    /// Seconds bettercap keeps an access point in its session after the last
    /// time it was seen. Mirrors real pwnagotchi's `personality.ap_ttl`
    /// (`pwnagotchi/defaults.toml:155`), pushed into bettercap as
    /// `set wifi.ap.ttl` during the bootstrap (`pwnagotchi/agent.py:78`).
    ///
    /// This is not cosmetic bookkeeping: the agent picks targets straight out
    /// of bettercap's AP list, so bettercap's own (longer) default keeps
    /// already-departed APs selectable and the unit spends deauth/assoc budget
    /// on radios that are no longer in range.
    #[serde(default = "default_ap_ttl")]
    pub ap_ttl: u32,

    /// Seconds bettercap keeps a *client station* in its session after the
    /// last time it was seen. Real pwnagotchi's `personality.sta_ttl`
    /// (`pwnagotchi/defaults.toml:156`) -> `set wifi.sta.ttl`
    /// (`pwnagotchi/agent.py:79`). Longer than `ap_ttl` upstream because a
    /// client that goes quiet for a couple of minutes is still worth
    /// deauthing; an AP that vanished is not.
    #[serde(default = "default_sta_ttl")]
    pub sta_ttl: u32,

    // Display
    #[serde(default)]
    pub position_x: i32,

    #[serde(default = "default_personality_position_y")]
    pub position_y: i32,

    #[serde(default = "default_frame_padding")]
    pub frame_padding: bool,

    #[serde(default = "default_frame_padding_min")]
    pub frame_padding_min_bytes: usize,
}

// Mood thresholds match real pwnagotchi's defaults (see config/defaults.toml).
fn default_bored_epochs() -> u64 {
    15
}
fn default_sad_epochs() -> u64 {
    25
}
fn default_angry_epochs() -> u64 {
    200
}
fn default_lonely_epochs() -> u64 {
    150
}
fn default_bond_factor() -> f32 {
    20000.0
}
fn default_max_interactions() -> u32 {
    3
}
fn default_throttle() -> u32 {
    30
}
fn default_reward_handshake() -> i32 {
    100
}
fn default_reward_new_ap() -> i32 {
    10
}
fn default_reward_assoc() -> i32 {
    5
}
fn default_penalty_missed() -> i32 {
    -10
}
fn default_penalty_reboot() -> i32 {
    -50
}
fn default_min_recon() -> u64 {
    5
}
fn default_max_recon() -> u64 {
    30
}
fn default_max_misses() -> u32 {
    5
}
fn default_hop_recon() -> u64 {
    10
}
fn default_min_rssi() -> i16 {
    // Real pwnagotchi's own default is -200, effectively unfiltered --
    // -80 (this schema's previous default) silently drops distant/weak
    // real targets from the moment bettercap's `set wifi.rssi.min` is
    // issued.
    -200
}
fn default_ap_ttl() -> u32 {
    // `pwnagotchi/defaults.toml:155`
    120
}
fn default_sta_ttl() -> u32 {
    // `pwnagotchi/defaults.toml:156`
    300
}
fn default_deauth() -> bool {
    true
}
fn default_associate() -> bool {
    true
}
fn default_personality_position_y() -> i32 {
    34
}
fn default_frame_padding() -> bool {
    true
}
fn default_frame_padding_min() -> usize {
    650
}

impl Default for PersonalityConfig {
    fn default() -> Self {
        Self {
            bored_num_epochs: default_bored_epochs(),
            sad_num_epochs: default_sad_epochs(),
            angry_num_epochs: default_angry_epochs(),
            lonely_num_epochs: default_lonely_epochs(),
            bond_encounters_factor: default_bond_factor(),
            max_interactions: default_max_interactions(),
            throttle: default_throttle(),
            reward_handshake: default_reward_handshake(),
            reward_new_ap: default_reward_new_ap(),
            reward_association: default_reward_assoc(),
            penalty_missed: default_penalty_missed(),
            penalty_reboot: default_penalty_reboot(),
            min_recon_time: default_min_recon(),
            max_recon_time: default_max_recon(),
            hop_recon_time: default_hop_recon(),
            // Empty = detect from the adapter at startup (see field docs).
            channels: Vec::new(),
            max_misses_for_recon: default_max_misses(),
            // Real pwnagotchi's core behavior: actively deauth discovered
            // APs to force handshakes. When enabled, the agent issues
            // deauth/assoc against targeted APs via the bettercap backend.
            deauth: true,
            associate: true,
            min_rssi: default_min_rssi(),
            ap_ttl: default_ap_ttl(),
            sta_ttl: default_sta_ttl(),
            position_x: 0,
            position_y: 34,
            frame_padding: default_frame_padding(),
            frame_padding_min_bytes: default_frame_padding_min(),
        }
    }
}

impl PersonalityConfig {
    pub fn validate(&self) -> Result<()> {
        if self.min_recon_time > self.max_recon_time {
            anyhow::bail!("min_recon_time must be <= max_recon_time");
        }
        if self.hop_recon_time > self.max_recon_time {
            anyhow::bail!("hop_recon_time must be <= max_recon_time");
        }
        Ok(())
    }

    /// Calculate recon time based on epoch state
    pub fn calc_recon_time(&self, epoch: &pwncore::EpochState) -> u64 {
        let base = self.min_recon_time;
        let max = self.max_recon_time;
        let ap_bonus = (epoch.aps_found as u64 * 2).min(10);
        (base + ap_bonus).clamp(base, max)
    }

    /// Calculate hop time based on epoch state
    pub fn calc_hop_time(&self, epoch: &pwncore::EpochState) -> u64 {
        let base = self.hop_recon_time;
        if epoch.aps_found == 0 {
            return base / 2;
        }
        let elapsed = epoch.duration().as_secs();
        if elapsed >= base {
            return 0;
        }
        base - elapsed
    }
}

/// UI configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiConfig {
    #[serde(default)]
    pub web: WebUiConfig,

    #[serde(default)]
    pub display: DisplayUiConfig,

    #[serde(default)]
    pub faces: FacesConfig,
}

impl UiConfig {
    pub fn validate(&self) -> Result<()> {
        self.web.validate()?;
        self.display.validate()?;
        Ok(())
    }
}

/// Web UI configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebUiConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    #[serde(default = "default_web_address")]
    pub address: String,

    #[serde(default)]
    pub auth: bool,

    #[serde(default = "default_web_user")]
    pub username: String,

    #[serde(default = "default_web_pass")]
    pub password: String,

    #[serde(default)]
    pub origin: String,

    #[serde(default = "default_web_port")]
    pub port: u16,

    #[serde(default)]
    pub on_frame: String,

    #[serde(default)]
    pub theme: WebThemeConfig,
}

fn default_web_address() -> String {
    "0.0.0.0".to_string()
}
fn default_web_user() -> String {
    "changeme".to_string()
}
fn default_web_pass() -> String {
    "changeme".to_string()
}
fn default_web_port() -> u16 {
    8080
}

impl Default for WebUiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            address: default_web_address(),
            auth: false,
            username: default_web_user(),
            password: default_web_pass(),
            origin: String::new(),
            port: default_web_port(),
            on_frame: String::new(),
            theme: WebThemeConfig::default(),
        }
    }
}

impl WebUiConfig {
    pub fn validate(&self) -> Result<()> {
        if self.port == 0 {
            anyhow::bail!("Web UI port must be > 0");
        }
        Ok(())
    }
}

/// Web UI theme configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebThemeConfig {
    #[serde(default = "default_accent_r")]
    pub accent_r: u8,

    #[serde(default = "default_accent_g")]
    pub accent_g: u8,

    #[serde(default = "default_accent_b")]
    pub accent_b: u8,
}

fn default_accent_r() -> u8 {
    76
}
fn default_accent_g() -> u8 {
    175
}
fn default_accent_b() -> u8 {
    80
}

impl Default for WebThemeConfig {
    fn default() -> Self {
        Self {
            accent_r: default_accent_r(),
            accent_g: default_accent_g(),
            accent_b: default_accent_b(),
        }
    }
}

/// Display UI configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayUiConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    #[serde(default = "default_rotation")]
    pub rotation: u16,

    /// Panel selector. Upstream pwnagotchi spells this key `ui.display.type`
    /// (see `DisplayType::from_config_str` in `crates/ui/display/src/driver.rs`,
    /// which handles the *value* half of the same divergence); this schema
    /// calls it `display_type`. The `type` alias means a config copied
    /// verbatim from upstream still selects the panel it names instead of
    /// silently falling through to the `default_display_type` default.
    /// Serialization keeps emitting `display_type`, so existing configs and
    /// anything round-tripping through this struct are unaffected.
    #[serde(default = "default_display_type", alias = "type")]
    pub display_type: String,

    /// Invert the panel to a black background with white text/faces, matching
    /// pwnagotchi's own `ui.invert`. Default false (white background), same as
    /// pwnagotchi's default.
    #[serde(default)]
    pub invert: bool,
}

fn default_rotation() -> u16 {
    180
}
fn default_display_type() -> String {
    "waveshare_v4".to_string()
}

impl Default for DisplayUiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rotation: default_rotation(),
            display_type: default_display_type(),
            invert: false,
        }
    }
}

impl DisplayUiConfig {
    pub fn validate(&self) -> Result<()> {
        if self.rotation > 360 {
            anyhow::bail!("Display rotation must be <= 360");
        }
        Ok(())
    }
}

/// Faces configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FacesConfig {
    #[serde(default)]
    pub png: bool,

    #[serde(default)]
    pub position_x: i32,

    // A bare `#[serde(default)]` here would silently give 0 (the type's
    // zero-value) for any config that omits this key, not this struct's
    // actual intended default of 34 -- the same landmine class already
    // caught once in `PersonalityConfig`.
    #[serde(default = "default_faces_position_y")]
    pub position_y: i32,

    /// Directory holding per-mood face PNGs when `png = true` (pwnagotchi's
    /// custom-faces mod, e.g. the pwnachu / Pikachu theme). Files are named by
    /// upstream face key: `LOOK_R.png`, `COOL.png`, `SAD.png`, ... (see
    /// `pwncore::Mood::face_image_name`). Empty disables image faces even if
    /// `png = true`.
    #[serde(default)]
    pub image_dir: String,

    #[serde(skip)]
    pub face_paths: HashMap<String, String>,
}

impl Default for FacesConfig {
    fn default() -> Self {
        Self {
            // Real pwnagotchi's own default is `false` -- a previous
            // version of this struct had `true`, diverging from upstream
            // (the deployed overlay config.toml already correctly used
            // `false`, so only this in-crate default was the odd one out).
            png: false,
            position_x: 0,
            // Matches real pwnagotchi's `ui.faces.position_y` default
            // (pwnagotchi/ui/view.py: face position comes directly from
            // this config value, not the per-panel layout dict) --
            // confirmed against a real jayofelony v2.8.9 device's
            // /usr/local/lib/python3.9/dist-packages/pwnagotchi/ui/view.py.
            // Previously 16, which rendered the face noticeably higher
            // than the original.
            position_y: 34,
            image_dir: String::new(),
            face_paths: HashMap::new(),
        }
    }
}

fn default_faces_position_y() -> i32 {
    34
}

/// Bettercap configuration -- connection settings for the real bettercap
/// REST API this agent now drives directly (`crates/bettercap`). bettercap
/// runs as a separate process/systemd unit (same architecture as real
/// pwnagotchi: `pwnagotchi/bettercap.py`'s `Client` talks to bettercap over
/// this exact REST API), bound to loopback only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BettercapConfig {
    #[serde(default = "default_handshakes_path")]
    pub handshakes: String,

    #[serde(default = "default_silence")]
    pub silence: Vec<String>,

    /// bettercap's REST API host. Always loopback in this project's setup
    /// (`api.rest.address 127.0.0.1` in the bettercap systemd unit) -- never
    /// exposed to the network.
    #[serde(default = "default_bettercap_hostname")]
    pub hostname: String,

    #[serde(default = "default_bettercap_port")]
    pub port: u16,

    #[serde(default = "default_bettercap_username")]
    pub username: String,

    #[serde(default = "default_bettercap_password")]
    pub password: String,
}

fn default_bettercap_hostname() -> String {
    "127.0.0.1".to_string()
}
fn default_bettercap_port() -> u16 {
    8081
}
fn default_bettercap_username() -> String {
    "pwnghost".to_string()
}
fn default_bettercap_password() -> String {
    "pwnghost".to_string()
}

fn default_handshakes_path() -> String {
    "/etc/pwnghost/handshakes".to_string()
}
pub fn default_silence() -> Vec<String> {
    vec![
        "ble.device.new".to_string(),
        "ble.device.lost".to_string(),
        "ble.device.service.discovered".to_string(),
        "ble.device.characteristic.discovered".to_string(),
        "ble.device.disconnected".to_string(),
        "ble.device.connected".to_string(),
        "ble.connection.timeout".to_string(),
        "wifi.client.new".to_string(),
        "wifi.client.lost".to_string(),
        "wifi.client.probe".to_string(),
        "wifi.ap.new".to_string(),
        "wifi.ap.lost".to_string(),
        "mod.started".to_string(),
    ]
}

impl Default for BettercapConfig {
    fn default() -> Self {
        Self {
            handshakes: default_handshakes_path(),
            silence: default_silence(),
            hostname: default_bettercap_hostname(),
            port: default_bettercap_port(),
            username: default_bettercap_username(),
            password: default_bettercap_password(),
        }
    }
}

/// Filesystem configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    #[serde(default)]
    pub mounts: HashMap<String, FsMountConfig>,
}

impl Default for FsConfig {
    fn default() -> Self {
        let mut mounts = HashMap::new();
        mounts.insert(
            "log".to_string(),
            FsMountConfig {
                enabled: true,
                mount: "/etc/pwnghost/log/".to_string(),
                size: "50M".to_string(),
                sync: 60,
                zram: true,
                rsync: true,
            },
        );
        mounts.insert(
            "data".to_string(),
            FsMountConfig {
                enabled: true,
                mount: "/var/tmp/pwnghost".to_string(),
                size: "10M".to_string(),
                sync: 3600,
                zram: true,
                rsync: true,
            },
        );
        Self {
            enabled: true,
            mounts,
        }
    }
}

/// Filesystem mount configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsMountConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,

    pub mount: String,

    pub size: String,

    #[serde(default = "default_sync")]
    pub sync: u32,

    #[serde(default = "default_true")]
    pub zram: bool,

    #[serde(default = "default_true")]
    pub rsync: bool,
}

fn default_sync() -> u32 {
    60
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_personality_validate() {
        let mut p = PersonalityConfig::default();
        assert!(p.validate().is_ok());

        p.min_recon_time = 30;
        p.max_recon_time = 10;
        assert!(p.validate().is_err());
    }

    #[test]
    fn test_calc_recon_time() {
        let p = PersonalityConfig::default();
        let epoch = pwncore::EpochState {
            epoch: 1,
            channel: pwncore::Channel::new(1).unwrap(),
            mode: pwncore::AgentMode::Recon,
            aps_found: 5,
            handshakes_this_epoch: 0,
            deauths_sent: 0,
            assoc_attempts: 0,
            mood: pwncore::Mood::LookR,
            timestamp: chrono::Utc::now(),
            started_at: chrono::Utc::now(),
            ended_at: None,
        };

        let time = p.calc_recon_time(&epoch);
        assert!(time >= p.min_recon_time);
        assert!(time <= p.max_recon_time);
    }

    /// `ap_ttl`/`sta_ttl` exist so bettercap's own (longer) session TTLs stop
    /// keeping departed APs selectable. Values are upstream's
    /// (`pwnagotchi/defaults.toml:155-156`) -- pinned here because drifting
    /// from them silently changes how much deauth budget the unit wastes.
    #[test]
    fn test_ttl_defaults_match_upstream() {
        let p = PersonalityConfig::default();
        assert_eq!(p.ap_ttl, 120);
        assert_eq!(p.sta_ttl, 300);
    }

    /// A config predating these keys must still load, and must land on the
    /// upstream values rather than `u32::default()` (0), which would tell
    /// bettercap to expire every AP instantly.
    #[test]
    fn test_ttls_default_when_absent_from_toml() {
        let p: PersonalityConfig = toml::from_str("deauth = true").expect("must parse");
        assert_eq!(p.ap_ttl, 120);
        assert_eq!(p.sta_ttl, 300);
    }

    #[test]
    fn test_ttls_are_overridable_from_toml() {
        let p: PersonalityConfig =
            toml::from_str("ap_ttl = 60\nsta_ttl = 90").expect("must parse");
        assert_eq!(p.ap_ttl, 60);
        assert_eq!(p.sta_ttl, 90);
    }

    #[test]
    fn test_default_plugins() {
        let config = PwnConfig::default();
        assert!(config.plugins.contains_key("auto_tune"));
        assert!(config.plugins.contains_key("webcfg"));
        assert!(config.plugins["auto_tune"].enabled);
    }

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

    #[test]
    fn test_default_plugins_opt_in_ones_are_off() {
        // Regression: `default_plugins()` used to enable every plugin
        // unconditionally, silently shipping upload plugins (wpa_sec/
        // wigle/ohcapi) active with no credential set, and every
        // optional-hardware plugin polling for hardware most installs
        // don't have.
        let config = PwnConfig::default();
        for name in [
            "auto_update",
            "wpa_sec",
            "wigle",
            "ohcapi",
            "bt_tether",
            "blueducky",
            "gps",
            "grid",
            "pisugarx",
            "ups_lite",
        ] {
            assert!(
                !config.plugins[name].enabled,
                "{name} should default to disabled (opt-in)"
            );
        }
    }

    #[test]
    fn buttons_default_to_the_pisugar_s_button_line_but_stay_disabled() {
        let c = PwnConfig::default();
        // BCM GPIO3: the PiSugar S button pin, which is also I2C1 SCL.
        assert_eq!(c.buttons.pin, 3);
        assert_eq!(c.buttons.long_press_secs, 3);
        assert_eq!(c.buttons.double_tap_ms, 400);
        assert_eq!(c.buttons.debounce_ms, 30);
        // Off by default: requires physical hardware, and the board's
        // auto-power-on switch must be OFF or SCL is held low while charging.
        assert!(!c.buttons.enabled);
    }

    #[test]
    fn gpio_buttons_is_no_longer_a_plugin() {
        let c = PwnConfig::default();
        assert!(
            !c.plugins.contains_key("gpio_buttons"),
            "button handling moved into the Rust watcher; a stale plugin entry              would spawn the old detached shell loop alongside it"
        );
    }

    // --- ui.display.type / ui.display.display_type key parity -------------
    //
    // Upstream pwnagotchi's config.toml says `ui.display.type`; this schema
    // named the field `display_type`. Without the serde alias an upstream
    // config deserialized into the *default* panel with no error, so a user
    // who asked for a v3 panel silently got a v4 driver.

    #[test]
    fn upstream_display_type_key_deserializes_the_same_as_the_native_one() {
        let native: DisplayUiConfig =
            toml::from_str("display_type = \"waveshare_3\"").expect("native key must parse");
        let upstream: DisplayUiConfig =
            toml::from_str("type = \"waveshare_3\"").expect("upstream `type` key must parse");

        assert_eq!(native.display_type, "waveshare_3");
        assert_eq!(
            upstream.display_type, native.display_type,
            "upstream `ui.display.type` must land in the same field as `display_type`"
        );
    }

    #[test]
    fn existing_display_type_key_still_works_nested_under_ui() {
        // Full nesting, the way a real pwnghost.conf reaches this struct --
        // guards against anyone's current config breaking.
        let c: PwnConfig = toml::from_str(
            r#"
            [ui.display]
            display_type = "waveshare_v4"
            rotation = 90
            "#,
        )
        .expect("existing key must keep parsing");
        assert_eq!(c.ui.display.display_type, "waveshare_v4");
        assert_eq!(c.ui.display.rotation, 90);
    }

    #[test]
    fn upstream_display_type_key_works_nested_under_ui_too() {
        let c: PwnConfig = toml::from_str(
            r#"
            [ui.display]
            type = "waveshare_2"
            "#,
        )
        .expect("upstream key must parse through the full config tree");
        assert_eq!(c.ui.display.display_type, "waveshare_2");
    }

    #[test]
    fn omitting_the_display_type_key_entirely_still_defaults() {
        let d: DisplayUiConfig = toml::from_str("").expect("empty table must parse");
        assert_eq!(d.display_type, default_display_type());
    }
}
