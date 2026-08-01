# Plugin Sidecar Infrastructure — Tasks

## Global constraints (all tasks)

- Python tests run with `pytest` + `pytest-asyncio` (dev-only, not shipped on-device — install with `pip install pytest pytest-asyncio` in your dev environment; they never touch `build.sh` or the image).
- Python code targets 3.9 syntax (the base image's actual interpreter, confirmed live: `python3 -V` → 3.9.2) — no `match` statements, no `X | Y` union type hints.
- Rust: run `cargo test --workspace` after every Rust step; `cargo check --workspace` must stay warning-free.
- No code path from `pwnghost-rs`'s main `select!` loop may `.await` the sidecar socket directly — only `SidecarClient::send_event()` (a non-blocking `try_send`) is allowed there.

---

### Task 1: `Plugin` base class + hook constants

**Files:**
- Create: `tools/rebase-jayofelony/plugind/pwnghost_plugind/__init__.py`

**Interfaces:**
- Produces: `class Plugin` (base class), `HOOKS: tuple[str, ...]` — both imported by every later task in this plan.

- [ ] **Step 1: Write the file (no test framework needed — this is a pure declaration, exercised indirectly by Task 2's tests)**

```python
"""Base class and hook names for pwnghost-plugind community-style plugins.

Mirrors the hook subset documented in
docs/superpowers/specs/2026-08-01-webui-plugin-hybrid-revamp-design.md's
Architecture section. A plugin overrides only the hooks it cares about;
unimplemented hooks are simply absent (same "optional hook, no-op if
absent" convention the existing Lua plugins already use).
"""

HOOKS = (
    "on_loaded",
    "on_ready",
    "on_internet_available",
    "on_handshake",
    "on_epoch",
    "on_webhook",
    "on_ui_update",
)


class Plugin:
    """Base class every sidecar plugin subclasses.

    `name` defaults to the source filename (set by the loader) if left
    unset on the subclass.
    """

    name = ""

    def on_loaded(self):
        pass

    def on_ready(self):
        pass

    def on_internet_available(self):
        pass

    def on_handshake(self, bssid, ssid, hashcat_path, pcapng_path):
        pass

    def on_epoch(self, epoch, status):
        pass

    def on_webhook(self, path, method, body):
        """Return (status_code: int, response_body: str)."""
        return 200, "OK"

    def on_ui_update(self, status):
        pass
```

- [ ] **Step 2: Commit**

```bash
git add tools/rebase-jayofelony/plugind/pwnghost_plugind/__init__.py
git commit -m "feat(plugind): Plugin base class and hook constants"
```

---

### Task 2: Plugin loader

**Files:**
- Create: `tools/rebase-jayofelony/plugind/pwnghost_plugind/loader.py`
- Create: `tools/rebase-jayofelony/plugind/tests/test_loader.py`

**Interfaces:**
- Consumes: `Plugin` (Task 1).
- Produces: `def load_plugins(plugin_dir) -> dict[str, Plugin]`.

- [ ] **Step 1: Write the failing tests**

```python
import textwrap

from pwnghost_plugind import Plugin
from pwnghost_plugind.loader import load_plugins


def test_loads_a_valid_plugin(tmp_path):
    (tmp_path / "hello.py").write_text(textwrap.dedent("""
        from pwnghost_plugind import Plugin

        class HelloPlugin(Plugin):
            name = "hello"
    """))
    plugins = load_plugins(tmp_path)
    assert "hello" in plugins
    assert isinstance(plugins["hello"], Plugin)


def test_skips_files_starting_with_underscore(tmp_path):
    (tmp_path / "_helper.py").write_text(
        "from pwnghost_plugind import Plugin\nclass X(Plugin):\n    pass\n"
    )
    assert load_plugins(tmp_path) == {}


def test_broken_plugin_does_not_crash_the_loader(tmp_path):
    (tmp_path / "broken.py").write_text("raise RuntimeError('boom')\n")
    (tmp_path / "good.py").write_text(textwrap.dedent("""
        from pwnghost_plugind import Plugin
        class GoodPlugin(Plugin):
            name = "good"
    """))
    plugins = load_plugins(tmp_path)
    assert list(plugins.keys()) == ["good"]


def test_missing_directory_returns_empty(tmp_path):
    assert load_plugins(tmp_path / "does-not-exist") == {}


def test_plugin_without_explicit_name_uses_filename(tmp_path):
    (tmp_path / "myplugin.py").write_text(textwrap.dedent("""
        from pwnghost_plugind import Plugin
        class SomeClass(Plugin):
            pass
    """))
    plugins = load_plugins(tmp_path)
    assert "myplugin" in plugins
```

- [ ] **Step 2: Run to verify failure**

Run (from `tools/rebase-jayofelony/plugind/`): `python3 -m pytest tests/test_loader.py -v`
Expected: FAIL — `ModuleNotFoundError: No module named 'pwnghost_plugind.loader'`

- [ ] **Step 3: Implement**

```python
"""Discovers and instantiates Plugin subclasses from a directory of .py
files.

Each file is imported by file path (not package import, so plugins don't
need to be installed anywhere) and every Plugin subclass found in it is
instantiated once. A plugin whose import or instantiation fails is skipped
with a logged error rather than crashing the whole sidecar -- one broken
community plugin must not take down every other plugin, which is the whole
point of running this as a separate process from the agent in the first
place.
"""

import importlib.util
import logging
import pathlib

from . import Plugin

log = logging.getLogger("pwnghost_plugind.loader")


def load_plugins(plugin_dir):
    plugin_dir = pathlib.Path(plugin_dir)
    plugins = {}
    if not plugin_dir.is_dir():
        return plugins

    for path in sorted(plugin_dir.glob("*.py")):
        if path.name.startswith("_"):
            continue
        try:
            spec = importlib.util.spec_from_file_location(path.stem, path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
        except Exception:
            log.exception("failed to import plugin file %s", path)
            continue

        for attr_name in dir(module):
            attr = getattr(module, attr_name)
            if isinstance(attr, type) and issubclass(attr, Plugin) and attr is not Plugin:
                try:
                    instance = attr()
                except Exception:
                    log.exception("failed to instantiate plugin class %s in %s", attr_name, path)
                    continue
                name = instance.name or path.stem
                plugins[name] = instance
                log.info("loaded plugin '%s' from %s", name, path)

    return plugins
```

- [ ] **Step 4: Run to verify success**

Run: `python3 -m pytest tests/test_loader.py -v`
Expected: 5 PASS.

- [ ] **Step 5: Commit**

```bash
git add tools/rebase-jayofelony/plugind/pwnghost_plugind/loader.py tools/rebase-jayofelony/plugind/tests/test_loader.py
git commit -m "feat(plugind): plugin loader, one broken plugin can't crash the rest"
```

---

### Task 3: Unix socket event listener + dispatch

**Files:**
- Create: `tools/rebase-jayofelony/plugind/pwnghost_plugind/socket_server.py`
- Create: `tools/rebase-jayofelony/plugind/tests/test_socket_server.py`
- Create: `tools/rebase-jayofelony/plugind/tests/conftest.py` (pytest-asyncio marker config)

**Interfaces:**
- Consumes: `Plugin`, `HOOKS` (Task 1).
- Produces: `def dispatch_event(plugins: dict, event: dict) -> None`, `async def serve(socket_path: str, plugins: dict) -> None` (never returns under normal operation).

- [ ] **Step 1: pytest-asyncio config**

```python
# tools/rebase-jayofelony/plugind/tests/conftest.py
import pytest

pytest_plugins = ("pytest_asyncio",)
```

Also create `tools/rebase-jayofelony/plugind/pytest.ini`:

```ini
[pytest]
asyncio_mode = auto
```

- [ ] **Step 2: Write the failing tests**

```python
import asyncio
import json

import pytest

from pwnghost_plugind import Plugin
from pwnghost_plugind.socket_server import dispatch_event, serve


class RecordingPlugin(Plugin):
    name = "recorder"

    def __init__(self):
        self.calls = []

    def on_handshake(self, bssid, ssid):
        self.calls.append(("on_handshake", bssid, ssid))


def test_dispatch_event_calls_matching_hook():
    p = RecordingPlugin()
    dispatch_event(
        {"recorder": p},
        {"hook": "on_handshake", "args": {"bssid": "AA:BB", "ssid": "net"}},
    )
    assert p.calls == [("on_handshake", "AA:BB", "net")]


def test_dispatch_event_ignores_unknown_hook():
    p = RecordingPlugin()
    dispatch_event({"recorder": p}, {"hook": "on_nonsense", "args": {}})
    assert p.calls == []


def test_dispatch_event_one_plugin_raising_does_not_stop_others():
    class BrokenPlugin(Plugin):
        name = "broken"

        def on_handshake(self, **kwargs):
            raise RuntimeError("boom")

    good = RecordingPlugin()
    broken = BrokenPlugin()
    dispatch_event(
        {"broken": broken, "recorder": good},
        {"hook": "on_handshake", "args": {"bssid": "AA:BB", "ssid": "net"}},
    )
    assert good.calls == [("on_handshake", "AA:BB", "net")]


async def test_socket_round_trip(tmp_path):
    sock_path = str(tmp_path / "test.sock")
    p = RecordingPlugin()
    server_task = asyncio.create_task(serve(sock_path, {"recorder": p}))
    await asyncio.sleep(0.05)  # let the listener bind

    try:
        reader, writer = await asyncio.open_unix_connection(sock_path)
        line = json.dumps({"hook": "on_handshake", "args": {"bssid": "AA:BB", "ssid": "net"}}) + "\n"
        writer.write(line.encode())
        await writer.drain()
        writer.close()
        await asyncio.sleep(0.05)  # let dispatch run
        assert p.calls == [("on_handshake", "AA:BB", "net")]
    finally:
        server_task.cancel()
```

- [ ] **Step 3: Run to verify failure**

Run: `python3 -m pytest tests/test_socket_server.py -v`
Expected: FAIL — `ModuleNotFoundError: No module named 'pwnghost_plugind.socket_server'`

- [ ] **Step 4: Implement**

```python
"""Unix socket server: reads newline-delimited JSON events from the agent
and dispatches each to every loaded plugin's matching hook.

Protocol: one JSON object per line, `{"hook": "<name>", "args": {...}}`.
`args` keys are passed as keyword arguments to the plugin's hook method.
Fire-and-forget from the agent's side -- no response is sent back over this
socket. This function never blocks the agent; the agent's own
non-blocking send is what guarantees that (see
crates/pwnghost-rs/src/sidecar.rs), not anything here.
"""

import asyncio
import json
import logging
import os

from . import HOOKS

log = logging.getLogger("pwnghost_plugind.socket_server")


def dispatch_event(plugins, event):
    hook = event.get("hook")
    if hook not in HOOKS:
        log.warning("ignoring unknown hook '%s'", hook)
        return
    args = event.get("args", {})
    for name, plugin in plugins.items():
        method = getattr(plugin, hook, None)
        if method is None:
            continue
        try:
            method(**args)
        except Exception:
            log.exception("plugin '%s' hook '%s' raised", name, hook)


async def handle_connection(reader, writer, plugins):
    try:
        while True:
            line = await reader.readline()
            if not line:
                break
            line = line.strip()
            if not line:
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                log.warning("ignoring malformed event line: %r", line[:200])
                continue
            dispatch_event(plugins, event)
    finally:
        writer.close()


async def serve(socket_path, plugins):
    """Run forever, accepting connections on socket_path (a Unix socket)."""
    if os.path.exists(socket_path):
        os.unlink(socket_path)
    parent = os.path.dirname(socket_path)
    if parent:
        os.makedirs(parent, exist_ok=True)

    server = await asyncio.start_unix_server(
        lambda r, w: handle_connection(r, w, plugins), path=socket_path
    )
    # Owner/group-only: a world-writable event socket would let any local
    # user forge agent events (fake handshakes, fake epochs) to every
    # loaded plugin.
    os.chmod(socket_path, 0o660)
    log.info("listening on %s", socket_path)
    async with server:
        await server.serve_forever()
```

- [ ] **Step 5: Run to verify success**

Run: `python3 -m pytest tests/test_socket_server.py -v`
Expected: 4 PASS.

- [ ] **Step 6: Commit**

```bash
git add tools/rebase-jayofelony/plugind/pwnghost_plugind/socket_server.py \
        tools/rebase-jayofelony/plugind/tests/test_socket_server.py \
        tools/rebase-jayofelony/plugind/tests/conftest.py \
        tools/rebase-jayofelony/plugind/pytest.ini
git commit -m "feat(plugind): Unix socket event listener with per-plugin fault isolation"
```

---

### Task 4: Flask HTTP app for webhook routes

**Files:**
- Create: `tools/rebase-jayofelony/plugind/pwnghost_plugind/http_app.py`
- Create: `tools/rebase-jayofelony/plugind/tests/test_http_app.py`

**Interfaces:**
- Consumes: `Plugin` (Task 1).
- Produces: `def create_app(plugins: dict) -> flask.Flask`.

- [ ] **Step 1: Write the failing test**

```python
from pwnghost_plugind import Plugin
from pwnghost_plugind.http_app import create_app


class EchoPlugin(Plugin):
    name = "echo"

    def on_webhook(self, path, method, body):
        return 200, f"{method} {path} {body}"


def test_webhook_routes_to_the_named_plugin():
    app = create_app({"echo": EchoPlugin()})
    client = app.test_client()
    resp = client.post("/plugins/echo/hello", data="payload")
    assert resp.status_code == 200
    assert resp.get_data(as_text=True) == "POST /hello payload"


def test_unknown_plugin_returns_404():
    app = create_app({})
    client = app.test_client()
    resp = client.get("/plugins/nope/x")
    assert resp.status_code == 404


def test_plugin_exception_returns_500_not_a_crash():
    class BrokenPlugin(Plugin):
        name = "broken"

        def on_webhook(self, path, method, body):
            raise RuntimeError("boom")

    app = create_app({"broken": BrokenPlugin()})
    client = app.test_client()
    resp = client.get("/plugins/broken/x")
    assert resp.status_code == 500
```

- [ ] **Step 2: Run to verify failure**

Run: `python3 -m pytest tests/test_http_app.py -v`
Expected: FAIL — `ModuleNotFoundError: No module named 'pwnghost_plugind.http_app'`

- [ ] **Step 3: Implement**

```python
"""Flask app exposing /plugins/<name>/<path:subpath> -> plugin.on_webhook().

Bound to 127.0.0.1 only (see __main__.py) -- reached exclusively via the
Rust web server's reverse proxy (crates/ui/web/src/proxy.rs), never
directly from the network. It does not need its own auth layer; the Rust
side's existing (currently default-off) Basic Auth is the single point of
control, same as every other route.
"""

from flask import Flask, request


def create_app(plugins):
    app = Flask(__name__)

    @app.route("/plugins/<name>/<path:subpath>", methods=["GET", "POST", "PUT", "DELETE"])
    def plugin_webhook(name, subpath):
        plugin = plugins.get(name)
        if plugin is None:
            return f"plugin '{name}' not found", 404
        try:
            status, body = plugin.on_webhook(
                "/" + subpath, request.method, request.get_data(as_text=True)
            )
        except Exception as e:
            return f"plugin '{name}' on_webhook error: {e}", 500
        return body, status

    return app
```

- [ ] **Step 4: Run to verify success**

Run: `python3 -m pytest tests/test_http_app.py -v`
Expected: 3 PASS.

- [ ] **Step 5: Commit**

```bash
git add tools/rebase-jayofelony/plugind/pwnghost_plugind/http_app.py tools/rebase-jayofelony/plugind/tests/test_http_app.py
git commit -m "feat(plugind): Flask webhook app, loopback-only"
```

---

### Task 5: Entrypoint

**Files:**
- Create: `tools/rebase-jayofelony/plugind/pwnghost_plugind/__main__.py`

**Interfaces:**
- Consumes: `load_plugins` (Task 2), `serve` (Task 3), `create_app` (Task 4).
- Produces: nothing consumed by other tasks — this is the process entrypoint.

No unit test for this file (it's pure wiring + blocking `asyncio.run` — the meaningful behavior is already tested in Tasks 2-4; this task's own verification is the flash-verify end-to-end check in Task 10).

- [ ] **Step 1: Write the entrypoint**

```python
"""pwnghost-plugind entrypoint: loads plugins, runs the Unix socket event
listener and the loopback HTTP app concurrently, forever."""

import asyncio
import logging
import os
import threading

from .loader import load_plugins
from .socket_server import serve
from .http_app import create_app

SOCKET_PATH = os.environ.get("PLUGIND_SOCKET", "/run/pwnghost/plugind.sock")
PLUGIN_DIR = os.environ.get("PLUGIND_PLUGIN_DIR", "/etc/pwnghost/plugins")
HTTP_HOST = "127.0.0.1"
HTTP_PORT = int(os.environ.get("PLUGIND_HTTP_PORT", "8765"))


def main():
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(name)s: %(message)s")
    plugins = load_plugins(PLUGIN_DIR)
    logging.info("loaded %d plugin(s) from %s", len(plugins), PLUGIN_DIR)

    for name, plugin in plugins.items():
        try:
            plugin.on_loaded()
        except Exception:
            logging.exception("plugin '%s' on_loaded failed", name)

    app = create_app(plugins)
    http_thread = threading.Thread(
        target=lambda: app.run(host=HTTP_HOST, port=HTTP_PORT, use_reloader=False),
        daemon=True,
    )
    http_thread.start()

    for name, plugin in plugins.items():
        try:
            plugin.on_ready()
        except Exception:
            logging.exception("plugin '%s' on_ready failed", name)

    asyncio.run(serve(SOCKET_PATH, plugins))


if __name__ == "__main__":
    main()
```

- [ ] **Step 2: Commit**

```bash
git add tools/rebase-jayofelony/plugind/pwnghost_plugind/__main__.py
git commit -m "feat(plugind): entrypoint wiring the socket listener and HTTP app"
```

---

### Task 6: Rust sidecar client

**Files:**
- Create: `crates/pwnghost-rs/src/sidecar.rs`
- Modify: `crates/pwnghost-rs/src/main.rs` (add `mod sidecar;`)

**Interfaces:**
- Produces: `SidecarClient::spawn(socket_path: PathBuf) -> SidecarClient` (Clone), `SidecarClient::send_event(&self, hook: &str, args: serde_json::Value)`.

- [ ] **Step 1: Write the failing tests**

```rust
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
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p pwnghost-rs sidecar:: -- --nocapture`
Expected: FAIL — module doesn't exist yet.

- [ ] **Step 3: Implement**

```rust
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
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tracing::{debug, warn};

const CHANNEL_CAPACITY: usize = 256;
const RECONNECT_BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);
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
```

Append the test module from Step 1 to the bottom of this same file.

- [ ] **Step 4: Register the module**

Add to `crates/pwnghost-rs/src/main.rs`, alongside the existing `mod bootcfg; mod pwngrid;` lines:

```rust
mod sidecar;
```

- [ ] **Step 5: Run to verify success**

Run: `cargo test -p pwnghost-rs sidecar::`
Expected: 3 PASS.

- [ ] **Step 6: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/pwnghost-rs/src/sidecar.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat(pwnghost-rs): fire-and-forget sidecar client, never blocks the main loop"
```

---

### Task 7: Wire `send_event` into the main loop

**Files:**
- Modify: `crates/pwnghost-rs/src/main.rs`

**Interfaces:**
- Consumes: `sidecar::SidecarClient` (Task 6).

- [ ] **Step 1: Instantiate the client near the other long-lived handles**

Modify `crates/pwnghost-rs/src/main.rs`, near where `heartbeat`/`pwngrid_client` are constructed (found during grounding, right after the `liveness::Heartbeat::new()` line):

```rust
    // Sidecar (community-style Python plugins, see plan 004). Spawned
    // unconditionally -- if pwnghost-plugind isn't installed or isn't
    // running, SidecarClient::send_event silently drops events after one
    // debug log line; nothing here needs to know whether it's up.
    let sidecar_client =
        sidecar::SidecarClient::spawn(std::path::PathBuf::from("/run/pwnghost/plugind.sock"));
```

- [ ] **Step 2: Fire on handshake capture**

Modify the handshake-captured block in the bettercap poll arm (directly after the existing `agent.plugins.on_handshake(...)` call found during grounding, `main.rs` around line 1350):

```rust
                                sidecar_client.send_event(
                                    "on_handshake",
                                    serde_json::json!({
                                        "bssid": hs.bssid.to_string(),
                                        "ssid": hs.ssid.clone().unwrap_or_default(),
                                        "hashcat_path": hs.hashcat_path.clone(),
                                        "pcapng_path": hs.pcapng_path.clone(),
                                    }),
                                );
```

- [ ] **Step 3: Fire on epoch boundary**

Modify the epoch arm, directly after the existing `agent.plugins.on_epoch(...)` call:

```rust
                sidecar_client.send_event(
                    "on_epoch",
                    serde_json::json!({
                        "epoch": agent.total_epochs().saturating_sub(1),
                        "status": finished_epoch,
                    }),
                );
```

- [ ] **Step 4: Fire on internet-available transition**

Modify the display arm's internet-check block, directly after the existing `agent.plugins.on_internet_available().await` call:

```rust
                            sidecar_client.send_event("on_internet_available", serde_json::json!({}));
```

- [ ] **Step 5: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/pwnghost-rs/src/main.rs
git commit -m "feat(pwnghost-rs): fire sidecar events on handshake/epoch/internet-available"
```

---

### Task 8: Reverse proxy for `/plugins/:name/*`

**Files:**
- Create: `crates/ui/web/src/proxy.rs`
- Modify: `crates/ui/web/src/server.rs`
- Modify: `crates/ui/web/Cargo.toml`

**Interfaces:**
- Produces: `pub async fn proxy_to_sidecar(...)` — an axum handler, wired into the router.

**The one new Rust dependency in this plan:** `reqwest`, for the actual HTTP relay to the sidecar. `axum` already pulls in `hyper` transitively, but driving it directly for a simple proxy is meaningfully more ceremony for no real benefit — `reqwest` is the standard choice and is added deliberately here, not by accident.

- [ ] **Step 1: Add the dependency**

Modify `crates/ui/web/Cargo.toml`, in `[dependencies]`:

```toml
reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }
```

- [ ] **Step 2: Implement the proxy handler**

```rust
//! Reverse proxy for `/plugins/:name/*` -> the pwnghost-plugind sidecar's
//! loopback-only HTTP listener (see docs/superpowers/specs/
//! 004-plugin-sidecar). A sidecar plugin's own page/webhook renders inside
//! this project's one web UI on its one externally-visible port, same as
//! the existing Lua `on_webhook` route already does for built-in plugins.

use axum::{
    body::Body,
    extract::Path,
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
};

const SIDECAR_BASE: &str = "http://127.0.0.1:8765";
const PROXY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub async fn proxy_to_sidecar(
    Path((name, subpath)): Path<(String, String)>,
    req: Request<Body>,
) -> Response {
    let url = format!("{}/plugins/{}/{}", SIDECAR_BASE, name, subpath);
    let method = req.method().clone();
    let body_bytes = match axum::body::to_bytes(req.into_body(), 1_048_576).await {
        Ok(b) => b,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, format!("could not read request body: {e}"))
                .into_response();
        }
    };

    let client = reqwest::Client::new();
    let result = client
        .request(method, &url)
        .body(body_bytes.to_vec())
        .timeout(PROXY_TIMEOUT)
        .send()
        .await;

    match result {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            (status, text).into_response()
        }
        Err(e) if e.is_timeout() => (
            StatusCode::GATEWAY_TIMEOUT,
            format!("plugind did not respond within {:?}", PROXY_TIMEOUT),
        )
            .into_response(),
        Err(e) => {
            (StatusCode::BAD_GATEWAY, format!("plugind unreachable: {e}")).into_response()
        }
    }
}
```

- [ ] **Step 3: Wire the route**

Modify `crates/ui/web/src/server.rs` — add to the `protected` router (same auth treatment as the sibling `/api/plugins/*` routes; unlike `/ws`, this is a plain HTTP route and can carry an `Authorization` header, so there is no reason to exempt it):

```rust
        .route("/plugins/:name/*subpath", any(crate::proxy::proxy_to_sidecar))
```

Modify `crates/ui/web/src/lib.rs` — the module list is currently exactly:

```rust
pub mod api;
pub mod server;
pub mod ws;
```

Add `pub mod proxy;` to that list (any position; alphabetical placement between `api` and `server` matches the existing ordering).

- [ ] **Step 4: Verify it compiles and the router still builds**

Run: `cargo test -p ui-web`
Expected: PASS, including the existing `test_create_router` test (which just constructs the router — this proves the new route doesn't panic or conflict with an existing path).

- [ ] **Step 5: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/ui/web/Cargo.toml crates/ui/web/src/proxy.rs crates/ui/web/src/server.rs crates/ui/web/src/lib.rs
git commit -m "feat(ui-web): reverse proxy /plugins/:name/* to the plugin sidecar"
```

---

### Task 9: Packaging — systemd unit + build.sh

**Files:**
- Create: `tools/rebase-jayofelony/overlay/etc/systemd/system/pwnghost-plugind.service`
- Modify: `tools/rebase-jayofelony/build.sh`

- [ ] **Step 1: Write the unit**

```ini
[Unit]
Description=PWNGHOST-RS plugin sidecar (community-style Python plugins)
After=network.target pwnghost-rs.service
Wants=pwnghost-rs.service

[Service]
Type=simple
ExecStart=/usr/bin/python3 -m pwnghost_plugind
WorkingDirectory=/opt/pwnghost-plugind
Environment=PYTHONPATH=/opt/pwnghost-plugind
Restart=always
RestartSec=5
# No sandboxing beyond the basics -- matches pwnghost-rs.service's own
# documented decision not to invent untested hardening
# (tools/rebase-jayofelony/overlay/etc/systemd/system/pwnghost-rs.service's
# own comment on this exact point). Runs as root because there is currently
# no per-plugin permission model to scope it down to; revisit once a real
# plugin defines what it actually needs.
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
```

- [ ] **Step 2: Install it in build.sh**

Modify `tools/rebase-jayofelony/build.sh`, directly after the existing `install -m 755 "$ARTIFACTS_DIR/$RUST_TARGET/pwnghost-rs" ...` block (~line 405-407):

```bash
log "Installing pwnghost-plugind (Python sidecar)"
install -d -m 755 "$ROOT_MNT/opt/pwnghost-plugind"
cp -r "$WORK_DIR/plugind/pwnghost_plugind" "$ROOT_MNT/opt/pwnghost-plugind/"
install -d -m 755 "$ROOT_MNT/etc/pwnghost/plugins"
```

`$WORK_DIR` is confirmed as `build.sh:154`: `WORK_DIR="${WORK_DIR:-/work}"` — inside the build container this resolves to `/work`, which is the bind-mounted `tools/rebase-jayofelony/` itself (the same variable the existing `OVERLAY_DIR="${OVERLAY_DIR:-$WORK_DIR/overlay}"` is built from), so `$WORK_DIR/plugind` is exactly `tools/rebase-jayofelony/plugind/` on the host.

- [ ] **Step 3: Enable the unit**

Modify `build.sh` at the existing `systemctl enable pwngrid-peer.service` line (added earlier this session) — add alongside it:

```bash
systemctl enable pwnghost-plugind.service 2>/dev/null || true
```

- [ ] **Step 4: Add to the explicit chmod list**

Modify `build.sh`'s existing explicit `chmod 644 /etc/systemd/system/pwnghost-rs.service \ ...` list (see plan `003`'s own fix to this exact list for the pattern) — add:

```bash
          /etc/systemd/system/pwnghost-plugind.service \
```

This is not optional: the earlier session found and fixed four overlay units left world-writable by the same bind-mount mode issue this new unit is equally exposed to.

- [ ] **Step 5: Commit**

```bash
git add tools/rebase-jayofelony/overlay/etc/systemd/system/pwnghost-plugind.service tools/rebase-jayofelony/build.sh
git commit -m "feat(build): install and enable pwnghost-plugind"
```

---

### Task 10: End-to-end proof (flash-verify, not a unit test)

**Files:**
- Create (temporary, for verification only, not committed to the plugin default set): a trivial test plugin dropped into `/etc/pwnghost/plugins/` on the flashed device.

- [ ] **Step 1: Cross-compile + rebuild the image**

Follow this session's established build sequence (armv7 cross-compile via the `pwnghost-crosscompile-bullseye` container against the persistent `/target` cache, then `pwnghost-rebase-jayofelony bash build.sh` for pi-zero-2w/2.8.9).

- [ ] **Step 2: Drop a trivial test plugin on the flashed device**

Over SSH:

```bash
cat > /etc/pwnghost/plugins/echo_test.py <<'EOF'
from pwnghost_plugind import Plugin

class EchoTest(Plugin):
    name = "echo_test"

    def on_loaded(self):
        with open("/tmp/echo_test.log", "a") as f:
            f.write("on_loaded\n")

    def on_epoch(self, epoch, status):
        with open("/tmp/echo_test.log", "a") as f:
            f.write(f"on_epoch {epoch}\n")

    def on_webhook(self, path, method, body):
        return 200, f"echo: {method} {path} {body}"
EOF
sudo systemctl restart pwnghost-plugind
```

- [ ] **Step 3: Confirm hook dispatch**

```bash
sleep 20
cat /tmp/echo_test.log
```

Expected: `on_loaded` followed by at least one `on_epoch N` line.

- [ ] **Step 4: Confirm the HTTP proxy**

```bash
curl -X POST http://127.0.0.1:8080/plugins/echo_test/hi -d 'hello'
```

Expected: `echo: POST /hi hello`

- [ ] **Step 5: Confirm sidecar-down degrades cleanly**

```bash
sudo systemctl stop pwnghost-plugind
sudo journalctl -u pwnghost-rs --since "1 minute ago" | grep -i sidecar
```

Expected: `sidecar: could not connect to ...` at debug level (or nothing, if log level isn't set to debug) — critically, **no watchdog timeout, no restart, no change in `pwnghost-rs.service`'s `NRestarts`** while the sidecar is down. This is the property the whole plan exists to guarantee.

```bash
sudo systemctl start pwnghost-plugind
```

- [ ] **Step 6: Clean up the test plugin**

```bash
rm /etc/pwnghost/plugins/echo_test.py
sudo systemctl restart pwnghost-plugind
```
