//! Internet connectivity checking and trigger state.

use tracing::{debug, warn};

/// True if the internet is reachable, tested with a single ICMP echo.
///
/// The flag spelling here is Linux/iputils, and that distinction was the cause
/// of the production watchdog kills. This used to run
/// `ping -n 1 -w 2000 8.8.8.8`, which is **Windows** `ping` syntax (`-n` =
/// count, `-w` = milliseconds). On iputils `-n` takes no argument, so `1` was
/// parsed as the destination and `-w 2000` as a **2000 second** deadline: a
/// subprocess that sat there for over half an hour whenever the network was
/// down. It was awaited inline in the display arm of the main `select!` (every
/// 30 display ticks, so roughly every 30s), which stalled the entire loop --
/// radio, capture, healer, watchdog notify, everything -- until systemd's
/// `WatchdogSec=45` fired.
///
/// Confirmed on hardware rather than reasoned about: `/var/log/syslog` on the
/// flashed card shows `pwnghost-rs.service: Watchdog timeout (limit 45s)!`
/// immediately followed by SIGABRT to *both* pwnghost-rs and a still-running
/// `ping` child in the same cgroup. The ~30s restart cycle that produced is
/// also what the e-ink panel was "randomly" flashing about: every restart
/// re-runs the display init.
///
/// Linux spelling: `-c 1` one echo, `-W 2` seconds to wait for that reply,
/// `-w 3` hard overall deadline, `-n` numeric-only so a wedged DNS resolver
/// can't block on its own. Belt and braces on top of the correct flags, since
/// this call sits on the main loop's critical path: an outer tokio timeout, and
/// `kill_on_drop` so a `ping` that somehow outlives it is reaped instead of
/// lingering in the cgroup.
pub async fn check_internet() -> bool {
    const INTERNET_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
    let ping = tokio::process::Command::new("ping")
        .args(["-n", "-c", "1", "-W", "2", "-w", "3", "8.8.8.8"])
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(INTERNET_CHECK_TIMEOUT, ping).await {
        Ok(Ok(out)) => out.status.success(),
        Ok(Err(e)) => {
            debug!("internet check: could not run ping: {}", e);
            false
        }
        Err(_) => {
            warn!(
                "internet check: ping exceeded {:?} -- treating as offline",
                INTERNET_CHECK_TIMEOUT
            );
            false
        }
    }
}

/// Decides when to fire the `on_internet_available` plugin hook.
///
/// This was previously a bare rising-edge check (`online && !was_online`)
/// living inside the display branch of the main loop. Two consequences: a
/// headless unit never fired the hook at all, and a unit that booted online
/// and stayed online fired it exactly once per session -- so every handshake
/// captured after that moment was never drained. Plugins that drain a backlog
/// need the hook on a cadence, not on a transition.
#[derive(Debug, Default)]
pub struct InternetTrigger {
    last_fired: Option<u64>,
    was_online: bool,
}

/// How often the hook fires while connectivity persists.
const INTERNET_HOOK_CADENCE_SECS: u64 = 60;

impl InternetTrigger {
    pub fn new() -> Self {
        Self::default()
    }

    /// `now_secs` is monotonic seconds since process start.
    pub fn should_fire(&mut self, online: bool, now_secs: u64) -> bool {
        if !online {
            self.was_online = false;
            return false;
        }
        // Regaining connectivity fires immediately rather than waiting out the
        // remaining cadence -- the backlog has been accumulating while offline.
        let regained = !self.was_online;
        self.was_online = true;
        let due = match self.last_fired {
            None => true,
            Some(last) => regained || now_secs.saturating_sub(last) >= INTERNET_HOOK_CADENCE_SECS,
        };
        if due {
            self.last_fired = Some(now_secs);
        }
        due
    }
}

#[cfg(test)]
mod internet_trigger_tests {
    use super::*;

    #[test]
    fn hook_fires_on_first_online_check() {
        let mut state = InternetTrigger::new();
        assert!(state.should_fire(true, 0));
    }

    #[test]
    fn hook_keeps_firing_while_online_at_the_configured_cadence() {
        let mut state = InternetTrigger::new();
        assert!(state.should_fire(true, 0));
        assert!(!state.should_fire(true, 30), "too soon");
        // The case the old rising-edge gate never handled, and the reason
        // sustained connectivity drained nothing.
        assert!(state.should_fire(true, 60));
    }

    #[test]
    fn hook_never_fires_while_offline() {
        let mut state = InternetTrigger::new();
        assert!(!state.should_fire(false, 0));
        assert!(!state.should_fire(false, 10_000));
    }

    #[test]
    fn going_offline_then_online_fires_immediately_rather_than_waiting_out_the_cadence() {
        let mut state = InternetTrigger::new();
        assert!(state.should_fire(true, 0));
        assert!(!state.should_fire(false, 10));
        assert!(state.should_fire(true, 20));
    }
}
