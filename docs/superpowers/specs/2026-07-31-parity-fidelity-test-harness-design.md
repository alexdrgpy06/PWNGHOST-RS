# Parity & Fidelity Test Harness — Rust vs tweaked-Python pwnagotchi

**Date:** 2026-07-31
**Status:** design (awaiting review)
**Target board:** Raspberry Pi Zero 2W, 32-bit (armhf, jayofelony 2.8.9 base)

## 1. Goal

Produce a repeatable way to compare **two implementations** of the same device
— our Rust `pwnghost-rs` and the stock jayofelony **Python pwnagotchi tweaked
to avoid its known failures** — across both a **simulated** environment (Docker
+ qemu, "as if on the Pi Zero 2W") and **real hardware** (one Zero 2W, swapping
SD cards), and to maintain a living **tracking doc** covering both *code*
parity and *functional* fidelity.

The "tweaked Python" is the existing `KEEP_PWNAGOTCHI=1` build variant: stock
pwnagotchi with the hardening that removes its crash sources (pwngrid mesh
disabled, RL AI brain disabled on the 512MB Zero 2W, WiFi power-save off,
restart damping). No new tweaks are invented here; this variant already exists
in `tools/rebase-jayofelony/build.sh`.

## 2. Non-goals

- Not replacing `GAP_MATRIX.md` — the code-parity map reconciles with it.
- Not achieving bit-identical RF results on hardware (physically impossible;
  see §6 limits).
- Not porting missing plugins or fixing divergences found — this harness
  *measures* parity; acting on findings is separate, user-directed work.
- Not a CI gate (yet) — first delivery is a runnable harness + tracking doc.

## 3. Architecture overview

Three deliverables, each independently usable:

```
                 ┌─────────────────────────────┐
   scenario.json │  shared, deterministic       │  (single source of
   ───────────►  │  synthetic-event timeline    │   radio "truth")
                 └─────────────────────────────┘
                      │                    │
        ┌─────────────▼──────┐   ┌─────────▼───────────┐
        │ A. SIM harness      │   │ B. HW harness        │
        │ Docker + qemu-arm   │   │ one Zero 2W,         │
        │ both stacks headless│   │ swap SD cards        │
        │ → per-step capture  │   │ → session log to FAT │
        └─────────┬───────────┘   └─────────┬───────────┘
                  │  capture records         │  session logs
                  └───────────┬──────────────┘
                              ▼
                 ┌─────────────────────────────┐
                 │ C. Tracking doc              │
                 │  A) code parity map          │
                 │  B) functional fidelity matrix│
                 └─────────────────────────────┘
```

Each unit has one job and a defined interface (a file format), so they can be
built and run independently: the scenario file feeds both harnesses; both
harnesses emit records in a shared capture schema; the tracking doc consumes
those records.

## 4. Shared scenario format (`tools/parity/scenario.json`)

A deterministic timeline both implementations are driven through. One purpose:
be the single definition of "what happened on the radio," so any behavioral
difference is attributable to the implementation, not to divergent input.

```jsonc
{
  "name": "baseline-capture-v1",
  "epoch_seconds": 15,          // must match both configs' epoch_duration
  "events": [
    { "t": 0,   "kind": "ap_appear",   "bssid": "d8:ef:42:a8:a2:24",
      "ssid": "MuggleNetworkThingy", "channel": 6, "rssi": -55, "wpa": 2 },
    { "t": 5,   "kind": "client_join", "bssid": "d8:ef:42:a8:a2:24",
      "station": "b2:68:e6:30:ab:3b" },
    { "t": 20,  "kind": "handshake",   "bssid": "d8:ef:42:a8:a2:24" },
    { "t": 40,  "kind": "ap_disappear","bssid": "d8:ef:42:a8:a2:24" }
    // ...
  ]
}
```

The mock bettercap replays these over its REST/session API; both stacks consume
the same mock, so both perceive the same world.

## 5. Component A — Simulated harness

**Directory:** `tools/parity/sim/`

**Environment.** A Docker image (`Dockerfile.parity-sim`) built on the same
Debian base as the rebase pipeline, carrying `qemu-user-static` and the
extracted **armhf jayofelony rootfs** (from the base image `build.sh` already
downloads). Both stacks run under `qemu-arm-static` inside a chroot of that
rootfs, so the userland (glibc, Python, libs) matches the real Zero 2W —
"as if on the pi02." Decision (user-approved): **full runtime, best-effort.**

