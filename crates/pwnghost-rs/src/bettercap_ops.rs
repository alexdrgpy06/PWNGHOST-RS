//! The handful of bettercap commands the daemon issues from more than one
//! place, gathered so each has exactly one spelling.
//!
//! Three of these -- the bootstrap string, the `wifi.recon off` + re-bootstrap
//! soft reset, and the `events.ignore` silence sweep -- used to be written out
//! inline at every site that needed them (`main.rs` startup, the bettercap-poll
//! reconnect path, and both healer arms). They had already drifted apart once:
//! the healer's two copies were still setting only `wifi.handshakes.file` /
//! `wifi.rssi.min` after `wifi.ap.ttl` / `wifi.sta.ttl` were added to the
//! startup copy, so *healing* the radio silently reverted the TTL settings for
//! the rest of uptime. A single source of truth is the only shape in which that
//! class of bug cannot recur.

use std::path::Path;

use config::PwnConfig;
use tracing::{debug, warn};

/// How long any single blocking bettercap REST call is allowed to occupy a
/// `select!` arm. Shared by the poll/re-assert paths, the healer, and
/// [`apply_silence`]; see `main.rs`'s `liveness` module docs for why this
/// budget has to stay bounded.
pub const BETTERCAP_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The idempotent bettercap bootstrap: point handshake capture at `staging_dir`
/// with aggregation off, apply the RSSI floor and the AP/station TTLs, and --
/// critically -- turn recon ON.
///
/// `wifi.rssi.min` mirrors real pwnagotchi's own bettercap bootstrap
/// (`Agent._reset_wifi_settings`). `wifi.ap.ttl` / `wifi.sta.ttl` are issued for
/// the same reason upstream does (`pwnagotchi/agent.py:78-79`): the agent
/// selects targets out of bettercap's own session list, and bettercap's
/// built-in TTLs are longer than pwnagotchi's 120 s / 300 s. Left unset, APs
/// that already left the area stay selectable and the unit spends its
/// deauth/assoc budget on radios that cannot answer.
///
/// Idempotence is what makes it safe to re-issue: the poll arm re-asserts it on
/// every bettercap reconnect (bettercap is a separate `Restart=always` unit, so
/// a restart after our bootstrap window would otherwise leave recon OFF for the
/// rest of uptime -- a silent "boots but never pwns" failure), and both healer
/// arms replay it after a reset or an interface rebuild.
pub fn build_bootstrap_cmd(config: &PwnConfig, staging_dir: &Path) -> String {
    format!(
        "set wifi.ap.ttl {}; set wifi.sta.ttl {}; set wifi.handshakes.file {}; \
         set wifi.handshakes.aggregate false; set wifi.rssi.min {}; wifi.recon on",
        config.personality.ap_ttl,
        config.personality.sta_ttl,
        staging_dir.display(),
        config.personality.min_rssi
    )
}

/// Toggle recon off and replay the bootstrap, from a blocking context.
///
/// This is the healer's "soft reset": bettercap runs as its own systemd unit
/// rather than a child process we own (see the `bettercap` crate's doc
/// comment), so restarting capture means resetting its wifi module over REST,
/// not killing a process. Both `RestartCapture` and the post-`RebuildInterface`
/// re-assert run exactly this pair.
pub fn soft_reset_blocking(
    bc: &bettercap::BettercapClient,
    bootstrap_cmd: &str,
) -> anyhow::Result<()> {
    bc.run_command("wifi.recon off")?;
    bc.run_command(bootstrap_cmd)
}

