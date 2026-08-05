//! System info, hardware, and procfs/sysfs metrics.

use std::str::FromStr;

/// Read the MAC address of `iface` from sysfs, for use as our mesh identity.
/// Returns the zero address if it can't be read (interface not up yet,
/// non-Linux dev environment, etc.) - mesh IE encoding still works, it just
/// advertises an all-zero MAC until the interface is available.
pub fn read_iface_mac(iface: &str) -> pwncore::MacAddr {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/address"))
        .ok()
        .and_then(|s| pwncore::MacAddr::from_str(s.trim()).ok())
        .unwrap_or_default()
}

/// CPU temperature in Celsius, for the display's resource footer. `None`
/// if unreadable (no thermal zone, or a non-Linux dev environment).
pub fn read_cpu_temp() -> Option<f32> {
    std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp")
        .ok()
        .and_then(|raw| parse_cpu_temp_millidegrees(&raw))
}

pub fn parse_cpu_temp_millidegrees(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .map(|milli_c| milli_c / 1000.0)
}

/// (used_mb, total_mb) RAM, for the display's resource footer. `(0, 0)` if
/// `/proc/meminfo` is unreadable.
pub fn read_ram_usage_mb() -> (u64, u64) {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .map(|raw| parse_ram_usage_mb(&raw))
        .unwrap_or((0, 0))
}

pub fn parse_ram_usage_mb(meminfo: &str) -> (u64, u64) {
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in meminfo.lines() {
        if let Some(kb) = parse_meminfo_field_kb(line, "MemTotal:") {
            total_kb = kb;
        } else if let Some(kb) = parse_meminfo_field_kb(line, "MemAvailable:") {
            avail_kb = kb;
        }
    }
    ((total_kb.saturating_sub(avail_kb)) / 1024, total_kb / 1024)
}

pub fn parse_meminfo_field_kb(line: &str, prefix: &str) -> Option<u64> {
    line.strip_prefix(prefix)?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// (face, line) for the display's "friend" fields: the strongest-signal
/// active mesh peer's own mood face, plus signal bars + name +
/// handshakes shared -- matches real pwnagotchi's
/// `View.set_closest_peer`/`friend_face`/`friend_name` (same RSSI
/// thresholds for the 1-4 signal bars, same "peer's own face" idea via
/// `peer.face()`).
pub fn closest_peer_face_and_line(peers: &[pwncore::Peer]) -> Option<(String, String)> {
    let peer = peers.iter().max_by_key(|p| p.signal)?;
    let num_bars = if peer.signal >= -67 {
        4
    } else if peer.signal >= -70 {
        3
    } else if peer.signal >= -80 {
        2
    } else {
        1
    };
    let bars: String = "|".repeat(num_bars) + &".".repeat(4 - num_bars);
    let face = agent::faces::face_for_mood(peer.mood).to_string();
    let line = format!("{bars} {} {}", peer.name, peer.handshakes_shared);
    Some((face, line))
}

/// CPU temperature in Celsius from the kernel thermal zone (Linux/Pi). Returns
/// `None` off-device (e.g. the Windows dev host) or if the sysfs node is
/// absent -- the info band then just omits the temp. Cheap: one small file
/// read, only called on the ~1s display tick in image-face mode.
pub fn read_cpu_temp_c() -> Option<f32> {
    let raw = std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp").ok()?;
    let milli: f32 = raw.trim().parse().ok()?;
    Some(milli / 1000.0)
}

/// 1-minute CPU load average from `/proc/loadavg` (Linux/Pi). `None` off-device.
pub fn read_loadavg1() -> Option<f32> {
    let raw = std::fs::read_to_string("/proc/loadavg").ok()?;
    raw.split_whitespace().next()?.parse().ok()
}

/// Used-memory percentage from `/proc/meminfo` (`(Total-Available)/Total`).
/// `None` off-device or if the fields are absent.
pub fn read_mem_percent() -> Option<f32> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    let mut total: Option<f32> = None;
    let mut avail: Option<f32> = None;
    for line in raw.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("MemTotal:") => total = it.next().and_then(|v| v.parse().ok()),
            Some("MemAvailable:") => avail = it.next().and_then(|v| v.parse().ok()),
            _ => {}
        }
    }
    let (total, avail) = (total?, avail?);
    if total <= 0.0 {
        return None;
    }
    Some((total - avail) / total * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_cpu_temp_millidegrees() {
        assert_eq!(parse_cpu_temp_millidegrees("45123\n"), Some(45.123));
        assert_eq!(parse_cpu_temp_millidegrees("not a number"), None);
        assert_eq!(parse_cpu_temp_millidegrees(""), None);
    }

    #[test]
    fn test_closest_peer_face_and_line_none_when_no_peers() {
        assert_eq!(closest_peer_face_and_line(&[]), None);
    }

    #[test]
    fn test_closest_peer_face_and_line_picks_strongest_signal() {
        let mut weak = pwncore::Peer::new(pwncore::MacAddr::default(), "far".to_string(), 6, -85);
        weak.handshakes_shared = 1;
        let mut strong =
            pwncore::Peer::new(pwncore::MacAddr::default(), "close".to_string(), 6, -60);
        strong.handshakes_shared = 5;
        let (_face, line) = closest_peer_face_and_line(&[weak, strong]).unwrap();
        assert!(line.contains("close"));
        assert!(line.contains('5'));
        assert!(
            line.starts_with("||||"),
            "strong signal should show 4 bars: {line}"
        );
    }

    #[test]
    fn test_closest_peer_face_and_line_weak_signal_shows_one_bar() {
        let peer = pwncore::Peer::new(pwncore::MacAddr::default(), "far".to_string(), 1, -90);
        let (_face, line) = closest_peer_face_and_line(&[peer]).unwrap();
        assert!(
            line.starts_with("|..."),
            "weak signal should show 1 bar: {line}"
        );
    }

    #[test]
    fn test_parse_meminfo_field_kb() {
        assert_eq!(
            parse_meminfo_field_kb("MemTotal:         474088 kB", "MemTotal:"),
            Some(474088)
        );
        assert_eq!(
            parse_meminfo_field_kb("MemAvailable:     356792 kB", "MemAvailable:"),
            Some(356792)
        );
        assert_eq!(
            parse_meminfo_field_kb("MemTotal:         474088 kB", "Cached:"),
            None
        );
    }

    #[test]
    fn test_parse_ram_usage_mb() {
        let meminfo = "\
MemTotal:         474088 kB
MemFree:          200000 kB
MemAvailable:     356792 kB
Buffers:           10000 kB
";
        let (used_mb, total_mb) = parse_ram_usage_mb(meminfo);
        // 474088 - 356792 = 117296 kB -> 114 MB (integer division)
        assert_eq!(used_mb, 114);
        // 474088 kB / 1024 = 462 MB (integer division)
        assert_eq!(total_mb, 462);
    }

    #[test]
    fn test_parse_ram_usage_mb_missing_fields_yields_zero() {
        let (used_mb, total_mb) = parse_ram_usage_mb("SomeOtherField: 123 kB\n");
        assert_eq!(used_mb, 0);
        assert_eq!(total_mb, 0);
    }
}
