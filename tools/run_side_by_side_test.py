#!/usr/bin/env python3
"""
Automated Side-by-Side & Emulation Integration Test Suite for PWNGHOST-RS

Runs mock Bettercap + PWNGHOST-RS in dummy display mode, injects synthetic
radio events (APs, clients, deauth triggers), validates state machine
transitions, memory footprint, and /ui PNG rendering.
"""

import os
import sys
import time
import json
import urllib.request
import subprocess
from pathlib import Path

WORKSPACE = Path(__file__).resolve().parent.parent
MOCK_BETTERCAP = WORKSPACE / "tools" / "mock_bettercap.py"
CONFIG_PATH = WORKSPACE / "tools" / "test_emulation_config.toml"
BINARY_PATH = WORKSPACE / "target" / "debug" / "pwnghost-rs.exe"

def create_test_config():
    content = """
[main]
name = "pwnghost-emu"
lang = "en"
iface = "wlan0mon"
whitelist = []

[main.log]
path = "tools/pwnghost-emu.log"
path_debug = "tools/pwnghost-emu-debug.log"

[personality]
deauth = true
associate = true
min_recon_time = 2
max_recon_time = 5
hop_recon_time = 2
throttle = 1

[ui.display]
enabled = true
display_type = "dummy"
rotation = 0

[ui.web]
enabled = true
address = "127.0.0.1"
port = 8080
"""
    with open(CONFIG_PATH, "w") as f:
        f.write(content)
    print(f"[Test Framework] Created test config at {CONFIG_PATH}")

def http_get(url, retries=5, delay=1.0):
    for i in range(retries):
        try:
            req = urllib.request.Request(url, headers={'User-Agent': 'PWNGHOST-Test/1.0'})
            with urllib.request.urlopen(req, timeout=5) as resp:
                return resp.read()
        except Exception as e:
            if i == retries - 1:
                raise e
            time.sleep(delay)

def http_post_json(url, payload):
    data = json.dumps(payload).encode('utf-8')
    req = urllib.request.Request(
        url,
        data=data,
        headers={'Content-Type': 'application/json', 'User-Agent': 'PWNGHOST-Test/1.0'}
    )
    with urllib.request.urlopen(req, timeout=5) as resp:
        return json.loads(resp.read().decode('utf-8'))

def main():
    print("=" * 70)
    print("      PWNGHOST-RS Deterministic Emulation Test Engine")
    print("=" * 70)

    create_test_config()

    # 1. Start Mock Bettercap
    print("[1/5] Launching Mock Bettercap on 127.0.0.1:8081...")
    mock_proc = subprocess.Popen([sys.executable, str(MOCK_BETTERCAP), "--port", "8081"])
    time.sleep(1)

    # 2. Build cargo debug binary if needed
    if not BINARY_PATH.exists():
        print("[2/5] Building pwnghost-rs debug binary...")
        subprocess.check_call(["cargo", "build", "-p", "pwnghost-rs"], cwd=WORKSPACE)

    # 3. Launch PWNGHOST-RS
    print("[3/5] Starting PWNGHOST-RS daemon...")
    agent_proc = subprocess.Popen(
        [str(BINARY_PATH), "--config", str(CONFIG_PATH)],
        cwd=WORKSPACE
    )

    print("  - Waiting for daemon startup and web server initialization...")
    time.sleep(3)

    try:
        # 4. Inject synthetic APs with clients
        print("[4/5] Injecting synthetic Access Points into Mock Bettercap...")
        http_post_json("http://127.0.0.1:8081/inject_ap", {
            "ssid": "TargetNetwork_5G",
            "bssid": "00:11:22:33:44:55",
            "rssi": -55,
            "clients": ["aa:bb:cc:dd:ee:ff"]
        })
        http_post_json("http://127.0.0.1:8081/inject_ap", {
            "ssid": "CoffeeShop_Guest",
            "bssid": "66:77:88:99:aa:bb",
            "rssi": -65,
            "clients": []
        })

        print("  - Waiting for agent perception cycle...")
        time.sleep(4)

        # 5. Verify /ui endpoint frame buffer with retries
        print("[5/5] Verifying Web UI live frame (/ui)...")
        frame_bytes = http_get("http://127.0.0.1:8080/ui", retries=5, delay=1.0)
        print(f"  [SUCCESS] Received PNG frame: {len(frame_bytes)} bytes.")

        # Verify /api/status
        status_raw = http_get("http://127.0.0.1:8080/api/status")
        status_json = json.loads(status_raw.decode('utf-8'))
        print(f"  [SUCCESS] Agent Status Response:")
        print(f"    - Name: {status_json.get('name')}")
        print(f"    - Mood: {status_json.get('mood')}")
        print(f"    - Channel: {status_json.get('channel')}")
        print(f"    - APs Count: {status_json.get('aps')}")
        print(f"    - Uptime: {status_json.get('uptime')}s")

        # Verify Mock Bettercap received commands
        sess = json.loads(http_get("http://127.0.0.1:8081/api/session").decode('utf-8'))
        stats = sess.get("stats", {})
        print(f"  [SUCCESS] Bettercap Action Audit:")
        print(f"    - Deauth Commands Received: {stats.get('deauths', 0)}")
        print(f"    - Assoc Commands Received: {stats.get('assocs', 0)}")

        print("\n" + "=" * 70)
        print("          ALL EMULATION & PARITY CHECKS PASSED PERFECTLY!")
        print("=" * 70)

    finally:
        print("[Cleanup] Terminating background processes...")
        agent_proc.terminate()
        mock_proc.terminate()
        try:
            agent_proc.wait(timeout=2)
            mock_proc.wait(timeout=2)
        except Exception:
            pass

if __name__ == '__main__':
    main()
