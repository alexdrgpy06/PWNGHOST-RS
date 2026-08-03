//! Merged wpa-sec cracked-credential store.
//!
//! wpa-sec's `?api&dl=1` endpoint returns the account's potfile as
//! `bssid:station:ssid:password` lines. The old plugin renamed each download
//! over the previous file, so any credential no longer present in the account
//! response vanished locally. This store **merges** instead, keyed on
//! `(bssid, ssid)`, so recovered credentials accumulate and survive dropping
//! off the remote account.
//!
//! It also records a local `first_seen` timestamp. The remote format carries
//! no time information at all, which is why the web API previously reported
//! `cracked_at: 0` for every row and could not order them or answer "what was
//! cracked most recently".
//!
//! # On-disk format
//! Tab-separated (`bssid <TAB> station <TAB> ssid <TAB> password <TAB>
//! first_seen`), not wpa-sec's native colon format, because the colon format
//! cannot carry `first_seen` and is already ambiguous for values containing
//! colons. [`Potfile::to_wpa_sec_format`] reconstructs the native layout for
//! the loot export, so external tooling still gets what it expects.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PotEntry {
    pub bssid: String,
    pub station: String,
    pub ssid: String,
    pub password: String,
    /// Unix seconds when this credential was first seen locally.
    pub first_seen: u64,
}

pub struct Potfile {
    path: PathBuf,
    entries: Vec<PotEntry>,
}

fn key(bssid: &str, ssid: &str) -> (String, String) {
    (bssid.to_ascii_lowercase(), ssid.to_string())
}

