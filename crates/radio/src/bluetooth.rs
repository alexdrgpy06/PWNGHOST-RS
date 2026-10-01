//! Bluetooth PAN tethering management
//!
//! Every spawn here sets `kill_on_drop(true)`; see the module docs on
//! [`crate::safe`] for the full rationale. The short version: dropping a
//! `tokio::process::Child` detaches it by default, so any caller-side timeout
//! or cancellation leaves an orphan. `bluetoothctl` in particular is an
//! interactive REPL that can sit forever when its D-Bus peer stalls, and
//! `dhclient` on `bnep0` blocks on a DHCP server that may never answer.

use anyhow::{Context, Result};
use tokio::process::Command;
use tracing::{info, warn};

/// Connect to Bluetooth PAN
pub async fn connect_pan(phone_mac: &str) -> Result<()> {
    info!("Connecting to Bluetooth PAN: {}", phone_mac);

    // Trust and pair if needed
    trust_device(phone_mac).await?;
    pair_device(phone_mac).await?;

    // Connect PAN
    let status = Command::new("bluetoothctl")
        .args(["connect", phone_mac])
        .kill_on_drop(true)
        .status()
        .await
        .context("Failed to run bluetoothctl")?;

    if !status.success() {
        warn!("Bluetooth connection failed, trying alternative");
        // Try via dbus directly
        connect_pan_dbus(phone_mac).await?;
    }

    // Wait for PAN interface
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;

    // Request DHCP
    request_dhcp("bnep0").await?;

    info!("Bluetooth PAN connected: {}", phone_mac);
    Ok(())
}

/// Disconnect PAN
pub async fn disconnect_pan() -> Result<()> {
    info!("Disconnecting Bluetooth PAN");

    let _ = Command::new("bluetoothctl")
        .args(["disconnect"])
        .kill_on_drop(true)
        .status()
        .await;

    // Bring down PAN interface
    let _ = Command::new("ip")
        .args(["link", "set", "bnep0", "down"])
        .kill_on_drop(true)
        .status()
        .await;

    Ok(())
}

/// Trust a Bluetooth device
async fn trust_device(mac: &str) -> Result<()> {
    let status = Command::new("bluetoothctl")
        .args(["trust", mac])
        .kill_on_drop(true)
        .status()
        .await?;

    if !status.success() {
        warn!("Failed to trust device {}", mac);
    }
    Ok(())
}

/// Pair with a Bluetooth device
async fn pair_device(mac: &str) -> Result<()> {
    let status = Command::new("bluetoothctl")
        .args(["pair", mac])
        .kill_on_drop(true)
        .status()
        .await?;

    if !status.success() {
        warn!("Failed to pair with device {}", mac);
    }
    Ok(())
}

/// Connect PAN via D-Bus directly
async fn connect_pan_dbus(mac: &str) -> Result<()> {
    // Use D-Bus to connect PAN profile
    let dev_path = format!("/org/bluez/hci0/dev_{}", mac.replace(':', "_"));
    let status = Command::new("dbus-send")
        .args([
            "--system",
            "--dest=org.bluez",
            "--type=method_call",
            dev_path.as_str(),
            "org.bluez.Network1.Connect",
            "string:nap",
        ])
        .kill_on_drop(true)
        .status()
        .await?;

    if !status.success() {
        anyhow::bail!("D-Bus PAN connect failed");
    }
    Ok(())
}

/// Request DHCP on PAN interface
async fn request_dhcp(iface: &str) -> Result<()> {
    // Try dhclient
    let status = Command::new("dhclient")
        .args([iface])
        .kill_on_drop(true)
        .status()
        .await;

    if let Ok(s) = status {
        if s.success() {
            return Ok(());
        }
    }

    // Try systemd-networkd
    let _ = Command::new("networkctl")
        .args(["reconfigure", iface])
        .kill_on_drop(true)
        .status()
        .await;

    Ok(())
}

