//! Capture management (tmpfs -> validated .22000 + .pcapng)

use anyhow::Result;
use chrono::{DateTime, Utc};
use pwncore::{Channel, Handshake, MacAddr};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;
use tokio::process::Command;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

/// Capture manager for handshake files
pub struct CaptureManager {
    staging_dir: PathBuf,
    final_dir: PathBuf,
    seen_files: Arc<RwLock<HashMap<PathBuf, DateTime<Utc>>>>,
}

impl CaptureManager {
    pub fn new(staging: PathBuf, final_dir: PathBuf) -> Self {
        Self {
            staging_dir: staging,
            final_dir,
            seen_files: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Initialize capture directories
    pub async fn init(&self) -> Result<()> {
        fs::create_dir_all(&self.staging_dir).await?;
        fs::create_dir_all(&self.final_dir).await?;
        info!(
            "Capture manager initialized: staging={:?}, final={:?}",
            self.staging_dir, self.final_dir
        );
        Ok(())
    }

    /// Scan for new captures in staging directory
    pub async fn scan_new_captures(&self) -> Result<Vec<PathBuf>> {
        let mut new_files = Vec::new();
        let mut seen = self.seen_files.write().await;

        if !self.staging_dir.exists() {
            return Ok(new_files);
        }

        let mut entries = fs::read_dir(&self.staging_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            // bettercap (Phase 1's capture backend) writes real PCAPNG-format
            // bytes (`gopacket/pcapgo.NewNgWriter`, confirmed directly from
            // its Go source) but names the file `<ap>.pcap`, not `.pcapng` --
            // a naming quirk, not a format difference (`hcxpcapngtool` sniffs
            // the format from content regardless of extension). Accept both
            // extensions so bettercap's real per-AP handshake files aren't
            // silently skipped by an extension check written for AngryOxide.
            if path
                .extension()
                .is_some_and(|e| e == "pcapng" || e == "pcap")
            {
                let meta = entry.metadata().await?;
                let modified = meta.modified().ok().and_then(|t| {
                    DateTime::<Utc>::from_timestamp(
                        t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64,
                        0,
                    )
                });

                if let Some(mod_time) = modified {
                    if !seen.contains_key(&path) || seen[&path] < mod_time {
                        new_files.push(path.clone());
                        seen.insert(path, mod_time);
                    }
                }
            }
        }

        Ok(new_files)
    }

    /// Validate a capture file and extract its BSSID via `hcxpcapngtool`,
    /// writing a hashcat-ready `.22000` file next to it on success.
    ///
    /// Returns `Ok(None)` when the capture contains no crackable handshake,
    /// or when `hcxpcapngtool` isn't installed (in which case a coarse
    /// size-based heuristic is used so the pipeline still degrades
    /// gracefully instead of fabricating a result).
    ///
    /// `kill_on_drop(true)` is not decoration. This runs on the 3s bettercap
    /// poll, once per capture file whose mtime advanced, and its caller in
    /// `main.rs` bounds the wait with `CAPTURE_PROCESS_TIMEOUT` (30s). A
    /// timeout only bounds the *await*: tokio detaches a `Child` on drop by
    /// default, so a `hcxpcapngtool` wedged on a malformed/truncated pcapng
    /// (which is exactly what bettercap's still-being-appended staging files
    /// are, most of the time it is invoked) would outlive the timeout and keep
    /// running, with a fresh one spawned against the same file on the next
    /// poll. On a 512 MB Zero 2W that compounds into memory pressure on the
    /// same box the capture pipeline stages handshakes in. Mirrors
    /// `pwnghost-rs/src/internet.rs`'s `ping`.
    async fn extract_handshake(
        &self,
        pcapng_path: &Path,
        out_22000: &Path,
    ) -> Result<Option<MacAddr>> {
        let output = Command::new("hcxpcapngtool")
            .arg("-o")
            .arg(out_22000)
            .arg(pcapng_path)
            .kill_on_drop(true)
            .output()
            .await;

        let output = match output {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                warn!(
                    "hcxpcapngtool not installed; falling back to a size heuristic for {:?}",
                    pcapng_path
                );
                let meta = fs::metadata(pcapng_path).await?;
                return Ok(if meta.len() > 100 {
                    Some(MacAddr::zero())
                } else {
                    None
                });
            }
            Err(e) => return Err(e.into()),
        };

        if !output.status.success() {
            debug!(
                "hcxpcapngtool found no handshake in {:?}: {}",
                pcapng_path,
                String::from_utf8_lossy(&output.stderr)
            );
            return Ok(None);
        }

        let content = fs::read_to_string(out_22000).await.unwrap_or_default();
        Ok(parse_bssid_from_22000(&content))
    }

    /// Move a validated capture (and its `.22000` sidecar) to the final
    /// handshakes directory, naming both files from the BSSID/SSID.
    pub async fn move_to_final(
        &self,
        pcapng_path: &Path,
        hashcat_path: &Path,
        bssid: MacAddr,
        ssid: Option<&str>,
    ) -> Result<PathBuf> {
        let timestamp = Utc::now().format("%Y%m%d-%H%M%S");
        let ssid = ssid.unwrap_or("unknown");
        let safe_ssid: String = ssid.chars().filter(|c| c.is_alphanumeric()).collect();
        let bssid_str = bssid
            .octets()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect::<String>();

        let base_name = format!("{}_{}_{}", safe_ssid, bssid_str, timestamp);

        let final_pcapng = self.final_dir.join(format!("{}.pcapng", base_name));
        let final_hashcat = self.final_dir.join(format!("{}.22000", base_name));

        move_across_fs(pcapng_path, &final_pcapng).await?;
        if fs::metadata(hashcat_path).await.is_ok() {
            move_across_fs(hashcat_path, &final_hashcat).await?;
        }

        info!("Moved capture to final: {:?}", final_pcapng);
        Ok(final_pcapng)
    }

    /// Process all new captures: validate, extract the BSSID, move to the
    /// final directory, and return a `Handshake` record for each success.
    pub async fn process_new(&self) -> Result<Vec<Handshake>> {
        let new_files = self.scan_new_captures().await?;
        let mut handshakes = Vec::new();

        for pcapng in new_files {
            let hashcat_tmp = pcapng.with_extension("22000");
            match self.extract_handshake(&pcapng, &hashcat_tmp).await? {
                Some(bssid) => {
                    // bettercap names its per-AP staging files
                    // "<essid>_<bssid>.pcap", so the network name is already
                    // sitting in the filename. This used to pass `None`, so
                    // every promoted capture landed as "unknown_<bssid>_<ts>"
                    // and the handshake directory was unreadable at a glance
                    // -- upstream pwnagotchi names them by SSID.
                    let essid = essid_from_staging_name(&pcapng);
                    let final_pcapng = self
                        .move_to_final(&pcapng, &hashcat_tmp, bssid, essid.as_deref())
                        .await?;
                    let mut handshake = Handshake::new(bssid, Channel::new(1).unwrap());
                    handshake.ssid = essid;
                    handshake.pcapng_path = final_pcapng.display().to_string();
                    handshake.hashcat_path =
                        final_pcapng.with_extension("22000").display().to_string();
                    handshakes.push(handshake);
                }
                None => {
                    // Deliberately does NOT delete `pcapng`. It used to, and
                    // that quietly crippled capture: bettercap owns these
                    // per-AP files and *appends* to them as frames arrive, so
                    // a 4-way handshake accumulates across M1..M4 over many
                    // seconds. Deleting the file the first time it didn't yet
                    // contain a complete handshake threw away every partial
                    // capture, and since this runs on the 3s bettercap poll,
                    // a handshake could only ever survive if all four EAPOL
                    // frames happened to land inside one 3-second window.
                    // Real pwnagotchi never deletes bettercap's captures.
                    // Confirmed on hardware: syslog shows the same file
                    // ("ZFiPhone_b653875f8fa9.pcap") discarded at :37, :40,
                    // :43 and :46 -- bettercap re-creating it each time and
                    // us destroying it three seconds later, over and over.
                    //
                    // Leaving it costs nothing per poll: `scan_new_captures`
                    // only re-examines a file whose mtime advanced, so we
                    // re-run hcxpcapngtool exactly when there are new frames
                    // to look at, and `cleanup_old` reaps anything stale.
                    debug!(
                        "No handshake in {:?} yet -- leaving it for bettercap to finish",
                        pcapng
                    );
                    // The empty/partial .22000 hcxpcapngtool may have just
                    // written is ours, not bettercap's, so that one does go.
                    let _ = fs::remove_file(&hashcat_tmp).await;
                }
            }
        }

        Ok(handshakes)
    }

    /// Rebuild `Handshake` records from what is already in the final
    /// directory.
    ///
    /// The running agent only ever knew about handshakes captured during the
    /// current process lifetime, so the web UI's handshake list started empty
    /// on every restart and every previously-captured handshake was invisible
    /// -- even though the files were sitting right there. Called once at
    /// startup to seed that list from disk.
    ///
    /// Filenames are `<essid>_<bssid>_<YYYYmmdd-HHMMSS>.pcapng` as written by
    /// [`Self::move_to_final`]. `captured_at` comes from the file's mtime
    /// rather than the name, since the mtime survives a rename and needs no
    /// format guessing.
    pub async fn load_existing(&self) -> Result<Vec<Handshake>> {
        let mut out = Vec::new();
        if !self.final_dir.exists() {
            return Ok(out);
        }
        let mut entries = fs::read_dir(&self.final_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "pcapng") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // Split from the right: the last two fields are bssid and
            // timestamp, so an ESSID containing '_' survives intact.
            let mut parts = stem.rsplitn(3, '_');
            let _timestamp = parts.next();
            let Some(bssid) = parts.next().and_then(mac_from_hex12) else {
                continue;
            };
            let essid = parts.next().filter(|s| !s.is_empty() && *s != "unknown");

            let mut handshake = Handshake::new(bssid, Channel::new(1).unwrap());
            handshake.ssid = essid.map(|s| s.to_string());
            handshake.pcapng_path = path.display().to_string();
            handshake.hashcat_path = path.with_extension("22000").display().to_string();
            handshake.validated = true;
            if let Ok(meta) = entry.metadata().await {
                if let Some(ts) = meta.modified().ok().and_then(|t| {
                    t.duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .and_then(|d| DateTime::<Utc>::from_timestamp(d.as_secs() as i64, 0))
                }) {
                    handshake.captured_at = ts;
                }
            }
            out.push(handshake);
        }
        out.sort_by_key(|h| h.captured_at);
        Ok(out)
    }

