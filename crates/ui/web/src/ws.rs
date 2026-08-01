//! WebSocket manager for live updates

use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    response::Response,
};
use futures::{sink::SinkExt, stream::StreamExt};
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::broadcast;
use tracing::debug;

/// Live update message types
#[derive(Serialize, Clone)]
#[serde(tag = "type")]
pub enum LiveUpdate {
    Session {
        epoch: u64,
        uptime: u64,
        aps: usize,
        handshakes: u32,
        channel: u8,
        mood: String,
        face: String,
        phrase: String,
        level: u32,
        xp: u32,
        peers: usize,
    },
    Handshake {
        id: String,
        bssid: String,
        ssid: Option<String>,
        channel: u8,
        handshake_type: String,
    },
    Peer {
        mac: String,
        name: String,
        channel: u8,
        mood: String,
        level: u32,
    },
    PeerLost {
        mac: String,
    },
    ChannelChange {
        channel: u8,
    },
    MoodChange {
        mood: String,
        face: String,
        phrase: String,
    },
    Status {
        cpu_temp: Option<f32>,
        ram_used: u64,
        ram_total: u64,
        battery: Option<u8>,
        charging: bool,
    },
    /// A real-time status line from the agent's capture/recon activity
    /// (level + free-text message, ANSI-stripped). This is the live signal
    /// of scanning/capture activity (channel hops, associations, deauths,
    /// etc.) available in the UI, so the web dashboard surfaces it directly
    /// as a scrolling feed instead of that activity being invisible outside
    /// `journalctl`.
    Activity {
        level: String,
        message: String,
    },
}

/// How many feed events to retain for replay to newly-connected clients.
const HISTORY_LIMIT: usize = 200;

/// WebSocket manager for broadcasting updates
pub struct WebSocketManager {
    sender: broadcast::Sender<LiveUpdate>,
    /// Recent feed events, replayed to each client on connect.
    ///
    /// A `broadcast` channel only ever delivers to subscribers that already
    /// existed when a message was sent, so a browser opening the dashboard saw
    /// a completely empty activity feed until the next event happened to fire
    /// -- and a page refresh threw away everything it had accumulated. That
    /// read as "live activity shows nothing", even on a device that had been
    /// capturing all along.
    ///
    /// A plain `std::sync::Mutex` is deliberate: it is only ever held for a
    /// push or a clone, never across an `.await`, so it cannot participate in
    /// the kind of lock-across-await stall that took the main loop down.
    history: std::sync::Mutex<std::collections::VecDeque<LiveUpdate>>,
}

impl WebSocketManager {
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(100);
        Self {
            sender,
            history: std::sync::Mutex::new(std::collections::VecDeque::new()),
        }
    }

    /// Broadcast update to all connected clients
    pub fn broadcast(&self, update: LiveUpdate) {
        // Only the discrete feed events are worth replaying. `Session` and
        // `Status` are high-frequency samples where only the newest value has
        // any meaning -- replaying 200 stale ones would just be noise, and a
        // fresh one arrives within a tick anyway.
        if matches!(
            update,
            LiveUpdate::Activity { .. }
                | LiveUpdate::Handshake { .. }
                | LiveUpdate::Peer { .. }
                | LiveUpdate::PeerLost { .. }
        ) {
            if let Ok(mut history) = self.history.lock() {
                if history.len() >= HISTORY_LIMIT {
                    history.pop_front();
                }
                history.push_back(update.clone());
            }
        }
        let _ = self.sender.send(update);
    }

    /// Snapshot of the retained feed events, oldest first.
    pub fn history(&self) -> Vec<LiveUpdate> {
        self.history
            .lock()
            .map(|h| h.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Subscribe to updates
    pub fn subscribe(&self) -> broadcast::Receiver<LiveUpdate> {
        self.sender.subscribe()
    }

    /// Handle a WebSocket upgrade for this manager.
    pub fn handle_upgrade(self: Arc<Self>, ws: WebSocketUpgrade) -> Response {
        ws.on_upgrade(move |socket| handle_socket(socket, self))
    }
}

/// Handle individual WebSocket connection
async fn handle_socket(socket: WebSocket, manager: Arc<WebSocketManager>) {
    // Subscribe BEFORE snapshotting the history, so an event landing between
    // the two is duplicated rather than dropped. A repeated line in the feed is
    // harmless; a missing one is the bug this is fixing.
    let mut broadcast_rx = manager.subscribe();
    let backlog = manager.history();
    let (mut sender, mut receiver_ws) = socket.split();

    // Spawn task to forward broadcasts to WebSocket
    let send_task = tokio::spawn(async move {
        // Replay what happened before this client connected, so the feed is
        // populated on page load instead of blank until the next event.
        for update in backlog {
            if let Ok(msg) = serde_json::to_string(&update) {
                if sender.send(Message::Text(msg)).await.is_err() {
                    return;
                }
            }
        }
        while let Ok(update) = broadcast_rx.recv().await {
            if let Ok(msg) = serde_json::to_string(&update) {
                if sender.send(Message::Text(msg)).await.is_err() {
                    break;
                }
            }
        }
    });

    // Drain incoming messages until the client closes (axum auto-answers pings).
    while let Some(msg) = receiver_ws.next().await {
        if matches!(msg, Ok(Message::Close(_)) | Err(_)) {
            break;
        }
    }

    send_task.abort();
    debug!("WebSocket connection closed");
}

/// Helper functions for broadcasting updates
impl WebSocketManager {
    #[allow(clippy::too_many_arguments)]
    pub fn broadcast_session(
        &self,
        epoch: u64,
        uptime: u64,
        aps: usize,
        handshakes: u32,
        channel: u8,
        mood: String,
        face: String,
        phrase: String,
        level: u32,
        xp: u32,
        peers: usize,
    ) {
        self.broadcast(LiveUpdate::Session {
            epoch,
            uptime,
            aps,
            handshakes,
            channel,
            mood,
            face,
            phrase,
            level,
            xp,
            peers,
        });
    }

    pub fn broadcast_handshake(
        &self,
        id: String,
        bssid: String,
        ssid: Option<String>,
        channel: u8,
        handshake_type: String,
    ) {
        self.broadcast(LiveUpdate::Handshake {
            id,
            bssid,
            ssid,
            channel,
            handshake_type,
        });
    }

    pub fn broadcast_peer(&self, mac: String, name: String, channel: u8, mood: String, level: u32) {
        self.broadcast(LiveUpdate::Peer {
            mac,
            name,
            channel,
            mood,
            level,
        });
    }

    pub fn broadcast_peer_lost(&self, mac: String) {
        self.broadcast(LiveUpdate::PeerLost { mac });
    }

    pub fn broadcast_channel_change(&self, channel: u8) {
        self.broadcast(LiveUpdate::ChannelChange { channel });
    }

    pub fn broadcast_mood_change(&self, mood: String, face: String, phrase: String) {
        self.broadcast(LiveUpdate::MoodChange { mood, face, phrase });
    }

    pub fn broadcast_status(
        &self,
        cpu_temp: Option<f32>,
        ram_used: u64,
        ram_total: u64,
        battery: Option<u8>,
        charging: bool,
    ) {
        self.broadcast(LiveUpdate::Status {
            cpu_temp,
            ram_used,
            ram_total,
            battery,
            charging,
        });
    }

    pub fn broadcast_activity(&self, level: String, message: String) {
        self.broadcast(LiveUpdate::Activity { level, message });
    }
}

impl Default for WebSocketManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ws_manager() {
        let manager = WebSocketManager::new();
        let _rx = manager.subscribe();
        // Just verify it creates
    }
}
