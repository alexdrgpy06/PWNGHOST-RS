//! Boot-partition control file and boot-stage breadcrumbs.
//!
//! # Why this exists
//! This device has no reachable console when it goes wrong. It has no serial
//! adapter attached, SSH is unavailable while the WiFi chip is being brought
//! up, and journald is volatile (zram-backed), so a hard hang loses every log
//! line that was never flushed. The one channel that always survives is the
//! FAT boot partition: pull the SD card, read it on any PC.
//!
//! Both halves of this module use that channel:
//!
//! * [`BootCfg`] reads `pwnghost.conf` **from** the boot partition, so a
//!   subsystem can be disabled by editing a text file in Notepad -- no
//!   rebuild, no reflash, one boot per experiment.
//! * [`breadcrumb`] writes `bootstage.txt` **to** the boot partition after
//!   each startup milestone, `fsync`ed immediately, so the last line that
//!   made it to disk names the stage the daemon died in.
//!
//! # Defaults are deliberately conservative
//! Every flag that can reach the SDIO WiFi bus defaults to **off**. Two
//! separate SDIO-touching subsystems were enabled for the first time in the
//! build that hard-hung a real Pi Zero 2W (BCM43436B0) on both the 32-bit and
//! 64-bit images. Neither had ever run on hardware. Until each is proven on a
//! device that survives a full session, the safe state is the default state
//! and enabling one is an explicit, per-device act.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Candidate mount points for the FAT boot partition, most likely first.
///
/// The jayofelony rebase targets a bullseye-layout image, which mounts the
/// boot partition at `/boot`; `/boot/firmware` is the bookworm convention and
/// is checked second so the same binary works on either base image.
const BOOT_MOUNTS: &[&str] = &["/boot", "/boot/firmware"];

const CONFIG_FILENAME: &str = "pwnghost.conf";
const BREADCRUMB_FILENAME: &str = "bootstage.txt";

/// Runtime switches read from the boot partition at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootCfg {
    /// Drive the e-ink panel. Safe to leave on: display failures are already
    /// non-fatal and are logged, and the panel is on SPI/GPIO, not the SDIO
    /// bus. Off is useful to isolate the display from a hang.
    pub display: bool,

    /// Run the firmware crash monitor (`fw_patcher::run_monitor`).
    ///
    /// **Off by default, and not merely as caution.** Despite taking a
    /// `firmware_dir` argument that makes the call site read as a filesystem
    /// poll, this opens a `NETLINK_NEXMON` socket and asks the nexmon-patched
    /// `brcmfmac` driver to perform raw **SDIO firmware-RAM transactions** --
    /// in kernel context, on a 30s cadence, with the first poll firing
    /// immediately at startup while `monstart` may still be creating the
    /// monitor interface. Every 15 minutes it additionally writes zeros into
    /// three firmware RAM addresses carried over from a sibling project's
    /// analysis, never verified against the firmware blob this image actually
    /// ships. Enabling this was one of two never-before-shipped changes in the
    /// build that hung the board.
    pub fw_monitor: bool,

    /// Allow the healer to escalate into the SoftRecover interface rebuild.
    ///
    /// **Off by default.** That path runs `modprobe -r brcmfmac` while
    /// bettercap holds `wlan0mon` open and `wlan_keepalive` has an AF_PACKET
    /// socket bound to it in promiscuous mode -- both `Restart=always`. It
    /// tears the SDIO driver out from under a live monitor interface, and its
    /// own rate limiter (`RebuildTracker`) is constructed nowhere, so nothing
    /// throttles it.
    pub healer_rebuild: bool,

    /// Watch the physical button (PiSugar S) on the configured GPIO.
    ///
    /// On by default -- `[buttons] enabled` in config.toml is the real gate,
    /// and this exists so a watcher that misbehaves on real hardware can be
    /// switched off by editing a text file on the FAT boot partition from any
    /// PC, with no rebuild and no reflash. The line it claims (GPIO3) is also
    /// I2C1 SCL, so "the button broke something" is a plausible enough field
    /// failure to deserve its own lever.
    pub buttons: bool,
}

impl Default for BootCfg {
    fn default() -> Self {
        Self {
            display: true,
            fw_monitor: false,
            healer_rebuild: false,
            buttons: true,
        }
    }
}

impl BootCfg {
    /// Locate the boot partition, if one of the known mount points exists.
    pub fn boot_mount() -> Option<PathBuf> {
        BOOT_MOUNTS
            .iter()
            .map(Path::new)
            .find(|p| p.is_dir())
            .map(Path::to_path_buf)
    }

    /// Load the control file from the boot partition.
    ///
    /// A missing file is not an error -- it yields [`BootCfg::default`], which
    /// is the safe configuration. This must never fail the daemon: the whole
    /// point is to be a recovery lever, so a malformed file degrades to
    /// defaults rather than preventing boot.
    pub fn load() -> Self {
        match Self::boot_mount() {
            Some(mount) => Self::load_from(&mount.join(CONFIG_FILENAME)),
            None => Self::default(),
        }
    }

