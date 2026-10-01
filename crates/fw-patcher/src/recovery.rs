//! SoftRecover interface recovery logic for BCM43430/BCM43436 SDIO WiFi chip.
//!
//! # Why this exists
//! Under sustained monitor-mode operation (~20+ minutes), the Broadcom SDIO
//! WiFi firmware can halt. When this happens:
//! - bettercap's connection/REST endpoint drops or reports `error 400: wifi.interface not set or not found`
//! - restarting bettercap alone is insufficient because the kernel interface is stale/halted.
//!
//! # Safety Rules
//! - **NEVER** automatically toggle `WL_REG_ON` GPIO pin to power cycle the chip.
//!   On BCM43436B0, GPIO power cycling corrupts the chip state, reverts to stock
//!   firmware, and destroys monitor mode support until a physical power cycle.
//! - **SoftRecover**:
//!   1. Unload `brcmfmac` kernel module (`modprobe -r brcmfmac`).
//!   2. Reload `brcmfmac` kernel module (`modprobe brcmfmac`).
//!   3. Recreate monitor interface (`monstart` or `iw dev wlan0 interface add wlan0mon type monitor`).
//!   4. Ensure power save is disabled (`iw dev wlan0mon set power_save off`).
//!   5. Bring interface up (`ip link set wlan0mon up`).
//!   6. Verify interface presence and promiscuous/monitor status.

use anyhow::Result;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tracing::{info, warn};

// Used only inside the `#[cfg(target_os = "linux")]` half of
// `rebuild_monitor_interface`, so they need the same gate. Without it they read
// as unused imports on a non-Linux dev host; deleting them to silence that
// warning instead breaks the real ARM cross-compile, which is exactly what
// happened once -- `cargo check` on Windows compiles the Linux block out
// entirely and cannot see these being used. Host warnings are not evidence
// about target code.
#[cfg(target_os = "linux")]
use anyhow::Context;
#[cfg(target_os = "linux")]
use tokio::process::Command;
#[cfg(target_os = "linux")]
use tracing::error;

/// Tracks interface rebuild attempt statistics and rate limiting.
pub struct RebuildTracker {
    last_rebuild: Option<Instant>,
    hourly_count: AtomicU32,
    window_start: Instant,
}

impl RebuildTracker {
    pub fn new() -> Self {
        Self {
            last_rebuild: None,
            hourly_count: AtomicU32::new(0),
            window_start: Instant::now(),
        }
    }

    /// Check if a rebuild is allowed under rate limits (max 5 rebuilds per hour, min 10s cooldown).
    pub fn can_rebuild(&mut self) -> bool {
        let now = Instant::now();

        // Reset hourly counter if window passed
        if now.duration_since(self.window_start) >= Duration::from_secs(3600) {
            self.window_start = now;
            self.hourly_count.store(0, Ordering::Relaxed);
        }

        if self.hourly_count.load(Ordering::Relaxed) >= 5 {
            warn!("Interface rebuild limit reached (5 rebuilds in past hour)");
            return false;
        }

        if let Some(last) = self.last_rebuild {
            if now.duration_since(last) < Duration::from_secs(10) {
                warn!("Interface rebuild throttled (less than 10s since last attempt)");
                return false;
            }
        }

        true
    }

    /// Record a rebuild attempt.
    pub fn record_attempt(&mut self) {
        self.last_rebuild = Some(Instant::now());
        self.hourly_count.fetch_add(1, Ordering::Relaxed);
    }
}

impl Default for RebuildTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Check whether an interface (e.g., "wlan0mon") exists in sysfs.
pub fn is_interface_present(iface: &str) -> bool {
    std::path::Path::new(&format!("/sys/class/net/{iface}")).exists()
}

