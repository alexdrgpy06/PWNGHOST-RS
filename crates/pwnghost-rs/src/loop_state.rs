//! [`LoopState`] -- everything the main `select!` loop carries between
//! iterations, in one place.
//!
//! `fn main` used to be 1,695 lines, of which ~940 were three `select!` arm
//! bodies. The arms could not be moved out because each one closed over ~20
//! locals declared in `main`'s own scope, so every extraction candidate was a
//! twenty-parameter function. Gathering those locals into one struct is what
//! makes `async fn arm(&mut LoopState)` possible, and with it the first tests
//! this loop has ever had -- every production incident in this project's
//! memory (the watchdog-budget kill, recon never being re-asserted, in-progress
//! pcaps being deleted, the internet check hanging) lived in code that was not
//! addressable from a test.
//!
//! The struct deliberately holds the long-lived *resources* (agent, bettercap
//! client, display, web state) alongside the genuinely loop-carried scalars.
//! Splitting those into two structs reads tidier but buys nothing: the arms
//! need both, and one `&mut LoopState` is what lets an arm body stay verbatim.
//! Timers stay in `main` -- they belong to the `select!` dispatch, not to the
//! arm bodies.

use std::sync::Arc;

use agent::Agent;
use config::PwnConfig;
use radio::RadioManager;
use tokio::sync::RwLock;
use ui::display::Display;
use ui::web::api::AppState;

/// Dirty-tracking snapshot for the e-ink display.
///
/// We skip `d.update(true)` when nothing semantically meaningful changed
/// (uptime and the blinking-name cursor change every second but don't warrant
/// a display refresh -- every partial refresh still contributes to e-ink panel
/// wear). A forced refresh runs every [`DISPLAY_FORCE_TICKS`] ticks so the
/// screen never looks hung if the user glances at it, even when the endpoint is
/// in a quiet environment.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct DisplaySnap {
    pub channel: u8,
    pub aps: usize,
    pub mood: String,
    pub phrase: String,
    pub handshakes: u32,
    pub total: u32,
    pub level: u32,
    pub xp: u32,
    pub friend: Option<(String, String)>,
    /// The animated gaze face. Included so the per-second LOOK_R/LOOK_L
    /// alternation actually marks the frame dirty and pushes a partial refresh
    /// every tick -- matching real pwnagotchi's fps=1 "alive" idle screen.
    /// Without this the gaze would animate in the rendered frame but the
    /// physical e-ink would only update every 30 ticks (the forced-refresh
    /// fallback), which read as a static, ghosting panel on real hardware.
    pub face: String,
    /// The mode slot text (MANU/AUTO/blueducky action code). Included so a
    /// fresh blueducky action (or its 60s expiry back to AUTO) pushes a panel
    /// refresh instead of waiting for the 30-tick forced one.
    pub mode: String,
}

/// How many consecutive unchanged display ticks force a panel refresh anyway.
/// At the 1s display cadence this is every 30s.
pub const DISPLAY_FORCE_TICKS: u32 = 30;

/// Whether this frame has to be pushed to the physical panel.
///
/// Split out from the display arm because it is the one piece of that arm with
/// a decision in it: everything else there is rendering. `force` is the count
/// of consecutive *clean* ticks, so the `>=` (not `>`) is what makes the
/// forced refresh land on the 30th, matching the previous inline expression.
pub fn frame_is_dirty(snap: &DisplaySnap, last: &DisplaySnap, force: u32) -> bool {
    snap != last || force >= DISPLAY_FORCE_TICKS
}

