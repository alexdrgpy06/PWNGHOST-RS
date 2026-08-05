//! PWNGHOST-RS Main Binary

use agent::Agent;
use clap::Parser;
use config::load_config;
use fw_patcher::apply_on_first_boot;
use radio::RadioManager;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use tokio::signal;
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;
use ui::display::Display;
use ui::web::api::WebhookRequest;
use ui::web::WebServer;

mod bootcfg;
mod buttons;
mod pwngrid;

/// Minimal `sd_notify(3)` client.
///
/// systemd `Type=notify` units expect the service to `sendto` a datagram
/// on the `AF_UNIX` socket named in `$NOTIFY_SOCKET` once startup is
/// complete (`READY=1`), and optionally ping a watchdog (`WATCHDOG=1`) if
/// the unit sets `WatchdogSec=`. This is the entire protocol, so it's
/// hand-rolled here rather than pulling in the `sd-notify` crate for a
/// single `sendto` call.
///
/// The real target is always Linux (Raspberry Pi), but this crate is
/// sometimes type-checked from non-Linux dev machines, so the actual
/// `AF_UNIX` datagram logic is `#[cfg(unix)]`-gated with a harmless no-op
/// fallback elsewhere rather than making the whole binary fail to compile
/// off-target.
mod sd_notify {
    #[cfg(unix)]
    pub fn notify(state: &str) -> std::io::Result<()> {
        use std::os::unix::net::UnixDatagram;

        let Ok(socket_path) = std::env::var("NOTIFY_SOCKET") else {
            return Ok(());
        };
        if socket_path.is_empty() {
            return Ok(());
        }

        let socket = UnixDatagram::unbound()?;
        socket.send_to(state.as_bytes(), &socket_path)?;
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn notify(_state: &str) -> std::io::Result<()> {
        Ok(())
    }

    /// Tell systemd the service finished starting up.
    pub fn ready() -> std::io::Result<()> {
        notify("READY=1")
    }

    /// Ping the systemd watchdog. Harmless no-op if the unit doesn't set
    /// `WatchdogSec=`.
    pub fn watchdog() -> std::io::Result<()> {
        notify("WATCHDOG=1")
    }
}

/// Durable upload-queue directory. On the SD card, never the 10 MB zram data
/// mount -- a queue that does not survive a power cut is not a queue.
const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";
/// Merged wpa-sec cracked-credential store (see `pwncore::potfile`).
const WPA_SEC_POTFILE: &str = "/var/lib/pwnghost/wpa-sec/potfile";

/// Main-loop liveness tracking for the systemd watchdog.
///
/// The watchdog ping used to be just another arm of the main `select!`, which
/// made "is this service alive?" mean "did control return to the top of the
/// loop in the last 45s?". Those are not the same question, and the difference
/// killed the service in production: the bettercap poll arm alone budgets
/// `BETTERCAP_JOIN_TIMEOUT` (20s) + a recon re-assert (another 20s) +
/// `CAPTURE_PROCESS_TIMEOUT` (30s) **sequentially**, so one arm can legitimately
/// run 70s -- well past the unit's `WatchdogSec=45`. Every per-operation
/// timeout added to bound a hang was spending a global budget nobody was
/// tracking, so the "fixes" made a SIGABRT more certain, not less.
///
/// The ping now lives in its own task that keeps beating while the loop is
/// merely *busy*, and stops only when the loop is genuinely *stuck* -- past
/// `MAIN_LOOP_STALL_LIMIT`, which is deliberately set above the worst-case
/// legitimate arm duration above. `WatchdogSec=45` then still applies, but it
/// now bounds how long after we conclude "hung" systemd waits before
/// restarting, rather than racing normal work.
mod liveness {
    use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    /// Longer than the worst-case legitimate `select!` arm (see module docs).
    /// A loop that hasn't iterated in this long is not busy, it's wedged.
    pub const MAIN_LOOP_STALL_LIMIT_SECS: u64 = 90;

    /// Which `select!` arm is currently in flight. Sampled by the watchdog task
    /// when the loop goes quiet, so the log names the culprit instead of
    /// leaving the same "activity then silence then SIGABRT" signature that
    /// made this bug take several blind flash cycles to place.
    #[derive(Clone, Copy)]
    #[repr(u8)]
    pub enum Arm {
        Idle = 0,
        BettercapPoll = 1,
        Epoch = 2,
        Display = 3,
        RecoverySave = 4,
        Webhook = 5,
    }

    pub fn arm_name(tag: u8) -> &'static str {
        match tag {
            1 => "bettercap_poll",
            2 => "epoch",
            3 => "display",
            4 => "recovery_save",
            5 => "webhook",
            _ => "idle/select",
        }
    }

    /// Shared heartbeat: seconds-since-start of the last main-loop iteration,
    /// plus the arm tag currently being executed.
    #[derive(Clone)]
    pub struct Heartbeat {
        start: Instant,
        last_iteration_secs: Arc<AtomicU64>,
        arm: Arc<AtomicU8>,
    }

    impl Heartbeat {
        pub fn new() -> Self {
            Self {
                start: Instant::now(),
                last_iteration_secs: Arc::new(AtomicU64::new(0)),
                arm: Arc::new(AtomicU8::new(Arm::Idle as u8)),
            }
        }

        /// Called at the top of every main-loop iteration.
        pub fn beat(&self) {
            self.last_iteration_secs
                .store(self.start.elapsed().as_secs(), Ordering::Relaxed);
            self.arm.store(Arm::Idle as u8, Ordering::Relaxed);
        }

        /// Called at the head of each `select!` arm body.
        pub fn enter(&self, arm: Arm) {
            self.arm.store(arm as u8, Ordering::Relaxed);
        }

        /// How long since the loop last iterated, in seconds.
        pub fn stalled_for_secs(&self) -> u64 {
            self.start
                .elapsed()
                .as_secs()
                .saturating_sub(self.last_iteration_secs.load(Ordering::Relaxed))
        }

        pub fn current_arm(&self) -> &'static str {
            arm_name(self.arm.load(Ordering::Relaxed))
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "pwnghost-rs",
    version,
    about = "PWNGHOST-RS - Rust Pwnagotchi Implementation"
)]
struct Args {
    /// Configuration file path
    #[arg(short, long, default_value = "/etc/pwnghost/config.toml")]
    config: PathBuf,

    /// Run in mock mode (no hardware)
    #[arg(long)]
    mock: bool,

    /// Log level
    #[arg(short, long, default_value = "info")]
    log_level: String,

    /// Run firmware patcher on first boot
    #[arg(long)]
    patch_firmware: bool,

    /// Interface to use
    #[arg(short, long)]
    interface: Option<String>,

    /// Manual mode: observe and display stats but never send deauth/associate
    /// commands to bettercap.  Useful for demos, debugging, or passive network
    /// monitoring without attacking endpoints.  Equivalent to setting
    /// `personality.deauth = false` and `personality.associate = false` at
    /// runtime without touching the config file.
    #[arg(short, long)]
    manual: bool,

    /// BlueDucky subcommands (BLE HID keystroke injection). When present,
    /// the daemon does not start -- the subcommand runs and exits.
    #[command(subcommand)]
    cmd: Option<Command>,
}

/// Top-level CLI subcommands. `blueducky` wraps the injection CLI so the
/// invocations stay namespaced: `pwnghost-rs blueducky inject` (as wired
/// in gpio_buttons.lua and the WebUI trigger).
#[derive(Debug, Clone, clap::Subcommand)]
enum Command {
    /// BLE HID keystroke injection (BlueDucky-style). Self-gates on
    /// `[plugins.blueducky].enabled`.
    Blueducky {
        #[command(subcommand)]
        cmd: blueducky::BlueduckyCli,
    },
    /// Merge a raw wpa-sec potfile download into the durable store.
    ///
    /// Invoked by `wpa_sec.lua` after it downloads the account potfile, so
    /// the merge logic has exactly one tested implementation
    /// (`pwncore::potfile`) rather than a second, untested one in Lua.
    PotfileMerge {
        /// Raw `bssid:station:ssid:password` download from wpa-sec.
        #[arg(long)]
        input: String,
        /// Durable merged store to update in place.
        #[arg(long)]
        potfile: String,
    },
}

/// Read the MAC address of `iface` from sysfs, for use as our mesh identity.
/// Returns the zero address if it can't be read (interface not up yet,
/// non-Linux dev environment, etc.) - mesh IE encoding still works, it just
/// advertises an all-zero MAC until the interface is available.
fn read_iface_mac(iface: &str) -> pwncore::MacAddr {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/address"))
        .ok()
        .and_then(|s| pwncore::MacAddr::from_str(s.trim()).ok())
        .unwrap_or_default()
}

/// CPU temperature in Celsius, for the display's resource footer. `None`
/// if unreadable (no thermal zone, or a non-Linux dev environment).
fn read_cpu_temp() -> Option<f32> {
    std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp")
        .ok()
        .and_then(|raw| parse_cpu_temp_millidegrees(&raw))
}

fn parse_cpu_temp_millidegrees(raw: &str) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .map(|milli_c| milli_c / 1000.0)
}

/// (used_mb, total_mb) RAM, for the display's resource footer. `(0, 0)` if
/// `/proc/meminfo` is unreadable.
fn read_ram_usage_mb() -> (u64, u64) {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .map(|raw| parse_ram_usage_mb(&raw))
        .unwrap_or((0, 0))
}