**Runners** (each a thin wrapper writing capture records; isolated so either
can run alone):
- `run_rust.sh` — executes the armv7 `pwnghost-rs` binary (from
  `artifacts/armv7-unknown-linux-gnueabihf/`) under qemu, config pointed at the
  mock bettercap, display = soft/PNG backend, web on :8080.
- `run_pwnagotchi.sh` — runs the tweaked pwnagotchi from the armhf rootfs under
  qemu: bettercap → mock; display factory → a PNG-writing stub driver; pwngrid
  off, AI brain off, power-save off (the keep-pwnagotchi config). Best-effort:
  any subsystem that cannot be stubbed headless is **logged as
  `unsupported-in-sim`**, never faked.

**Shared services:**
- `mock_bettercap_full.py` (extended) — replays `scenario.json`, serves the
  session/REST API both clients poll, accepts deauth/associate commands and
  records them.
- Display capture — both stacks render to PNG per frame into
  `results/<impl>/frames/`.

**Capture.** At each epoch and on each event, per implementation, write a
record (schema in §7) capturing: mood, channel, AP/client view, chosen action
(recon/deauth/associate/hop) + target, handshake handling, web/API responses,
frame PNG path, mem/CPU (from qemu cgroup where available), and any errors.

**Diff engine** (`diff_runs.py`) — aligns the two implementations' records by
scenario time, classifies each field: **match**, **benign-diff** (e.g. crisp
TTF vs PIL bitmap text — a known intentional visual divergence), or
**divergence**. Frame PNGs are compared at the pixel level (fraction of
differing pixels, above a threshold → flagged for human review, since crisp-TTF
vs PIL-bitmap text is an expected non-zero diff). Emits `results/fidelity.json`
feeding tracking-doc Part B.

## 6. Component B — Hardware harness

**Directory:** `tools/parity/hw/`

**Runtime session tracker** — both images write a common-schema session log to
the **FAT boot partition** (readable on Windows by pulling the card), extending
the existing `bootstage.txt` mechanism into a periodic + event-driven log:
- Rust: native, in `pwnghost-rs` (reuse `bootcfg`'s FAT writer; add a
  `session.jsonl` appender, fsync per line).
- Python: a small systemd unit + script (`pwnghost-session-tracker`) installed
  by the keep-pwnagotchi overlay branch of `build.sh`, sampling the same fields
  from pwnagotchi's state/web API and bettercap, writing the identical schema.

**Protocol** (one Zero 2W, sequential — user-approved):
1. Flash Rust image, run a fixed **wall-clock session** (e.g. 30 min) in a
   known location; power down cleanly; pull card; copy `session.jsonl`.
2. Flash keep-pwnagotchi image, **same location, same time-of-day, same
   duration**; pull card; copy `session.jsonl`.
3. `diff_runs.py --hw` compares aggregate + event-level metrics.

**Limit (explicit).** Real RF is not reproducible run-to-run: AP populations,
interference, and client activity differ between the two sessions. The hardware
comparison therefore reports **aggregate and event-shaped** metrics (handshakes
per hour, mood distribution, channel-dwell behavior, error/restart counts,
mem/temp envelope), not frame-for-frame equality. Frame-for-frame equality is
the simulation's job (§5); hardware answers "do both behave sanely and
similarly on the same real radio."

## 7. Data schemas

**Capture / session record** (one JSON object per epoch or event; `.jsonl`):
```jsonc
{
  "impl": "rust" | "pwnagotchi",
  "source": "sim" | "hw",
  "t": 20,                    // scenario seconds (sim) or uptime seconds (hw)
  "epoch": 1,
  "mood": "Intense",
  "channel": 6,
  "aps_seen": 5,
  "clients_seen": 1,
  "action": "deauth",        // recon|deauth|associate|hop|none
  "action_target": "d8:ef:42:a8:a2:24",
  "handshakes_total": 1,
  "mem_mb": 146, "temp_c": 48.3,
  "services": { "capture_backend": "up", "web": "up" },
  "errors": [],
  "frame_png": "frames/0001.png"   // sim only
}
```