/// Parse one line of `bluetoothctl scan on` output into a device, if it's a
/// device-notification line. Real output prefixes these with a change tag
/// (`[NEW] Device AA:BB:CC:DD:EE:FF Name`, `[CHG] Device ...`), not the bare
/// `Device MAC Name` the previous version of this parser assumed -- that
/// mismatch shifted every field by one, so `parts[1]` (assumed to be the MAC)
/// was actually the literal word "Device", and the real MAC ended up folded
/// into the name. Confirmed on hardware: blueducky's state file showed
/// `"last_target_mac":"Device"` with real MAC-shaped text sitting in
/// `last_target_name` instead.
///
/// Anchoring on the "Device" token itself (wherever it falls) rather than a
/// fixed field position makes this robust to whatever prefix bluetoothctl
/// puts in front of it, including no prefix at all.
fn parse_bluetoothctl_scan_line(line: &str) -> Option<BluetoothDevice> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let device_idx = parts.iter().position(|&p| p == "Device")?;
    let mac = *parts.get(device_idx + 1)?;
    if !is_mac_like(mac) {
        return None;
    }
    let name = match parts.get(device_idx + 2..) {
        Some(rest) if !rest.is_empty() => rest.join(" "),
        _ => mac.to_string(),
    };
    Some(BluetoothDevice {
        mac: mac.to_string(),
        name,
        rssi: None,
    })
}

fn is_mac_like(s: &str) -> bool {
    let octets: Vec<&str> = s.split(':').collect();
    octets.len() == 6
        && octets
            .iter()
            .all(|o| o.len() == 2 && o.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Scan for Bluetooth devices
pub async fn scan_devices(duration_secs: u64) -> Result<Vec<BluetoothDevice>> {
    info!("Scanning for Bluetooth devices for {}s", duration_secs);

    let output = Command::new("bluetoothctl")
        .args(["--timeout", &duration_secs.to_string(), "scan", "on"])
        .kill_on_drop(true)
        .output()
        .await
        .context("Failed to start scan")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    // Dedupe by MAC, keeping the LAST parsed entry: a device typically first
    // appears as `[NEW] Device <mac> <real name>` and later gets `[CHG]`
    // lines that may carry only RSSI text as the trailing fields. Simple
    // last-write-wins is an accepted simplification here -- worst case a
    // target's displayed name temporarily shows RSSI text instead of its
    // real name, which is cosmetic, not a scanning/targeting correctness
    // issue (the MAC, which injection actually uses, is never affected).
    let mut by_mac: std::collections::HashMap<String, BluetoothDevice> =
        std::collections::HashMap::new();
    for line in stdout.lines() {
        if let Some(device) = parse_bluetoothctl_scan_line(line) {
            by_mac.insert(device.mac.clone(), device);
        }
    }

    // Stop scan
    let _ = Command::new("bluetoothctl")
        .args(["scan", "off"])
        .kill_on_drop(true)
        .status()
        .await;

    Ok(by_mac.into_values().collect())
}

/// Bluetooth device info
#[derive(Debug, Clone)]
pub struct BluetoothDevice {
    pub mac: String,
    pub name: String,
    pub rssi: Option<i16>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_new_device_line_with_change_tag_prefix() {
        let d = parse_bluetoothctl_scan_line("[NEW] Device AA:BB:CC:DD:EE:FF Pixel 7")
            .expect("should parse");
        assert_eq!(d.mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.name, "Pixel 7");
    }

    #[test]
    fn parses_bare_device_line_with_no_prefix() {
        // Some bluetoothctl builds do emit bare lines -- must still work.
        let d = parse_bluetoothctl_scan_line("Device AA:BB:CC:DD:EE:FF Pixel 7")
            .expect("should parse");
        assert_eq!(d.mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.name, "Pixel 7");
    }

    #[test]
    fn parses_device_line_with_no_name() {
        let d = parse_bluetoothctl_scan_line("[NEW] Device AA:BB:CC:DD:EE:FF")
            .expect("should parse");
        assert_eq!(d.mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.name, "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn rejects_non_device_lines() {
        assert!(parse_bluetoothctl_scan_line("[bluetooth]# scan on").is_none());
        assert!(parse_bluetoothctl_scan_line("Discovery started").is_none());
        assert!(parse_bluetoothctl_scan_line("").is_none());
    }

    #[test]
    fn rejects_the_literal_bug_this_fixes() {
        // The exact failure mode observed on hardware: if a naive parser took
        // parts[1] after "Device" appeared anywhere, a [CHG] RSSI line could
        // be misread. This confirms a real 17-char MAC is required at the
        // position right after the "Device" token, not just "something".
        assert!(parse_bluetoothctl_scan_line("[CHG] Device not-a-mac RSSI: -60").is_none());
    }
}