fn parse_ram_usage_mb(meminfo: &str) -> (u64, u64) {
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

fn parse_meminfo_field_kb(line: &str, prefix: &str) -> Option<u64> {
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
fn closest_peer_face_and_line(peers: &[pwncore::Peer]) -> Option<(String, String)> {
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

/// Choose the face to draw on a given ~1s display tick, animating the gaze
/// during passive recon the way real pwnagotchi does in its `ui/view.py`
/// `wait()` loop (alternating LOOK_R/LOOK_L, using the happy gaze variants
/// when in a good mood). This is most of what makes the idle screen feel
/// alive; the agent's own epoch/mood cycle runs far slower than 1s, so
/// without animating here the face would freeze between epochs.
///
/// Only the passive/neutral recon moods animate. Genuine event moods -- a
/// capture (Happy/Excited/Grateful), Sad/Angry/Lonely/Bored, uploading, a
/// friend greeting, sleeping -- are returned unchanged (as `base_face`,
/// the real mood face cached from the last epoch tick) because they carry
/// meaning the scan animation must not paint over.
/// The mood to draw for the current frame. Deliberately does NOT animate the
/// gaze per display tick: real pwnagotchi on an e-ink panel runs `ui.fps = 0`,
/// which only redraws on major state changes (its own startup logs even warn
/// "ui.fps is 0, the display will only update for major changes"). The
/// per-second LOOK_R<->LOOK_L animation this used to do refreshed the panel
/// every second, which on real hardware reads as constant flashing/"going too
/// hard" and accelerates e-ink wear/ghosting -- not what the stock unit does.
/// The face now changes only when the agent's mood/state actually changes
/// (an epoch's gaze, an attack, a capture, a mood shift), so the display stays
/// calm and event-driven; liveliness comes from the device actually doing
/// things, not from cosmetic per-tick animation.
fn animated_mood(mood: pwncore::Mood, _tick: u64, _good_mood: bool) -> pwncore::Mood {
    mood
}

fn animated_face(
    _mood: pwncore::Mood,
    base_face: &'static str,
    _tick: u64,
    _good_mood: bool,
) -> &'static str {
    // Event-driven, calm (see `animated_mood`): draw the mood's current face
    // unchanged. `base_face` is the face cached from the last agent tick, which
    // only changes on a real mood/state transition.
    base_face
}

/// The 2.4 GHz channels this machine's wifi hardware reports as usable, in
/// ascending order, or `None` if that can't be determined.
///
/// Parses `iw phy`, skipping any frequency marked `(disabled)` -- that marker
/// is precisely what the kernel rejects with "Channel is disabled", the error
/// bettercap logged 195 times on the flashed `REGDOMAIN=US` card while the
/// agent kept asking for channel 12. Restricted to the 2.4 GHz band (2400-2500
/// MHz) because that's the band this agent operates in; 5 GHz entries from a
/// dual-band adapter would otherwise enter the hop rotation and strand it on
/// channels its monitor interface isn't reconning.
///
/// `(no IR)` channels are deliberately kept: "no initiating radiation" still
/// permits passive monitoring, which is the bulk of what this does.
async fn detect_supported_channels() -> Option<Vec<u8>> {
    const IW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
    let iw = tokio::process::Command::new("iw")
        .arg("phy")
        .kill_on_drop(true)
        .output();
    let out = match tokio::time::timeout(IW_TIMEOUT, iw).await {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(out)) => {
            debug!("`iw phy` exited with {}", out.status);
            return None;
        }
        Ok(Err(e)) => {
            debug!("could not run `iw phy`: {}", e);
            return None;
        }
        Err(_) => {
            warn!("`iw phy` exceeded {:?}", IW_TIMEOUT);
            return None;
        }
    };

    let text = String::from_utf8_lossy(&out.stdout);
    let mut channels: Vec<u8> = Vec::new();
    for line in text.lines() {
        // e.g. "\t\t\t* 2412 MHz [1] (20.0 dBm)"
        //      "\t\t\t* 2472 MHz [13] (disabled)"
        let line = line.trim();
        if !line.starts_with('*') || !line.contains("MHz [") || line.contains("(disabled)") {
            continue;
        }
        let Some(mhz) = line
            .split_whitespace()
            .nth(1)
            .and_then(|f| f.parse::<u32>().ok())
        else {
            continue;
        };
        if !(2400..=2500).contains(&mhz) {
            continue;
        }
        let Some(ch) = line
            .split_once('[')
            .and_then(|(_, rest)| rest.split_once(']'))
            .and_then(|(num, _)| num.trim().parse::<u8>().ok())
        else {
            continue;
        };
        if !channels.contains(&ch) {
            channels.push(ch);
        }
    }

    if channels.is_empty() {
        return None;
    }
    channels.sort_unstable();
    Some(channels)
}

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
async fn check_internet() -> bool {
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

/// What a gesture does. Separated from the event so the mapping is testable
/// without a display, an agent, or a running loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonAction {
    CycleScreen,
    BlueduckyInject,
    Shutdown,
}

fn action_for(event: buttons::ButtonEvent) -> ButtonAction {
    use buttons::ButtonEvent;
    match event {
        ButtonEvent::SingleTap => ButtonAction::CycleScreen,
        // Deliberately double, not single: a stray tap must never transmit.
        ButtonEvent::DoubleTap => ButtonAction::BlueduckyInject,
        ButtonEvent::LongHold => ButtonAction::Shutdown,
    }
}

/// Build the labelled rows for one info screen.
///
/// `Screen::Face` returns `None`: it is drawn by the main frame renderer, not
/// here, and the two share no layout.
fn info_screen_rows(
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
                    read_cpu_temp()
                        .map(|c| format!("{c:.0}C"))
                        .unwrap_or_else(|| "--".into()),
                ),
                ("RAM".into(), {
                    let (used, total) = read_ram_usage_mb();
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
                std::path::Path::new(UPLOAD_QUEUE_DIR),
                "wpa-sec",
            );
            // A read failure here is cosmetic -- show dashes rather than
            // refusing to draw the screen at all.
            let counts = pwncore::upload_queue::UploadQueue::load(&qpath)
                .map(|q| q.counts())
                .unwrap_or_default();
            let pot = pwncore::potfile::Potfile::load(std::path::Path::new(WPA_SEC_POTFILE)).ok();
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

/// First IPv4 address of an interface, for the network screen.
fn iface_addr(name: &str) -> Option<String> {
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

/// Draw one info screen and push it to the panel. `Screen::Face` is a no-op
/// here; the main display tick redraws the face.
async fn render_info_screen(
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

/// Run the action bound to a button gesture.
async fn handle_button_event(
    event: buttons::ButtonEvent,
    screen_state: &mut ui::display::screens::ScreenState,
    display: &Option<ui::display::Display>,
    agent: &agent::Agent,
) {
    match action_for(event) {
        ButtonAction::CycleScreen => {
            let screen = screen_state.advance(agent.start.elapsed());
            info!("button: screen -> {:?}", screen);
            if let Some(d) = display {
                render_info_screen(d, screen, agent).await;
            }
        }
        ButtonAction::BlueduckyInject => {
            // Self-gating: the CLI checks `[plugins.blueducky].enabled`
            // itself, so the gate lives in exactly one place and a disabled
            // plugin makes this a fast no-op.
            info!("button: blueducky inject");
            tokio::spawn(async {
                let exe = std::env::current_exe()
                    .unwrap_or_else(|_| std::path::PathBuf::from("pwnghost-rs"));
                let _ = tokio::process::Command::new(exe)
                    .args(["blueducky", "inject"])
                    .kill_on_drop(true)
                    .status()
                    .await;
            });
        }
        ButtonAction::Shutdown => {
            info!("button: long hold, shutting down");
            let _ = tokio::process::Command::new("systemctl")
                .arg("poweroff")
                .status()
                .await;
        }
    }
}

#[cfg(test)]
mod button_action_tests {
    use super::*;
    use crate::buttons::ButtonEvent;

    #[test]
    fn each_gesture_maps_to_exactly_one_action() {
        assert_eq!(action_for(ButtonEvent::SingleTap), ButtonAction::CycleScreen);
        assert_eq!(
            action_for(ButtonEvent::DoubleTap),
            ButtonAction::BlueduckyInject
        );
        assert_eq!(action_for(ButtonEvent::LongHold), ButtonAction::Shutdown);
    }

    #[test]
    fn blueducky_is_on_double_tap_so_a_stray_single_tap_cannot_inject() {
        // Moving BLE injection off single tap is a safety property, not a
        // preference: a stray tap must never transmit.
        assert_ne!(
            action_for(ButtonEvent::SingleTap),
            ButtonAction::BlueduckyInject
        );
        // Nor may a stray tap power the unit off mid-session.
        assert_ne!(action_for(ButtonEvent::SingleTap), ButtonAction::Shutdown);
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
struct InternetTrigger {
    last_fired: Option<u64>,
    was_online: bool,
}

/// How often the hook fires while connectivity persists.
const INTERNET_HOOK_CADENCE_SECS: u64 = 60;

impl InternetTrigger {
    fn new() -> Self {
        Self::default()
    }

    /// `now_secs` is monotonic seconds since process start.
    fn should_fire(&mut self, online: bool, now_secs: u64) -> bool {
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

/// CPU temperature in Celsius from the kernel thermal zone (Linux/Pi). Returns
/// `None` off-device (e.g. the Windows dev host) or if the sysfs node is
/// absent -- the info band then just omits the temp. Cheap: one small file
/// read, only called on the ~1s display tick in image-face mode.
fn read_cpu_temp_c() -> Option<f32> {
    let raw = std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp").ok()?;
    let milli: f32 = raw.trim().parse().ok()?;
    Some(milli / 1000.0)
}

/// 1-minute CPU load average from `/proc/loadavg` (Linux/Pi). `None` off-device.
fn read_loadavg1() -> Option<f32> {
    let raw = std::fs::read_to_string("/proc/loadavg").ok()?;
    raw.split_whitespace().next()?.parse().ok()
}

/// Used-memory percentage from `/proc/meminfo` (`(Total-Available)/Total`).
/// `None` off-device or if the fields are absent.
fn read_mem_percent() -> Option<f32> {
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

/// Short action code for the e-ink mode slot from the blueducky state
/// file, but ONLY while the last attempt is fresh (<60s) -- otherwise the
/// slot falls back to AUTO. `RL{n}` = n successful rickrolls (the
/// persistent counter, capped at 99 to fit the 4-char slot at x=225);
/// `ERR` = last inject failed; `NONE` = scan found no targets; `SND` =
/// inject in progress. `None` when the state file is absent/unparseable
/// (also covers the Windows dev box) or the attempt is stale. One small
/// file read per ~1s display tick, same cost class as the readers above.
fn blueducky_mode_code() -> Option<String> {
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    // BlueDucky subcommand mode: run and exit before any daemon init
    // (no logging, no bettercap, no display). The CLI self-gates on
    // `[plugins.blueducky].enabled`, so a disabled plugin is a fast no-op.
    if let Some(Command::Blueducky { cmd }) = &args.cmd {
        let code = blueducky::run_cli(cmd, &args.config).await?;
        std::process::exit(code);
    }

    if let Some(Command::PotfileMerge { input, potfile }) = &args.cmd {
        let raw = std::fs::read_to_string(input)
            .map_err(|e| anyhow::anyhow!("reading wpa-sec download {input}: {e}"))?;
        let path = std::path::Path::new(potfile);
        // NOT `unwrap_or_else(|_| empty())`: `load` already returns Ok(empty)
        // for a missing file, so swallowing an error here would discard every
        // credential recovered so far and then overwrite the file with only
        // whatever this one download happened to contain.
        let mut pot = pwncore::potfile::Potfile::load(path)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let added = pot.merge_raw(&raw, now);
        pot.persist()?;
        println!(
            "merged {} new credential(s), {} total",
            added,
            pot.entries().len()
        );
        std::process::exit(0);
    }

    // Config has to load before logging is initialized -- the log file
    // path comes from `config.toml`'s `[main.log] path`. Previously
    // logging was initialized first, unconditionally to stdout only, so
    // that config value was silently never honored: no file was ever
    // created there, no matter what config.toml said.
    let mut config = load_config(&args.config).await?;
    if let Some(iface) = args.interface {
        config.main.iface = iface;
    }
    // Environment overrides for the bettercap connection. Lets a containerized
    // deploy (and the `tools/parity` simulation harness) point the daemon at a
    // bettercap on another host without editing config.toml -- the parity
    // docker-compose sets BETTERCAP_HOSTNAME/BETTERCAP_PORT expecting exactly
    // this, so without it the harness could never actually reach the mock.
    if let Ok(h) = std::env::var("BETTERCAP_HOSTNAME") {
        if !h.is_empty() {
            config.bettercap.hostname = h;
        }
    }
    if let Ok(p) = std::env::var("BETTERCAP_PORT") {
        if let Ok(p) = p.parse::<u16>() {
            config.bettercap.port = p;
        }
    }
    if let Ok(u) = std::env::var("BETTERCAP_USERNAME") {
        if !u.is_empty() {
            config.bettercap.username = u;
        }
    }
    if let Ok(pw) = std::env::var("BETTERCAP_PASSWORD") {
        if !pw.is_empty() {
            config.bettercap.password = pw;
        }
    }
    let manual = args.manual;

    // Non-rotating (exact filename, no date suffix) so this matches the
    // literal path config.toml (and other tooling expecting to find it
    // there, e.g. the `logtail` Lua plugin) specifies -- tracing-
    // appender's rotating writers append a date suffix to the filename
    // instead, which would silently break anything reading the plain
    // path. `config.toml`'s `[main.log.rotation]` size-based rotation
    // isn't implemented here (a real, separate follow-up); logging to a
    // real file that actually exists is strictly better than the
    // previous stdout-only behavior even without it.
    let log_path = std::path::Path::new(&config.main.log.path);
    let log_dir = log_path.parent().filter(|p| !p.as_os_str().is_empty());
    let log_file_name = log_path
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or("pwnghost.log");
    if let Some(dir) = log_dir {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("warning: could not create log directory {dir:?}: {e}");
        }
    }
    let file_appender = tracing_appender::rolling::never(
        log_dir.unwrap_or_else(|| std::path::Path::new(".")),
        log_file_name,
    );
    let (non_blocking_file, _log_guard) = tracing_appender::non_blocking(file_appender);

    // Initialize logging: journal (stdout, systemd captures this via
    // StandardOutput=journal) and the real log file, together.
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(&args.log_level))
        .with_writer(std::io::stdout.and(non_blocking_file))
        .init();

    // With the release profile now panic="unwind" (not "abort" -- see
    // Cargo.toml's comment), a panic in a spawn_blocking/spawned task
    // unwinds into a catchable JoinError instead of killing the process,
    // but by default still prints nothing but a bare Rust panic message
    // to stderr, which StandardOutput=journal captures separately from
    // our own tracing-formatted lines. Route it through tracing::error!
    // too so a panic shows up structured, correlated with the rest of
    // the log, and searchable the same way any other error is -- this is
    // what a bare SIGABRT (the old panic="abort" behavior) could never
    // give us.
    std::panic::set_hook(Box::new(|panic_info| {
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "<unknown location>".to_string());
        let payload = panic_info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| {
                panic_info
                    .payload()
                    .downcast_ref::<String>()
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "<non-string panic payload>".to_string());
        tracing::error!(target: "panic", %location, %payload, "panic occurred");
    }));

    info!("Starting PWNGHOST-RS v{}", env!("CARGO_PKG_VERSION"));

    // Boot-partition control file + breadcrumb trail. Read first, before any
    // subsystem is touched, so the switches are in effect for everything below
    // and the trail records how far we get even if the box hangs hard.
    bootcfg::begin_trail();
    bootcfg::breadcrumb(&format!(
        "start: pwnghost-rs v{}",
        env!("CARGO_PKG_VERSION")
    ));
    let boot_cfg = bootcfg::BootCfg::load();
    info!(
        "Boot config: display={} fw_monitor={} healer_rebuild={}",
        boot_cfg.display, boot_cfg.fw_monitor, boot_cfg.healer_rebuild
    );
    bootcfg::breadcrumb(&format!(
        "bootcfg: display={} fw_monitor={} healer_rebuild={}",
        boot_cfg.display, boot_cfg.fw_monitor, boot_cfg.healer_rebuild
    ));

    // Persistent unit identity (Workstream D1): generated once, on first
    // boot, and reused forever after -- gives this unit a stable
    // fingerprint independent of its MAC address, and something a future
    // grid/mesh integration can build real identity on top of (see
    // `agent::identity`'s doc comment). Not yet consumed by anything else
    // in this build; logging it is the visible, testable part of "stable
    // across reboots" today.
    match agent::Identity::load_or_generate("/var/lib/pwnghost/identity.key").await {
        Ok(identity) => info!("Unit identity fingerprint: {}", identity.fingerprint()),
        Err(e) => warn!("Failed to load/generate unit identity: {}", e),
    }

    // Apply firmware patches on first boot
    if args.patch_firmware {
        info!("Applying firmware patches...");
        apply_on_first_boot(&PathBuf::from("/lib/firmware/brcm")).await?;
    }

    // Firmware crash monitor. OFF unless explicitly enabled on the boot
    // partition -- see `bootcfg::BootCfg::fw_monitor` for why: this is not a
    // filesystem poll despite its `firmware_dir` argument, it drives raw SDIO
    // firmware-RAM transactions through the nexmon brcmfmac netlink interface,
    // starting immediately at startup while `monstart` may still be creating
    // the monitor interface.
    if boot_cfg.fw_monitor {
        warn!("Firmware crash monitor ENABLED via boot partition (raw SDIO access)");
        bootcfg::breadcrumb("fw-monitor: enabled, spawning");
        let fw_dir = PathBuf::from("/lib/firmware/brcm");
        tokio::spawn(async move {
            if let Err(e) = fw_patcher::run_monitor(&fw_dir).await {
                warn!("Firmware crash monitor exited with error: {}", e);
            }
        });
    } else {
        info!("Firmware crash monitor disabled (default; set fw_monitor=1 in pwnghost.conf to enable)");
    }
    bootcfg::breadcrumb("fw-monitor: decided");

    // Capture pipeline directory: bettercap (Phase 1's capture backend --
    // replaces AngryOxide, which cannot capture on this hardware at all;
    // see `bettercap` crate's doc comment) writes one real PCAPNG-format
    // file per AP directly into this directory once `wifi.handshakes.file`
    // is pointed at it with `aggregate=false` (confirmed directly from
    // bettercap's Go source, `modules/wifi/wifi_recon_handshakes.go`).
    // `CaptureManager` (unchanged from the AngryOxide era) validates
    // candidates with `hcxpcapngtool` and moves confirmed handshakes into
    // the final handshakes directory.
    let staging_dir = PathBuf::from("/var/tmp/pwnghost/bettercap-output");
    let handshakes_dir = config.main.handshakes_dir();

    let capture_manager = agent::CaptureManager::new(staging_dir.clone(), handshakes_dir);
    if let Err(e) = capture_manager.init().await {
        warn!("Failed to initialize capture manager directories: {}", e);
    }

    // bettercap runs as its own systemd unit (real pwnagotchi's own
    // architecture: `pwnagotchi/bettercap.py`'s `Client` talks to a
    // separately-running bettercap process over this exact REST API) --
    // we only need a client, not a process handle. Bootstrap it for
    // autonomous recon + real per-AP handshake capture, matching real
    // pwnagotchi's own bettercap bootstrap commands. Retried with backoff
    // since bettercap's own startup (and its `ExecStartPre=monstart`
    // nexmon monitor-mode bring-up) can take a few seconds longer than
    // this service's own startup.
    let bc = bettercap::BettercapClient::new(
        &config.bettercap.hostname,
        config.bettercap.port,
        &config.bettercap.username,
        &config.bettercap.password,
    );
    // Bettercap bootstrap command (idempotent): sets the handshake output
    // file, disables aggregation, applies the RSSI floor, and -- critically --
    // turns recon ON. `wifi.rssi.min` mirrors real pwnagotchi's own bettercap
    // bootstrap (`Agent._reset_wifi_settings`). Hoisted to function scope so
    // the main poll loop can RE-ASSERT it whenever bettercap (re)connects:
    // bettercap runs as its own `Restart=always` systemd unit, so if it starts
    // late or restarts after this initial bootstrap window, recon would
    // otherwise stay OFF forever and the agent would perceive zero APs for the
    // rest of its uptime -- a silent "boots but never pwns" failure.
    let bootstrap_cmd = format!(
        "set wifi.handshakes.file {}; set wifi.handshakes.aggregate false; set wifi.rssi.min {}; wifi.recon on",
        staging_dir.display(),
        config.personality.min_rssi
    );
    // Whether the last bettercap interaction succeeded. Seeded from the initial
    // bootstrap so the poll loop can detect an offline->online transition and
    // re-run `bootstrap_cmd` (re-enabling recon) exactly once per reconnect.
    let mut bettercap_reachable;
    // Latched once bettercap has answered anything at all. Gates crash
    // accounting so pre-first-contact startup noise can't drive the healer.
    let mut bettercap_ever_reachable;
    {
        let mut last_err = None;
        for attempt in 1..=10u32 {
            match tokio::task::spawn_blocking({
                let bc = bc.clone();
                let cmd = bootstrap_cmd.clone();
                move || bc.run_command(&cmd)
            })
            .await
            {
                Ok(Ok(())) => {
                    info!("bettercap bootstrap succeeded (attempt {attempt})");
                    last_err = None;
                    break;
                }
                Ok(Err(e)) => last_err = Some(e),
                Err(join_err) => last_err = Some(anyhow::anyhow!("{join_err}")),
            }
            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
        }
        bettercap_reachable = last_err.is_none();
        bettercap_ever_reachable = bettercap_reachable;
        bootcfg::breadcrumb(&format!(
            "bettercap: bootstrap finished (reachable={bettercap_reachable})"
        ));
        if let Some(e) = last_err {
            warn!(
                "bettercap bootstrap failed after 10 attempts, continuing anyway \
                 (recon/capture won't work until bettercap is reachable): {}",
                e
            );
        }
    }

    // Initialize radio manager
    let mut radio = RadioManager::new(config.main.iface.clone());

    // Initialize display if enabled. A display/hardware-wiring problem (wrong
    // SPI path, wrong GPIO chip, a pin that doesn't match the physical HAT)
    // must never take down the rest of the agent -- WiFi scanning, capture,
    // healing, and the web UI are all independent of whether the e-ink panel
    // is working, and a device that's otherwise fully functional shouldn't
    // crash-loop just because its screen doesn't light up.
    bootcfg::breadcrumb("display: constructing driver");
    let mut display = if config.ui.display.enabled && boot_cfg.display {
        let disp_cfg = ui::display::DisplayConfig {
            rotation: match config.ui.display.rotation {
                90 => ui::display::DisplayRotation::Rotate90,
                180 => ui::display::DisplayRotation::Rotate180,
                270 => ui::display::DisplayRotation::Rotate270,
                _ => ui::display::DisplayRotation::Rotate0,
            },
            display_type: ui::display::DisplayType::from_config_str(
                &config.ui.display.display_type,
            ),
            invert: config.ui.display.invert,
            faces_png: config.ui.faces.png,
            faces_image_dir: config.ui.faces.image_dir.clone(),
            ..Default::default()
        };
        match Display::new(disp_cfg) {
            Ok(d) => Some(d),
            Err(e) => {
                error!(
                    "Failed to construct display driver, continuing without a display: {}",
                    e
                );
                None
            }
        }
    } else {
        None
    };

    // Initialize web server if enabled
    let web_server = if config.ui.web.enabled {
        Some(WebServer::new(ui::web::WebConfig::default()))
    } else {
        None
    };
    // Keep a handle to the shared app state before `web_server` is consumed
    // by `serve()` below, so the tick loop can push live updates to it.
    let web_state = web_server.as_ref().map(|w| w.state());
    // `AppState::default()` starts with `PwnConfig::default()`, not the
    // config actually loaded above -- `/api/config` (and the web UI's
    // config viewer) would otherwise always show defaults regardless of
    // what's really in config.toml. `config_path` is what `update_config`
    // writes back to.
    if let Some(ref state_arc) = web_state {
        let mut state = state_arc.write().await;
        state.config = config.clone();
        state.config_path = args.config.clone();
    }

    // Webhook channel: bridges web server requests to the agent's main
    // loop thread, where `PluginManager` lives. Buffer 32 requests to
    // absorb brief bursts without backpressuring the HTTP handler.
    let (webhook_tx, mut webhook_rx) = tokio::sync::mpsc::channel::<WebhookRequest>(32);
    if let Some(ref state_arc) = web_state {
        let mut state = state_arc.write().await;
        state.webhook_tx = Some(webhook_tx);
    }

    // Create agent
    let mut agent = Agent::new(agent::Personality::new(config.personality.clone().into()));
    // Honour the boot-partition switch for the destructive SoftRecover layer.
    // Default is off; enabling it requires editing pwnghost.conf on the boot
    // partition. See `bootcfg::BootCfg::healer_rebuild`.
    agent.set_healing_config(agent::HealingConfig {
        enable_interface_rebuild: boot_cfg.healer_rebuild,
        ..Default::default()
    });
    if boot_cfg.healer_rebuild {
        warn!("Healer SoftRecover interface rebuild ENABLED via boot partition (unloads brcmfmac)");
    }
    // Seed the web UI's handshake list from what's already on disk, so the
    // dashboard shows previously captured handshakes immediately instead of
    // starting empty on every restart and only ever showing what this one
    // process happened to catch.
    if let Some(ref state_arc) = web_state {
        match capture_manager.load_existing().await {
            Ok(existing) if !existing.is_empty() => {
                info!("Loaded {} existing handshakes from disk", existing.len());
                state_arc.write().await.handshakes_list = existing;
            }
            Ok(_) => {}
            Err(e) => warn!("Could not load existing handshakes: {}", e),
        }
    }
    agent.capture_manager = Some(Arc::new(capture_manager));
    // Previously never consulted at all -- see `Agent::is_whitelisted`'s
    // doc comment for the real-world consequence this had.
    agent.whitelist = config.main.whitelist.clone();

    // Constrain hopping to channels this adapter's regulatory domain actually
    // permits. The hop set used to be a hardcoded 1-13; on the flashed
    // `REGDOMAIN=US` card that produced 195 `Channel is disabled` errors from
    // bettercap in one short run, each burning a full `hop_recon_time` on a
    // channel the kernel would never allow. `personality.channels` narrows it
    // further if set; detection failure leaves the built-in order untouched.
    {
        let detected = detect_supported_channels().await;
        let configured = &config.personality.channels;
        let allowed: Option<Vec<u8>> = match (detected, configured.is_empty()) {
            (Some(d), true) => Some(d),
            // Intersect: config may narrow the adapter's set, never widen it
            // past what the regulatory domain permits.
            (Some(d), false) => Some(
                configured
                    .iter()
                    .copied()
                    .filter(|c| d.contains(c))
                    .collect(),
            ),
            (None, false) => Some(configured.clone()),
            (None, true) => None,
        };
        match allowed {
            Some(list) if !list.is_empty() => {
                info!("channel hop set: {:?}", list);
                agent.set_channels(&list);
            }
            _ => warn!(
                "could not determine usable channels; keeping default hop order {:?}",
                agent.channels()
            ),
        }
    }

    // Load Lua plugins: built-ins (embedded via `include_str!`) plus any
    // user plugins found under `config.main.custom_plugins`.
    match agent::PluginManager::load(&config).await {
        Ok(mgr) => {
            info!("Loaded {} Lua plugin(s)", mgr.list_plugins().len());
            agent.plugins = mgr;
        }
        Err(e) => warn!("Failed to load plugins, continuing without them: {}", e),
    }

    // Load the RL agent: uses a trained model if one is present on disk,
    // otherwise falls back to the heuristic policy. `rl_agent::init_agent`
    // already implements that fallback - the only thing missing before was
    // ever calling it, which left `agent.rl_agent` permanently `None`.
    let model_path = PathBuf::from("/etc/pwnghost/models/rl_model.safetensors");
    let using_model = model_path.exists();
    let rl_config = rl_agent::RlAgentConfig {
        model_path: if using_model {
            Some(model_path.to_string_lossy().to_string())
        } else {
            None
        },
        ..rl_agent::RlAgentConfig::default()
    };
    match rl_agent::init_agent(&rl_config) {
        Ok(rl) => {
            agent.rl_agent = Some(Arc::new(RwLock::new(rl)));
            // Only let the RL policy *drive* action selection when a genuinely
            // trained model is loaded. With no model, `init_agent` falls back
            // to an epsilon=1.0 (100% random) bandit; letting it drive makes a
            // freshly-flashed device flail at random and almost never mount a
            // sustained deauth/associate campaign, unlike real pwnagotchi's
            // deterministic threshold model. Deterministic heuristic drives by
            // default; the bandit still learns in the background (rewards fed
            // via `observe_rl_reward`) so it's ready if a model is later added.
            agent.rl_drives_actions = using_model;
            info!(
                "RL agent ready ({}, action selection: {})",
                if using_model {
                    "trained model"
                } else {
                    "heuristic policy"
                },
                if using_model {
                    "RL-driven"
                } else {
                    "deterministic heuristic"
                }
            );
        }
        Err(e) => warn!(
            "Failed to initialize RL agent, continuing with heuristic-only decisions: {}",
            e
        ),
    }

    // Recovery: restore progress (xp/level/handshake+pmkid counts, per-AP
    // bond encounters, the RL policy's learned Q-values) from a prior run,
    // so a device's progression survives a reboot instead of resetting to
    // zero every power cycle. `RecoveryManager`/`RecoveryState` and the RL
    // policy's `export_state`/`import_state` were all fully implemented and
    // unit-tested but never actually wired up before - this is the fix.
    // Lives under /var/lib/pwnghost, not the zram-backed /var/log or
    // /var/tmp (see SPEC.md's SD-card-longevity design) since this is
    // exactly the state we want to survive a reboot/power loss.
    let mut recovery_manager =
        agent::recovery::RecoveryManager::new("/var/lib/pwnghost/recovery.json", 300);
    if let Err(e) = recovery_manager.load().await {
        warn!(
            "Failed to load recovery state (starting fresh, this is expected on first boot): {}",
            e
        );
    }
    recovery_manager.apply_to_agent(&mut agent);
    agent.personality.update_on_reboot();

    // Mesh manager: advertises our own state via `build_mesh_ie` (for
    // whatever embeds it into beacons/probe responses) and prunes stale
    // peers each tick. NOTE: nothing calls `update_peer()` with real data
    // yet - that requires parsing vendor IEs out of raw beacon/probe-
    // response frames, which bettercap's REST API doesn't expose either
    // (it's a real-AP/client list, not raw 802.11 management frames) --
    // this is a separate, not-yet-decided mesh workstream (see
    // REWORK_PLAN.md), independent of the Phase 1 capture-backend switch.
    // `MeshManager` is fully implemented and unit-tested; wiring a real
    // IE-capture source later just means calling
    // `update_peer()` from that source.
    let our_mac = read_iface_mac(&config.main.iface);
    let mesh_manager = agent::MeshManager::new(our_mac, config.main.name.clone());

    // Start web server in background
    if let Some(web) = web_server {
        let addr: std::net::SocketAddr =
            format!("{}:{}", config.ui.web.address, config.ui.web.port).parse()?;
        tokio::spawn(async move {
            if let Err(e) = web.serve(addr).await {
                error!("Web server error: {}", e);
            }
        });
    }

    // Initialize display. See the comment above: a real hardware/wiring
    // failure here (never verified against real silicon -- see
    // ui::display::hardware's module docs) must disable the display, not
    // crash the whole agent. Check `journalctl -u pwnghost-rs` for the exact
    // error if the e-ink panel doesn't light up.
    if let Some(d) = display.as_ref() {
        bootcfg::breadcrumb("display: init() entering (SPI/GPIO, BUSY-line poll)");
        if let Err(e) = d.init().await {
            error!(
                "Display hardware init failed, continuing without a display: {:?}",
                e
            );
            display = None;
        }
        bootcfg::breadcrumb("display: init() returned");
    } else {
        bootcfg::breadcrumb("display: skipped (disabled)");
    }

    // Main loop
    bootcfg::breadcrumb("main loop: entering");
    info!("Entering main loop");
    agent.start();

    let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(
        config.agent.epoch_duration,
    ));
    // Display refresh, decoupled from the (much slower, `epoch_duration`-
    // paced) agent tick above -- confirmed on real hardware that tying
    // the display to the epoch interval directly made it feel static
    // compared to real pwnagotchi, which redraws roughly once a second
    // (`ui.fps=1` is the common e-ink default there) regardless of how
    // often the underlying recon/decision cycle actually runs. 1s
    // matches that convention; this project has no `ui.fps` config knob
    // yet to make it tunable. `latest_face` is the only piece of drawn
    // state that can't be safely recomputed outside `agent.tick()`
    // (calling it again here would double-advance epoch state) --
    // everything else the fast tick draws (stats, phrase, aps, mode,
    // friend) is cheap and side-effect-free to recompute every second.
    let mut display_interval = tokio::time::interval(tokio::time::Duration::from_secs(1));
    let mut latest_face: &str = agent::faces::face_for_mood(agent.current_mood());
    // Counter driving the per-second face "looking around" animation (see
    // `animated_face`). Real pwnagotchi's idle screen feels alive because
    // the face alternates gaze direction roughly every second during recon;
    // our epoch tick is far slower than 1s, so without animating here the
    // face would sit frozen between epochs.
    let mut display_tick: u64 = 0;
    // Dirty-tracking snapshot for the e-ink display.  We skip
    // `d.update(true)` when nothing semantically meaningful changed
    // (uptime and the blinking-name cursor change every second but
    // don't warrant a display refresh -- every partial refresh still
    // contributes to e-ink panel wear).  A forced refresh runs every
    // 30 ticks so the screen never looks hung if the user glances at
    // it, even when the endpoint is in a quiet environment.
    #[derive(Default, Clone, PartialEq)]
    struct DisplaySnap {
        channel: u8,
        aps: usize,
        mood: String,
        phrase: String,
        handshakes: u32,
        total: u32,
        level: u32,
        xp: u32,
        friend: Option<(String, String)>,
        // The animated gaze face. Included so the per-second LOOK_R/LOOK_L
        // alternation (see `animated_face`) actually marks the frame dirty and
        // pushes a partial refresh every tick -- matching real pwnagotchi's
        // fps=1 "alive" idle screen. Without this the gaze would animate in the
        // rendered frame but the physical e-ink would only update every 30
        // ticks (the forced-refresh fallback), which read as a static, ghosting
        // panel on real hardware.
        face: String,
        // The mode slot text (MANU/AUTO/blueducky action code). Included so
        // a fresh blueducky action (or its 60s expiry back to AUTO) pushes
        // a panel refresh instead of waiting for the 30-tick forced one.
        mode: String,
    }
    let mut last_display = DisplaySnap::default();
    let mut display_force = 0u32;
    let mut was_online = false;
    let mut internet_trigger = InternetTrigger::new();
    let mut previous_peers: Vec<(String, String)> = Vec::new();

    // Main-loop liveness, pinged to systemd from a dedicated task below rather
    // than from a `select!` arm. See the `liveness` module docs for why that
    // distinction is the whole bug.
    let heartbeat = liveness::Heartbeat::new();

    // Mesh peers, fetched from pwngrid on the epoch tick and cached here so the
    // much faster display tick can render them without re-querying.
    let pwngrid_client = Arc::new(pwngrid::PwngridClient::default());
    let mut latest_peers: Vec<pwncore::Peer> = Vec::new();

    // Periodic recovery save, throttled to `recovery_manager.save_interval()`
    // (real wall-clock time, independent of the epoch tick rate) rather than
    // every tick, since /var/lib/pwnghost lives on the SD card, not zram.
    let mut recovery_save_interval = tokio::time::interval(recovery_manager.save_interval());
    recovery_save_interval.tick().await; // first tick fires immediately; skip it

    // Poll bettercap for the live AP/client list (the agent's "eyes" --
    // previously always empty; see `agent::Agent::aps_count`'s doc comment
    // from the AngryOxide era) and scan for new capture files, decoupled
    // from the slow epoch tick so a handshake gets processed within a few
    // seconds of bettercap writing it, not up to a full epoch later.
    let mut bettercap_poll_interval = tokio::time::interval(tokio::time::Duration::from_secs(3));

    // Tell systemd (Type=notify) that startup is complete, now that the
    // agent/AO/display/web are all initialized and we're about to enter the
    // main loop. No-op if not running under systemd.
    bootcfg::breadcrumb("systemd: sending READY=1");
    if let Err(e) = sd_notify::ready() {
        warn!("sd_notify READY=1 failed: {}", e);
    }

    // Watchdog pinger. Independent of main-loop scheduling on purpose: it keeps
    // beating while the loop is busy inside a long-but-bounded arm, and goes
    // silent (letting systemd restart us) only once the loop has genuinely not
    // iterated for `MAIN_LOOP_STALL_LIMIT_SECS`. The `error!` names the arm that
    // was in flight, so the next occurrence is diagnosable from one log line
    // instead of another blind flash cycle.
    {
        let heartbeat = heartbeat.clone();
        tokio::spawn(async move {
            let mut ping_interval = tokio::time::interval(tokio::time::Duration::from_secs(15));
            let mut reported_stall = false;
            loop {
                ping_interval.tick().await;
                let stalled = heartbeat.stalled_for_secs();
                if stalled <= liveness::MAIN_LOOP_STALL_LIMIT_SECS {
                    if reported_stall {
                        info!("main loop recovered after {}s stall", stalled);
                        reported_stall = false;
                    }
                    if let Err(e) = sd_notify::watchdog() {
                        warn!("sd_notify WATCHDOG=1 failed: {}", e);
                    }
                } else if !reported_stall {
                    reported_stall = true;
                    error!(
                        "main loop stalled {}s in arm `{}` (limit {}s) -- withholding \
                         systemd watchdog ping; systemd will restart the service if \
                         this does not clear",
                        stalled,
                        heartbeat.current_arm(),
                        liveness::MAIN_LOOP_STALL_LIMIT_SECS
                    );
                }
            }
        });
    }

    // Real pwnagotchi fires plugins' `on_ready` once at startup, after
    // everything else is up -- previously the only hook ever invoked was
    // `on_epoch`, so plugins needing one-time setup (grid announcing this
    // unit, webcfg priming state, etc.) never got a chance to run it.
    if let Err(e) = agent.plugins.on_ready().await {
        warn!("Plugin on_ready hook failed: {}", e);
    }

    // Physical button (PiSugar S). Gated by both the config section and the
    // boot-partition kill switch, so a watcher misbehaving in the field can be
    // silenced without a reflash.
    let mut screen_state = ui::display::screens::ScreenState::new(
        config
            .plugins
            .get("wpa_sec")
            .map(|p| p.enabled)
            .unwrap_or(false),
    );

    let mut button_rx = if boot_cfg.buttons && config.buttons.enabled {
        match buttons::spawn_watcher(&config.buttons) {
            Ok(rx) => {
                info!("button input active on GPIO{}", config.buttons.pin);
                Some(rx)
            }
            Err(e) => {
                // Loud, not silent. The previous Lua watcher failed silently
                // when it could not claim the line, so the button just never
                // worked and nothing in any log said why.
                error!("button input unavailable: {:#}", e);
                None
            }
        }
    } else {
        None
    };

    loop {
        heartbeat.beat();
        tokio::select! {
            Some(event) = async {
                match button_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    // No watcher: park this arm forever rather than spinning
                    // the select loop on an immediately-ready None.
                    None => std::future::pending().await,
                }
            } => {
                handle_button_event(event, &mut screen_state, &display, &agent).await;
            }
            _ = bettercap_poll_interval.tick() => {
                heartbeat.enter(liveness::Arm::BettercapPoll);
                // Real perception: pull bettercap's live AP+client list and
                // feed it to the agent. Previously `agent.aps` was only
                // ever populated by tests (AngryOxide exposed no such data
                // over its CLI/stdout interface), so targeting/mood/RL
                // features always saw an empty world; this is the fix.
                let bc_for_session = bc.clone();
                // Bound the join: `wifi_session` runs in a blocking thread
                // and ureq has its own 10s connect/read timeout, but a
                // socket wedged at the kernel level (or a blocking-pool
                // thread stuck behind a previous hang) can defeat that and
                // starve this `select!` arm past the 45s systemd watchdog
                // limit -- the watchdog tick below only fires when control
                // returns to the top of the loop. Cap the whole join so a
                // stuck bettercap can never take down the service.
                const BETTERCAP_JOIN_TIMEOUT: std::time::Duration =
                    std::time::Duration::from_secs(20);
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
                        // Bettercap answered: healthy heartbeat. Feeds the
                        // Healer's 6-layer state machine (`check_healing`
                        // below), which was otherwise permanently inert --
                        // `report_crash`/`report_alive` were fully
                        // implemented but never called from any real
                        // failure path, so the crash-window never had
                        // anything in it and `decide()` could never
                        // escalate past `FwWatchdog`.
                        agent.report_alive();
                        bettercap_ever_reachable = true;
                        // Recon self-heal: if bettercap was unreachable and has
                        // just come back (late start, or a `Restart=always`
                        // cycle after our initial bootstrap window), re-run the
                        // bootstrap so recon is turned back ON. Without this a
                        // post-bootstrap bettercap restart leaves recon OFF for
                        // the rest of uptime and the device silently never sees
                        // an AP again -- a prime "boots but never pwns" cause.
                        if !bettercap_reachable {
                            info!("bettercap reachable again -- re-asserting recon bootstrap");
                            let bc_boot = bc.clone();
                            let cmd = bootstrap_cmd.clone();
                            // Same bounding rationale as the poll above: a
                            // wedged socket must not be able to starve this
                            // `select!` arm past the systemd watchdog limit.
                            let join = tokio::task::spawn_blocking(move || bc_boot.run_command(&cmd));
                            let boot_result = tokio::time::timeout(
                                BETTERCAP_JOIN_TIMEOUT,
                                join,
                            )
                            .await;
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
                        }
                        bettercap_reachable = true;
                        let aps = session.to_pwncore();
                        // Diagnostic bisect point (reboot-loop investigation):
                        // the wedge signature observed in syslog is a bettercap
                        // GET 200 then total silence until SIGABRT -- this log
                        // marks that the poll body survived the GET and reached
                        // the state-write, distinguishing "stuck in state
                        // write/broadcast/plugins" from "stuck in process_new".
                        debug!("bettercap poll ok: {} aps decoded", aps.len());
                        if let Some(ref state_arc) = web_state {
                            state_arc.write().await.aps = aps.clone();
                        }
                        let new_aps = agent.update_aps(aps);
                        // Live activity feed: previously `WebSocketManager::
                        // broadcast_activity` was fully implemented but never
                        // called from anywhere, so the WebUI's "Live activity"
                        // panel stayed on its static placeholder forever no
                        // matter how much real capture activity happened.
                        if let Some(ref state_arc) = web_state {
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
                        // Only a failure AFTER bettercap has answered at least
                        // once is evidence of a real fault. Before first
                        // contact it just means bettercap is still starting:
                        // it's a separate unit whose own ExecStartPre
                        // (`monstart`) has to bring `wlan0mon` up first, and on
                        // a Zero 2W that routinely outlasts our bootstrap
                        // window. Counting those as crashes made the healer
                        // escalate roughly a minute into EVERY boot, purely
                        // from startup ordering -- see `HealingConfig::
                        // enable_interface_rebuild` for what that escalation
                        // then did to the board.
                        if bettercap_ever_reachable {
                            agent.report_crash();
                        } else {
                            debug!("bettercap has not answered yet; not counting as a crash");
                        }
                        // Mark unreachable so the next successful poll re-runs
                        // the bootstrap and re-enables recon (see above).
                        bettercap_reachable = false;
                    }
                    Err(join_err) => {
                        warn!("bettercap wifi_session task panicked: {}", join_err);
                        if bettercap_ever_reachable {
                            agent.report_crash();
                        }
                        bettercap_reachable = false;
                    }
                }

                // A real per-AP handshake file may have appeared in the
                // staging dir since the last poll: run the capture pipeline
                // (hcxpcapngtool validation + move-to-final) and attribute
                // the result to the real AP it extracts the BSSID for.
                // File-appearance stays the authoritative capture signal
                // (matches the honest, non-fabricated design this project
                // already used for AngryOxide -- we don't need bettercap's
                // websocket event stream for this).
                if let Some(cm) = agent.capture_manager.clone() {
                    // Bound the capture pipeline: `process_new` runs
                    // `hcxpcapngtool` as a subprocess with no timeout of its
                    // own (crates/agent/src/capture.rs::extract_handshake),
                    // and a wedged subprocess must not be able to starve this
                    // `select!` arm past the systemd watchdog limit -- same
                    // bounding rationale as the bettercap join above.
                    const CAPTURE_PROCESS_TIMEOUT: std::time::Duration =
                        std::time::Duration::from_secs(30);
                    let process_result = tokio::time::timeout(
                        CAPTURE_PROCESS_TIMEOUT,
                        cm.process_new(),
                    )
                    .await;
                    match process_result {
                        Ok(handshakes_result) => match handshakes_result {
                            Ok(handshakes) => {
                                for hs in handshakes {
                                info!(
                                    "Captured handshake: {} ({:?})",
                                    hs.bssid, hs.handshake_type
                                );
                                agent.mark_handshake_captured(hs.bssid);
                                // Feeds the on-screen/web "PWND" per-epoch
                                // counter -- previously only ever bumped
                                // from `Agent::handle_event`'s AngryOxide
                                // `HandshakeFileWritten` branch, which
                                // nothing calls now that bettercap replaces
                                // AngryOxide (see the capture-manager scan
                                // above), so it has to happen here instead.
                                agent.epoch_tracker.current.track_handshake();

                                if let Some(ref state_arc) = web_state {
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

                                // Enqueue for every upload service that is
                                // enabled, before the plugin hook runs. The
                                // device is almost always offline at capture
                                // time, so the upload itself cannot happen
                                // here -- but the *record* of what is owed
                                // must be durable regardless of whether the
                                // plugin ran or the link was up.
                                {
                                    // Each service wants a DIFFERENT artifact,
                                    // so they cannot share one enqueue call:
                                    //
                                    // * wpa-sec runs its own extraction
                                    //   server-side and wants the raw
                                    //   `.pcapng`.
                                    // * OnlineHashCrack takes hashcat 22000
                                    //   lines directly, so it wants the
                                    //   already-validated `.hc22000`. Queuing
                                    //   the pcap for it would upload a file
                                    //   its API cannot parse.
                                    //
                                    // wigle is deliberately absent: it uploads
                                    // neither file. It builds a CSV row from a
                                    // *live gpsd fix taken at the moment of
                                    // capture*, which no longer exists by the
                                    // time a queue drains, so it spools its own
                                    // rows instead (see wigle.lua).
                                    //
                                    // Note the plugin is named `wpa_sec`
                                    // (underscore) but its queue file is
                                    // `wpa-sec.tsv` (hyphen), matching the
                                    // service's own name and the existing
                                    // `/var/lib/pwnghost/wpa-sec/` directory.
                                    let enabled = |plugin: &str| {
                                        config
                                            .plugins
                                            .get(plugin)
                                            .map(|p| p.enabled)
                                            .unwrap_or(false)
                                    };
                                    let queue_dir = std::path::Path::new(UPLOAD_QUEUE_DIR);
                                    for (plugin, service, artifact) in [
                                        ("wpa_sec", "wpa-sec", hs.pcapng_path.as_str()),
                                        ("ohcapi", "ohcapi", hs.hashcat_path.as_str()),
                                    ] {
                                        if !enabled(plugin) {
                                            continue;
                                        }
                                        if let Err(e) = pwncore::upload_queue::enqueue_for_services(
                                            queue_dir,
                                            &[service],
                                            artifact,
                                        ) {
                                            warn!("upload queue enqueue failed for {service}: {e}");
                                        }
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

                                if let Some(ref state_arc) = web_state {
                                    let ws = state_arc.read().await.ws_manager.clone();
                                    ws.broadcast_handshake(
                                        hs.id.to_string(),
                                        hs.bssid.to_string(),
                                        hs.ssid.clone(),
                                        hs.channel.value(),
                                        format!("{:?}", hs.handshake_type),
                                    );
                                }

                                // Record it in the list `/api/handshakes`
                                // serves. That field was declared on AppState
                                // and read by `get_handshakes`, but nothing in
                                // the entire codebase ever assigned it -- so
                                // the endpoint returned `[]` forever and the
                                // dashboard's handshake table was permanently
                                // empty no matter how many captures landed.
                                // The WebSocket broadcast above only reaches
                                // clients connected at that instant, which is
                                // why a page refresh appeared to "lose" them.
                                if let Some(ref state_arc) = web_state {
                                    state_arc.write().await.handshakes_list.push(hs);
                                }
                            }
                        }
                        Err(e) => warn!("Capture processing failed: {}", e),
                    }
                    Err(_elapsed) => warn!(
                        "Capture processing timed out after {:?} (wedged hcxpcapngtool?)",
                        CAPTURE_PROCESS_TIMEOUT
                    ),
                }
            }
            }
            _ = interval.tick() => {
                heartbeat.enter(liveness::Arm::Epoch);
                let previous_mood = agent.current_mood();

                // Tick agent
                let (face, action) = agent.tick();

                // Mesh: prune stale peers and feed whatever's left into the
                // personality engine (peers affect mood - see
                // `Personality::compute_mood`).
                mesh_manager.cleanup_stale().await;
                // Peers come from pwngrid, the Go mesh daemon. `MeshManager`
                // is a complete mesh-IE codec that nothing ever feeds with
                // real data (see src/pwngrid.rs), so on its own it reports
                // zero peers forever -- which is exactly what the dashboard
                // showed. A missing or stopped pwngrid degrades to "no peers"
                // rather than an error path, so this is safe on a build where
                // the daemon isn't installed.
                const PWNGRID_JOIN_TIMEOUT: std::time::Duration =
                    std::time::Duration::from_secs(5);
                let grid = pwngrid_client.clone();
                let fetched = tokio::time::timeout(
                    PWNGRID_JOIN_TIMEOUT,
                    tokio::task::spawn_blocking(move || grid.peers()),
                )
                .await;
                let peers: Vec<pwncore::Peer> = match fetched {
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
                };
                latest_peers = peers.clone();
                agent.update_peers(peers.clone());

                // Peer diff for on_peer_detected / on_peer_lost
                let current_peers: Vec<(String, String)> = peers
                    .iter()
                    .map(|p| (p.mac.to_string(), p.name.clone()))
                    .collect();
                for peer in &peers {
                    let mac = peer.mac.to_string();
                    if !previous_peers.iter().any(|(m, _)| m == &mac) {
                        agent.plugins.on_peer_detected(&mac, &peer.name, peer.channel);
                    }
                }
                for (prev_mac, prev_name) in &previous_peers {
                    if !current_peers.iter().any(|(m, _)| m == prev_mac) {
                        agent.plugins.on_peer_lost(prev_mac, prev_name);
                    }
                }
                previous_peers = current_peers;

                // Run the on_epoch hook for every loaded Lua plugin, reporting
                // the epoch that just finished (real counts, from history)
                // rather than `epoch_tracker.current`, which `agent.tick()`
                // already replaced with the next epoch's freshly-zeroed
                // state above -- see `EpochTracker::last_completed`'s doc
                // comment. Mirrors real pwnagotchi's own `epoch - 1`
                // adjustment in `Automata.next_epoch()` for the same reason.
                let finished_epoch = agent
                    .epoch_tracker
                    .last_completed()
                    .unwrap_or(&agent.epoch_tracker.current);
                if let Err(e) = agent
                    .plugins
                    .on_epoch(agent.total_epochs().saturating_sub(1), finished_epoch)
                    .await
                {
                    warn!("Plugin on_epoch hook failed: {}", e);
                }

                if let Some(ref state_arc) = web_state {
                    let errors: std::collections::HashMap<String, String> = agent
                        .plugins
                        .list_plugins()
                        .into_iter()
                        .filter_map(|name| {
                            agent.plugins.last_error(&name).map(|e| (name, e))
                        })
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
                // tune_hop_recon_time/tune_min_recon_time/tune_max_recon_time
                // during on_epoch gets its suggestion applied now, clamped
                // by Personality::apply_tuning. tune_requests() iterates a
                // HashMap, so if multiple plugins request conflicting values
                // in the same epoch, which one actually applies is arbitrary
                // -- plugin authors should not rely on load order for
                // precedence (see PluginManager::tune_requests's doc
                // comment).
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

                // Real stats, shared by both the web dashboard below and
                // (recomputed fresh every second) the display-refresh
                // tick further down.
                let stats = agent.personality.stats();
                let mood_str = format!("{:?}", agent.current_mood());
                let phrase = agent.current_phrase().to_string();
                let aps_count = agent.aps_count();
                let cpu_temp = read_cpu_temp();
                let (ram_used_mb, ram_total_mb) = read_ram_usage_mb();
                // Cache the face for the faster, decoupled display-refresh
                // tick below -- `agent.tick()` (which produced it) also
                // advances epoch state, so it can't be safely re-derived
                // outside this slower interval the way the rest of the
                // drawn state can.
                latest_face = face;

                // Push live state to the web UI so the dashboard isn't static.
                if let Some(ref state_arc) = web_state {
                    let mood_changed = previous_mood != agent.current_mood();

                    {
                        let mut state = state_arc.write().await;
                        state.epoch = agent.total_epochs();
                        state.uptime = agent.start.elapsed().as_secs();
                        state.current_channel = agent.current_channel();
                        state.mood = agent.current_mood();
                        state.face = face.to_string();
                        state.phrase = phrase.clone();
                        // The CUMULATIVE total, not `handshakes_this_epoch`.
                        // This used to be the per-epoch counter, which resets
                        // every epoch (15s by default) -- so the dashboard's
                        // handshake count read 0 almost all the time and
                        // "went away on refresh" even though captures were
                        // landing on disk. The per-epoch figure is still the
                        // right thing for the e-ink PWND slot (that matches
                        // pwnagotchi's own display), just not for a status API
                        // that a browser polls at arbitrary moments.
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

                // Execute action. Phase 1: these now drive bettercap for
                // real (`wifi.recon.channel`/`wifi.deauth`/`wifi.assoc`),
                // replacing the AngryOxide era where all three were no-ops
                // (AngryOxide exposed no runtime control channel at all).
                // Commands run via `spawn_blocking` (ureq is a blocking
                // client) so a slow/unreachable bettercap can't stall the
                // main loop.
                // Plugin hooks fire after the bettercap command so plugins
                // see the side-effect as having happened.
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
                        let target_name = if !ssid.is_empty() { ssid.clone() } else { bssid_for_hook.clone() };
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
                        // Surface the attack in the live feed. Deauth and
                        // associate are the agent's main visible activity, and
                        // they only ever went to the log -- so the dashboard's
                        // feed had almost nothing to show between handshakes.
                        if let Some(ref state_arc) = web_state {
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
                        let target_name = if !ssid.is_empty() { ssid.clone() } else { bssid_for_hook.clone() };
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
                        if let Some(ref state_arc) = web_state {
                            let ws = state_arc.read().await.ws_manager.clone();
                            ws.broadcast_activity(
                                "info".to_string(),
                                format!("Associating to {target_name}"),
                            );
                        }
                        // Fire plugin hook.
                        if let Err(e) = agent
                            .plugins
                            .on_association(&bssid_for_hook, &ssid)
                            .await
                        {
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

                // Check healing
                let healing_action = agent.check_healing();
                match healing_action {
                    agent::HealingAction::RestartCapture => {
                        // bettercap now runs as its own systemd unit rather
                        // than a child process we spawn/restart ourselves
                        // (see the bettercap crate's doc comment), so
                        // "restart" here means a soft REST-driven reset of
                        // the wifi module -- toggle recon off/on and
                        // reapply the handshake-capture settings -- rather
                        // than killing the bettercap process.
                        warn!("Healer: Soft-resetting bettercap's wifi module");
                        let bc = bc.clone();
                        let staging = staging_dir.clone();
                        let min_rssi = config.personality.min_rssi;
                        let reset = tokio::task::spawn_blocking(move || {
                            bc.run_command("wifi.recon off")?;
                            bc.run_command(&format!(
                                "set wifi.handshakes.file {}; set wifi.handshakes.aggregate false; set wifi.rssi.min {}; wifi.recon on",
                                staging.display(),
                                min_rssi
                            ))
                        })
                        .await
                        .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
                        if let Err(e) = reset {
                            error!("Failed to soft-reset bettercap: {}", e);
                        }
                    }
                    agent::HealingAction::RebuildInterface => {
                        warn!("Healer: Executing SoftRecover interface rebuild");
                        let iface = config.main.iface.clone();
                        let bc = bc.clone();
                        let staging = staging_dir.clone();
                        let min_rssi = config.personality.min_rssi;
                        tokio::spawn(async move {
                            if let Err(e) = fw_patcher::recovery::rebuild_monitor_interface(&iface).await {
                                error!("SoftRecover interface rebuild failed: {}", e);
                            } else {
                                info!("Interface rebuild complete; re-asserting bettercap bootstrap");
                                let _ = tokio::task::spawn_blocking(move || {
                                    bc.run_command("wifi.recon off")?;
                                    bc.run_command(&format!(
                                        "set wifi.handshakes.file {}; set wifi.handshakes.aggregate false; set wifi.rssi.min {}; wifi.recon on",
                                        staging.display(),
                                        min_rssi
                                    ))
                                }).await;
                            }
                        });
                    }
                    agent::HealingAction::EnterSafeMode => {
                        error!("Healer: Entering safe mode");
                        let _ = radio.switch_to(radio::RadioMode::Safe, None, None, Some("fallback"), Some("fallback")).await;
                    }
                    agent::HealingAction::EnableUsbLifeline => {
                        error!("Healer: Enabling USB lifeline");
                    }
                    agent::HealingAction::None => {}
                }
            }
            _ = display_interval.tick() => {
                heartbeat.enter(liveness::Arm::Display);
                // Redraws every second regardless of the (much slower)
                // agent/epoch cadence above -- matches real pwnagotchi's
                // `ui.fps=1` e-ink convention. Only `latest_face` is
                // cached from the epoch tick; everything else here is
                // cheap and side-effect-free to recompute fresh, so the
                // uptime clock and current stats visibly move every
                // second instead of only when the (much slower) agent
                // tick happens to fire.
                // Advanced outside the `display` guard below: a headless unit
                // still has to reach the connectivity check, and gating the
                // counter on the display meant `display_tick % 30` never became
                // true without a panel. Every other use of this counter lives
                // inside the display branch, so hoisting it changes nothing there.
                display_tick = display_tick.wrapping_add(1);

                // Connectivity check, deliberately OUTSIDE the `display` guard:
                // a headless unit still has to drain its upload backlog.
                if display_tick.is_multiple_of(30) {
                    let online = check_internet().await;
                    if online && !was_online {
                        info!("Internet available");
                    }
                    was_online = online;
                    // Fires on a cadence while online, not merely on the rising
                    // edge. A unit that boots online and stays online used to
                    // fire this exactly once per session, so every handshake
                    // captured afterwards was never drained.
                    if internet_trigger.should_fire(online, agent.start.elapsed().as_secs()) {
                        if let Err(e) = agent.plugins.on_internet_available().await {
                            warn!("Plugin on_internet_available error: {}", e);
                        }
                    }
                }

                // An untouched info screen falls back to the face, so the panel
                // is never left parked on stale data.
                if let Some(screen) = screen_state.poll_auto_return(agent.start.elapsed()) {
                    info!("button: idle, screen -> {:?}", screen);
                }

                // Only redraw the face when the face is what's showing. Without
                // this guard the next status change would silently stomp an
                // info screen the operator is still reading.
                if screen_state.current() != ui::display::screens::Screen::Face {
                    continue;
                }

                if let Some(ref d) = display {
                    // NOTE: no per-tick status "muttering" here. Re-rolling the
                    // phrase every second forced a panel refresh every second
                    // (the "looping too hard on looking around" the stock unit
                    // never does at ui.fps=0). The status line changes only when
                    // the agent sets a new phrase on a real event (mood shift,
                    // deauth/assoc, capture) -- calm and event-driven.
                    let uptime = format_uptime(agent.start.elapsed().as_secs());
                    let stats = agent.personality.stats();
                    let phrase = agent.current_phrase().to_string();
                    let aps_count = agent.aps_count();
                    let mode = if manual {
                        "MANU".to_string()
                    } else {
                        // AUTO slot now doubles as the "what the device just
                        // did" sector: a fresh blueducky action (RL counter /
                        // ERR / NONE / SND) replaces the otherwise-stale AUTO
                        // text for 60s, then it reverts. Manual still wins.
                        blueducky_mode_code().unwrap_or_else(|| "AUTO".to_string())
                    };
                    // Reuse the peer list the epoch arm already fetched from
                    // pwngrid rather than hitting the daemon again on every
                    // ~1s display tick: this arm redraws far more often than
                    // peers can plausibly change, and it must stay well inside
                    // the watchdog budget.
                    let peers = latest_peers.clone();
                    let friend = closest_peer_face_and_line(&peers);
                    // Animate the gaze during passive recon so the idle
                    // screen moves every second like real pwnagotchi,
                    // instead of freezing on `latest_face` until the next
                    // (much slower) epoch tick. Event moods (a capture,
                    // sad/angry/bored, uploading, a friend) are shown as-is
                    // -- they carry real meaning and shouldn't be
                    // overridden by the scan animation. "Good mood" (happy
                    // gaze variant) when peers are nearby or we just caught
                    // something, mirroring real pwnagotchi's
                    // `in_good_mood` gate in its `wait()` loop.
                    let good_mood = !peers.is_empty()
                        || agent.epoch_tracker.current.handshakes_this_epoch > 0;
                    let face = animated_face(
                        agent.current_mood(),
                        latest_face,
                        display_tick,
                        good_mood,
                    );
                    // Image-face mode (custom-faces mod, e.g. pwnachu): the
                    // per-mood PNG to draw instead of the text face, keyed off
                    // the same animated (gaze-alternating) mood so the PNG eyes
                    // move in lockstep with the text path.
                    let face_image: Option<&'static str> = if config.ui.faces.png {
                        Some(
                            animated_mood(agent.current_mood(), display_tick, good_mood)
                                .face_image_name(),
                        )
                    } else {
                        None
                    };
                    // System-info block shown in the right column under the
                    // voice text in image-face mode (like a memtemp/system
                    // plugin's own UI element): CPU load, memory use, temp.
                    // Newline-separated -> one short line each. Channel and
                    // pwned count are deliberately omitted: they already show in
                    // the top bar (CH) and bottom bar (PWND). Only built when
                    // image faces are on.
                    let info_line: Option<String> = if config.ui.faces.png {
                        let mut lines: Vec<String> = Vec::new();
                        if let Some(load) = read_loadavg1() {
                            lines.push(format!("CPU {load:.2}"));
                        }
                        if let Some(mem) = read_mem_percent() {
                            lines.push(format!("MEM {mem:.0}%"));
                        }
                        if let Some(t) = read_cpu_temp_c() {
                            lines.push(format!("TMP {t:.0}C"));
                        }
                        if lines.is_empty() {
                            None
                        } else {
                            // One compact row (drawn beside the XP bar in the
                            // bottom band); layout flattens any newlines too.
                            Some(lines.join("  "))
                        }
                    } else {
                        None
                    };
                    // Blinking name cursor, matching real pwnagotchi's
                    // `_refresh_handler` trailing block that toggles at fps
                    // -- a small always-moving element so the screen never
                    // looks hung even when nothing else changed this second.
                    let name = if display_tick.is_multiple_of(2) {
                        config.main.name.to_string()
                    } else {
                        format!("{}\u{2588}", config.main.name)
                    };
                    // Dirty-track the semantically meaningful state so we
                    // can skip the physical e-ink update when nothing
                    // actually changed (partial refreshes still contribute
                    // to panel wear over time).  Uptime and the blinking
                    // cursor are excluded: they change every tick but
                    // don't warrant a panel refresh.  A forced refresh
                    // every 30 ticks prevents a truly static screen from
                    // looking locked-up.
                    let snap = DisplaySnap {
                        channel: agent.current_channel(),
                        aps: aps_count,
                        mood: format!("{:?}", agent.current_mood()),
                        phrase: phrase.clone(),
                        handshakes: agent.epoch_tracker.current.handshakes_this_epoch,
                        total: stats.handshakes,
                        level: stats.level,
                        xp: stats.xp,
                        friend: friend
                            .as_ref()
                            .map(|(f, l)| (f.clone(), l.clone())),
                        face: face.to_string(),
                        mode: mode.clone(),
                    };
                    let dirty = snap != last_display || display_force >= 30;
                    if dirty {
                        last_display = snap;
                        display_force = 0;
                    } else {
                        display_force += 1;
                    }
                    // Both display calls below are wrapped in a timeout.
                    // epd-waveshare's wait_until_idle (the real SPI/GPIO
                    // BUSY-line poll under `draw_pwnagotchi_frame`/`update`)
                    // is an unbounded busy-loop with no cap of its own -- a
                    // stuck BUSY line (loose HAT connector, dead panel)
                    // would otherwise hang this entire `select!` arm
                    // forever, which stalls the whole main loop (radio,
                    // capture, healer, watchdog notify, everything else in
                    // this `select!`), not just the display. 5s is well
                    // above any real draw+refresh latency on this hardware
                    // but short enough that a genuine hang is caught almost
                    // immediately rather than silently freezing the agent.
                    const DISPLAY_OP_TIMEOUT: std::time::Duration =
                        std::time::Duration::from_secs(5);
                    let draw_result = tokio::time::timeout(
                        DISPLAY_OP_TIMEOUT,
                        d.draw_pwnagotchi_frame(
                            agent.current_channel(),
                            aps_count,
                            &uptime,
                            &name,
                            &phrase,
                            face,
                            face_image,
                            agent.epoch_tracker.current.handshakes_this_epoch,
                            stats.handshakes,
                            stats.level,
                            stats.xp,
                            &mode,
                            friend
                                .as_ref()
                                .map(|(face, line)| (face.as_str(), line.as_str())),
                            info_line.as_deref(),
                        ),
                    )
                    .await;
                    match draw_result {
                        Err(_) => warn!(
                            "Display draw timed out after {:?} (possible stuck BUSY line)",
                            DISPLAY_OP_TIMEOUT
                        ),
                        Ok(Err(e)) => warn!("Display draw failed: {}", e),
                        Ok(Ok(())) => {
                            // Always publish the freshly-drawn frame to the
                            // web UI live view regardless of dirty status --
                            // the browser cache is cheap even when we skip
                            // the physical e-ink update.
                            if let Some(ref state_arc) = web_state {
                                // `frame_png` must not be able to wedge this
                                // arm either -- like `draw`/`update` below, it
                                // touches the same framebuffer mutex the
                                // (bounded) draw path holds, so a stuck panel
                                // lock must not stall the whole loop including
                                // the watchdog tick.
                                match tokio::time::timeout(DISPLAY_OP_TIMEOUT, d.frame_png()).await {
                                    Ok(Ok(png)) => {
                                        state_arc.write().await.frame_png = png;
                                    }
                                    Ok(Err(e)) => warn!("Display frame_png failed: {}", e),
                                    Err(_) => warn!(
                                        "Display frame_png timed out after {:?} (possible stuck BUSY line)",
                                        DISPLAY_OP_TIMEOUT
                                    ),
                                }
                            }
                            // Only push to the physical e-ink panel when
                            // the semantically meaningful state changed or
                            // the periodic force timer elapsed.
                            if dirty {
                                match tokio::time::timeout(DISPLAY_OP_TIMEOUT, d.update(true)).await {
                                    Err(_) => warn!(
                                        "Display update timed out after {:?} (possible stuck BUSY line)",
                                        DISPLAY_OP_TIMEOUT
                                    ),
                                    Ok(Err(e)) => warn!("Display update failed: {}", e),
                                    Ok(Ok(())) => {}
                                }
                            }
                        }
                    }
                }
            }
            // NOTE: there is deliberately no watchdog arm here any more. Pinging
            // systemd from inside this `select!` conflated "the loop is alive"
            // with "the loop is idle enough to reach the top", and a single
            // legitimately-long arm (see the `liveness` module docs) then read
            // as a hang. The ping now comes from its own task.
            _ = recovery_save_interval.tick() => {
                heartbeat.enter(liveness::Arm::RecoverySave);
                recovery_manager.update_from_agent(&agent);
                if let Err(e) = recovery_manager.save().await {
                    warn!("Failed to save recovery state: {}", e);
                }
            }
            r = webhook_rx.recv() => {
                heartbeat.enter(liveness::Arm::Webhook);
                let Some(req) = r else { break; };
                let (status, response) = agent.plugins.on_webhook(
                    &req.plugin_name,
                    &req.path,
                    &req.method,
                    &req.body,
                );
                let _ = req.reply.send((status, response));
            }
            _ = signal::ctrl_c() => {
                info!("Shutdown signal received");
                break;
            }
        }
    }

    // Shutdown
    info!("Shutting down...");
    agent.stop();
    // bettercap is a separate systemd unit we don't own the lifecycle of
    // (unlike AngryOxide, which was our own child process) -- best-effort
    // tell it to stop reconning rather than leaving the radio hopping with
    // no agent attached; non-fatal if bettercap is already unreachable.
    {
        let bc = bc.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || bc.run_command("wifi.recon off"))
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
        {
            warn!("Failed to stop bettercap wifi.recon on shutdown: {}", e);
        }
    }

    // Final recovery save so a clean shutdown never loses progress made
    // since the last periodic save.
    recovery_manager.update_from_agent(&agent);
    if let Err(e) = recovery_manager.save().await {
        warn!("Failed to save recovery state on shutdown: {}", e);
    }

    if let Some(d) = display {
        if let Err(e) = d.show_shutdown().await {
            warn!("Display show_shutdown failed: {}", e);
        }
        if let Err(e) = d.sleep().await {
            warn!("Display sleep failed: {}", e);
        }
    }

    info!("PWNGHOST-RS stopped");
    Ok(())
}

fn format_uptime(secs: u64) -> String {
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, s)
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
