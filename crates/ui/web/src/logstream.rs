//! Live journal tail over WebSocket. One-directional (server -> browser
//! only); the child process is killed the moment the socket closes so a
//! closed browser tab never leaves a `journalctl -f` running forever.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tracing::debug;

pub async fn logstream_handler(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(handle_logstream)
}

async fn handle_logstream(socket: WebSocket) {
    let mut child = match Command::new("journalctl")
        .args([
            "-f",
            "-u",
            "pwnghost-rs",
            "-u",
            "bettercap",
            "-u",
            "pwngrid-peer",
            "-o",
            "short-iso",
        ])
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            debug!("logstream: failed to spawn journalctl: {}", e);
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return;
    };
    let mut lines = BufReader::new(stdout).lines();

    let (mut ws_tx, mut ws_rx) = socket.split();

    // Detect the browser closing the tab even though this side never sends
    // anything -- axum answers pings automatically, so any Err/Close here
    // means the connection is really gone.
    let (close_tx, mut close_rx) = tokio::sync::mpsc::channel::<()>(1);
    tokio::spawn(async move {
        while let Some(msg) = ws_rx.next().await {
            if matches!(msg, Ok(Message::Close(_)) | Err(_)) {
                let _ = close_tx.send(()).await;
                break;
            }
        }
    });

    loop {
        tokio::select! {
            line = lines.next_line() => {
                match line {
                    Ok(Some(text)) => {
                        if ws_tx.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            _ = close_rx.recv() => {
                break;
            }
        }
    }

    let _ = child.kill().await;
    debug!("logstream: session ended, journalctl killed");
}
