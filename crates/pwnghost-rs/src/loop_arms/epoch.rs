//! The epoch arm: one agent tick, and everything that hangs off it.
//!
//! Paced by `agent.epoch_duration`. In order: tick the agent (which is what
//! produces the next action and the face), refresh the mesh/pwngrid peer view
//! and diff it for plugin hooks, run the `on_epoch` hook and apply any tuning
//! it requested, push live state to the web UI, execute the selected action
//! against bettercap, and finally run one step of the healer state machine.
//!
//! This was the largest of the three inline arms (363 lines) and the most
//! entangled -- it touches the agent, the plugins, bettercap, the web state,
//! the radio and the healer. It is split here into `run` plus one function per
//! phase, so the two pieces with real decisions in them (the peer diff and the
//! action dispatch) are addressable on their own.

use tracing::{debug, error, info, warn};

use crate::bettercap_ops;
use crate::loop_state::LoopState;
use crate::sysinfo;

/// A missing or stopped pwngrid degrades to "no peers" rather than an error
/// path, so this is safe on a build where the daemon isn't installed -- but it
/// still has to be bounded, because it sits in the watchdog's budget.
const PWNGRID_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Bound on the safe-mode radio switch.
///
/// The SAFE path is the single longest unbounded thing the main loop can call:
/// `radio::safe::connect_known_wifi` shells out to `nmcli device wifi connect`
/// and then `dhclient`, both with no internal deadline of their own. A router
/// that accepts the association but stalls the 4-way handshake, or a DHCP
/// server that never answers, parks this `select!` arm indefinitely -- past
/// `MAIN_LOOP_STALL_LIMIT_SECS` and therefore into a watchdog-forced reboot,
/// which is the *opposite* of what a heal is for. The timeout is generous (an
/// honest WPA2 association plus DHCP is single-digit seconds) but finite; the
/// healer will simply try again on a later tick.
///
/// NOTE: this bounds the *await*, it does not reap the children --
/// `crates/radio/src/safe.rs` still spawns `nmcli`/`dhclient`/`wpa_supplicant`
/// without `kill_on_drop(true)`, so an abandoned one lingers in the cgroup
/// until it exits on its own. That fix has to land in the radio crate.
const SAFE_MODE_SWITCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Which peers appeared and which disappeared since the previous epoch.
#[derive(Debug, Default, PartialEq)]
pub struct PeerDiff {
    /// `(mac, name, channel)` for peers not present last epoch.
    pub detected: Vec<(String, String, u8)>,
    /// `(mac, name)` for peers present last epoch and gone now.
    pub lost: Vec<(String, String)>,
}

/// Diff this epoch's peer list against the previous one.
///
/// Matching is by MAC only: a peer that renames itself between epochs is the
/// same peer, and firing `on_peer_lost` + `on_peer_detected` for a rename would
/// make every plugin that counts encounters (the bond/affection ones especially)
/// double-count it. `previous` is `(mac, name)` rather than the full `Peer`
/// because the name is all `on_peer_lost` needs and the rest is stale by then.
pub fn diff_peers(previous: &[(String, String)], peers: &[pwncore::Peer]) -> PeerDiff {
    let current: Vec<String> = peers.iter().map(|p| p.mac.to_string()).collect();
    PeerDiff {
        detected: peers
            .iter()
            .map(|p| (p.mac.to_string(), p.name.clone(), p.channel))
            .filter(|(mac, _, _)| !previous.iter().any(|(m, _)| m == mac))
            .collect(),
        lost: previous
            .iter()
            .filter(|(mac, _)| !current.contains(mac))
            .cloned()
            .collect(),
    }
}

/// The `(mac, name)` form the next epoch's diff compares against.
pub fn peer_keys(peers: &[pwncore::Peer]) -> Vec<(String, String)> {
    peers
        .iter()
        .map(|p| (p.mac.to_string(), p.name.clone()))
        .collect()
}

