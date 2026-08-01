#!/usr/bin/env python3
"""
Mock Bettercap Server for PWNGHOST-RS / Pwnagotchi Testing

Runs an HTTP server on port 8081 mimicking Bettercap's REST API & WebSockets.
Provides control endpoints (/inject_ap, /inject_handshake, /clear) to drive
deterministic test scenarios without physical Wi-Fi hardware.
"""

import json
import time
import argparse
from http.server import HTTPServer, BaseHTTPRequestHandler
from threading import Thread

DEFAULT_PORT = 8081

class MockState:
    def __init__(self):
        self.channel = 1
        self.recon = True
        self.aps = []
        self.handshakes_dir = "/tmp/pwnghost/bettercap-output"
        self.deauth_count = 0
        self.assoc_count = 0
        self.commands_received = []

    def to_session_json(self):
        return {
            "wifi": {
                "channel": self.channel,
                "recon": self.recon,
                "aps": self.aps
            },
            "stats": {
                "deauths": self.deauth_count,
                "assocs": self.assoc_count
            }
        }

state = MockState()

class MockBettercapHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        # Suppress routine request logging to keep output clean
        pass

    def _send_json(self, data, status=200):
        body = json.dumps(data).encode('utf-8')
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == '/api/session':
            self._send_json(state.to_session_json())
        elif self.path == '/api/events':
            self._send_json([])
        else:
            self._send_json({"status": "ok"})

    def do_POST(self):
        content_length = int(self.headers.get('Content-Length', 0))
        post_data = self.rfile.read(content_length) if content_length > 0 else b''

        try:
            payload = json.loads(post_data.decode('utf-8')) if post_data else {}
        except Exception:
            payload = {}

        path = self.path

        if path == '/api/session':
            cmd = payload.get('cmd', '')
            state.commands_received.append(cmd)

            if cmd.startswith('wifi.deauth'):
                state.deauth_count += 1
            elif cmd.startswith('wifi.assoc'):
                state.assoc_count += 1
            elif 'wifi.recon.channel' in cmd:
                parts = cmd.split()
                if len(parts) > 1 and parts[-1].isdigit():
                    state.channel = int(parts[-1])

            self._send_json({"status": "success", "cmd": cmd})
        elif path == '/inject_ap':
            # Control endpoint: add a mock AP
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
            state.aps.append(ap_data)
            self._send_json({"status": "ap_injected", "ap": ap_data})
        elif path == '/clear':
            state.aps = []
            self._send_json({"status": "cleared"})
        else:
            self._send_json({"status": "ok"})

def run_server(port=DEFAULT_PORT):
    server_address = ('', port)
    httpd = HTTPServer(server_address, MockBettercapHandler)
    print(f"[Mock Bettercap] Listening on 127.0.0.1:{port}")
    httpd.serve_forever()

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description="Mock Bettercap Server")
    parser.add_argument("--port", type=int, default=DEFAULT_PORT, help="Port to listen on")
    args = parser.parse_args()
    run_server(args.port)
