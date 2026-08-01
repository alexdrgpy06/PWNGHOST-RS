//! Real interactive terminal over WebSocket: spawns a PTY running `bash`
//! and bridges its bytes to/from the socket in both directions. Served by
//! axum's own task pool -- structurally outside pwnghost-rs's main
//! `select!` loop, so a terminal session cannot stall the watchdog no
//! matter how long it's left open or what runs inside it.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use futures::{SinkExt, StreamExt};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use tracing::{debug, warn};

pub async fn terminal_handler(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(handle_terminal)
}

async fn handle_terminal(socket: WebSocket) {
    let pty_system = native_pty_system();
    let pair = match pty_system.openpty(PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    }) {
        Ok(p) => p,
        Err(e) => {
            warn!("terminal: failed to open PTY: {}", e);
            return;
        }
    };

    let mut cmd = CommandBuilder::new("bash");
    cmd.env("TERM", "xterm-256color");
    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(e) => {
            warn!("terminal: failed to spawn shell: {}", e);
            return;
        }
    };
    drop(pair.slave);

    let mut pty_reader = match pair.master.try_clone_reader() {
        Ok(r) => r,
        Err(e) => {
            warn!("terminal: failed to clone PTY reader: {}", e);
            let _ = child.kill();
            let _ = tokio::task::spawn_blocking(move || child.wait()).await;
            return;
        }
    };
    let mut pty_writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(e) => {
            warn!("terminal: failed to take PTY writer: {}", e);
            let _ = child.kill();
            let _ = tokio::task::spawn_blocking(move || child.wait()).await;
            return;
        }
    };

    let (mut ws_tx, mut ws_rx) = socket.split();

    // PTY -> WebSocket: portable-pty's reader is a blocking std::io::Read,
    // so it runs on a dedicated blocking thread and forwards bytes through
    // an mpsc channel to the async side, same "don't block the runtime"
    // shape used for the sidecar's own socket I/O in plan 004.
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = [0u8; 4096];
        loop {
            match pty_reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let forward_out = tokio::spawn(async move {
        while let Some(chunk) = out_rx.recv().await {
            if ws_tx.send(Message::Binary(chunk)).await.is_err() {
                break;
            }
        }
    });

    // WebSocket -> PTY: the browser sends keystrokes as Binary/Text frames;
    // written straight to the PTY's stdin. Each write goes through
    // spawn_blocking since the writer is a blocking std::io::Write and a
    // stalled write (large paste, suspended foreground process) must not
    // stall a shared tokio worker.
    while let Some(Ok(msg)) = ws_rx.next().await {
        let bytes = match msg {
            Message::Binary(b) => b,
            Message::Text(t) => t.into_bytes(),
            Message::Close(_) => break,
            _ => continue,
        };
        let write = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let result = pty_writer.write_all(&bytes);
            (pty_writer, result)
        })
        .await;
        match write {
            Ok((w, Ok(()))) => pty_writer = w,
            _ => break,
        }
    }

    debug!("terminal: session ending, killing shell");
    let _ = child.kill();
    let _ = tokio::task::spawn_blocking(move || child.wait()).await;
    forward_out.abort();
}
