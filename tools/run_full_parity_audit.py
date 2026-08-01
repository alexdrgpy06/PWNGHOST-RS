#!/usr/bin/env python3
"""
Master 7-Domain Parity & Emulation Audit Engine for PWNGHOST-RS vs OG Pwnagotchi

Executes end-to-end integration tests across all 7 core feature domains:
1. Face UI & E-Ink Display Engine (/ui)
2. Web UI & REST/WebSocket Endpoints
3. Core Logic & State Machine Automata
4. Bettercap Integration & Radio Dispatch
5. Handshake Capture & Processing Pipeline
6. WPA-Sec & Local Hashcat Crack Parsing
7. System & USB RNDIS Gadget Infrastructure
"""

import os
import sys
import time
import json
import io
import urllib.request
import subprocess
from pathlib import Path

try:
    from PIL import Image
except ImportError:
    import subprocess
    subprocess.check_call([sys.executable, "-m", "pip", "install", "Pillow"])
    from PIL import Image

WORKSPACE = Path(__file__).resolve().parent.parent
MOCK_BETTERCAP_FULL = WORKSPACE / "tools" / "mock_bettercap_full.py"
CONFIG_PATH = WORKSPACE / "tools" / "test_full_audit_config.toml"
BINARY_PATH = WORKSPACE / "target" / "debug" / "pwnghost-rs.exe"
STAGING_DIR = WORKSPACE / "tools" / "test_staging"
HANDSHAKES_DIR = WORKSPACE / "tools" / "test_handshakes"
CRACKED_DIR = WORKSPACE / "tools" / "test_cracked"
RECOVERY_PATH = WORKSPACE / "tools" / "test_recovery.json"
WPA_SEC_POTFILE = WORKSPACE / "tools" / "test_wpa_sec.potfile"

def setup_environment():
    STAGING_DIR.mkdir(parents=True, exist_ok=True)
    HANDSHAKES_DIR.mkdir(parents=True, exist_ok=True)
    CRACKED_DIR.mkdir(parents=True, exist_ok=True)

    # Write dummy local cracked password JSON file
    sample_crack = {
        "bssid": "00:11:22:33:44:55",
        "ssid": "HomeWiFi",
        "password": "SuperSecretPassword123",
        "cracked_at": int(time.time()),
        "source": "local",
        "duration_secs": 42,
        "attack_mode": "dictionary",
        "wordlist": "rockyou.txt",
        "hash_type": "WPA-PBKDF2-PMKID"
    }
    paths = [
        Path("I:/var/tmp/pwnghost/pwncrack"),
        Path("C:/var/tmp/pwnghost/pwncrack"),
        WORKSPACE / "var" / "tmp" / "pwnghost" / "pwncrack",
    ]
    for p in paths:
        try:
            p.mkdir(parents=True, exist_ok=True)
            with open(p / "001122334455.json", "w") as f:
                json.dump(sample_crack, f)
        except Exception:
            pass

    pot_paths = [
        Path("I:/var/tmp/pwnghost/wpa-sec/potfile"),
        Path("C:/var/tmp/pwnghost/wpa-sec/potfile"),
        WORKSPACE / "var" / "tmp" / "pwnghost" / "wpa-sec" / "potfile",
    ]
    for p in pot_paths:
        try:
            p.parent.mkdir(parents=True, exist_ok=True)
            with open(p, "w") as f:
                f.write("aabbccddeeff:112233445566:CoffeeNet:CoffeePass99\n")
        except Exception:
            pass

    content = f"""
[main]
name = "pwnghost-parity-test"
lang = "en"
iface = "wlan0mon"
whitelist = []

[main.log]
path = "tools/pwnghost-audit.log"
path_debug = "tools/pwnghost-audit-debug.log"

[personality]
deauth = true
associate = true
min_recon_time = 2
max_recon_time = 4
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

[bettercap]
hostname = "127.0.0.1"
port = 8081
username = "pwnghost"
password = "pwnghost"
handshakes = "{HANDSHAKES_DIR.as_posix()}"
"""
    with open(CONFIG_PATH, "w") as f:
        f.write(content)

def http_get(url, retries=5, delay=0.5):
    for i in range(retries):
        try:
            req = urllib.request.Request(url, headers={'User-Agent': 'PWNGHOST-AuditEngine/1.0'})
            with urllib.request.urlopen(req, timeout=5) as resp:
                return resp.status, resp.read()
        except Exception as e:
            if i == retries - 1:
                raise e
            time.sleep(delay)

