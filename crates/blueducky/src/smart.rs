//! Target scoring and round-robin cycling.
//!
//! Phones are the primary targets (a phone is what a rickroll actually
//! reaches); keyboards and generic devices still work but score lower.
//! Stronger RSSI and prior success raise a target. The most recently
//! injected target is skipped while it's in cooldown (unless it's the
//! only one around), so repeated button presses cycle through targets
//! instead of hammering the same device.

/// A discovered Bluetooth device.
#[derive(Debug, Clone)]
pub struct Target {
    pub mac: String,
    pub name: String,
    pub rssi: Option<i16>,
}

const PHONE_HINTS: &[&str] = &[
    "android", "iphone", "ipad", "pixel", "galaxy", "huawei", "xiaomi", "redmi", "oneplus", "oppo",
    "vivo", "nokia", "lg ", "sony", "phone", "samsung",
];
const KEYBOARD_HINTS: &[&str] = &["keyboard", "kbd", "ducky", "type"];

/// Score a target: phone class dominates, keyboards second, generic last.
/// RSSI adds ~1-6 points (stronger = higher). Prior success adds a bonus.
pub fn score(t: &Target, prior_success: bool) -> i32 {
    let name = t.name.to_lowercase();
    let class = if PHONE_HINTS.iter().any(|h| name.contains(h)) {
        100
    } else if KEYBOARD_HINTS.iter().any(|h| name.contains(h)) {
        50
    } else {
        10
    };
    let rssi = t
        .rssi
        .map(|r| ((r as i32 + 100) / 10).clamp(0, 6))
        .unwrap_or(0);
    let bonus = if prior_success { 20 } else { 0 };
    class + rssi + bonus
}

/// Sort targets by score (desc), capped at `max_targets`.
pub fn rank(devices: &[Target], max_targets: usize) -> Vec<Target> {
    let mut v: Vec<Target> = devices.to_vec();
    v.sort_by(|a, b| score(b, false).cmp(&score(a, false)));
    v.truncate(max_targets.max(1));
    v
}

/// Pick the next target round-robin from a ranked list, skipping the most
/// recently injected MAC while it is within `cooldown_secs` (window ends at
/// `now_unix`). If every candidate is the cooling-down target, the rotation
/// picks it anyway rather than stalling.
pub fn pick_next(
    ranked: &[Target],
    cycle_index: usize,
    cooldown_secs: u64,
    now_unix: u64,
    last_target_mac: Option<&str>,
    last_attempt_unix: Option<u64>,
) -> Target {
    assert!(!ranked.is_empty(), "ranked must not be empty");
    let start = cycle_index % ranked.len();

    let cooling = |t: &Target| -> bool {
        if cooldown_secs == 0 {
            return false;
        }
        match (last_target_mac, last_attempt_unix) {
            (Some(mac), Some(ts)) => t.mac == mac && now_unix.saturating_sub(ts) < cooldown_secs,
            _ => false,
        }
    };

    for i in 0..ranked.len() {
        let idx = (start + i) % ranked.len();
        if !cooling(&ranked[idx]) {
            return ranked[idx].clone();
        }
    }
    ranked[start].clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(mac: &str, name: &str, rssi: Option<i16>) -> Target {
        Target {
            mac: mac.into(),
            name: name.into(),
            rssi,
        }
    }

    #[test]
    fn test_phone_scores_above_keyboard_above_generic() {
        let phone = t("AA:AA:AA:AA:AA:01", "Pixel 7", Some(-50));
        let kbd = t("AA:AA:AA:AA:AA:02", "BT Keyboard", Some(-50));
        let generic = t("AA:AA:AA:AA:AA:03", "MysteryDevice", Some(-50));
        assert!(score(&phone, false) > score(&kbd, false));
        assert!(score(&kbd, false) > score(&generic, false));
    }

    #[test]
    fn test_rssi_bonus_and_prior_success() {
        let strong = t("AA:AA:AA:AA:AA:04", "generic", Some(-40));
        let weak = t("AA:AA:AA:AA:AA:05", "generic", Some(-90));
        assert!(score(&strong, false) > score(&weak, false));
        assert!(score(&weak, true) > score(&weak, false));
    }

    #[test]
    fn test_rank_sorts_and_caps() {
        let devices = vec![
            t("AA:AA:AA:AA:AA:01", "Pixel", None),
            t("AA:AA:AA:AA:AA:02", "Keyboard", None),
            t("AA:AA:AA:AA:AA:03", "Widget", None),
        ];
        let ranked = rank(&devices, 2);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].name, "Pixel");
    }

    #[test]
    fn test_pick_next_cycles_round_robin() {
        let ranked = vec![t("AA:AA:AA:AA:AA:01", "Pixel", None)];
        let p0 = pick_next(&ranked, 0, 60, 1000, None, None);
        let p1 = pick_next(&ranked, 1, 60, 1000, None, None);
        assert_eq!(p0.mac, p1.mac); // single target always wins
    }

    #[test]
    fn test_pick_next_skips_cooldown_target_when_alternatives_exist() {
        let ranked = vec![
            t("AA:AA:AA:AA:AA:01", "Pixel", None),
            t("AA:AA:AA:AA:AA:02", "iPhone", None),
        ];
        // Just injected Pixel at t=1000, now=1020, cooldown 60s → skip Pixel
        let picked = pick_next(&ranked, 0, 60, 1020, Some("AA:AA:AA:AA:AA:01"), Some(1000));
        assert_eq!(picked.mac, "AA:AA:AA:AA:AA:02");
    }

    #[test]
    fn test_pick_next_falls_back_when_all_in_cooldown() {
        let ranked = vec![t("AA:AA:AA:AA:AA:01", "Pixel", None)];
        // Only target, still cooling → picked anyway (no stall)
        let picked = pick_next(&ranked, 0, 60, 1020, Some("AA:AA:AA:AA:AA:01"), Some(1000));
        assert_eq!(picked.mac, "AA:AA:AA:AA:AA:01");
    }

    #[test]
    fn test_pick_next_cooldown_expired() {
        let ranked = vec![
            t("AA:AA:AA:AA:AA:01", "Pixel", None),
            t("AA:AA:AA:AA:AA:02", "iPhone", None),
        ];
        // Injected Pixel at t=1000, now=2000 (>60s later) → Pixel eligible
        let picked = pick_next(&ranked, 0, 60, 2000, Some("AA:AA:AA:AA:AA:01"), Some(1000));
        assert_eq!(picked.mac, "AA:AA:AA:AA:AA:01");
    }
}
