//! Managed WiFi (SAFE mode)
//!
//! # Why every spawn in this file carries `kill_on_drop(true)`
//!
//! This is the SAFE-mode connection chain the healer drives
//! (`HealingAction::EnterSafeMode`), and its call site in `main.rs` wraps the
//! whole chain in a 30s `tokio::time::timeout`. A timeout only bounds the
//! **await**: when it fires, the future is dropped, and tokio's default on
//! drop is to *leak* the child -- it is detached and keeps running. So a
//! `nmcli device wifi connect` wedged on a router that associates but never
//! finishes the 4-way handshake, or a `dhclient` waiting on a DHCP server
//! that never answers, survives the timeout as an orphan still holding
//! `wlan0`. The healer retries on a later tick and spawns another one; on a
//! device that heals repeatedly these accumulate in the cgroup, and the
//! interface they are sitting on is the one the next attempt needs.
//!
//! `kill_on_drop(true)` makes dropping the future SIGKILL the child, so the
//! timeout actually reaps rather than merely stops waiting. Same pattern as
//! `pwnghost-rs/src/internet.rs`'s `ping`, for the same reason. Applied to
//! *every* spawn here, not just the ones currently under a timeout: the flag
//! is inert on a child that exits normally, so there is no reason to leave a
//! future timeout with nothing to reap.

use anyhow::{Context, Result};
use tokio::process::Command;
use tracing::info;

/// Connect to known WiFi network
pub async fn connect_known_wifi(ssid: &str, password: &str) -> Result<()> {
    info!("Connecting to WiFi: {}", ssid);

    // Use nmcli for connection
    let status = Command::new("nmcli")
        .args(["device", "wifi", "connect", ssid, "password", password])
        .kill_on_drop(true)
        .status()
        .await
        .context("Failed to run nmcli")?;

    if !status.success() {
        // Try wpa_supplicant directly
        connect_wpa_supplicant(ssid, password).await?;
    }

    // Wait for connection
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;

    // Verify connection
    if verify_connection().await? {
        info!("Connected to WiFi: {}", ssid);
        Ok(())
    } else {
        anyhow::bail!("Failed to connect to {}", ssid)
    }
}

/// Connect using wpa_supplicant directly
async fn connect_wpa_supplicant(ssid: &str, password: &str) -> Result<()> {
    // Create temporary wpa_supplicant config
    let config = format!(
        r#"network={{
    ssid="{}"
    psk="{}"
    key_mgmt=WPA-PSK
}}"#,
        ssid, password
    );

    let config_path = "/tmp/wpa_supplicant_pwnghost.conf";
    tokio::fs::write(config_path, config).await?;

    // Run wpa_supplicant
    let status = Command::new("wpa_supplicant")
        .args(["-B", "-i", "wlan0", "-c", config_path, "-D", "nl80211"])
        .kill_on_drop(true)
        .status()
        .await?;

    if !status.success() {
        anyhow::bail!("wpa_supplicant failed");
    }

    // Request DHCP. `-B` above already daemonised wpa_supplicant, so the child
    // reaped here is the short-lived launcher, not the supplicant itself --
    // dropping this future must not leave the *launcher* wedged either.
    let _ = Command::new("dhclient")
        .args(["wlan0"])
        .kill_on_drop(true)
        .status()
        .await;

    Ok(())
}

/// Disconnect from WiFi
pub async fn disconnect_wifi() -> Result<()> {
    info!("Disconnecting from WiFi");

    let _ = Command::new("nmcli")
        .args(["device", "disconnect", "wlan0"])
        .kill_on_drop(true)
        .status()
        .await;

    let _ = Command::new("wpa_cli")
        .args(["disconnect"])
        .kill_on_drop(true)
        .status()
        .await;

    Ok(())
}

/// Verify internet connectivity
async fn verify_connection() -> Result<bool> {
    // Try to reach a known host
    let output = Command::new("ping")
        .args(["-c", "1", "-W", "2", "8.8.8.8"])
        .kill_on_drop(true)
        .output()
        .await?;

    Ok(output.status.success())
}

/// Get current WiFi status
pub async fn get_wifi_status() -> Result<WifiStatus> {
    let output = Command::new("nmcli")
        .args(["-t", "-f", "ACTIVE,SSID,SIGNAL", "device", "wifi"])
        .kill_on_drop(true)
        .output()
        .await?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut connected_ssid = None;
    let mut signal = 0;

    for line in stdout.lines() {
        if line.starts_with("yes:") {
            let parts: Vec<&str> = line.split(':').collect();
            if parts.len() >= 3 {
                connected_ssid = Some(parts[1].to_string());
                signal = parts[2].parse().unwrap_or(0);
            }
        }
    }

    Ok(WifiStatus {
        connected: connected_ssid.is_some(),
        ssid: connected_ssid,
        signal,
    })
}

/// WiFi connection status
#[derive(Debug, Clone)]
pub struct WifiStatus {
    pub connected: bool,
    pub ssid: Option<String>,
    pub signal: i32,
}

#[cfg(test)]
mod tests {

    #[test]
    fn test_safe_module() {
        // Module structure test
    }
}
