//! pwnghost-rs library modules

pub mod display_runner;
pub mod internet;
pub mod sysinfo;

/// Durable upload-queue directory. On the SD card, never the 10 MB zram data
/// mount -- a queue that does not survive a power cut is not a queue.
pub const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";
/// Merged wpa-sec cracked-credential store (see `pwncore::potfile`).
pub const WPA_SEC_POTFILE: &str = "/var/lib/pwnghost/wpa-sec/potfile";
