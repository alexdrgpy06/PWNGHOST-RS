//! The bettercap poll arm: the agent's eyes, and the capture pipeline's pump.
//!
//! Runs every 3s, decoupled from the much slower epoch tick so a handshake gets
//! processed within a few seconds of bettercap writing it rather than up to a
//! full epoch later. Two responsibilities, in order:
//!
//! 1. Pull bettercap's live AP+client list into the agent, maintaining the
//!    reachability latches that drive both the healer and the
//!    re-assert-recon-on-reconnect self-heal.
//! 2. Drain the capture staging directory: validate, attribute, enqueue for
//!    upload, notify plugins and the web UI.
//!
//! Every blocking call here is bounded. This arm alone can legitimately spend
//! `BETTERCAP_JOIN_TIMEOUT` (20s) + a recon re-assert (another 20s) +
//! `CAPTURE_PROCESS_TIMEOUT` (30s) **sequentially**, which is precisely why the
//! systemd watchdog ping had to move out of the `select!` and into its own task
//! -- see `main.rs`'s `liveness` module docs.

use tracing::{debug, info, warn};

use crate::bettercap_ops::{self, BETTERCAP_JOIN_TIMEOUT};
use crate::loop_state::LoopState;
use pwnghost_rs::UPLOAD_QUEUE_DIR;

/// Bound on the capture pipeline. `process_new` runs `hcxpcapngtool` as a
/// subprocess with no timeout of its own
/// (`crates/agent/src/capture.rs::extract_handshake`), and a wedged subprocess
/// must not be able to starve this `select!` arm past the systemd watchdog
/// limit -- same bounding rationale as the bettercap join.
const CAPTURE_PROCESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The (plugin name, queue service name, artifact) upload targets for one
/// handshake, honouring the whitelist gate and each plugin's enabled flag.
///
/// Each service wants a **different** artifact, so they cannot share one
/// enqueue call:
///
/// * wpa-sec runs its own extraction server-side and wants the raw `.pcapng`.
/// * OnlineHashCrack takes hashcat 22000 lines directly, so it wants the
///   already-validated `.hc22000`. Queuing the pcap for it would upload a file
///   its API cannot parse.
///
/// wigle is deliberately absent: it uploads neither file. It builds a CSV row
/// from a *live gpsd fix taken at the moment of capture*, which no longer
/// exists by the time a queue drains, so it spools its own rows instead (see
/// `wigle.lua`).
///
/// Note the plugin is named `wpa_sec` (underscore) but its queue file is
/// `wpa-sec.tsv` (hyphen), matching the service's own name and the existing
/// `/var/lib/pwnghost/wpa-sec/` directory.
fn upload_targets<'a>(
    config: &config::PwnConfig,
    uploadable: bool,
    hs: &'a pwncore::Handshake,
) -> Vec<(&'static str, &'a str)> {
    if !uploadable {
        return Vec::new();
    }
    [
        ("wpa_sec", "wpa-sec", hs.pcapng_path.as_str()),
        ("ohcapi", "ohcapi", hs.hashcat_path.as_str()),
    ]
    .into_iter()
    .filter(|(plugin, _, _)| crate::loop_state::plugin_enabled(config, plugin))
    .map(|(_, service, artifact)| (service, artifact))
    .collect()
}

