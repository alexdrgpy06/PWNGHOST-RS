//! Minimal client for the pwngrid mesh peer daemon.
//!
//! pwngrid is the Go daemon upstream pwnagotchi uses for its mesh: it listens
//! on `127.0.0.1:8666`, beacons this unit's identity on the monitor interface,
//! and collects the advertisements of nearby units. Its REST API is the only
//! peer source that actually works on this hardware today.
//!
//! This exists because `agent::MeshManager` is a complete but *unfed*
//! implementation -- it encodes and decodes mesh information elements
//! correctly, yet nothing in the codebase ever calls `update_peer()` with real
//! data (a fact `main.rs` itself documented). Combined with the rebase build
//! deleting pwngrid outright, the dashboard's peer count was structurally
//! pinned at zero, and no amount of UI work could have changed it.
//!
//! Deliberately blocking (`ureq`, same as the bettercap client): callers run it
//! through `spawn_blocking` with a bounded join, because anything awaited on
//! the main loop has to fit inside the systemd watchdog budget.

use anyhow::{Context, Result};
use pwncore::{MacAddr, Mood, Peer};
use serde::Deserialize;

/// What pwngrid reports for a single nearby unit.
///
/// Only the fields consumed here are modelled; pwngrid sends considerably more
/// (encounter counts, session ids, policy) and `serde` ignores the rest, so a
/// pwngrid upgrade that adds fields cannot break this.
#[derive(Debug, Deserialize)]
struct GridPeer {
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    channel: u8,
    #[serde(default)]
    rssi: i16,
    #[serde(default)]
    advertisement: GridAdvertisement,
}

#[derive(Debug, Default, Deserialize)]
struct GridAdvertisement {
    #[serde(default)]
    name: String,
    #[serde(default)]
    identity: String,
    #[serde(default)]
    version: String,
    /// Handshakes captured in the peer's current run.
    #[serde(default)]
    pwnd_run: u32,
    /// pwnagotchi has no explicit level field in the advertisement; it derives
    /// one from lifetime captures. Kept for exactly that.
    #[serde(default)]
    pwnd_tot: u32,
}

pub struct PwngridClient {
    base_url: String,
    agent: ureq::Agent,
}

impl Default for PwngridClient {
    fn default() -> Self {
        Self::new("http://127.0.0.1:8666/api/v1")
    }
}

impl PwngridClient {
    pub fn new(base_url: &str) -> Self {
        // Short timeouts on purpose. pwngrid is a loopback service, so a slow
        // reply means it is wedged rather than busy, and this call sits on the
        // main loop's critical path.
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(2))
            .timeout_read(std::time::Duration::from_secs(3))
            .build();
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            agent,
        }
    }

    /// Nearby mesh peers, translated into this project's [`Peer`] type.
    ///
    /// Peers whose identity cannot be resolved to a MAC are skipped rather than
    /// given a placeholder address: a fabricated peer identity would corrupt
    /// the mood/bond calculations that consume this list.
    pub fn peers(&self) -> Result<Vec<Peer>> {
        let url = format!("{}/mesh/peers", self.base_url);
        let resp = match self.agent.get(&url).call() {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                anyhow::bail!("GET {url} failed: HTTP {code}: {body}");
            }
            Err(e) => return Err(e).with_context(|| format!("GET {url}")),
        };
        let raw: Vec<GridPeer> = resp.into_json().context("decoding pwngrid peer list")?;

        Ok(raw
            .into_iter()
            .filter_map(|p| {
                let mac = mac_from_identity(&p.advertisement.identity)
                    .or_else(|| mac_from_identity(&p.fingerprint))?;
                let name = if p.advertisement.name.is_empty() {
                    mac.to_string()
                } else {
                    p.advertisement.name.clone()
                };
                let mut peer = Peer::new(mac, name, p.channel, p.rssi);
                peer.handshakes_shared = p.advertisement.pwnd_run;
                // Same curve the local personality uses, so a peer's level
                // means the same thing as our own rather than being an
                // unrelated number from another unit's config.
                peer.level = p.advertisement.pwnd_tot / 1000;
                peer.version = p.advertisement.version.clone();
                peer.mood = Mood::Awake;
                Some(peer)
            })
            .collect())
    }
}

/// Best-effort MAC from a pwngrid identity or fingerprint string.
///
/// pwngrid identities are `<mac>_<fingerprint-ish>` in some builds and a bare
/// hex fingerprint in others, so this pulls the first 12 hex characters of the
/// leading field and gives up cleanly if that isn't a MAC.
fn mac_from_identity(identity: &str) -> Option<MacAddr> {
    let head = identity.split('_').next()?;
    let hex: String = head.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() < 12 {
        return None;
    }
    let mut octets = [0u8; 6];
    for (i, octet) in octets.iter_mut().enumerate() {
        *octet = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(MacAddr::from_octets(octets))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac_from_underscore_identity() {
        let mac = mac_from_identity("aabbccddeeff_somefingerprint").unwrap();
        assert_eq!(mac.octets(), [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
    }

    #[test]
    fn parses_mac_from_colon_separated_identity() {
        let mac = mac_from_identity("aa:bb:cc:dd:ee:ff").unwrap();
        assert_eq!(mac.octets(), [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
    }

    #[test]
    fn rejects_too_short_identity() {
        assert!(mac_from_identity("abcd").is_none());
        assert!(mac_from_identity("").is_none());
    }

    /// A peer we cannot identify must be dropped, never given a placeholder
    /// MAC -- a fabricated identity would corrupt bond/mood calculations.
    #[test]
    fn unidentifiable_peers_are_skipped_not_faked() {
        assert!(mac_from_identity("zzzz").is_none());
    }
}
