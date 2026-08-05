//! Display runner helpers and info screen rendering for PWNGHOST-RS.

use tracing::warn;

/// Choose the mood to draw for the current frame.
#[allow(dead_code)]
pub fn animated_mood(mood: pwncore::Mood, _tick: u64, _good_mood: bool) -> pwncore::Mood {
    mood
}

/// Choose the face to draw on a given display tick.
#[allow(dead_code)]
pub fn animated_face(
    _mood: pwncore::Mood,
    base_face: &'static str,
    _tick: u64,
    _good_mood: bool,
) -> &'static str {
    base_face
}

/// Format uptime in seconds to HH:MM:SS format.
#[allow(dead_code)]
pub fn format_uptime(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, s)
}

/// First IPv4 address of an interface, for the network screen.
#[allow(dead_code)]
pub fn iface_addr(name: &str) -> Option<String> {
    let out = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", name])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .skip_while(|t| *t != "inet")
        .nth(1)
        .map(|cidr| cidr.split('/').next().unwrap_or(cidr).to_string())
}

/// Build the labelled rows for one info screen.
///
/// `Screen::Face` returns `None`: it is drawn by the main frame renderer, not
/// here, and the two share no layout.
#[allow(dead_code)]
pub fn info_screen_rows(
    screen: ui::display::screens::Screen,
    agent: &agent::Agent,
) -> Option<(&'static str, Vec<(String, String)>)> {
    use ui::display::screens::Screen;
    match screen {
        Screen::Face => None,
        Screen::Session => Some((
            "SESSION",
            vec![
                ("UP".into(), format_uptime(agent.start.elapsed().as_secs())),
                ("APS".into(), agent.aps_count().to_string()),
                (
                    "TEMP".into(),
                    crate::sysinfo::read_cpu_temp()
                        .map(|c| format!("{c:.0}C"))
                        .unwrap_or_else(|| "--".into()),
                ),
                ("RAM".into(), {
                    let (used, total) = crate::sysinfo::read_ram_usage_mb();
                    format!("{used}/{total}MB")
                }),
            ],
        )),
        Screen::Network => Some((
            "NETWORK",
            vec![
                ("WLAN".into(), iface_addr("wlan0").unwrap_or("--".into())),
                ("USB".into(), iface_addr("usb0").unwrap_or("--".into())),
            ],
        )),
        Screen::WpaSec => {
            let qpath = pwncore::upload_queue::queue_path(
                std::path::Path::new(crate::UPLOAD_QUEUE_DIR),
                "wpa-sec",
            );
            // A read failure here is cosmetic -- show dashes rather than
            // refusing to draw the screen at all.
            let counts = pwncore::upload_queue::UploadQueue::load(&qpath)
                .map(|q| q.counts())
                .unwrap_or_default();
            let pot = pwncore::potfile::Potfile::load(std::path::Path::new(crate::WPA_SEC_POTFILE)).ok();
            let latest = pot
                .as_ref()
                .and_then(|p| p.latest())
                .map(|e| format!("{} {}", e.ssid, e.password))
                .unwrap_or_else(|| "none yet".into());
            let cracked = pot.as_ref().map(|p| p.entries().len()).unwrap_or(0);
            Some((
                "WPA-SEC",
                vec![
                    ("QUEUE".into(), format!("{} pending", counts.pending)),
                    (
                        "SENT".into(),
                        format!("{} ok {} rej", counts.done, counts.rejected),
                    ),
                    ("CRACKED".into(), cracked.to_string()),
                    ("LATEST".into(), latest),
                ],
            ))
        }
    }
}

/// Draw one info screen and push it to the panel. `Screen::Face` is a no-op
/// here; the main display tick redraws the face.
pub async fn render_info_screen(
    display: &ui::display::Display,
    screen: ui::display::screens::Screen,
    agent: &agent::Agent,
) {
    let Some((title, rows)) = info_screen_rows(screen, agent) else {
        return;
    };
    if let Err(e) = display.draw_info_screen(title, &rows).await {
        warn!("info screen render failed: {}", e);
        return;
    }
    // Full refresh, not partial: an info screen replaces the face entirely,
    // and a partial update would ghost the old frame underneath it.
    if let Err(e) = display.update(false).await {
        warn!("info screen update failed: {}", e);
    }
}

/// Short action code for the e-ink mode slot from the blueducky state
/// file, but ONLY while the last attempt is fresh (<60s) -- otherwise the
/// slot falls back to AUTO. `RL{n}` = n successful rickrolls (the
/// persistent counter, capped at 99 to fit the 4-char slot at x=225);
/// `ERR` = last inject failed; `NONE` = scan found no targets; `SND` =
/// inject in progress. `None` when the state file is absent/unparseable
/// (also covers the Windows dev box) or the attempt is stale. One small
/// file read per ~1s display tick, same cost class as the readers above.
pub fn blueducky_mode_code() -> Option<String> {
    const FRESH_SECS: u64 = 60;
    let store = blueducky::state::StateStore::new(blueducky::default_state_path());
    let st: blueducky::state::BlueduckyState = store.load().ok()??;
    let last = st.last_attempt_unix?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    if now.saturating_sub(last) >= FRESH_SECS {
        return None;
    }
    match st.last_action.as_deref() {
        Some("rickroll") => Some(format!("RL{}", st.success_count.min(99))),
        Some("failed") => Some("ERR".to_string()),
        Some("scan-empty") => Some("NONE".to_string()),
        Some(_) => Some("SND".to_string()),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_face_animation() {
        let mood = pwncore::Mood::Happy;
        assert_eq!(animated_mood(mood, 10, true), pwncore::Mood::Happy);
        assert_eq!(animated_face(mood, "(o_o)", 10, true), "(o_o)");
    }

    #[test]
    fn test_info_screen_rows() {
        let agent = agent::Agent::new(agent::Personality::default());

        assert!(info_screen_rows(ui::display::screens::Screen::Face, &agent).is_none());

        let (title, rows) =
            info_screen_rows(ui::display::screens::Screen::Session, &agent).unwrap();
        assert_eq!(title, "SESSION");
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].0, "UP");
        assert_eq!(rows[1].0, "APS");
        assert_eq!(rows[2].0, "TEMP");
        assert_eq!(rows[3].0, "RAM");

        let (title, rows) =
            info_screen_rows(ui::display::screens::Screen::Network, &agent).unwrap();
        assert_eq!(title, "NETWORK");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "WLAN");
        assert_eq!(rows[1].0, "USB");

        let (title, rows) =
            info_screen_rows(ui::display::screens::Screen::WpaSec, &agent).unwrap();
        assert_eq!(title, "WPA-SEC");
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].0, "QUEUE");
        assert_eq!(rows[1].0, "SENT");
        assert_eq!(rows[2].0, "CRACKED");
        assert_eq!(rows[3].0, "LATEST");
    }
}
