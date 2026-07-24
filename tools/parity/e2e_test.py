#!/usr/bin/env python3
"""
Pre-flash end-to-end test for PWNGHOST-RS.

Brings up the parity stack (mock bettercap + pwnghost daemon) and asserts the
FULL runtime pwn loop works WITHOUT any hardware:

  perceive APs  ->  select + emit real attacks  ->  capture a handshake  ->
  count it  ->  mood/status actually change

This is the gate to run before flashing an image: if the loop is green here,
the Rust logic + bettercap perception + capture pipeline are all working; a
remaining on-device failure is then isolated to hardware (bettercap/monstart/
firmware), per docs/parity/HARDWARE_BOOT_AUDIT.md.

Usage:
    python tools/parity/e2e_test.py            # up, test, tear down
    python tools/parity/e2e_test.py --keep     # leave the stack running
    python tools/parity/e2e_test.py --no-up    # assume stack already running

Exit code 0 = all assertions passed.
"""
import argparse
import json
import os
import subprocess
import sys
import time
import urllib.request

COMPOSE_DIR = os.path.dirname(os.path.abspath(__file__)) + "/compose"
PWN_STATUS = "http://localhost:8082/api/status"
PWN_HANDSHAKES = "http://localhost:8082/api/handshakes"
DAEMON = "pwnghost_daemon"
OBSERVE_SECS = 100


def sh(args, **kw):
    return subprocess.run(args, capture_output=True, text=True, **kw)


def compose(*args):
    return sh(["docker", "compose", *args], cwd=COMPOSE_DIR)


def fetch(url):
    try:
        with urllib.request.urlopen(url, timeout=4) as r:
            return json.loads(r.read().decode())
    except Exception:
        return None


def daemon_logs():
    return sh(["docker", "logs", DAEMON]).stdout + sh(["docker", "logs", DAEMON]).stderr


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--keep", action="store_true", help="don't tear the stack down")
    ap.add_argument("--no-up", action="store_true", help="assume stack already up")
    args = ap.parse_args()

    if not args.no_up:
        print("[e2e] bringing up stack (mock + pwnghost)...")
        up = compose("up", "-d", "mock_bettercap", "pwnghost")
        if up.returncode != 0:
            print("[e2e] FAIL: docker compose up failed:\n" + up.stderr)
            return 1

    # Observed peaks over the run.
    peak_aps = 0
    saw_bootstrap = False
    moods = set()
    phrases = set()
    max_handshakes = 0

    print(f"[e2e] observing up to {OBSERVE_SECS}s for the full pwn loop...")
    deadline = time.time() + OBSERVE_SECS
    while time.time() < deadline:
        st = fetch(PWN_STATUS)
        if st:
            peak_aps = max(peak_aps, st.get("aps", 0))
            max_handshakes = max(max_handshakes, st.get("handshakes", 0))
            moods.add(st.get("mood"))
            phrases.add(st.get("phrase"))
        logs = daemon_logs()
        if "bootstrap succeeded" in logs:
            saw_bootstrap = True
        attacks = logs.count("Deauthing") + logs.count("Associating")
        captured = ("Captured handshake" in logs) or max_handshakes > 0
        mood_changed = len(moods) > 1 or len(phrases) > 1
        # Early exit only once EVERY assertion below is already satisfied --
        # otherwise the break can fire on the first capture, before the AP
        # timeline has advanced enough to exercise a mood/status change, and
        # the run fails on `mood_changed` purely because we stopped watching
        # too soon (capture used to never succeed, so this never surfaced).
        if saw_bootstrap and peak_aps > 0 and attacks > 0 and captured and mood_changed:
            break
        time.sleep(3)

    logs = daemon_logs()
    attacks = logs.count("Deauthing") + logs.count("Associating")
    captured_log = "Captured handshake" in logs
    hs = fetch(PWN_HANDSHAKES)
    hs_count = len(hs) if isinstance(hs, list) else 0

    checks = [
        ("bettercap bootstrap succeeded", saw_bootstrap),
        ("agent perceived APs (aps > 0)", peak_aps > 0),
        ("agent emitted real attacks (deauth/assoc)", attacks > 0),
        ("handshake captured end-to-end", captured_log or max_handshakes > 0 or hs_count > 0),
        ("mood/status actually changed", len(moods) > 1 or len(phrases) > 1),
    ]

    print("\n===== PRE-FLASH E2E RESULTS =====")
    print(f"  peak APs perceived   : {peak_aps}")
    print(f"  attack commands      : {attacks}")
    print(f"  handshakes (status)  : {max_handshakes}   (/api/handshakes: {hs_count})")
    print(f"  distinct moods       : {sorted(m for m in moods if m)}")
    print(f"  distinct phrases     : {len(phrases)}")
    print("  ---------------------------------")
    ok = True
    for name, passed in checks:
        print(f"  [{'PASS' if passed else 'FAIL'}] {name}")
        ok = ok and passed
    print("=================================")

    if not args.keep and not args.no_up:
        print("[e2e] tearing down stack...")
        compose("down", "-v")

    if ok:
        print("[e2e] ALL CHECKS PASSED -- safe to flash (hardware caveats aside).")
        return 0
    print("[e2e] FAILURES above. See `docker compose logs` and HARDWARE_BOOT_AUDIT.md.")
    return 1


if __name__ == "__main__":
    sys.exit(main())
