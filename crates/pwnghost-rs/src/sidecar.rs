//! Fire-and-forget client for the pwnghost-plugind Unix socket.
//!
//! The single hard rule this file exists to enforce: nothing on the main
//! `select!` loop may ever `.await` a round-trip to the sidecar. This
//! project already paid for that lesson once (the plugin_webhook lock, the
//! `ping` timeout that took the watchdog down) -- `send_event` is a
//! non-blocking `try_send` into a bounded channel; a background task owns
//! the actual socket connection, reconnect logic, and all I/O.
//!
//! Sidecar unreachable, crashed, or restarting all look identical from the
//! caller's side: the event is dropped after one debug log line, never an
//! error the main loop has to handle.

use serde::Serialize;
use std::path::PathBuf;
use tokio::sync::mpsc;
use tracing::{debug, warn};

#[cfg(target_os = "linux")]
use tokio::io::AsyncWriteExt;
#[cfg(target_os = "linux")]
use tokio::net::UnixStream;

const CHANNEL_CAPACITY: usize = 256;
#[cfg(target_os = "linux")]
const RECONNECT_BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(target_os = "linux")]
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Serialize)]
struct Event<'a> {
    hook: &'a str,
    args: serde_json::Value,
}

#[derive(Clone)]
pub struct SidecarClient {
    tx: mpsc::Sender<String>,
}

impl SidecarClient {
    /// Spawn the background task that owns the actual socket connection and
    /// return a cheap-to-clone handle. `socket_path` is typically
    /// `/run/pwnghost/plugind.sock`.
    pub fn spawn(socket_path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel(CHANNEL_CAPACITY);
        tokio::spawn(run(socket_path, rx));
        Self { tx }
    }

    /// Queue `hook` with `args` for delivery. Never blocks: a full channel
    /// (sidecar unreachable, events piling up) drops the event and logs
    /// once at debug level -- this must never be a reason the main loop
    /// stalls or the watchdog misses a beat.
    pub fn send_event(&self, hook: &str, args: serde_json::Value) {
        let line = match serde_json::to_string(&Event { hook, args }) {
            Ok(mut s) => {
                s.push('\n');
                s
            }
            Err(e) => {
                warn!("sidecar: failed to serialize event '{}': {}", hook, e);
                return;
            }
        };
        if self.tx.try_send(line).is_err() {
            debug!("sidecar: event queue full or closed, dropping '{}' event", hook);
        }
    }
}

/// Owns the actual connection: reconnects with a fixed backoff whenever the
/// socket is missing or a write fails, otherwise drains the queue.
///
/// This is the real Linux implementation and the only one that ships -- the
/// sidecar is a `pwnghost-plugind` Unix socket that only ever exists on the
/// target hardware. Non-Linux hosts get the stub below purely so
/// `cargo check`/`cargo test` succeed on dev machines that never run the
/// actual binary.
#[cfg(target_os = "linux")]
async fn run(socket_path: PathBuf, mut rx: mpsc::Receiver<String>) {
    let mut stream: Option<UnixStream> = None;
    while let Some(line) = rx.recv().await {
        if stream.is_none() {
            match UnixStream::connect(&socket_path).await {
                Ok(s) => stream = Some(s),
                Err(e) => {
                    debug!(
                        "sidecar: could not connect to {:?}: {} (dropping event)",
                        socket_path, e
                    );
                    tokio::time::sleep(RECONNECT_BACKOFF).await;
                    continue;
                }
            }
        }
        let result = tokio::time::timeout(WRITE_TIMEOUT, async {
            stream.as_mut().unwrap().write_all(line.as_bytes()).await
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                debug!("sidecar: write failed ({}), will reconnect on next event", e);
                stream = None;
            }
            Err(_) => {
                warn!("sidecar: write timed out after {:?}, will reconnect", WRITE_TIMEOUT);
                stream = None;
            }
        }
    }
}

/// Non-Linux stub: there is no Unix socket sidecar on this platform (this
/// build only exists for `cargo check`/`cargo test` on a dev host such as
/// Windows). Drain the channel so senders never block on a full queue, and
/// log once that events are being discarded rather than attempting any real
/// socket I/O.
#[cfg(not(target_os = "linux"))]
async fn run(socket_path: PathBuf, mut rx: mpsc::Receiver<String>) {
    debug!(
        "sidecar: no Unix socket support on this platform, {:?} will not be used; draining events",
        socket_path
    );
    while let Some(_line) = rx.recv().await {
        debug!("sidecar: dropping event, unsupported platform");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_serializes_with_hook_and_args() {
        let json = serde_json::to_string(&Event {
            hook: "on_handshake",
            args: serde_json::json!({"bssid": "AA:BB"}),
        })
        .unwrap();
        assert!(json.contains("\"hook\":\"on_handshake\""));
        assert!(json.contains("\"bssid\":\"AA:BB\""));
    }

    #[tokio::test]
    async fn send_event_does_not_panic_when_receiver_is_dropped() {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let client = SidecarClient { tx };
        client.send_event("on_handshake", serde_json::json!({}));
    }

    #[tokio::test]
    async fn send_event_does_not_block_when_channel_is_full() {
        let (tx, mut rx) = mpsc::channel(1);
        let client = SidecarClient { tx };
        client.send_event("on_epoch", serde_json::json!({}));
        let start = std::time::Instant::now();
        client.send_event("on_epoch", serde_json::json!({}));
        assert!(
            start.elapsed() < std::time::Duration::from_millis(50),
            "send_event must never block the caller"
        );
        rx.close();
    }
}