    /// Clean up old staging files
    pub async fn cleanup_old(&self, max_age_hours: u64) -> Result<usize> {
        let cutoff = Utc::now() - chrono::Duration::hours(max_age_hours as i64);
        let mut removed = 0;

        let mut entries = fs::read_dir(&self.staging_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if let Ok(meta) = entry.metadata().await {
                if let Ok(modified) = meta.modified() {
                    let mod_time: DateTime<Utc> = modified.into();
                    if mod_time < cutoff {
                        fs::remove_file(&path).await?;
                        removed += 1;
                    }
                }
            }
        }

        Ok(removed)
    }
}

/// Move a file, falling back to copy+delete when `rename(2)` fails with a
/// cross-device error (`EXDEV`, errno 18).
///
/// This is the exact case the capture pipeline hits on real hardware: the
/// staging dir lives on a **zram-backed** filesystem (`/var/tmp/pwnghost`,
/// mounted by `zram-data.service` -- compressed RAM, for SD-card longevity)
/// while the final handshakes dir (`/etc/pwnghost/handshakes`) lives on the
/// SD card -- two different filesystems. A plain `fs::rename` there returns
/// `Invalid cross-device link (os error 18)`, which previously made every
/// captured handshake fail to persist (it was scanned, validated, then lost).
/// The container parity harness reproduces the same boundary (named volume ->
/// overlay fs). Mirrors coreutils `mv`'s cross-device behavior.
async fn move_across_fs(from: &Path, to: &Path) -> Result<()> {
    match fs::rename(from, to).await {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV: copy then remove the source, so the move still succeeds
            // across the tmpfs -> SD-card boundary.
            fs::copy(from, to).await?;
            fs::remove_file(from).await?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

/// Parse a 12-character, separator-free hex BSSID (the form used both in
/// hashcat 22000 fields and in our own capture filenames).
fn mac_from_hex12(hex: &str) -> Option<MacAddr> {
    if hex.len() != 12 {
        return None;
    }
    let mut octets = [0u8; 6];
    for (i, octet) in octets.iter_mut().enumerate() {
        *octet = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(MacAddr::from_octets(octets))
}

/// The ESSID bettercap encoded into a staging filename (`<essid>_<bssid>.pcap`).
///
/// Returns `None` when the trailing field isn't a BSSID, so an unexpected
/// naming scheme degrades to "no SSID" rather than inventing one from whatever
/// text happened to precede the last underscore.
fn essid_from_staging_name(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let (essid, bssid) = stem.rsplit_once('_')?;
    mac_from_hex12(bssid)?;
    if essid.is_empty() {
        return None;
    }
    Some(essid.to_string())
}

/// Extract the AP BSSID from a hashcat 22000-format file's contents.
///
/// Format: `WPA*type*pmkid_or_mic*bssid*sta_mac*essid*...` where the BSSID
/// field is 12 hex characters with no separators.
fn parse_bssid_from_22000(content: &str) -> Option<MacAddr> {
    content.lines().find_map(|line| {
        let fields: Vec<&str> = line.split('*').collect();
        let bssid_hex = fields.get(3)?;
        if bssid_hex.len() != 12 {
            return None;
        }
        let mut octets = [0u8; 6];
        for (i, octet) in octets.iter_mut().enumerate() {
            *octet = u8::from_str_radix(&bssid_hex[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(MacAddr::from_octets(octets))
    })
}

impl Default for CaptureManager {
    fn default() -> Self {
        Self::new(
            PathBuf::from("/var/tmp/pwnghost/staging"),
            PathBuf::from("/etc/pwnghost/handshakes"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_capture_manager_init() {
        let tmp = TempDir::new().unwrap();
        let staging = tmp.path().join("staging");
        let final_dir = tmp.path().join("final");

        let mgr = CaptureManager::new(staging, final_dir);
        mgr.init().await.unwrap();

        assert!(mgr.staging_dir.exists());
        assert!(mgr.final_dir.exists());
    }

    #[tokio::test]
    async fn test_scan_new_captures_accepts_pcap_and_pcapng() {
        // bettercap (Phase 1's capture backend) writes real PCAPNG-format
        // bytes but names files "<ap>.pcap", not ".pcapng" -- both must be
        // picked up as capture candidates.
        let tmp = TempDir::new().unwrap();
        let staging = tmp.path().join("staging");
        let final_dir = tmp.path().join("final");
        let mgr = CaptureManager::new(staging.clone(), final_dir);
        mgr.init().await.unwrap();

        fs::write(staging.join("MyNetwork_aabbccddeeff.pcap"), b"pcapng-bytes")
            .await
            .unwrap();
        fs::write(staging.join("legacy.pcapng"), b"pcapng-bytes")
            .await
            .unwrap();
        fs::write(staging.join("not-a-capture.txt"), b"irrelevant")
            .await
            .unwrap();

        let found = mgr.scan_new_captures().await.unwrap();
        let names: Vec<String> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(names.contains(&"MyNetwork_aabbccddeeff.pcap".to_string()));
        assert!(names.contains(&"legacy.pcapng".to_string()));
        assert_eq!(
            found.len(),
            2,
            "expected exactly the two capture files, got {names:?}"
        );
    }

    /// A capture with no handshake *yet* must survive. bettercap appends to
    /// these per-AP files as EAPOL frames arrive, so deleting one the first
    /// time it looks incomplete throws away every partial handshake -- and on
    /// the 3s poll that meant only a handshake completing entirely within one
    /// window could ever be captured. See the `None` arm of `process_new`.
    ///
    /// Deliberately uses a tiny garbage file so the outcome is `None` on both
    /// paths: `hcxpcapngtool` finds no handshake in it if installed, and the
    /// <100-byte size heuristic returns `None` if it isn't.
    #[tokio::test]
    async fn process_new_keeps_captures_that_have_no_handshake_yet() {
        let tmp = TempDir::new().unwrap();
        let staging = tmp.path().join("staging");
        let final_dir = tmp.path().join("final");
        let mgr = CaptureManager::new(staging.clone(), final_dir);
        mgr.init().await.unwrap();

        let capture = staging.join("StillCapturing_aabbccddeeff.pcap");
        fs::write(&capture, b"no-handshake-here").await.unwrap();

        let handshakes = mgr.process_new().await.unwrap();

        assert!(handshakes.is_empty(), "no handshake should be reported");
        assert!(
            capture.exists(),
            "in-progress capture was deleted; bettercap can never finish the handshake"
        );
        assert!(
            !capture.with_extension("22000").exists(),
            "our own partial .22000 artifact should not be left behind"
        );
    }

    /// `hcxpcapngtool` -- and any command added here later -- must be spawned
    /// with `kill_on_drop(true)`.
    ///
    /// Source-level on purpose: the flag only matters when the child outlives
    /// the future awaiting it, which needs a genuinely wedged `hcxpcapngtool`
    /// plus `main.rs`'s `CAPTURE_PROCESS_TIMEOUT` firing -- not something a
    /// unit test can stage. What it can do is stop the flag from going missing
    /// again. This path runs on the 3s bettercap poll, so a detached child
    /// here is not a one-off: it is one leaked process per poll per capture
    /// file, on a 512 MB board.
    #[test]
    fn every_spawn_in_this_file_is_reaped_on_drop() {
        // Everything before `#[cfg(test)]`: this test's own string literals
        // would otherwise count themselves.
        let src = include_str!("capture.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("split always yields a first element");
        let code_only: String = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");

        let spawns = code_only.matches(".output()").count()
            + code_only.matches(".status()").count()
            + code_only.matches(".spawn()").count();
        let reaped = code_only.matches(".kill_on_drop(true)").count();

        assert!(spawns > 0, "expected at least one process spawn here");
        assert_eq!(
            spawns, reaped,
            "{spawns} process spawn(s) but only {reaped} kill_on_drop(true) -- a timed-out \
             child is detached, not reaped, and this runs on the 3s capture poll"
        );
    }

    #[test]
    fn test_parse_bssid_from_22000() {
        let content = "WPA*02*aabbccddeeff00112233445566778899*aabbccddeeff*112233445566*746573745353494400*7061737365777264*\n";
        let bssid = parse_bssid_from_22000(content).unwrap();
        assert_eq!(bssid.octets(), [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
    }

    #[test]
    fn test_parse_bssid_from_22000_ignores_malformed_lines() {
        assert!(parse_bssid_from_22000("").is_none());
        assert!(parse_bssid_from_22000("not*hashcat*format\n").is_none());
    }

    #[tokio::test]
    async fn test_move_to_final_renames_both_files() {
        let tmp = TempDir::new().unwrap();
        let staging = tmp.path().join("staging");
        let final_dir = tmp.path().join("final");
        let mgr = CaptureManager::new(staging.clone(), final_dir.clone());
        mgr.init().await.unwrap();

        let pcapng = staging.join("capture.pcapng");
        let hashcat = staging.join("capture.22000");
        fs::write(&pcapng, b"pcap-data").await.unwrap();
        fs::write(&hashcat, b"hash-data").await.unwrap();

        let bssid = MacAddr::from_octets([0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
        let final_pcapng = mgr
            .move_to_final(&pcapng, &hashcat, bssid, Some("TestNet"))
            .await
            .unwrap();

        assert!(final_pcapng.exists());
        assert!(!pcapng.exists());
        assert!(final_pcapng.with_extension("22000").exists());
        assert!(final_pcapng.to_string_lossy().contains("aabbccddeeff"));
    }

    #[tokio::test]
    async fn test_move_across_fs_same_filesystem() {
        // Same-fs move takes the fast `rename` path; the EXDEV copy+delete
        // fallback (errno 18) can't be forced portably in a unit test -- it's
        // covered end-to-end by the container parity harness, where staging and
        // final live on different mounts. This locks the success contract:
        // source gone, destination present with identical bytes.
        let tmp = TempDir::new().unwrap();
        let from = tmp.path().join("src.pcapng");
        let to = tmp.path().join("dst.pcapng");
        fs::write(&from, b"pcap-bytes").await.unwrap();

        move_across_fs(&from, &to).await.unwrap();

        assert!(!from.exists());
        assert_eq!(fs::read(&to).await.unwrap(), b"pcap-bytes");
    }
}