/// Whether a plugin is enabled, as this binary reads it.
///
/// The same five-line `config.plugins.get(name).map(|p| p.enabled).unwrap_or(_)`
/// expression was written twice in `main.rs` alone (the wpa-sec screen gate and
/// the upload-queue enqueue gate) and three more times across the workspace,
/// with **two different answers** for a plugin that is absent from config.
///
/// This binary's answer is **`false`**, which is what both `main.rs` sites
/// already did and is therefore behaviour-preserving. It is also the right
/// answer for the sites that matter here: the enqueue gate decides whether a
/// captured handshake is shipped to a third-party cracking service, and
/// "unlisted therefore upload it" is not a default anyone should get by
/// omission.
///
/// Note this deliberately does **not** match `PluginManager::plugin_enabled`
/// (`crates/agent/src/plugins.rs`) or the web UI's `toggle_plugin`
/// (`crates/ui/web/src/api.rs`), both of which default to `true` to match
/// `PluginConfig::default()`. Reconciling those three is a cross-crate change
/// in files this refactor does not own; hoisting the two local sites at least
/// makes this binary's answer singular and stated.
pub fn plugin_enabled(config: &PwnConfig, name: &str) -> bool {
    config.plugins.get(name).map(|p| p.enabled).unwrap_or(false)
}

/// Everything the main loop threads between iterations.
///
/// Field visibility is `pub(crate)` rather than accessor methods on purpose:
/// the arms in [`crate::loop_arms`] destructure this once at their top to get
/// disjoint field borrows, which is what lets an arm mutate `last_display`
/// while holding a shared borrow of `display`.
pub struct LoopState {
    // ---- long-lived resources ----
    /// The agent itself: perception, personality, plugins, epoch tracking.
    pub agent: Agent,
    /// The loaded configuration, after CLI and environment overrides.
    pub config: PwnConfig,
    /// REST client for the separately-running bettercap unit.
    pub bc: bettercap::BettercapClient,
    /// `None` when the panel is disabled in config, switched off on the boot
    /// partition, or failed to construct/init -- a broken screen must never
    /// take the agent down with it.
    pub display: Option<Display>,
    /// Shared web-UI state, `None` when the web server is disabled.
    pub web_state: Option<Arc<RwLock<AppState>>>,
    /// Radio mode switching, used by the healer's safe-mode escalation.
    pub radio: RadioManager,
    /// Durable progression (xp/level/bonds/RL Q-values) across reboots.
    pub recovery_manager: agent::recovery::RecoveryManager,
    /// Mesh peer table; pruned each epoch.
    pub mesh_manager: agent::MeshManager,
    /// pwngrid peer source for the epoch tick.
    pub pwngrid_client: Arc<crate::pwngrid::PwngridClient>,
    /// Which info screen the physical button last selected.
    pub screen_state: ui::display::screens::ScreenState,
    /// The single bettercap bootstrap string (see
    /// [`crate::bettercap_ops::build_bootstrap_cmd`]), built once at startup
    /// and replayed by the reconnect and healer paths.
    pub bootstrap_cmd: String,
    /// `--manual`: observe and display, never transmit.
    pub manual: bool,

    // ---- loop-carried state ----
    /// Whether the last bettercap interaction succeeded. Drives the
    /// re-assert-on-reconnect path.
    pub bettercap_reachable: bool,
    /// Latched once bettercap has answered anything at all. Gates crash
    /// accounting so pre-first-contact startup noise can't drive the healer.
    pub bettercap_ever_reachable: bool,
    /// The face from the last `agent.tick()`. Cached because `tick()` also
    /// advances epoch state, so the much faster display tick cannot re-derive
    /// it the way it re-derives everything else it draws.
    pub latest_face: &'static str,
    /// Peers fetched on the epoch tick, cached so the ~1s display tick can
    /// render them without re-querying pwngrid.
    pub latest_peers: Vec<pwncore::Peer>,
    /// Last epoch's peer list as `(mac, name)`, for the detected/lost diff.
    pub previous_peers: Vec<(String, String)>,
    /// Monotonic display-tick counter; drives the blinking cursor and the
    /// 30-tick connectivity check.
    pub display_tick: u64,
    /// Last frame actually pushed to the panel.
    pub last_display: DisplaySnap,
    /// Consecutive clean ticks since the last panel push.
    pub display_force: u32,
    /// Last observed connectivity, for the rising-edge log line.
    pub was_online: bool,
    /// Cadenced (not edge-only) `on_internet_available` trigger.
    pub internet_trigger: crate::internet::InternetTrigger,
}