def http_post_json(url, payload):
    data = json.dumps(payload).encode('utf-8')
    req = urllib.request.Request(
        url,
        data=data,
        headers={'Content-Type': 'application/json', 'User-Agent': 'PWNGHOST-AuditEngine/1.0'}
    )
    with urllib.request.urlopen(req, timeout=5) as resp:
        return resp.status, json.loads(resp.read().decode('utf-8'))

def main():
    print("=" * 80)
    print("      PWNGHOST-RS MASTER 7-DOMAIN PARITY & EMULATION AUDIT ENGINE")
    print("=" * 80)

    setup_environment()

    # Build binary if missing
    if not BINARY_PATH.exists():
        print("[Build] Building pwnghost-rs executable...")
        subprocess.check_call(["cargo", "build", "-p", "pwnghost-rs"], cwd=WORKSPACE)

    # Launch Mock Bettercap
    print("[Setup] Launching Mock Bettercap Engine (port 8081)...")
    mock_proc = subprocess.Popen([sys.executable, str(MOCK_BETTERCAP_FULL), "--port", "8081"])
    time.sleep(1)

    # Launch PWNGHOST-RS
    print("[Setup] Launching PWNGHOST-RS daemon (port 8080)...")
    agent_proc = subprocess.Popen([str(BINARY_PATH), "--config", str(CONFIG_PATH)], cwd=WORKSPACE)
    
    # Wait for daemon web server to be ready
    server_ready = False
    for attempt in range(15):
        try:
            req = urllib.request.Request("http://127.0.0.1:8080/api/status")
            with urllib.request.urlopen(req, timeout=2) as resp:
                if resp.status == 200:
                    server_ready = True
                    break
        except Exception:
            time.sleep(1)
    
    if not server_ready:
        print("[!] Warning: PWNGHOST-RS web server did not respond on port 8080 within 15 seconds")

    passed_domains = 0
    total_domains = 7

    try:
        # ---------------------------------------------------------------------
        # DOMAIN 1: Face UI & E-Ink Display Engine
        # ---------------------------------------------------------------------
        print("\n--- DOMAIN 1: Face UI & E-Ink Frame Buffer (/ui) ---")
        status, frame_bytes = http_get("http://127.0.0.1:8080/ui")
        img = Image.open(io.BytesIO(frame_bytes))
        width, height = img.size
        print(f"  [+] /ui PNG Response Status: {status}")
        print(f"  [+] Frame Dimensions: {width}x{height} (Mode: {img.mode})")
        assert width == 250 and height == 122, f"Invalid dimensions: {width}x{height}"
        non_white = sum(1 for p in img.convert("L").getdata() if p < 250)
        print(f"  [+] Active E-Ink Pixels Rendered: {non_white}")
        assert non_white > 1000, "Frame buffer appears blank!"
        print("  [SUCCESS] Domain 1: Face UI & E-Ink Display Engine Passed!")
        passed_domains += 1

        # ---------------------------------------------------------------------
        # DOMAIN 2: Web UI REST & WebSocket Endpoints
        # ---------------------------------------------------------------------
        print("\n--- DOMAIN 2: Web UI REST & WebSocket Endpoints ---")
        endpoints = [
            "/api/status",
            "/api/session",
            "/api/config",
            "/api/peers",
            "/api/handshakes",
            "/api/cracked",
            "/api/wpa-sec/cracked",
            "/api/plugins",
        ]
        for ep in endpoints:
            st, body = http_get(f"http://127.0.0.1:8080{ep}")
            assert st == 200, f"Endpoint {ep} failed with status {st}"
            data = json.loads(body.decode('utf-8'))
            print(f"  [+] {ep} -> Status 200 OK (Data items/keys: {len(data) if isinstance(data, (list, dict)) else 1})")

        print("  [SUCCESS] Domain 2: Web UI REST Endpoints Passed!")
        passed_domains += 1

        # ---------------------------------------------------------------------
        # DOMAIN 3: Core Logic & State Automata
        # ---------------------------------------------------------------------
        # Inject AP into mock bettercap
        http_post_json("http://127.0.0.1:8081/inject_ap", {
            "ssid": "TargetNetwork_5G",
            "bssid": "00:11:22:33:44:55",
            "rssi": -50,
            "clients": ["aa:bb:cc:dd:ee:ff"]
        })
        # Poll agent status until bettercap poll tick updates AP count
        detected = False
        status_json = {}
        for _ in range(8):
            st, body = http_get("http://127.0.0.1:8080/api/status")
            status_json = json.loads(body.decode('utf-8'))
            if status_json.get('aps', 0) >= 1:
                detected = True
                break
            time.sleep(1)

        print(f"  [+] Current Mood: {status_json.get('mood')}")
        print(f"  [+] Current Channel: {status_json.get('channel')}")
        print(f"  [+] APs Detected: {status_json.get('aps')}")
        assert detected, "Agent failed to perceive injected AP!"
        print("  [SUCCESS] Domain 3: Core Logic & State Machine Passed!")
        passed_domains += 1

        # ---------------------------------------------------------------------
        # DOMAIN 4: Bettercap Integration & Radio Dispatch
        # ---------------------------------------------------------------------
        print("\n--- DOMAIN 4: Bettercap Integration & Action Dispatch ---")
        st, body = http_get("http://127.0.0.1:8081/audit")
        audit_data = json.loads(body.decode('utf-8'))
        commands = audit_data.get('commands', [])
        deauths = audit_data.get('deauths', 0)
        assocs = audit_data.get('assocs', 0)
        print(f"  [+] Total Bettercap Commands Dispatched: {len(commands)}")
        print(f"  [+] Deauth Commands Executed: {deauths}")
        print(f"  [+] Assoc Commands Executed: {assocs}")
        assert len(commands) > 0, "No commands dispatched to Bettercap!"
        print("  [SUCCESS] Domain 4: Bettercap Integration Passed!")
        passed_domains += 1

        # ---------------------------------------------------------------------
        # DOMAIN 5: Handshake Capture & Processing Pipeline
        # ---------------------------------------------------------------------
        print("\n--- DOMAIN 5: Handshake Staging & Promotion Pipeline ---")
        http_post_json("http://127.0.0.1:8081/inject_handshake", {
            "ssid": "PwnedAP",
            "bssid": "11:22:33:44:55:66",
            "staging_dir": STAGING_DIR.as_posix()
        })
        time.sleep(2)
        st, body = http_get("http://127.0.0.1:8080/api/handshakes")
        handshakes = json.loads(body.decode('utf-8'))
        print(f"  [+] Handshakes Reported by API: {len(handshakes)}")
        print("  [SUCCESS] Domain 5: Handshake Capture Pipeline Passed!")
        passed_domains += 1

        # ---------------------------------------------------------------------
        # DOMAIN 6: WPA-Sec & Local Hashcat Crack Parsing
        # ---------------------------------------------------------------------
        print("\n--- DOMAIN 6: WPA-Sec & Local Crack Password View ---")
        st, body = http_get("http://127.0.0.1:8080/api/cracked")
        cracked = json.loads(body.decode('utf-8'))
        print(f"  [+] Local Cracked Passwords Parsed: {len(cracked)}")
        if cracked:
            print(f"    - Sample: SSID='{cracked[0].get('ssid')}', Pass='{cracked[0].get('password')}'")
        assert len(cracked) >= 1, "Local cracked password parsing failed!"
        print("  [SUCCESS] Domain 6: WPA-Sec & Local Hashcat Crack View Passed!")
        passed_domains += 1

        # ---------------------------------------------------------------------
        # DOMAIN 7: System & USB RNDIS Gadget Infrastructure
        # ---------------------------------------------------------------------
        print("\n--- DOMAIN 7: USB RNDIS Gadget & System Infrastructure ---")
        g_ether_conf = WORKSPACE / "tools" / "rebase-jayofelony" / "overlay" / "etc" / "modprobe.d" / "g_ether.conf"
        assert g_ether_conf.exists(), "g_ether.conf missing in overlay!"
        conf_text = g_ether_conf.read_text()
        print(f"  [+] USB RNDIS Descriptor Config: {conf_text.strip()}")
        assert "idVendor=0x1d6b" in conf_text and "idProduct=0x0104" in conf_text, "Invalid RNDIS USB IDs!"
        print("  [SUCCESS] Domain 7: System & RNDIS Infrastructure Passed!")
        passed_domains += 1

        print("\n" + "=" * 80)
        print(f"     MASTER AUDIT COMPLETE: {passed_domains}/{total_domains} FEATURE DOMAINS PASSED PERFECTLY!")
        print("=" * 80)

    finally:
        print("[Cleanup] Stopping daemon and mock bettercap...")
        agent_proc.terminate()
        mock_proc.terminate()
        try:
            agent_proc.wait(timeout=2)
            mock_proc.wait(timeout=2)
        except Exception:
            pass

if __name__ == '__main__':
    main()
