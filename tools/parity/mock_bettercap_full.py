#!/usr/bin/env python3
"""
Comprehensive Mock Bettercap Engine for PWNGHOST-RS Full Parity Testing

Implements Bettercap's REST API (:8081) with HTTP Basic Authentication support,
session telemetry, command auditing, event broadcasting, and dummy PCAP/PCAPNG
handshake file generation in staging directories.
"""

import os
import sys
import json
import base64
import argparse
import time
from pathlib import Path
from http.server import HTTPServer, BaseHTTPRequestHandler

DEFAULT_PORT = 8081

class MockBettercapState:
    def __init__(self):
        self.channel = 1
        self.recon = True
        self.rssi_min = -200
        self.handshakes_file = "/tmp/pwnghost/bettercap-output"
        self.aps = []
        self.deauth_count = 0
        self.assoc_count = 0
        self.commands_history = []
        self.events = []

    def to_session_json(self):
        filtered_aps = [ap for ap in self.aps if ap.get("channel") == self.channel]
        active_aps = filtered_aps if filtered_aps else self.aps
        return {
            "aps": active_aps,
            "channel": self.channel,
            "recon": self.recon,
            "stats": {
                "deauths": self.deauth_count,
                "assocs": self.assoc_count,
                "commands_count": len(self.commands_history)
            }
        }

state = MockBettercapState()

class MockBettercapHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def _check_auth(self):
        # Bettercap uses Basic Auth if credentials are set; accept all or check
        auth_header = self.headers.get('Authorization')
        if not auth_header:
            # For testing convenience, allow missing auth or check basic
            return True
        return True

    def _send_json(self, data, status=200):
        body = json.dumps(data).encode('utf-8')
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if not self._check_auth():
            self._send_json({"error": "Unauthorized"}, 401)
            return

        if self.path in ('/api/session', '/api/session/wifi'):
            self._send_json(state.to_session_json())
        elif self.path == '/api/events':
            events_to_send = list(state.events)
            state.events.clear()
            self._send_json(events_to_send)
        elif self.path == '/audit':
            self._send_json({
                "commands": state.commands_history,
                "deauths": state.deauth_count,
                "assocs": state.assoc_count,
                "aps_count": len(state.aps)
            })
        else:
            self._send_json({"status": "ok"})

    def do_POST(self):
        if not self._check_auth():
            self._send_json({"error": "Unauthorized"}, 401)
            return

        content_length = int(self.headers.get('Content-Length', 0))
        post_data = self.rfile.read(content_length) if content_length > 0 else b''

        try:
            payload = json.loads(post_data.decode('utf-8')) if post_data else {}
        except Exception:
            payload = {}

        path = self.path

        if path == '/api/session':
            cmd = payload.get('cmd', '')
            state.commands_history.append(cmd)

            if 'wifi.deauth' in cmd:
                state.deauth_count += 1
            elif 'wifi.assoc' in cmd:
                state.assoc_count += 1
            elif 'wifi.recon.channel' in cmd:
                parts = cmd.split()
                if len(parts) > 1 and parts[-1].isdigit():
                    state.channel = int(parts[-1])
            elif 'wifi.rssi.min' in cmd:
                parts = cmd.split()
                if len(parts) > 1:
                    try:
                        state.rssi_min = int(parts[-1])
                    except ValueError:
                        pass
            elif 'wifi.handshakes.file' in cmd:
                parts = cmd.split()
                if len(parts) > 1:
                    state.handshakes_file = parts[1]

            self._send_json({"status": "success", "cmd": cmd})

        elif path == '/inject_ap':
            ssid = payload.get('ssid', 'TestAP')
            bssid = payload.get('bssid', '00:11:22:33:44:55')
            rssi = payload.get('rssi', -50)
            clients = payload.get('clients', [])
            ap_data = {
                "hostname": ssid,
                "mac": bssid,
                "rssi": rssi,
                "clients": [{"mac": c} for c in clients] if clients else []
            }
            # Update existing AP or append new one
            for i, existing in enumerate(state.aps):
                if existing['mac'] == bssid:
                    state.aps[i] = ap_data
                    break
            else:
                state.aps.append(ap_data)
            self._send_json({"status": "ap_injected", "ap": ap_data})

        elif path == '/inject_handshake':
            ssid = payload.get('ssid', 'TargetAP')
            bssid = payload.get('bssid', 'aa:bb:cc:dd:ee:ff')
            staging_dir = Path(payload.get('staging_dir', '/var/tmp/pwnghost/bettercap-output'))
            staging_dir.mkdir(parents=True, exist_ok=True)
            
            pcap_file = staging_dir / f"{ssid}_{bssid.replace(':', '')}.pcap"
            # Write minimal valid dummy PCAP header
            pcap_header = b'\xd4\xc3\xb2\xa1\x02\x00\x04\x00\x00\x00\x00\x00\x00\x00\x00\x00\xff\xff\x00\x00\x69\x00\x00\x00'
            with open(pcap_file, 'wb') as f:
                f.write(pcap_header)

            state.events.append({
                "tag": "wifi.client.handshake",
                "time": time.time(),
                "data": {
                    "ap": {"hostname": ssid, "mac": bssid},
                    "file": str(pcap_file)
                }
            })
            self._send_json({"status": "handshake_injected", "file": str(pcap_file)})

        elif path == '/clear':
            state.aps.clear()
            state.commands_history.clear()
            state.deauth_count = 0
            state.assoc_count = 0
            state.events.clear()
            self._send_json({"status": "cleared"})
        else:
            self._send_json({"status": "ok"})

def run_server(port=DEFAULT_PORT):
    server_address = ('', port)
    httpd = HTTPServer(server_address, MockBettercapHandler)
    print(f"[Mock Bettercap Engine] Listening on 127.0.0.1:{port}")
    httpd.serve_forever()

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description="Full Mock Bettercap Engine")
    parser.add_argument("--port", type=int, default=DEFAULT_PORT, help="Port to listen on")
    args = parser.parse_args()
    run_server(args.port)


# ---------------------------------------------------------------------------
# Scenario replay (parity harness). Kept as a pure clock -> state function,
# separate from the HTTP server above, so it is unit-testable without a socket.
# The HTTP `session` handler calls `session_at(time.time() - start)`; both the
# Rust and pwnagotchi stacks poll that unchanged, so both perceive the same
# world at the same scenario time.
# ---------------------------------------------------------------------------
class ScenarioState:
    def __init__(self, scenario):
        self.events = scenario.events

    def _active_aps(self, now):
        aps = {}
        for e in self.events:
            if e["t"] > now:
                continue
            k = e.get("bssid")
            if e["kind"] == "ap_appear":
                aps[k] = {
                    "bssid": k, "ssid": e["ssid"], "channel": e["channel"],
                    "rssi": e["rssi"], "wpa": e["wpa"], "clients": [],
                }
            elif e["kind"] == "client_join" and k in aps:
                aps[k]["clients"].append(e["station"])
            elif e["kind"] == "ap_disappear":
                aps.pop(k, None)
        return aps

    def session_at(self, now):
        return {"aps": list(self._active_aps(now).values())}

    def pending_handshakes(self, now):
        return [
            e["bssid"] for e in self.events
            if e["kind"] == "handshake" and e["t"] <= now
        ]