    /// Parse the control file at an explicit path.
    pub fn load_from(path: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&contents)
    }

    /// Parse `key=value` lines, ignoring blanks, `#` comments, and any key we
    /// don't recognise (so a file written for a newer build still works).
    pub fn parse(contents: &str) -> Self {
        let mut cfg = Self::default();

        for line in contents.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(on) = parse_bool(value.trim()) else {
                continue;
            };
            match key.trim().to_ascii_lowercase().as_str() {
                "display" => cfg.display = on,
                "fw_monitor" | "monitor" => cfg.fw_monitor = on,
                "healer_rebuild" | "healer" => cfg.healer_rebuild = on,
                "buttons" | "button" => cfg.buttons = on,
                _ => {}
            }
        }

        cfg
    }
}

/// Accept the spellings a person is plausibly going to type into Notepad.
fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "enabled" => Some(true),
        "0" | "false" | "no" | "off" | "disabled" => Some(false),
        _ => None,
    }
}

/// Append a boot-stage marker to `bootstage.txt` on the boot partition and
/// flush it to disk immediately.
///
/// The `fsync` is the entire point. Without it the marker sits in the page
/// cache and is lost in exactly the scenario this exists for -- a hang with no
/// clean unmount. Best-effort by design: any failure is silently ignored,
/// because diagnostics must never be able to take the daemon down.
pub fn breadcrumb(stage: &str) {
    let Some(mount) = BootCfg::boot_mount() else {
        return;
    };
    let path = mount.join(BREADCRUMB_FILENAME);

    let uptime = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "?".to_string());

    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| {
            writeln!(f, "[+{uptime}s] {stage}")?;
            f.flush()?;
            f.sync_all()
        });
}

/// Start a fresh breadcrumb trail, so the file reflects the current boot
/// rather than accumulating every boot since the card was flashed.
///
/// Keeps the previous boot's trail as `bootstage.prev.txt`: if a boot hangs
/// and the user power-cycles into a working configuration, the evidence from
/// the failed boot is still there to read.
pub fn begin_trail() {
    let Some(mount) = BootCfg::boot_mount() else {
        return;
    };
    let path = mount.join(BREADCRUMB_FILENAME);
    if path.exists() {
        let _ = std::fs::rename(&path, mount.join("bootstage.prev.txt"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_flag_can_be_disabled_from_the_boot_partition() {
        assert!(BootCfg::parse("").buttons, "defaults on");
        assert!(!BootCfg::parse("buttons = off").buttons);
        assert!(BootCfg::parse("buttons = on").buttons);
        // Singular spelling accepted -- an operator editing this on a phone
        // at 2am should not be defeated by an `s`.
        assert!(!BootCfg::parse("button = off").buttons);
    }

    #[test]
    fn defaults_keep_every_sdio_path_disabled() {
        let cfg = BootCfg::default();
        assert!(
            !cfg.fw_monitor,
            "fw_monitor must default off: it drives raw SDIO firmware-RAM I/O"
        );
        assert!(
            !cfg.healer_rebuild,
            "healer_rebuild must default off: it unloads brcmfmac under a live interface"
        );
        assert!(
            cfg.display,
            "display is not on the SDIO bus and its failures are already non-fatal"
        );
    }

    #[test]
    fn missing_file_yields_safe_defaults() {
        let cfg = BootCfg::load_from(Path::new("/nonexistent/pwnghost.conf"));
        assert_eq!(cfg, BootCfg::default());
    }

    #[test]
    fn parses_flags_and_tolerates_comments_and_blanks() {
        let cfg = BootCfg::parse(
            "# bisect switches\n\
             \n\
             display = 0\n\
             fw_monitor=1   # raw SDIO poll\n\
             healer_rebuild: nonsense\n\
             unknown_key=1\n",
        );
        assert!(!cfg.display);
        assert!(cfg.fw_monitor);
        // Unparseable line leaves the safe default in place.
        assert!(!cfg.healer_rebuild);
    }

    #[test]
    fn accepts_the_spellings_a_person_would_type() {
        for on in ["1", "true", "TRUE", "yes", "on", "Enabled"] {
            assert!(
                BootCfg::parse(&format!("fw_monitor={on}")).fw_monitor,
                "{on}"
            );
        }
        for off in ["0", "false", "No", "off", "disabled"] {
            assert!(
                BootCfg::parse(&format!("display={off}")).display == false,
                "{off}"
            );
        }
    }

    #[test]
    fn short_aliases_work() {
        let cfg = BootCfg::parse("monitor=1\nhealer=1\n");
        assert!(cfg.fw_monitor);
        assert!(cfg.healer_rebuild);
    }

    #[test]
    fn a_malformed_file_cannot_prevent_boot() {
        let cfg = BootCfg::parse("\u{0}\u{1}garbage\n====\n=\nkey=\n");
        assert_eq!(cfg, BootCfg::default());
    }
}