pub async fn run(state: &mut LoopState) {
    let LoopState {
        agent,
        config,
        bc,
        web_state,
        bootstrap_cmd,
        bettercap_reachable,
        bettercap_ever_reachable,
        ..
    } = state;
    let config = &*config;
    let bc = &*bc;
    let web_state = &*web_state;
    let bootstrap_cmd = &*bootstrap_cmd;

    // Real perception: pull bettercap's live AP+client list and feed it to the
    // agent. Previously `agent.aps` was only ever populated by tests
    // (AngryOxide exposed no such data over its CLI/stdout interface), so
    // targeting/mood/RL features always saw an empty world; this is the fix.
    let bc_for_session = bc.clone();
    // Bound the join: `wifi_session` runs in a blocking thread and ureq has its
    // own 10s connect/read timeout, but a socket wedged at the kernel level (or
    // a blocking-pool thread stuck behind a previous hang) can defeat that and
    // starve this `select!` arm past the 45s systemd watchdog limit. Cap the
    // whole join so a stuck bettercap can never take down the service.
    let join = tokio::task::spawn_blocking(move || bc_for_session.wifi_session());
    let polled = tokio::time::timeout(BETTERCAP_JOIN_TIMEOUT, join).await;
    let result = match polled {
        Ok(join_result) => join_result.map_err(anyhow::Error::from),
        Err(_) => Err(anyhow::anyhow!(
            "bettercap wifi_session join timed out after {:?}",
            BETTERCAP_JOIN_TIMEOUT
        )),
    };
    match result {
        Ok(Ok(session)) => {
            // Bettercap answered: healthy heartbeat. Feeds the Healer's
            // 6-layer state machine (`check_healing` in the epoch arm), which
            // was otherwise permanently inert -- `report_crash`/`report_alive`
            // were fully implemented but never called from any real failure
            // path, so the crash-window never had anything in it and `decide()`
            // could never escalate past `FwWatchdog`.
            agent.report_alive();
            *bettercap_ever_reachable = true;
            // Recon self-heal: if bettercap was unreachable and has just come
            // back (late start, or a `Restart=always` cycle after our initial
            // bootstrap window), re-run the bootstrap so recon is turned back
            // ON. Without this a post-bootstrap bettercap restart leaves recon
            // OFF for the rest of uptime and the device silently never sees an
            // AP again -- a prime "boots but never pwns" cause.
            if !*bettercap_reachable {
                info!("bettercap reachable again -- re-asserting recon bootstrap");
                let bc_boot = bc.clone();
                let cmd = bootstrap_cmd.clone();
                // Same bounding rationale as the poll above: a wedged socket
                // must not be able to starve this `select!` arm past the
                // systemd watchdog limit.
                let join = tokio::task::spawn_blocking(move || bc_boot.run_command(&cmd));
                let boot_result = tokio::time::timeout(BETTERCAP_JOIN_TIMEOUT, join).await;
                match boot_result {
                    Ok(join_result) => match join_result {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => warn!("recon re-assert failed: {}", e),
                        Err(je) => warn!("recon re-assert task panicked: {}", je),
                    },
                    Err(_) => warn!(
                        "recon re-assert join timed out after {:?}",
                        BETTERCAP_JOIN_TIMEOUT
                    ),
                }
                // A bettercap restart resets its event filters too, so the
                // silence list has to be re-applied with the rest of the
                // bootstrap -- otherwise one restart is enough to put the
                // log-spam back for the remainder of uptime.
                bettercap_ops::apply_silence(bc, &config.bettercap.silence).await;
            }
            *bettercap_reachable = true;
            let aps = session.to_pwncore();
            // Diagnostic bisect point (reboot-loop investigation): the wedge
            // signature observed in syslog is a bettercap GET 200 then total
            // silence until SIGABRT -- this log marks that the poll body
            // survived the GET and reached the state-write, distinguishing
            // "stuck in state write/broadcast/plugins" from "stuck in
            // process_new".
            debug!("bettercap poll ok: {} aps decoded", aps.len());
            if let Some(state_arc) = web_state {
                state_arc.write().await.aps = aps.clone();
            }
            let new_aps = agent.update_aps(aps);
            // Live activity feed: previously `WebSocketManager::
            // broadcast_activity` was fully implemented but never called from
            // anywhere, so the WebUI's "Live activity" panel stayed on its
            // static placeholder forever no matter how much real capture
            // activity happened.
            if let Some(state_arc) = web_state {
                let ws = state_arc.read().await.ws_manager.clone();
                for ap in &new_aps {
                    ws.broadcast_activity(
                        "info".to_string(),
                        format!(
                            "New AP detected: {} ({})",
                            ap.ssid.as_deref().unwrap_or("<hidden>"),
                            ap.bssid
                        ),
                    );
                }
            }

            let mut agent_ref = agent.build_agent_ref();
            agent_ref.name = config.main.name.clone();
            agent.plugins.on_wifi_update(&agent_ref);
        }
        Ok(Err(e)) => {
            warn!("bettercap wifi_session poll failed: {}", e);
            // Only a failure AFTER bettercap has answered at least once is
            // evidence of a real fault. Before first contact it just means
            // bettercap is still starting: it's a separate unit whose own
            // ExecStartPre (`monstart`) has to bring `wlan0mon` up first, and
            // on a Zero 2W that routinely outlasts our bootstrap window.
            // Counting those as crashes made the healer escalate roughly a
            // minute into EVERY boot, purely from startup ordering -- see
            // `HealingConfig::enable_interface_rebuild` for what that
            // escalation then did to the board.
            if *bettercap_ever_reachable {
                agent.report_crash();
            } else {
                debug!("bettercap has not answered yet; not counting as a crash");
            }
            // Mark unreachable so the next successful poll re-runs the
            // bootstrap and re-enables recon (see above).
            *bettercap_reachable = false;
        }
        Err(join_err) => {
            warn!("bettercap wifi_session task panicked: {}", join_err);
            if *bettercap_ever_reachable {
                agent.report_crash();
            }
            *bettercap_reachable = false;
        }
    }

    // A real per-AP handshake file may have appeared in the staging dir since
    // the last poll: run the capture pipeline (hcxpcapngtool validation +
    // move-to-final) and attribute the result to the real AP it extracts the
    // BSSID for. File-appearance stays the authoritative capture signal
    // (matches the honest, non-fabricated design this project already used for
    // AngryOxide -- we don't need bettercap's websocket event stream for this).
    let Some(cm) = agent.capture_manager.clone() else {
        return;
    };
    let process_result = tokio::time::timeout(CAPTURE_PROCESS_TIMEOUT, cm.process_new()).await;
    let handshakes = match process_result {
        Ok(Ok(handshakes)) => handshakes,
        Ok(Err(e)) => {
            warn!("Capture processing failed: {}", e);
            return;
        }
        Err(_elapsed) => {
            warn!(
                "Capture processing timed out after {:?} (wedged hcxpcapngtool?)",
                CAPTURE_PROCESS_TIMEOUT
            );
            return;
        }
    };

    for hs in handshakes {
        info!("Captured handshake: {} ({:?})", hs.bssid, hs.handshake_type);
        agent.mark_handshake_captured(hs.bssid);
        // Feeds the on-screen/web "PWND" per-epoch counter -- previously only
        // ever bumped from `Agent::handle_event`'s AngryOxide
        // `HandshakeFileWritten` branch, which nothing calls now that bettercap
        // replaces AngryOxide (see the capture-manager scan above), so it has
        // to happen here instead.
        agent.epoch_tracker.current.track_handshake();

        if let Some(state_arc) = web_state {
            let ws = state_arc.read().await.ws_manager.clone();
            ws.broadcast_activity(
                "priority".to_string(),
                format!(
                    "Captured handshake: {} ({})",
                    hs.ssid.as_deref().unwrap_or("<unknown>"),
                    hs.bssid
                ),
            );
        }

        // Enqueue for every upload service that is enabled, before the plugin
        // hook runs. The device is almost always offline at capture time, so
        // the upload itself cannot happen here -- but the *record* of what is
        // owed must be durable regardless of whether the plugin ran or the link
        // was up.
        //
        // Privacy gate, ahead of every service: a whitelisted network is one
        // the user asked us to leave alone, which has to mean "and don't ship
        // its handshake to a public cracking service" too. The handshake is
        // still kept locally and still counts for the epoch/panel -- only the
        // outbound queue is skipped.
        let uploadable = crate::handshake_is_uploadable(&config.main.whitelist, &hs);
        if !uploadable {
            info!(
                "handshake for {} ({}) is whitelisted -- kept locally, not queued for upload",
                hs.ssid.as_deref().unwrap_or("<unknown>"),
                hs.bssid
            );
        }
        let queue_dir = std::path::Path::new(UPLOAD_QUEUE_DIR);
        for (service, artifact) in upload_targets(config, uploadable, &hs) {
            if let Err(e) =
                pwncore::upload_queue::enqueue_for_services(queue_dir, &[service], artifact)
            {
                warn!("upload queue enqueue failed for {service}: {e}");
            }
        }

        if let Err(e) = agent
            .plugins
            .on_handshake(
                &hs.bssid.to_string(),
                hs.ssid.as_deref().unwrap_or(""),
                &hs.hashcat_path,
                &hs.pcapng_path,
            )
            .await
        {
            warn!("Plugin on_handshake hook failed: {}", e);
        }

        if let Some(state_arc) = web_state {
            let ws = state_arc.read().await.ws_manager.clone();
            ws.broadcast_handshake(
                hs.id.to_string(),
                hs.bssid.to_string(),
                hs.ssid.clone(),
                hs.channel.value(),
                format!("{:?}", hs.handshake_type),
            );
        }

        // Record it in the list `/api/handshakes` serves. That field was
        // declared on AppState and read by `get_handshakes`, but nothing in the
        // entire codebase ever assigned it -- so the endpoint returned `[]`
        // forever and the dashboard's handshake table was permanently empty no
        // matter how many captures landed. The WebSocket broadcast above only
        // reaches clients connected at that instant, which is why a page
        // refresh appeared to "lose" them.
        if let Some(state_arc) = web_state {
            state_arc.write().await.handshakes_list.push(hs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::schema::PluginConfig;
    use pwncore::{Channel, Handshake, MacAddr};

    fn config_with(plugins: &[(&str, bool)]) -> config::PwnConfig {
        let mut config = config::PwnConfig::default();
        config.plugins.clear();
        for (name, enabled) in plugins {
            config.plugins.insert(
                (*name).to_string(),
                PluginConfig {
                    enabled: *enabled,
                    ..Default::default()
                },
            );
        }
        config
    }

    fn handshake() -> Handshake {
        let mut hs = Handshake::new(
            "aa:bb:cc:dd:ee:ff".parse::<MacAddr>().expect("test BSSID"),
            Channel::new(6).expect("test channel"),
        );
        hs.pcapng_path = "/var/lib/pwnghost/handshakes/test.pcapng".into();
        hs.hashcat_path = "/var/lib/pwnghost/handshakes/test.hc22000".into();
        hs
    }

    #[test]
    fn a_whitelisted_handshake_is_queued_for_nothing() {
        let config = config_with(&[("wpa_sec", true), ("ohcapi", true)]);
        assert!(
            upload_targets(&config, false, &handshake()).is_empty(),
            "the whitelist gate must beat every enabled service, not just the first"
        );
    }

    #[test]
    fn no_enabled_upload_plugin_means_no_targets() {
        let config = config_with(&[("wpa_sec", false), ("ohcapi", false)]);
        assert!(upload_targets(&config, true, &handshake()).is_empty());
    }

    /// An unlisted plugin is disabled for this binary (see
    /// `loop_state::plugin_enabled`); a handshake must not leave the device
    /// because a plugin section was simply omitted from config.toml.
    #[test]
    fn an_unlisted_upload_plugin_does_not_queue() {
        let config = config_with(&[]);
        assert!(upload_targets(&config, true, &handshake()).is_empty());
    }

    /// The two services take *different* artifacts. Queuing the pcapng for
    /// OnlineHashCrack would upload a file its API cannot parse, and queuing
    /// the hc22000 for wpa-sec would deprive it of the raw capture it extracts
    /// from server-side.
    #[test]
    fn each_service_gets_its_own_artifact() {
        let hs = handshake();
        let config = config_with(&[("wpa_sec", true), ("ohcapi", true)]);
        let targets = upload_targets(&config, true, &hs);

        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0], ("wpa-sec", hs.pcapng_path.as_str()));
        assert_eq!(targets[1], ("ohcapi", hs.hashcat_path.as_str()));
    }

    /// The plugin is `wpa_sec` (underscore) but the queue file is `wpa-sec`
    /// (hyphen). Getting this wrong silently writes to a queue nothing drains,
    /// which is exactly the `wpa-sec-offline-capture-queue` failure mode.
    #[test]
    fn the_wpa_sec_queue_name_is_hyphenated_even_though_the_plugin_is_not() {
        let config = config_with(&[("wpa_sec", true)]);
        let hs = handshake();
        let targets = upload_targets(&config, true, &hs);
        assert_eq!(targets, vec![("wpa-sec", hs.pcapng_path.as_str())]);
    }

    #[test]
    fn one_enabled_service_does_not_drag_the_other_along() {
        let config = config_with(&[("wpa_sec", false), ("ohcapi", true)]);
        let hs = handshake();
        assert_eq!(
            upload_targets(&config, true, &hs),
            vec![("ohcapi", hs.hashcat_path.as_str())]
        );
    }
}
