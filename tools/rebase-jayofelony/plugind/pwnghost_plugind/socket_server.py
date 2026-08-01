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
            except (json.JSONDecodeError, UnicodeDecodeError):
                log.warning("ignoring malformed event line: %r", line[:200])
                continue
            if not isinstance(event, dict):
                log.warning("ignoring non-object event line: %r", line[:200])
                continue
            dispatch_event(plugins, event)
    finally:
        writer.close()
        await writer.wait_closed()


async def serve(socket_path, plugins):
    """Run forever, accepting connections on socket_path (a Unix socket)."""
    if os.path.exists(socket_path):
        os.unlink(socket_path)
    parent = os.path.dirname(socket_path)
    if parent:
        os.makedirs(parent, exist_ok=True)

    # Owner/group-only: a world-writable event socket would let any local
    # user forge agent events (fake handshakes, fake epochs) to every
    # loaded plugin. Set the umask *before* the socket file is created so
    # the restrictive mode applies atomically -- chmod'ing afterward leaves
    # a TOCTOU window (bind/listen can start accepting connections before
    # chmod runs) where the socket has whatever the process's default
    # umask left it with.
    old_umask = os.umask(0o117)  # 0o666 & ~0o117 == 0o660
    try:
        server = await asyncio.start_unix_server(
            lambda r, w: handle_connection(r, w, plugins), path=socket_path
        )
    finally:
        os.umask(old_umask)
    log.info("listening on %s", socket_path)
    async with server:
        await server.serve_forever()
