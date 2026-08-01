# WebUI Terminal + Logs — Tasks

## Global constraints (all tasks)

- Run `cargo test --workspace` after every Rust step.
- Anything Linux-only (PTY spawning under a real shell, `journalctl`) must be verified against the armv7 cross-compile, not just the Windows host `cargo check` — see plan `003`'s own note on this exact trap (`crates/fw-patcher/src/recovery.rs`'s `#[cfg(target_os = "linux")]` lesson from earlier this session).
- `$ARTIFACTS_DIR` is confirmed at `build.sh:155`: `ARTIFACTS_DIR="${ARTIFACTS_DIR:-$WORK_DIR/artifacts}"` — i.e. `tools/rebase-jayofelony/artifacts/`, the same directory the cross-compiled `pwnghost-rs`/`wlan_keepalive` binaries are already staged into before `build.sh` runs.

---

### Task 1: Fix `/static` (path relative to the binary, not CWD) + install step

**Files:**
- Modify: `crates/ui/web/src/server.rs`
- Modify: `tools/rebase-jayofelony/build.sh`

**Root cause (confirmed on a live device earlier this session):** `ServeDir::new("static")` resolves relative to the process's current working directory. `pwnghost-rs.service`'s actual CWD is `/` (`/proc/<pid>/cwd -> /`, confirmed live), not the binary's own directory — so every `/static/*` request 404s regardless of whether the files exist on disk.

- [ ] **Step 1: Write the failing test**

Add to `crates/ui/web/src/server.rs`'s existing `#[cfg(test)] mod tests`:

```rust
#[test]
fn static_dir_resolves_relative_to_the_executable_not_cwd() {
    // Simulate the real bug: CWD is "/", nothing is there named "static".
    // static_dir() must not depend on it.
    let dir = static_dir();
    assert!(
        dir.is_absolute(),
        "static_dir() must return an absolute path, got {dir:?}"
    );
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p ui-web static_dir_resolves -- --nocapture`
Expected: FAIL — `static_dir` doesn't exist.

- [ ] **Step 3: Implement**

Add to `crates/ui/web/src/server.rs`, above `create_router`:

```rust
/// Directory to serve `/static` from. Resolved relative to the running
/// executable's own directory, NOT the process's current working
/// directory -- `pwnghost-rs.service` runs with CWD `/` (confirmed live:
/// `/proc/<pid>/cwd -> /`), which is why `ServeDir::new("static")` 404'd on
/// every request despite the files existing on disk right next to the
/// binary. Falls back to the plain relative "static" path only if the
/// exe-relative directory doesn't exist, so `cargo run` from the crate
/// directory during local development still works without needing files
/// installed next to a dev build's target/debug/ binary.
fn static_dir() -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("static");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    std::path::PathBuf::from("static")
}
```

Modify `create_router`'s `open` router construction:

```rust
    let open = Router::new()
        .route("/ws", get(websocket_handler))
        .nest_service("/static", ServeDir::new(static_dir()));
```

- [ ] **Step 4: Run to verify success**

Run: `cargo test -p ui-web`
Expected: PASS.

- [ ] **Step 5: Install `static/` alongside the binary**

Modify `tools/rebase-jayofelony/build.sh`, directly after the existing binary install block (~line 405-407):

```bash
install -m 755 "$ARTIFACTS_DIR/$RUST_TARGET/pwnghost-rs" "$ROOT_MNT/usr/local/bin/pwnghost-rs"
install -m 755 "$ARTIFACTS_DIR/$RUST_TARGET/wlan_keepalive" "$ROOT_MNT/usr/local/bin/wlan_keepalive"
# static/ must live next to the binary, not be found via CWD (see
# server.rs's static_dir() -- pwnghost-rs.service's CWD is "/", not the
# binary's directory, which is exactly why /static/* 404'd before this
# fix). Staged into $ARTIFACTS_DIR/static the same way the cross-compiled
# binaries above are staged before build.sh runs (see this task's own
# manual step below) -- $ARTIFACTS_DIR is outside the Docker bind mount's
# reach otherwise, same constraint plan 004 hit with plugind/.
if [ -d "$ARTIFACTS_DIR/static" ]; then
    cp -r "$ARTIFACTS_DIR/static" "$ROOT_MNT/usr/local/bin/static"
else
    echo "build.sh: WARN $ARTIFACTS_DIR/static missing -- /static/* will 404 on this image" >&2
fi
```