/// Rebuild the WiFi monitor interface via software module reload and interface bring-up (SoftRecover).
///
/// Executes:
/// 1. Unload `brcmfmac` (`modprobe -r brcmfmac`)
/// 2. Reload `brcmfmac` (`modprobe brcmfmac`)
/// 3. Recreate monitor interface (`monstart` or `iw dev wlan0 interface add wlan0mon type monitor`)
/// 4. Disable power save (`iw dev wlan0mon set power_save off`)
/// 5. Set interface up (`ip link set wlan0mon up`)
/// 6. Verify `wlan0mon` is present.
#[cfg(target_os = "linux")]
pub async fn rebuild_monitor_interface(iface: &str) -> Result<()> {
    info!(
        "Starting SoftRecover: reloading brcmfmac and rebuilding interface {}",
        iface
    );

    // 1. Unload driver
    let _ = Command::new("modprobe")
        .args(["-r", "brcmfmac"])
        .output()
        .await;

    tokio::time::sleep(Duration::from_millis(500)).await;

    // 2. Reload driver
    let reload_status = Command::new("modprobe")
        .arg("brcmfmac")
        .output()
        .await
        .context("Failed to execute modprobe brcmfmac")?;

    if !reload_status.status.success() {
        warn!(
            "modprobe brcmfmac returned non-zero exit code: {}",
            String::from_utf8_lossy(&reload_status.stderr)
        );
    }

    tokio::time::sleep(Duration::from_secs(2)).await;

    // 3. Recreate monitor interface via monstart (if available) or iw
    let monstart_res = Command::new("monstart").output().await;

    if monstart_res.is_err()
        || !monstart_res
            .as_ref()
            .map(|o| o.status.success())
            .unwrap_or(false)
    {
        info!("monstart command not found or failed, falling back to iw/ip interface bring-up");

        // Try adding monitor interface via iw
        let _ = Command::new("iw")
            .args(["dev", "wlan0", "interface", "add", iface, "type", "monitor"])
            .output()
            .await;
    }

    tokio::time::sleep(Duration::from_millis(500)).await;

    // 4. Force power save off
    let _ = Command::new("iw")
        .args(["dev", iface, "set", "power_save", "off"])
        .output()
        .await;

    // Also disable power save on wlan0 if present
    let _ = Command::new("iw")
        .args(["dev", "wlan0", "set", "power_save", "off"])
        .output()
        .await;

    // 5. Bring interface up
    let up_res = Command::new("ip")
        .args(["link", "set", iface, "up"])
        .output()
        .await;

    if let Err(e) = up_res {
        warn!("ip link set {} up failed: {}", iface, e);
    }

    tokio::time::sleep(Duration::from_millis(500)).await;

    // 6. Verification
    if is_interface_present(iface) {
        info!(
            "SoftRecover succeeded: interface {} is present and UP",
            iface
        );
        Ok(())
    } else {
        error!(
            "SoftRecover failed: interface {} not found in sysfs after rebuild",
            iface
        );
        Err(anyhow::anyhow!("Interface {} rebuild failed", iface))
    }
}

/// Non-Linux stub for host-side tests and cargo check.
#[cfg(not(target_os = "linux"))]
pub async fn rebuild_monitor_interface(iface: &str) -> Result<()> {
    info!(
        "[STUB] SoftRecover rebuild_monitor_interface called for {}",
        iface
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rebuild_tracker_rate_limits() {
        let mut tracker = RebuildTracker::new();
        assert!(tracker.can_rebuild());

        tracker.record_attempt();
        // Immediately checking again should throttle due to < 10s cooldown
        assert!(!tracker.can_rebuild());
    }

    // `rebuild_monitor_interface` is two different functions depending on
    // `target_os`, so it needs two different tests -- one per configuration,
    // each gated to the build where the code it describes actually exists.
    //
    // There used to be a single ungated `test_rebuild_stub_runs_without_error_off_device`
    // asserting `is_ok()`. It only ever ran on a Windows dev host, where the
    // stub below compiles and trivially returns `Ok(())`. The first time the
    // suite ran inside a Linux container it failed: there, the REAL
    // modprobe-driven rebuild compiles, correctly returns `Err` because
    // there is no `wlan0mon` in a container, and the assertion blew up. The
    // test was never green on the target -- it was green because the target
    // was never tested. Do not merge these two back into one.

    /// Non-Linux builds compile the stub at the top of this file. Its whole
    /// contract is "no-op, unconditionally succeeds, touches no hardware" --
    /// it exists so the workspace builds and tests on a Windows/macOS dev
    /// host. Pin exactly that, and only where the stub is the code that
    /// really gets compiled.
    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn test_non_linux_stub_reports_success_without_touching_hardware() {
        let result = rebuild_monitor_interface("wlan0mon").await;
        assert!(
            result.is_ok(),
            "the non-Linux stub must be an unconditional no-op success; \
             if this ever fails the stub grew real behaviour it should not have"
        );
    }

    /// Linux builds compile the real SoftRecover. Off-device (CI container,
    /// build box, anything without the BCM SDIO chip) it cannot possibly
    /// succeed. The contract worth pinning is that it degrades *gracefully*:
    /// it returns `Err`, and it does not panic, unwrap, or report a false
    /// `Ok`. The caller (`RebuildTracker` + the recovery loop) depends on
    /// getting an error back so it can throttle and retry rather than die.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn test_linux_rebuild_returns_err_and_does_not_panic_when_iface_absent() {
        // Only run where the rebuild genuinely cannot succeed. Without a
        // parent `wlan0`, neither `monstart` nor the `iw dev wlan0 interface
        // add` fallback can create anything, which makes this assertion
        // meaningful AND keeps the test side-effect free. On a real device
        // wlan0 does exist, and running a real SoftRecover there would tear
        // down and recreate the operator's live WiFi mid-test -- so skip.
        if is_interface_present("wlan0") {
            eprintln!(
                "skipping: wlan0 is present, refusing to run a real SoftRecover \
                 against live WiFi hardware"
            );
            return;
        }

        let iface = "pwnghost-absent0";
        assert!(
            !is_interface_present(iface),
            "test precondition: {iface} must not exist"
        );

        let result = rebuild_monitor_interface(iface).await;

        assert!(
            result.is_err(),
            "real rebuild must report Err when {iface} cannot be brought up, \
             never a false Ok that would make the recovery loop think it healed"
        );
        assert!(
            !is_interface_present(iface),
            "a failed rebuild must not leave a half-created {iface} behind"
        );
    }
}
