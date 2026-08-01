//! L2CAP sockaddr byte layout — platform-free, unit-tested everywhere.
//!
//! `struct sockaddr_l2` (bluetooth/l2cap.h), 14 bytes:
//! family (LE u16 = AF_BLUETOOTH), psm (BE u16), 6-byte BD_ADDR,
//! cid (BE u16), bdaddr_type (0 = BR/EDR), ts.

use anyhow::{Context, Result};

pub const AF_BLUETOOTH: u16 = 31;
/// HID interrupt channel (the classic BlueDucky target PSM).
pub const PSM_HID_INTERRUPT: u16 = 0x0011;

/// Build a `struct sockaddr_l2` byte image for the given MAC.
pub fn sockaddr_l2(mac: &str) -> Result<[u8; 14]> {
    let octets: Vec<u8> = mac
        .split(':')
        .map(|p| u8::from_str_radix(p, 16).context("bad MAC octet"))
        .collect::<Result<_>>()?;
    if octets.len() != 6 {
        anyhow::bail!("MAC must have 6 octets: {mac}");
    }
    let mut a = [0u8; 14];
    a[0..2].copy_from_slice(&AF_BLUETOOTH.to_le_bytes());
    a[2..4].copy_from_slice(&PSM_HID_INTERRUPT.to_be_bytes()); // PSM is network order
    a[4..10].copy_from_slice(&octets);
    a[10..12].copy_from_slice(&0u16.to_be_bytes()); // cid
    a[12] = 0; // bdaddr_type: BR/EDR
    a[13] = 0; // ts
    Ok(a)
}

pub fn mac_from_sockaddr(a: &[u8; 14]) -> String {
    a[4..10]
        .iter()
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
        // PSM 0x0011 big-endian
        assert_eq!(a[2], 0x00);
        assert_eq!(a[3], 0x11);
        // MAC octets in order
        assert_eq!(&a[4..10], &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);
        // cid 0, bdaddr_type BR/EDR, ts 0
        assert_eq!(&a[10..14], &[0, 0, 0, 0]);
        assert_eq!(mac_from_sockaddr(&a), "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn test_sockaddr_rejects_bad_mac() {
        assert!(sockaddr_l2("nope").is_err());
        assert!(sockaddr_l2("AA:BB:CC").is_err());
        assert!(sockaddr_l2("GG:BB:CC:DD:EE:FF").is_err());
    }
}