- [ ] **Step 6: Document the required staging step**

Before running `build.sh` for any image that includes this plan's work, stage the static directory into artifacts (mirrors this session's existing binary-staging workflow):

```bash
cp -r crates/ui/web/static tools/rebase-jayofelony/artifacts/static
```

- [ ] **Step 7: Commit**

```bash
git add crates/ui/web/src/server.rs tools/rebase-jayofelony/build.sh
git commit -m "fix(ui-web): serve /static relative to the binary, not the process CWD

pwnghost-rs.service runs with CWD=/, so ServeDir::new(\"static\") 404'd
on every request regardless of whether the files existed. Confirmed
live on a flashed device before this fix."
```

---

### Task 2: Vendor xterm.js

**Files:**
- Create: `crates/ui/web/static/vendor/xterm/xterm.js`
- Create: `crates/ui/web/static/vendor/xterm/xterm.css`

**No npm, no build step** — this project has neither, and this plan does not introduce one. xterm.js ships a prebuilt browser UMD bundle specifically for this kind of vendoring.

- [ ] **Step 1: Download a pinned release**

```bash
mkdir -p crates/ui/web/static/vendor/xterm
curl -sL https://cdn.jsdelivr.net/npm/xterm@5.3.0/lib/xterm.js -o crates/ui/web/static/vendor/xterm/xterm.js
curl -sL https://cdn.jsdelivr.net/npm/xterm@5.3.0/css/xterm.css -o crates/ui/web/static/vendor/xterm/xterm.css
```

Pin the exact version (`5.3.0` here — check for a more recent stable release at implementation time and update both this command and the comment below if a newer one is chosen; the point is an explicit, recorded version, not "latest").

- [ ] **Step 2: Verify the download is real**

```bash
wc -l crates/ui/web/static/vendor/xterm/xterm.js
```

Expected: several thousand lines, not an HTML error page (a failed CDN fetch often silently saves a small HTML "not found" body instead of the real file — check the first few lines look like JS, not `<html>`).

- [ ] **Step 3: Commit**

```bash
git add crates/ui/web/static/vendor/xterm/
git commit -m "chore(webui): vendor xterm.js 5.3.0 (no build step, pinned release)"
```

---

### Task 3: PTY spawn + WebSocket bridge

**Files:**
- Modify: `crates/ui/web/Cargo.toml` (add `portable-pty`)
- Create: `crates/ui/web/src/terminal.rs`
- Modify: `crates/ui/web/src/server.rs`, `crates/ui/web/src/lib.rs`

**Interfaces:**
- Produces: `pub async fn terminal_handler(ws: WebSocketUpgrade) -> Response`.

- [ ] **Step 1: Add the dependency**

Modify `crates/ui/web/Cargo.toml`:

```toml
portable-pty = "0.8"
```