/// Fetch the current pwngrid peer list, bounded.
///
/// Peers come from pwngrid, the Go mesh daemon. `MeshManager` is a complete
/// mesh-IE codec that nothing ever feeds with real data (see `src/pwngrid.rs`),
/// so on its own it reports zero peers forever -- which is exactly what the
/// dashboard showed.
async fn fetch_peers(client: &std::sync::Arc<crate::pwngrid::PwngridClient>) -> Vec<pwncore::Peer> {
    let grid = client.clone();
    let fetched = tokio::time::timeout(
        PWNGRID_JOIN_TIMEOUT,
        tokio::task::spawn_blocking(move || grid.peers()),
    )
    .await;
    match fetched {
        Ok(Ok(Ok(p))) => p,
        Ok(Ok(Err(e))) => {
            debug!("pwngrid peer fetch failed: {}", e);
            Vec::new()
        }
        Ok(Err(e)) => {
            warn!("pwngrid peer task panicked: {}", e);
            Vec::new()
        }
        Err(_) => {
            warn!(
                "pwngrid peer fetch timed out after {:?}",
                PWNGRID_JOIN_TIMEOUT
            );
            Vec::new()
        }
    }
}

/// Execute the action the agent selected.
///
/// Phase 1: these drive bettercap for real
/// (`wifi.recon.channel`/`wifi.deauth`/`wifi.assoc`), replacing the AngryOxide
/// era where all three were no-ops (AngryOxide exposed no runtime control
/// channel at all). Commands run via `spawn_blocking` (ureq is a blocking
/// client) so a slow/unreachable bettercap can't stall the main loop. Plugin
/// hooks fire *after* the bettercap command so plugins see the side-effect as
/// having happened.
async fn dispatch_action(
    agent: &mut agent::Agent,
    bc: &bettercap::BettercapClient,
    web_state: &Option<std::sync::Arc<tokio::sync::RwLock<ui::web::api::AppState>>>,
    manual: bool,
    action: agent::AgentAction,
) {
    let old_channel = agent.current_channel();
    match action {
        agent::AgentAction::Hop(ch) => {
            info!("Hopping to channel {}", ch);
            agent.set_channel(ch);
            if let Err(e) = agent.plugins.on_channel_hop(old_channel, ch).await {
                warn!("Plugin on_channel_hop error: {}", e);
            }
            let bc = bc.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || {
                bc.run_command(&format!("wifi.recon.channel {ch}"))
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
            {
                warn!("bettercap wifi.recon.channel failed: {}", e);
            }
        }
        agent::AgentAction::Deauth(bssid) => {
            let bssid_for_hook = bssid.clone();
            let ssid = agent.ap_ssid(&bssid_for_hook).unwrap_or("").to_string();
            let target_name = if !ssid.is_empty() {
                ssid.clone()
            } else {
                bssid_for_hook.clone()
            };
            agent.set_phrase(format!("Deauthenticating {target_name}..."));
            if manual {
                info!("[MANUAL] Would deauth {}", bssid);
            } else {
                info!("Deauthing {}", bssid);
                let bc = bc.clone();
                if let Err(e) = tokio::task::spawn_blocking(move || {
                    bc.run_command(&format!("wifi.deauth {bssid}"))
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
                {
                    warn!("bettercap wifi.deauth failed: {}", e);
                }
            }
            // Surface the attack in the live feed. Deauth and associate are the
            // agent's main visible activity, and they only ever went to the log
            // -- so the dashboard's feed had almost nothing to show between
            // handshakes.
            if let Some(state_arc) = web_state {
                let ws = state_arc.read().await.ws_manager.clone();
                ws.broadcast_activity(
                    "info".to_string(),
                    format!("Deauthenticating {target_name}"),
                );
            }
            // Fire plugin hook so plugins are aware of the intent
            if let Err(e) = agent
                .plugins
                .on_deauthentication(&bssid_for_hook, &ssid, "")
                .await
            {
                warn!("Plugin on_deauthentication error: {}", e);
            }
        }
        agent::AgentAction::Associate(bssid) => {
            let bssid_for_hook = bssid.clone();
            let ssid = agent.ap_ssid(&bssid_for_hook).unwrap_or("").to_string();
            let target_name = if !ssid.is_empty() {
                ssid.clone()
            } else {
                bssid_for_hook.clone()
            };
            agent.set_phrase(format!("Associating to {target_name}..."));
            if manual {
                info!("[MANUAL] Would associate with {}", bssid);
            } else {
                info!("Associating with {}", bssid);
                let bc = bc.clone();
                if let Err(e) = tokio::task::spawn_blocking(move || {
                    bc.run_command(&format!("wifi.assoc {bssid}"))
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
                {
                    warn!("bettercap wifi.assoc failed: {}", e);
                }
            }
            // Same rationale as the deauth feed event above.
            if let Some(state_arc) = web_state {
                let ws = state_arc.read().await.ws_manager.clone();
                ws.broadcast_activity("info".to_string(), format!("Associating to {target_name}"));
            }
            // Fire plugin hook.
            if let Err(e) = agent.plugins.on_association(&bssid_for_hook, &ssid).await {
                warn!("Plugin on_association error: {}", e);
            }
        }
        agent::AgentAction::Sleep(secs) => {
            info!("Sleeping for {}s", secs);
            tokio::time::sleep(tokio::time::Duration::from_secs(secs)).await;
        }
        agent::AgentAction::Stay => {}
        agent::AgentAction::Wait => {}
    }
}

/// Run one step of the healer state machine.
async fn dispatch_healing(
    action: agent::HealingAction,
    bc: &bettercap::BettercapClient,
    bootstrap_cmd: &str,
    silence: &[String],
    iface: &str,
    radio: &mut radio::RadioManager,
) {
    match action {
        agent::HealingAction::RestartCapture => {
            // bettercap now runs as its own systemd unit rather than a child
            // process we spawn/restart ourselves (see the bettercap crate's doc
            // comment), so "restart" here means a soft REST-driven reset of the
            // wifi module -- toggle recon off/on and reapply the
            // handshake-capture settings -- rather than killing the bettercap
            // process.
            warn!("Healer: Soft-resetting bettercap's wifi module");
            let bc_reset = bc.clone();
            let cmd = bootstrap_cmd.to_string();
            let reset = tokio::task::spawn_blocking(move || {
                bettercap_ops::soft_reset_blocking(&bc_reset, &cmd)
            })
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            if let Err(e) = reset {
                error!("Failed to soft-reset bettercap: {}", e);
            } else {
                bettercap_ops::apply_silence(bc, silence).await;
            }
        }
        agent::HealingAction::RebuildInterface => {
            warn!("Healer: Executing SoftRecover interface rebuild");
            let iface = iface.to_string();
            let bc_rebuild = bc.clone();
            let cmd = bootstrap_cmd.to_string();
            let silence = silence.to_vec();
            tokio::spawn(async move {
                if let Err(e) = fw_patcher::recovery::rebuild_monitor_interface(&iface).await {
                    error!("SoftRecover interface rebuild failed: {}", e);
                } else {
                    info!("Interface rebuild complete; re-asserting bettercap bootstrap");
                    let bc_cmd = bc_rebuild.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        bettercap_ops::soft_reset_blocking(&bc_cmd, &cmd)
                    })
                    .await;
                    bettercap_ops::apply_silence(&bc_rebuild, &silence).await;
                }
            });
        }
        agent::HealingAction::EnterSafeMode => {
            error!("Healer: Entering safe mode");
            let safe_switch = radio.switch_to(
                radio::RadioMode::Safe,
                None,
                None,
                Some("fallback"),
                Some("fallback"),
            );
            match tokio::time::timeout(SAFE_MODE_SWITCH_TIMEOUT, safe_switch).await {
                Ok(Ok(_)) => info!("Healer: safe mode active"),
                Ok(Err(e)) => error!("Healer: safe mode switch failed: {}", e),
                Err(_) => error!(
                    "Healer: safe mode switch exceeded {:?} (stalled nmcli/dhclient?) -- \
                     abandoning so the main loop keeps feeding the watchdog",
                    SAFE_MODE_SWITCH_TIMEOUT
                ),
            }
        }
        agent::HealingAction::EnableUsbLifeline => {
            error!("Healer: Enabling USB lifeline");
        }
        agent::HealingAction::None => {}
    }
}

pub async fn run(state: &mut LoopState) {
    let LoopState {
        agent,
        config,
        bc,
        web_state,
        radio,
        mesh_manager,
        pwngrid_client,
        bootstrap_cmd,
        manual,
        latest_face,
        latest_peers,
        previous_peers,
        ..
    } = state;
    let config = &*config;
    let bc = &*bc;
    let web_state = &*web_state;
    let bootstrap_cmd = &*bootstrap_cmd;
    let manual = *manual;

    let previous_mood = agent.current_mood();

    // Tick agent
    let (face, action) = agent.tick();

    // Mesh: prune stale peers and feed whatever's left into the personality
    // engine (peers affect mood - see `Personality::compute_mood`).
    mesh_manager.cleanup_stale().await;
    let peers = fetch_peers(pwngrid_client).await;
    *latest_peers = peers.clone();
    agent.update_peers(peers.clone());

    // Peer diff for on_peer_detected / on_peer_lost
    let diff = diff_peers(previous_peers, &peers);
    for (mac, name, channel) in &diff.detected {
        agent.plugins.on_peer_detected(mac, name, *channel);
    }
    for (mac, name) in &diff.lost {
        agent.plugins.on_peer_lost(mac, name);
    }
    *previous_peers = peer_keys(&peers);

    // Run the on_epoch hook for every loaded Lua plugin, reporting the epoch
    // that just finished (real counts, from history) rather than
    // `epoch_tracker.current`, which `agent.tick()` already replaced with the
    // next epoch's freshly-zeroed state above -- see
    // `EpochTracker::last_completed`'s doc comment. Mirrors real pwnagotchi's
    // own `epoch - 1` adjustment in `Automata.next_epoch()` for the same
    // reason.
    let total_epochs = agent.total_epochs();
    let finished_epoch = agent
        .epoch_tracker
        .last_completed()
        .unwrap_or(&agent.epoch_tracker.current);
    if let Err(e) = agent
        .plugins
        .on_epoch(total_epochs.saturating_sub(1), finished_epoch)
        .await
    {
        warn!("Plugin on_epoch hook failed: {}", e);
    }

    if let Some(state_arc) = web_state {
        let errors: std::collections::HashMap<String, String> = agent
            .plugins
            .list_plugins()
            .into_iter()
            .filter_map(|name| agent.plugins.last_error(&name).map(|e| (name, e)))
            .collect();
        let history: Vec<serde_json::Value> = agent
            .epoch_tracker
            .history()
            .iter()
            .filter_map(|e| serde_json::to_value(e).ok())
            .collect();

        let mut guard = state_arc.write().await;
        guard.plugin_errors = errors;
        guard.stats_history = history;
    }

    // Auto-tune closed loop: any plugin that set
    // tune_hop_recon_time/tune_min_recon_time/tune_max_recon_time during
    // on_epoch gets its suggestion applied now, clamped by
    // Personality::apply_tuning. tune_requests() iterates a HashMap, so if
    // multiple plugins request conflicting values in the same epoch, which one
    // actually applies is arbitrary -- plugin authors should not rely on load
    // order for precedence (see PluginManager::tune_requests's doc comment).
    for (plugin_name, request) in agent.plugins.tune_requests() {
        debug!(
            "applying tune request from plugin '{}': {:?}",
            plugin_name, request
        );
        agent.personality.apply_tuning(
            request.hop_recon_time,
            request.min_recon_time,
            request.max_recon_time,
        );
    }

    // Real stats, shared by both the web dashboard below and (recomputed fresh
    // every second) the display-refresh tick.
    let stats = agent.personality.stats();
    let mood_str = format!("{:?}", agent.current_mood());
    let phrase = agent.current_phrase().to_string();
    let aps_count = agent.aps_count();
    let cpu_temp = sysinfo::read_cpu_temp();
    let (ram_used_mb, ram_total_mb) = sysinfo::read_ram_usage_mb();
    // Cache the face for the faster, decoupled display-refresh tick --
    // `agent.tick()` (which produced it) also advances epoch state, so it can't
    // be safely re-derived outside this slower interval the way the rest of the
    // drawn state can.
    *latest_face = face;

    // Push live state to the web UI so the dashboard isn't static.
    if let Some(state_arc) = web_state {
        let mood_changed = previous_mood != agent.current_mood();

        {
            let mut state = state_arc.write().await;
            state.epoch = agent.total_epochs();
            state.uptime = agent.start.elapsed().as_secs();
            state.current_channel = agent.current_channel();
            state.mood = agent.current_mood();
            state.face = face.to_string();
            state.phrase = phrase.clone();
            // The CUMULATIVE total, not `handshakes_this_epoch`. This used to
            // be the per-epoch counter, which resets every epoch (15s by
            // default) -- so the dashboard's handshake count read 0 almost all
            // the time and "went away on refresh" even though captures were
            // landing on disk. The per-epoch figure is still the right thing
            // for the e-ink PWND slot (that matches pwnagotchi's own display),
            // just not for a status API that a browser polls at arbitrary
            // moments.
            state.handshakes = stats.handshakes;
            state.level = stats.level;
            state.xp = stats.xp;
            state.peers = peers.clone();
            state.cpu_temp = cpu_temp;
            state.ram_used = ram_used_mb;
            state.ram_total = ram_total_mb;
        }

        let ws = state_arc.read().await.ws_manager.clone();
        ws.broadcast_session(
            agent.total_epochs(),
            agent.start.elapsed().as_secs(),
            aps_count,
            agent.epoch_tracker.current.handshakes_this_epoch,
            agent.current_channel(),
            mood_str.clone(),
            face.to_string(),
            phrase.clone(),
            stats.level,
            stats.xp,
            peers.len(),
        );

        if mood_changed {
            ws.broadcast_mood_change(mood_str, face.to_string(), phrase.clone());
        }
    }

    dispatch_action(agent, bc, web_state, manual, action).await;

    // Check healing
    let healing_action = agent.check_healing();
    dispatch_healing(
        healing_action,
        bc,
        bootstrap_cmd,
        &config.bettercap.silence,
        &config.main.iface,
        radio,
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use pwncore::{MacAddr, Peer};

    fn peer(mac: &str, name: &str, channel: u8) -> Peer {
        Peer::new(
            mac.parse::<MacAddr>().expect("test peer MAC"),
            name.to_string(),
            channel,
            -50,
        )
    }

    #[test]
    fn the_first_epoch_reports_every_peer_as_newly_detected() {
        let peers = vec![peer("aa:bb:cc:dd:ee:01", "alpha", 6)];
        let diff = diff_peers(&[], &peers);
        assert_eq!(
            diff.detected,
            vec![("aa:bb:cc:dd:ee:01".to_string(), "alpha".to_string(), 6)]
        );
        assert!(diff.lost.is_empty());
    }

    #[test]
    fn a_peer_that_stays_is_neither_detected_nor_lost() {
        let peers = vec![peer("aa:bb:cc:dd:ee:01", "alpha", 6)];
        let diff = diff_peers(&peer_keys(&peers), &peers);
        assert_eq!(diff, PeerDiff::default());
    }

    #[test]
    fn a_peer_that_disappears_is_reported_lost_with_its_last_known_name() {
        let previous = peer_keys(&[peer("aa:bb:cc:dd:ee:01", "alpha", 6)]);
        let diff = diff_peers(&previous, &[]);
        assert!(diff.detected.is_empty());
        assert_eq!(
            diff.lost,
            vec![("aa:bb:cc:dd:ee:01".to_string(), "alpha".to_string())]
        );
    }

    /// A rename is not a departure. Firing lost+detected for one would make
    /// every plugin that counts encounters double-count the same unit.
    #[test]
    fn a_renamed_peer_is_not_reported_lost_and_rediscovered() {
        let previous = peer_keys(&[peer("aa:bb:cc:dd:ee:01", "alpha", 6)]);
        let peers = vec![peer("aa:bb:cc:dd:ee:01", "alpha-renamed", 6)];
        let diff = diff_peers(&previous, &peers);
        assert_eq!(diff, PeerDiff::default());
    }

    /// Likewise a channel hop by a peer we already know is not a new peer.
    #[test]
    fn a_peer_that_changed_channel_is_still_the_same_peer() {
        let previous = peer_keys(&[peer("aa:bb:cc:dd:ee:01", "alpha", 6)]);
        let peers = vec![peer("aa:bb:cc:dd:ee:01", "alpha", 11)];
        assert_eq!(diff_peers(&previous, &peers), PeerDiff::default());
    }

    #[test]
    fn arrivals_and_departures_in_the_same_epoch_are_both_reported() {
        let previous = peer_keys(&[
            peer("aa:bb:cc:dd:ee:01", "alpha", 6),
            peer("aa:bb:cc:dd:ee:02", "beta", 1),
        ]);
        let peers = vec![
            peer("aa:bb:cc:dd:ee:02", "beta", 1),
            peer("aa:bb:cc:dd:ee:03", "gamma", 11),
        ];
        let diff = diff_peers(&previous, &peers);
        assert_eq!(
            diff.detected,
            vec![("aa:bb:cc:dd:ee:03".to_string(), "gamma".to_string(), 11)]
        );
        assert_eq!(
            diff.lost,
            vec![("aa:bb:cc:dd:ee:01".to_string(), "alpha".to_string())]
        );
    }

    /// The empty-to-empty case is the steady state for a unit that never sees a
    /// friend -- it must not manufacture hook calls out of nothing.
    #[test]
    fn no_peers_at_all_produces_no_hooks() {
        assert_eq!(diff_peers(&[], &[]), PeerDiff::default());
    }

    #[test]
    fn peer_keys_drops_everything_the_lost_hook_does_not_need() {
        let keys = peer_keys(&[peer("aa:bb:cc:dd:ee:01", "alpha", 6)]);
        assert_eq!(
            keys,
            vec![("aa:bb:cc:dd:ee:01".to_string(), "alpha".to_string())]
        );
    }
}