**Fidelity verdict** (per compared field/step): `match` | `benign_diff` |
`divergence`, with a note and the two observed values.

## 8. Component C — Tracking doc

**File:** `docs/parity/PARITY_FIDELITY_TRACKING.md` (living doc).

**Part A — Code parity map.** Full Python-module → Rust-fn map across all **7
domains + 24 plugins** (user-approved scope):

| Domain | pwnagotchi (py) | pwnghost-rs (rust) | Status | Notes |
|--------|-----------------|--------------------|--------|-------|
| 1 UI/e-ink | `ui/hw/waveshare2in13_V4.py` | `ui/display/epd_v4.rs` | ported | byte-for-byte port |
| … | … | … | ported/partial/missing/divergent | … |

Statuses reconcile with `GAP_MATRIX.md` (which stays the authority on
functional gaps); this map is the *code-location* cross-reference.

**Part B — Functional fidelity matrix.** Per feature / scenario step, populated
from `fidelity.json` (sim) and the hardware diff:

| Feature / step | pwnagotchi behavior | pwnghost-rs behavior | Verdict | Evidence |
|----------------|---------------------|----------------------|---------|----------|
| AP appears → perceive | mood→Intense, ch=6 | mood→Intense, ch=6 | match | sim t=0 |
| Handshake capture | writes pcap, XP+ | writes pcapng, XP+ | benign_diff (fmt) | sim t=20 |
| … | … | … | match/benign/divergence | sim/hw ref |

## 9. File layout (deliverables)

```
tools/parity/
  scenario.json               # shared timeline
  sim/
    Dockerfile.parity-sim     # qemu + armhf rootfs
    run_rust.sh
    run_pwnagotchi.sh
    mock_bettercap_full.py    # extended (moved/linked from tools/)
    capture.py                # writes capture records
    diff_runs.py              # sim + --hw diff engine
  hw/
    pwnghost-session-tracker  # python tracker script (keep-pwnagotchi)
    pwnghost-session-tracker.service
    README-hw-protocol.md     # the swap-card runbook
docs/parity/PARITY_FIDELITY_TRACKING.md
```

Rust-side session tracker lives in a new `crates/pwnghost-rs/src/session.rs`
that reuses `bootcfg`'s FAT-partition writer (`BootCfg::boot_mount` +
fsync-per-line), keeping the boot-config and session-log concerns separate.

## 10. Risks & limits

- **R1 — pwnagotchi headless under qemu (highest risk).** It is systemd /
  nl80211 / GPIO coupled. Mitigation: best-effort; every subsystem that resists
  stubbing is recorded as `unsupported-in-sim` and covered by the hardware run
  instead. The sim is not blocked by any one subsystem failing to stub.
- **R2 — RF non-reproducibility on hardware.** Covered by §6: aggregate/event
  metrics, not frame equality.
- **R3 — qemu-arm timing.** Emulated timing ≠ real silicon; treat sim mem/CPU
  as relative (Rust-vs-Python under the same qemu), never as absolute Zero 2W
  numbers. Real resource numbers come from the hardware run.
- **R4 — scenario/epoch alignment.** Both configs must share `epoch_duration`
  and iface names or the timelines desync; the harness asserts this at startup.

## 11. Success criteria

- Sim: one command runs both stacks through `scenario.json` and emits
  `fidelity.json` + per-frame PNGs for both, with every field classified
  match/benign_diff/divergence (or the Python subsystem flagged
  `unsupported-in-sim`).
- Hardware: both images ship the session tracker writing the identical schema
  to the FAT partition; the swap-card runbook + `diff_runs.py --hw` produce an
  aggregate comparison.
- Tracking doc: Part A maps all 7 domains + 24 plugins to code locations;
  Part B is populated from at least one sim run.

## 12. Prepared now vs run later

- **Prepared now (this work):** all harness scripts, the sim Docker/qemu
  environment, `scenario.json`, both session trackers, the tracking-doc skeleton
  with Part A filled from the codebase.
- **Run later (needs the user / real time):** the hardware swap-card sessions
  (flashing + physical dwell). The **sim** can be run as part of delivery to
  populate Part B with a first data point.