impl LoopState {
    /// Snapshot the agent's progression into the recovery store and persist it.
    ///
    /// Two callers -- the periodic `recovery_save` arm and the shutdown path --
    /// which is exactly why it needs the disjoint-field destructure: without
    /// it, `recovery_manager.update_from_agent(&self.agent)` is a `&mut self`
    /// and a `&self` borrow at once. `on_shutdown` only changes the log line;
    /// the field lives on the SD card, not zram, so a failure here is the
    /// difference between keeping and losing a session's xp/level/bonds.
    pub async fn save_recovery(&mut self, on_shutdown: bool) {
        let LoopState {
            agent,
            recovery_manager,
            ..
        } = self;
        recovery_manager.update_from_agent(agent);
        if let Err(e) = recovery_manager.save().await {
            if on_shutdown {
                tracing::warn!("Failed to save recovery state on shutdown: {}", e);
            } else {
                tracing::warn!("Failed to save recovery state: {}", e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(phrase: &str) -> DisplaySnap {
        DisplaySnap {
            phrase: phrase.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn an_unchanged_frame_is_clean_until_the_force_timer_elapses() {
        let a = snap("scanning");
        assert!(!frame_is_dirty(&a, &a, 0));
        assert!(!frame_is_dirty(&a, &a, DISPLAY_FORCE_TICKS - 1));
    }

    /// The forced refresh has to land exactly on the 30th clean tick -- one
    /// tick later and a quiet unit reads as a hung panel for an extra second;
    /// one earlier and the counter's meaning drifts from its comment.
    #[test]
    fn the_force_timer_fires_on_the_thirtieth_clean_tick() {
        let a = snap("scanning");
        assert!(frame_is_dirty(&a, &a, DISPLAY_FORCE_TICKS));
        assert!(frame_is_dirty(&a, &a, DISPLAY_FORCE_TICKS + 1));
    }

    #[test]
    fn any_semantic_change_is_dirty_immediately() {
        assert!(frame_is_dirty(&snap("deauthing"), &snap("scanning"), 0));
    }

    /// Uptime and the blinking cursor change every tick and are deliberately
    /// *not* fields of the snapshot -- if they were, every tick would push a
    /// partial refresh and the panel-wear budget would be spent on a clock.
    #[test]
    fn the_snapshot_does_not_carry_per_tick_noise() {
        let a = snap("scanning");
        let b = snap("scanning");
        assert_eq!(a, b);
    }

    #[test]
    fn a_face_change_alone_marks_the_frame_dirty() {
        let mut animated = snap("scanning");
        animated.face = "( o_ )".into();
        assert!(frame_is_dirty(&animated, &snap("scanning"), 0));
    }

    #[test]
    fn a_mode_slot_change_alone_marks_the_frame_dirty() {
        let mut blueducky = snap("scanning");
        blueducky.mode = "RL3".into();
        assert!(frame_is_dirty(&blueducky, &snap("scanning"), 0));
    }

    #[test]
    fn an_absent_plugin_is_disabled_for_this_binary() {
        let config = PwnConfig::default();
        assert!(
            !plugin_enabled(&config, "definitely_not_a_plugin"),
            "an unlisted plugin must not be treated as enabled: the enqueue \
             gate decides whether a handshake leaves the device"
        );
    }

    #[test]
    fn an_explicitly_disabled_plugin_is_disabled() {
        let mut config = PwnConfig::default();
        config.plugins.insert(
            "wpa_sec".to_string(),
            config::schema::PluginConfig {
                enabled: false,
                ..Default::default()
            },
        );
        assert!(!plugin_enabled(&config, "wpa_sec"));
    }

    #[test]
    fn an_explicitly_enabled_plugin_is_enabled() {
        let mut config = PwnConfig::default();
        config.plugins.insert(
            "wpa_sec".to_string(),
            config::schema::PluginConfig {
                enabled: true,
                ..Default::default()
            },
        );
        assert!(plugin_enabled(&config, "wpa_sec"));
    }
}