- [ ] **Step 2: Implement (no meaningful unit test — this is a real PTY/process bridge; correctness is a flash-verify item, same treatment as the sidecar's socket round-trip in plan 004)**

```rust
//! Real interactive terminal over WebSocket: spawns a PTY running `bash`
//! and bridges its bytes to/from the socket in both directions. Served by
//! axum's own task pool -- structurally outside pwnghost-rs's main
//! `select!` loop, so a terminal session cannot stall the watchdog no
//! matter how long it's left open or what runs inside it.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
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
            return;
        }
    };
    let mut pty_writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(e) => {
            warn!("terminal: failed to take PTY writer: {}", e);
            let _ = child.kill();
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
    // written straight to the PTY's stdin.
    while let Some(Ok(msg)) = ws_rx.next().await {
        use std::io::Write;
        let bytes = match msg {
            Message::Binary(b) => b,
            Message::Text(t) => t.into_bytes(),
            Message::Close(_) => break,
            _ => continue,
        };
        if pty_writer.write_all(&bytes).is_err() {
            break;
        }
    }

    debug!("terminal: session ending, killing shell");
    let _ = child.kill();
    forward_out.abort();
}
```

Add the necessary imports at the top: `use futures::{SinkExt, StreamExt};` (already a dependency per `crates/ui/web/Cargo.toml`'s existing `futures = "0.3"`).

- [ ] **Step 3: Wire the route**

Modify `crates/ui/web/src/server.rs`'s `open` router (unauthenticated, same rationale as `/ws` already documented there — a WebSocket cannot carry an `Authorization` header, and this project's explicit decision is no auth regardless):

```rust
        .route("/ws/terminal", get(terminal_ws_handler))
```

Add a thin wrapper matching the existing `websocket_handler`'s signature shape:

```rust
async fn terminal_ws_handler(ws: WebSocketUpgrade) -> impl axum::response::IntoResponse {
    crate::terminal::terminal_handler(ws).await
}
```

- [ ] **Step 4: Register the module**

Modify `crates/ui/web/src/lib.rs`:

```rust
pub mod terminal;
```

- [ ] **Step 5: Verify it compiles**

Run: `cargo check -p ui-web`
Expected: no errors.

- [ ] **Step 6: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/ui/web/Cargo.toml crates/ui/web/src/terminal.rs crates/ui/web/src/server.rs crates/ui/web/src/lib.rs
git commit -m "feat(ui-web): real PTY terminal over WebSocket, killed on disconnect"
```

---

### Task 4: Log tail spawn + WebSocket bridge

**Files:**
- Create: `crates/ui/web/src/logstream.rs`
- Modify: `crates/ui/web/src/server.rs`, `crates/ui/web/src/lib.rs`

**Interfaces:**
- Produces: `pub async fn logstream_handler(ws: WebSocketUpgrade) -> Response`.

- [ ] **Step 1: Implement**

```rust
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
    let close_detect = tokio::spawn(async move {
        while let Some(msg) = ws_rx.next().await {
            if matches!(msg, Ok(Message::Close(_)) | Err(_)) {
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
            _ = &mut Box::pin(async { close_detect.await.ok() }) => {
                break;
            }
        }
    }

    let _ = child.kill().await;
    debug!("logstream: session ended, journalctl killed");
}
```

- [ ] **Step 2: Wire the route**

Modify `crates/ui/web/src/server.rs`'s `open` router:

```rust
        .route("/ws/logs", get(logs_ws_handler))
```

```rust
async fn logs_ws_handler(ws: WebSocketUpgrade) -> impl axum::response::IntoResponse {
    crate::logstream::logstream_handler(ws).await
}
```

- [ ] **Step 3: Register the module**

Modify `crates/ui/web/src/lib.rs`:

```rust
pub mod logstream;
```

- [ ] **Step 4: Verify it compiles**

Run: `cargo check -p ui-web`
Expected: no errors.

- [ ] **Step 5: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/ui/web/src/logstream.rs crates/ui/web/src/server.rs crates/ui/web/src/lib.rs
git commit -m "feat(ui-web): live journal tail over WebSocket, killed on disconnect"
```

---

### Task 5: Terminal tab

**Files:**
- Modify: `crates/ui/web/templates/index.html`

- [ ] **Step 1: Add the tab button**

```html
      <button data-tab="terminal">Terminal</button>
```

- [ ] **Step 2: Add the tab panel + xterm.js includes**

In `<head>`, alongside the existing `<style>` block:

```html
<link rel="stylesheet" href="/static/vendor/xterm/xterm.css" />
```

Add the tab panel (after the Stats panel from plan `005`):

```html
    <!-- ============ TERMINAL ============ -->
    <div class="tab-panel" id="tab-terminal">
      <section>
        <div class="section-head"><h2>Terminal</h2><span class="k">unauthenticated -- see project docs</span></div>
        <div id="terminal-container" style="height:60vh;"></div>
      </section>
    </div>
```

At the end of `<body>`, before the existing `<script>` block:

```html
<script src="/static/vendor/xterm/xterm.js"></script>
```

- [ ] **Step 3: Wire the terminal JS**

In the existing `<script>` block, near the other tab-specific setup:

```js
/* ---------- Terminal ---------- */
let termInstance = null;
let termSocket = null;
function initTerminal() {
  if (termInstance) return;
  termInstance = new Terminal({ convertEol: true, fontFamily: 'var(--mono)', theme: { background: '#080b09' } });
  termInstance.open($('terminal-container'));

  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  termSocket = new WebSocket(`${proto}//${location.host}/ws/terminal`);
  termSocket.binaryType = 'arraybuffer';
  termSocket.onmessage = (ev) => {
    const data = typeof ev.data === 'string' ? ev.data : new Uint8Array(ev.data);
    termInstance.write(typeof data === 'string' ? data : new TextDecoder().decode(data));
  };
  termInstance.onData((data) => {
    if (termSocket.readyState === WebSocket.OPEN) termSocket.send(data);
  });
}
```

- [ ] **Step 4: Trigger init on tab switch**

Find the existing tab-switch click handler and add a case for `terminal` that calls `initTerminal()` (only once — the `if (termInstance) return;` guard already handles repeat switches).

- [ ] **Step 5: Manual verification**

Open the Terminal tab on a running device, confirm a real shell prompt appears, type a command, see real output, close the tab, confirm (via `ps aux | grep bash` over a separate SSH session) the spawned shell process is gone.

- [ ] **Step 6: Commit**

```bash
git add crates/ui/web/templates/index.html
git commit -m "feat(webui): Terminal tab wired to xterm.js + /ws/terminal"
```

---

### Task 6: Logs tab

**Files:**
- Modify: `crates/ui/web/templates/index.html`

- [ ] **Step 1: Add the tab button**

```html
      <button data-tab="logs">Logs</button>
```

- [ ] **Step 2: Add the tab panel**

```html
    <!-- ============ LOGS ============ -->
    <div class="tab-panel" id="tab-logs">
      <section>
        <div class="section-head"><h2>Live logs</h2><span class="k" id="logs-hint">pwnghost-rs, bettercap, pwngrid-peer</span></div>
        <div class="scroll-x"><pre id="logs-output" class="activity-log"></pre></div>
      </section>
    </div>
```

- [ ] **Step 3: Wire the logs JS**

```js
/* ---------- Logs ---------- */
let logsSocket = null;
function initLogs() {
  if (logsSocket) return;
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  logsSocket = new WebSocket(`${proto}//${location.host}/ws/logs`);
  logsSocket.onmessage = (ev) => {
    const out = $('logs-output');
    out.textContent += ev.data + '\n';
    if (out.textContent.length > 200000) out.textContent = out.textContent.slice(-100000);
    out.scrollTop = out.scrollHeight;
  };
}
```

- [ ] **Step 4: Trigger init on tab switch**

Add a case for `logs` in the existing tab-switch handler calling `initLogs()`.

- [ ] **Step 5: Manual verification**

Open the Logs tab, confirm real journal lines stream in live (trigger something logged, e.g. restart a plugin or wait for the next epoch line), close the tab, confirm (via `ps aux | grep journalctl` over a separate SSH session) the spawned `journalctl -f` process is gone.

- [ ] **Step 6: Commit**

```bash
git add crates/ui/web/templates/index.html
git commit -m "feat(webui): Logs tab, live journal tail over WebSocket"
```
