//! PWNGHOST-RS Main Binary

use agent::Agent;
use clap::Parser;
use config::load_config;
use fw_patcher::apply_on_first_boot;
use radio::RadioManager;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::signal;
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;
use ui::display::Display;
use ui::web::api::WebhookRequest;
use ui::web::WebServer;

mod bettercap_ops;
mod bootcfg;
mod buttons;
mod display_runner;
mod internet;
mod loop_arms;
mod loop_state;
mod pwngrid;
mod sysinfo;

use display_runner::render_info_screen;
use loop_state::LoopState;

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

use pwnghost_rs::{UPLOAD_QUEUE_DIR, WPA_SEC_POTFILE};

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

/// Whether a captured handshake may be handed to a third-party cracking
/// service (wpa-sec, OnlineHashCrack).
///
/// `main.whitelist` protects a network from being *attacked*; until now it did
/// nothing at all about what happened to a handshake once captured. Handshakes
/// arrive here from passive capture as well as from targeting, so a user who
/// whitelisted their own home SSID -- precisely the person who most cared --
/// still had that handshake enqueued and, on the next time the unit saw the
/// internet, uploaded to a public cracking service. Upstream filters this at
/// `pwnagotchi/plugins/default/wpa-sec.py:72` via `remove_whitelisted()`
/// before its own queue insert; this is the same gate at the same point.
///
/// The matching rules deliberately mirror `Agent::is_targetable`
/// (`crates/agent/src/lib.rs`), which is the behaviour a user's whitelist
/// already has everywhere else: real pwnagotchi's `main.whitelist` mixes SSIDs
/// and MAC addresses in one list, so entries are compared against the SSID as
/// plain strings first, and entries that parse as a MAC are compared against
/// the BSSID. It cannot simply call that method -- it is private to `Agent`
/// and takes an `AccessPoint`, and a `Handshake` is not one.
///
/// A handshake with **no** SSID is still checked against the MAC entries; only
/// a genuinely unmatched capture is uploadable. `whitelist` empty => everything
/// is uploadable, same as before.
fn handshake_is_uploadable(whitelist: &[String], hs: &pwncore::Handshake) -> bool {
    if whitelist.is_empty() {
        return true;
    }
    if let Some(ssid) = hs.ssid.as_deref() {
        if whitelist.iter().any(|w| w == ssid) {
            return false;
        }
    }
    !whitelist
        .iter()
        .filter_map(|w| w.parse::<pwncore::MacAddr>().ok())
        .any(|mac| mac == hs.bssid)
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
    // The one bettercap bootstrap string, built once here and replayed by every
    // path that needs it (the reconnect self-heal and both healer arms). See
    // `bettercap_ops::build_bootstrap_cmd` for what it sets and why -- and for
    // what went wrong when three inline copies of it drifted apart.
    let bootstrap_cmd = bettercap_ops::build_bootstrap_cmd(&config, &staging_dir);
    // Whether the last bettercap interaction succeeded. Seeded from the initial
    // bootstrap so the poll loop can detect an offline->online transition and
    // re-run `bootstrap_cmd` (re-enabling recon) exactly once per reconnect.
    let bettercap_reachable;
    // Latched once bettercap has answered anything at all. Gates crash
    // accounting so pre-first-contact startup noise can't drive the healer.
    let bettercap_ever_reachable;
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
        // Only worth attempting once bettercap has actually answered --
        // otherwise this is 13 guaranteed-failing requests on the boot path.
        // Re-applied on every reconnect below, because a bettercap restart
        // drops its event filters along with everything else.
        if bettercap_reachable {
            bettercap_ops::apply_silence(&bc, &config.bettercap.silence).await;
        }
    }

    // Initialize radio manager
    let radio = RadioManager::new(config.main.iface.clone());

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
    let our_mac = sysinfo::read_iface_mac(&config.main.iface);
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

    // Main-loop liveness, pinged to systemd from a dedicated task below rather
    // than from a `select!` arm. See the `liveness` module docs for why that
    // distinction is the whole bug.
    let heartbeat = liveness::Heartbeat::new();

    // Mesh peers, fetched from pwngrid on the epoch tick and cached in
    // `LoopState` so the much faster display tick can render them without
    // re-querying.
    let pwngrid_client = Arc::new(pwngrid::PwngridClient::default());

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
    let screen_state =
        ui::display::screens::ScreenState::new(loop_state::plugin_enabled(&config, "wpa_sec"));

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

    // Everything the loop carries between iterations, gathered into one value.
    // This is what makes the three big `select!` arms nameable at all -- see
    // `loop_state`'s module docs for why twenty closed-over locals were the
    // thing blocking every extraction (and every test). The timers above stay
    // out of it deliberately: they belong to the `select!` dispatch, not to the
    // arm bodies.
    //
    // `latest_face` is listed first because it has to be read off `agent`
    // before `agent` is moved in; struct-literal fields evaluate in written
    // order.
    let mut state = LoopState {
        latest_face: agent::faces::face_for_mood(agent.current_mood()),
        agent,
        config,
        bc,
        display,
        web_state,
        radio,
        recovery_manager,
        mesh_manager,
        pwngrid_client,
        screen_state,
        bootstrap_cmd,
        manual,
        bettercap_reachable,
        bettercap_ever_reachable,
        latest_peers: Vec::new(),
        previous_peers: Vec::new(),
        display_tick: 0,
        last_display: loop_state::DisplaySnap::default(),
        display_force: 0,
        was_online: false,
        internet_trigger: internet::InternetTrigger::new(),
    };

    // The `select!` is now a dispatch table: mark the liveness arm, then hand
    // `LoopState` to that arm's body. Each arm's rationale lives with its
    // module under `loop_arms`.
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
                handle_button_event(
                    event,
                    &mut state.screen_state,
                    &state.display,
                    &state.agent,
                )
                .await;
            }
            _ = bettercap_poll_interval.tick() => {
                heartbeat.enter(liveness::Arm::BettercapPoll);
                loop_arms::bettercap_poll::run(&mut state).await;
            }
            _ = interval.tick() => {
                heartbeat.enter(liveness::Arm::Epoch);
                loop_arms::epoch::run(&mut state).await;
            }
            _ = display_interval.tick() => {
                heartbeat.enter(liveness::Arm::Display);
                loop_arms::display_tick::run(&mut state).await;
            }
            // NOTE: there is deliberately no watchdog arm here any more. Pinging
            // systemd from inside this `select!` conflated "the loop is alive"
            // with "the loop is idle enough to reach the top", and a single
            // legitimately-long arm (see the `liveness` module docs) then read
            // as a hang. The ping now comes from its own task.
            _ = recovery_save_interval.tick() => {
                heartbeat.enter(liveness::Arm::RecoverySave);
                state.save_recovery(false).await;
            }
            r = webhook_rx.recv() => {
                heartbeat.enter(liveness::Arm::Webhook);
                let Some(req) = r else { break; };
                let (status, response) = state.agent.plugins.on_webhook(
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
    state.agent.stop();
    // bettercap is a separate systemd unit we don't own the lifecycle of
    // (unlike AngryOxide, which was our own child process) -- best-effort
    // tell it to stop reconning rather than leaving the radio hopping with
    // no agent attached; non-fatal if bettercap is already unreachable.
    {
        let bc = state.bc.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || bc.run_command("wifi.recon off"))
            .await
            .unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")))
        {
            warn!("Failed to stop bettercap wifi.recon on shutdown: {}", e);
        }
    }

    // Final recovery save so a clean shutdown never loses progress made
    // since the last periodic save.
    state.save_recovery(true).await;

    if let Some(d) = state.display {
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

/// Regression tests for the whitelist gate on third-party uploads. The bug
/// these lock down is not hypothetical: every capture was enqueued
/// unconditionally, so whitelisting your own SSID stopped the unit attacking
/// it while still shipping a passively-captured handshake for it to
/// wpa-sec.stanev.org.
#[cfg(test)]
mod upload_whitelist_tests {
    use super::*;
    use pwncore::{Channel, Handshake, MacAddr};

    fn hs(ssid: Option<&str>, bssid: &str) -> Handshake {
        let mut h = Handshake::new(
            bssid.parse::<MacAddr>().expect("test BSSID must parse"),
            Channel::new(6).unwrap(),
        );
        h.ssid = ssid.map(str::to_string);
        h
    }

    #[test]
    fn empty_whitelist_uploads_everything() {
        assert!(handshake_is_uploadable(
            &[],
            &hs(Some("SomeCafe"), "aa:bb:cc:dd:ee:ff")
        ));
    }

    #[test]
    fn whitelisted_ssid_is_not_uploaded() {
        let wl = vec!["MyHomeNetwork".to_string()];
        assert!(!handshake_is_uploadable(
            &wl,
            &hs(Some("MyHomeNetwork"), "aa:bb:cc:dd:ee:ff")
        ));
    }

    #[test]
    fn whitelisted_bssid_is_not_uploaded_even_without_an_ssid() {
        // A hidden/unnamed AP still has to be protected -- the MAC is the only
        // thing the user could have whitelisted it by.
        let wl = vec!["aa:bb:cc:dd:ee:ff".to_string()];
        assert!(!handshake_is_uploadable(&wl, &hs(None, "aa:bb:cc:dd:ee:ff")));
    }

    #[test]
    fn mixed_ssid_and_mac_whitelist_protects_both_kinds_of_entry() {
        // Real pwnagotchi's `main.whitelist` mixes the two in one list, so a
        // MAC entry must not stop the SSID entries being honoured.
        let wl = vec![
            "MyHomeNetwork".to_string(),
            "aa:bb:cc:dd:ee:ff".to_string(),
        ];
        assert!(!handshake_is_uploadable(
            &wl,
            &hs(Some("MyHomeNetwork"), "11:22:33:44:55:66")
        ));
        assert!(!handshake_is_uploadable(
            &wl,
            &hs(Some("Unrelated"), "aa:bb:cc:dd:ee:ff")
        ));
    }

    #[test]
    fn non_whitelisted_network_still_uploads_when_a_whitelist_is_set() {
        // The whitelist protects only what it lists -- it must not degrade into
        // an allow-list that silently stops every upload.
        let wl = vec![
            "MyHomeNetwork".to_string(),
            "aa:bb:cc:dd:ee:ff".to_string(),
        ];
        assert!(handshake_is_uploadable(
            &wl,
            &hs(Some("SomeCafe"), "11:22:33:44:55:66")
        ));
    }

    #[test]
    fn ssid_match_is_exact_not_substring() {
        let wl = vec!["Home".to_string()];
        assert!(handshake_is_uploadable(
            &wl,
            &hs(Some("Home Guest"), "11:22:33:44:55:66")
        ));
    }
}