/// Push `bettercap.silence` into bettercap as `events.ignore <tag>` filters.
///
/// This is real pwnagotchi's `Agent.setup_events()`
/// (`pwnagotchi/agent.py:66-72`), which had no counterpart here at all: the 13
/// tags in `[bettercap].silence` were parsed into the config and then read by
/// nothing, so bettercap kept emitting a session event for every client probe,
/// every new AP and every lost AP. On this board the log mount is a 50 MB zram
/// (`defaults.toml` `[fs.mounts.log]`), i.e. that spam competes for the same
/// RAM the capture pipeline stages handshakes in -- it is not cosmetic.
///
/// Each tag is issued as its **own** request rather than one semicolon-chained
/// command, for the same reason upstream wraps each one in its own
/// `try/except` with `verbose_errors=False`: bettercap answers a chained
/// command with a single status, so one rejected tag would take the whole
/// batch down with it. Failures are logged at debug and skipped; a *timeout*
/// aborts the remaining tags instead of paying the timeout 13 times over,
/// because event filtering is best-effort and the watchdog budget is not.
pub async fn apply_silence(bc: &bettercap::BettercapClient, tags: &[String]) {
    for tag in tags {
        let bc = bc.clone();
        let cmd = format!("events.ignore {tag}");
        let join = tokio::task::spawn_blocking(move || bc.run_command(&cmd));
        match tokio::time::timeout(BETTERCAP_JOIN_TIMEOUT, join).await {
            Ok(Ok(Ok(()))) => debug!("bettercap: silenced event tag {tag}"),
            Ok(Ok(Err(e))) => debug!("bettercap: events.ignore {tag} rejected: {e}"),
            Ok(Err(join_err)) => warn!("bettercap: events.ignore {tag} task failed: {join_err}"),
            Err(_) => {
                warn!(
                    "bettercap: events.ignore {tag} exceeded {:?} -- skipping remaining silence tags",
                    BETTERCAP_JOIN_TIMEOUT
                );
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The point of hoisting this string is that *every* consumer gets every
    /// setting. Assert each one is present rather than pinning the exact
    /// formatting, so re-ordering stays free but dropping a setting does not.
    #[test]
    fn bootstrap_cmd_carries_every_setting() {
        let mut config = PwnConfig::default();
        config.personality.ap_ttl = 120;
        config.personality.sta_ttl = 300;
        config.personality.min_rssi = -200;
        let cmd = build_bootstrap_cmd(&config, Path::new("/var/tmp/staging"));

        assert!(cmd.contains("set wifi.ap.ttl 120"), "{cmd}");
        assert!(cmd.contains("set wifi.sta.ttl 300"), "{cmd}");
        assert!(
            cmd.contains("set wifi.handshakes.file /var/tmp/staging"),
            "{cmd}"
        );
        assert!(cmd.contains("set wifi.handshakes.aggregate false"), "{cmd}");
        assert!(cmd.contains("set wifi.rssi.min -200"), "{cmd}");
    }

    /// Recon ON is the whole reason the healer and the reconnect path replay
    /// this command; a bootstrap that sets everything else and leaves recon off
    /// is the "boots but never pwns" failure with extra steps.
    #[test]
    fn bootstrap_cmd_turns_recon_on_last() {
        let cmd = build_bootstrap_cmd(&PwnConfig::default(), Path::new("/tmp/x"));
        assert!(cmd.trim_end().ends_with("wifi.recon on"), "{cmd}");
    }

    #[test]
    fn bootstrap_cmd_uses_the_configured_staging_dir() {
        let cmd = build_bootstrap_cmd(&PwnConfig::default(), Path::new("/var/tmp/pwnghost/bc"));
        assert!(
            cmd.contains("set wifi.handshakes.file /var/tmp/pwnghost/bc"),
            "{cmd}"
        );
    }

    /// Two calls with the same inputs must produce the same string -- the
    /// startup copy and the healer copy are only interchangeable if this holds.
    #[test]
    fn bootstrap_cmd_is_deterministic() {
        let config = PwnConfig::default();
        let dir = Path::new("/var/tmp/staging");
        assert_eq!(
            build_bootstrap_cmd(&config, dir),
            build_bootstrap_cmd(&config, dir)
        );
    }
}
