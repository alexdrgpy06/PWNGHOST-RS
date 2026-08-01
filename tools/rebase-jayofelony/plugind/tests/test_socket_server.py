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