/// Strip the field and record separators from text that came from a server.
/// The remote controls SSIDs and passwords, so a tab in either would otherwise
/// corrupt the on-disk codec.
fn sanitise(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

impl Potfile {
    pub fn empty(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            entries: Vec::new(),
        }
    }

    /// A missing file is an empty store, not an error. Malformed lines are
    /// skipped so one bad row cannot cost the whole credential history.
    ///
    /// Note this returns `Err` **only** for genuine I/O failures. Callers must
    /// not write `load(p).unwrap_or_else(|_| empty(p))`: that would silently
    /// discard every recovered credential on a transient read error, and the
    /// next `persist` would overwrite the file with the remainder.
    pub fn load(path: &Path) -> Result<Self> {
        let mut pot = Self::empty(path);
        let raw = match std::fs::read_to_string(path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(pot),
            Err(e) => return Err(e).with_context(|| format!("reading potfile {}", path.display())),
        };
        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.splitn(5, '\t').collect();
            if f.len() < 5 {
                continue;
            }
            let Ok(first_seen) = f[4].trim().parse::<u64>() else {
                continue;
            };
            pot.entries.push(PotEntry {
                bssid: f[0].to_string(),
                station: f[1].to_string(),
                ssid: f[2].to_string(),
                password: f[3].to_string(),
                first_seen,
            });
        }
        Ok(pot)
    }

    /// Merge a raw wpa-sec download. Returns how many entries were new.
    ///
    /// `splitn(4, ':')` means a password containing colons survives intact.
    /// An SSID containing a colon is still ambiguous -- that is a limitation
    /// of wpa-sec's own wire format, not something this parser can resolve.
    pub fn merge_raw(&mut self, raw: &str, now: u64) -> usize {
        let mut added = 0;
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.splitn(4, ':').collect();
            if parts.len() < 4 {
                continue;
            }
            let (bssid, station, ssid, password) = (
                sanitise(parts[0]),
                sanitise(parts[1]),
                sanitise(parts[2]),
                sanitise(parts[3]),
            );
            if bssid.is_empty() || password.is_empty() {
                continue;
            }
            let k = key(&bssid, &ssid);
            match self.entries.iter_mut().find(|e| key(&e.bssid, &e.ssid) == k) {
                Some(existing) => {
                    // Keep first_seen: it records when *we* first learned it.
                    existing.password = password;
                    existing.station = station;
                }
                None => {
                    self.entries.push(PotEntry {
                        bssid,
                        station,
                        ssid,
                        password,
                        first_seen: now,
                    });
                    added += 1;
                }
            }
        }
        added
    }

    pub fn entries(&self) -> &[PotEntry] {
        &self.entries
    }

    /// The most recently first-seen credential, for the e-ink wpa-sec screen.
    pub fn latest(&self) -> Option<&PotEntry> {
        self.entries.iter().max_by_key(|e| e.first_seen)
    }

    /// Reconstruct wpa-sec's native colon format, for the loot export.
    pub fn to_wpa_sec_format(&self) -> String {
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&format!(
                "{}:{}:{}:{}\n",
                e.bssid, e.station, e.ssid, e.password
            ));
        }
        out
    }

    /// Atomic replace; temp file in the same directory so the rename never
    /// crosses a filesystem boundary (`EXDEV`).
    pub fn persist(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating potfile dir {}", parent.display()))?;
        }
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                e.bssid, e.station, e.ssid, e.password, e.first_seen
            ));
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, out.as_bytes())
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("renaming {} -> {}", tmp.display(), self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const RAW: &str = "aabbccddeeff:112233445566:HomeNet:hunter2\n\
                       001122334455:665544332211:CafeWiFi:latte123\n";

    #[test]
    fn merge_parses_the_wpa_sec_colon_format() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        assert_eq!(pot.merge_raw(RAW, 1_000), 2);
        assert_eq!(pot.entries().len(), 2);
        let e = pot.entries().iter().find(|e| e.ssid == "HomeNet").unwrap();
        assert_eq!(e.bssid, "aabbccddeeff");
        assert_eq!(e.station, "112233445566");
        assert_eq!(e.password, "hunter2");
        assert_eq!(e.first_seen, 1_000);
    }

    #[test]
    fn merging_the_same_download_twice_adds_nothing_and_preserves_first_seen() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw(RAW, 1_000);
        assert_eq!(pot.merge_raw(RAW, 9_000), 0);
        assert_eq!(pot.entries().len(), 2);
        assert!(pot.entries().iter().all(|e| e.first_seen == 1_000));
    }

    #[test]
    fn entries_absent_from_a_later_download_still_survive_locally() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw(RAW, 1_000);
        // The account now only returns one of them.
        pot.merge_raw("001122334455:665544332211:CafeWiFi:latte123\n", 2_000);
        assert_eq!(
            pot.entries().len(),
            2,
            "dropping off the account must not delete it locally"
        );
    }

    #[test]
    fn latest_is_the_most_recently_first_seen_entry() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:hunter2\n", 1_000);
        pot.merge_raw("001122334455:665544332211:CafeWiFi:latte123\n", 2_000);
        assert_eq!(pot.latest().unwrap().ssid, "CafeWiFi");
    }

    #[test]
    fn a_password_containing_colons_survives_parsing() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:Net:a:b:c\n", 1_000);
        assert_eq!(pot.entries()[0].password, "a:b:c");
    }

    #[test]
    fn a_changed_password_updates_in_place_without_resetting_first_seen() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:old\n", 1_000);
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:new\n", 5_000);
        assert_eq!(pot.entries().len(), 1);
        assert_eq!(pot.entries()[0].password, "new");
        assert_eq!(pot.entries()[0].first_seen, 1_000);
    }

    #[test]
    fn malformed_and_blank_lines_are_skipped_rather_than_fatal() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        let added = pot.merge_raw("garbage\n\naabbccddeeff:1:Net:pw\nonly:three:fields\n", 1_000);
        assert_eq!(added, 1);
    }

    #[test]
    fn persist_then_load_roundtrips_including_first_seen() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("potfile");
        let mut pot = Potfile::empty(&path);
        pot.merge_raw(RAW, 1_234);
        pot.persist().unwrap();

        let loaded = Potfile::load(&path).unwrap();
        assert_eq!(loaded.entries().len(), 2);
        assert!(loaded.entries().iter().all(|e| e.first_seen == 1_234));
    }

    #[test]
    fn to_wpa_sec_format_reconstructs_the_native_colon_layout_for_export() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:hunter2\n", 1_000);
        assert_eq!(
            pot.to_wpa_sec_format(),
            "aabbccddeeff:112233445566:HomeNet:hunter2\n"
        );
    }

    #[test]
    fn load_of_a_missing_file_is_an_empty_store_not_an_error() {
        let dir = tempdir().unwrap();
        let pot = Potfile::load(&dir.path().join("absent")).unwrap();
        assert_eq!(pot.entries().len(), 0);
    }

    #[test]
    fn a_real_io_error_surfaces_rather_than_masquerading_as_an_empty_store() {
        // A directory where the potfile should be yields a non-NotFound I/O
        // error. Swallowing it would discard every recovered credential.
        let dir = tempdir().unwrap();
        let path = dir.path().join("potfile");
        std::fs::create_dir_all(&path).unwrap();
        assert!(Potfile::load(&path).is_err());
    }

    #[test]
    fn a_tab_in_a_server_supplied_field_cannot_corrupt_the_codec() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("potfile");
        let mut pot = Potfile::empty(&path);
        pot.merge_raw("aabbccddeeff:112233445566:Ev\til:pw\tword\n", 1_000);
        pot.persist().unwrap();

        let loaded = Potfile::load(&path).unwrap();
        assert_eq!(loaded.entries().len(), 1, "row must survive the roundtrip");
        assert_eq!(loaded.entries()[0].ssid, "Ev il");
        assert_eq!(loaded.entries()[0].password, "pw word");
    }
}
