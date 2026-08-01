//! L2CAP sockaddr byte layout — platform-free, unit-tested everywhere.
//!
//! `struct sockaddr_l2` (BlueZ `bluetooth/l2cap.h`), 14 bytes:
//! ```c
//! struct sockaddr_l2 {
//!     sa_family_t     l2_family;      // 2 bytes, host order (AF_BLUETOOTH)
//!     unsigned short  l2_psm;         // 2 bytes, LITTLE-endian (htobs)
//!     bdaddr_t        l2_bdaddr;      // 6 bytes, BD_ADDR stored REVERSED
//!     unsigned short  l2_cid;         // 2 bytes, little-endian (htobs)
//!     uint8_t         l2_bdaddr_type; // 1 byte (0 = BR/EDR)
//! };                                  // + 1 pad byte = 14
//! ```
//!
//! Two byte-order details are load-bearing and were previously wrong here
//! (the old code stored the PSM big-endian and the MAC in forward order, with
//! unit tests that asserted that wrong layout -- passing on the dev box while
//! guaranteeing the on-device connect would target the wrong PSM/address):
//!   * `l2_psm` uses `htobs()` -> little-endian on the wire, NOT network order.
//!   * `l2_bdaddr` (`bdaddr_t`) is stored REVERSED vs the human MAC string --
//!     BlueZ's own `str2ba()` reverses the octets, so `AA:BB:CC:DD:EE:FF`
//!     becomes bytes `FF EE DD CC BB AA`. Every raw `sockaddr_l2` user must do
//!     the same or it connects to a byte-reversed (i.e. different) device.

use anyhow::{Context, Result};

pub const AF_BLUETOOTH: u16 = 31;
/// HID Control channel PSM (Bluetooth HID profile).
pub const PSM_HID_CONTROL: u16 = 0x0011;
/// HID Interrupt channel PSM -- where keyboard input reports are delivered
/// (Bluetooth HID profile). This is the channel BlueDucky writes reports to.
pub const PSM_HID_INTERRUPT: u16 = 0x0013;

/// Build a `struct sockaddr_l2` byte image for `mac`, connecting to `psm`
/// (e.g. [`PSM_HID_INTERRUPT`]).
pub fn sockaddr_l2_for_psm(mac: &str, psm: u16) -> Result<[u8; 14]> {
    let mut octets: Vec<u8> = mac
        .split(':')
        .map(|p| u8::from_str_radix(p, 16).context("bad MAC octet"))
        .collect::<Result<_>>()?;
    if octets.len() != 6 {
        anyhow::bail!("MAC must have 6 octets: {mac}");
    }
    // BlueZ bdaddr_t is the MAC reversed (little-endian), matching str2ba().
    octets.reverse();

    let mut a = [0u8; 14];
    a[0..2].copy_from_slice(&AF_BLUETOOTH.to_le_bytes());
    a[2..4].copy_from_slice(&psm.to_le_bytes()); // htobs -> little-endian
    a[4..10].copy_from_slice(&octets); // reversed BD_ADDR
    a[10..12].copy_from_slice(&0u16.to_le_bytes()); // cid
    a[12] = 0; // bdaddr_type: BR/EDR
    a[13] = 0; // pad
    Ok(a)
}

/// Convenience: build the sockaddr targeting the HID interrupt channel.
pub fn sockaddr_l2(mac: &str) -> Result<[u8; 14]> {
    sockaddr_l2_for_psm(mac, PSM_HID_INTERRUPT)
}

/// Recover the human-readable MAC from a sockaddr byte image (un-reverses the
/// stored BD_ADDR).
pub fn mac_from_sockaddr(a: &[u8; 14]) -> String {
    a[4..10]
        .iter()
        .rev()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sockaddr_layout() {
        let a = sockaddr_l2("AA:BB:CC:DD:EE:FF").unwrap();
        // family LE = 31 (0x1F)
        assert_eq!(a[0], 0x1F);
        assert_eq!(a[1], 0x00);
        // PSM 0x0013 (HID interrupt) little-endian -> [0x13, 0x00]
        assert_eq!(a[2], 0x13);
        assert_eq!(a[3], 0x00);
        // BD_ADDR is the MAC reversed
        assert_eq!(&a[4..10], &[0xFF, 0xEE, 0xDD, 0xCC, 0xBB, 0xAA]);
        // cid 0, bdaddr_type BR/EDR, pad 0
        assert_eq!(&a[10..14], &[0, 0, 0, 0]);
        // round-trips back to the original human MAC
        assert_eq!(mac_from_sockaddr(&a), "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn test_psm_selectable() {
        let ctrl = sockaddr_l2_for_psm("AA:BB:CC:DD:EE:FF", PSM_HID_CONTROL).unwrap();
        assert_eq!(&ctrl[2..4], &[0x11, 0x00]); // control PSM, little-endian
    }

    #[test]
    fn test_sockaddr_rejects_bad_mac() {
        assert!(sockaddr_l2("nope").is_err());
        assert!(sockaddr_l2("AA:BB:CC").is_err());
        assert!(sockaddr_l2("GG:BB:CC:DD:EE:FF").is_err());
    }
}
