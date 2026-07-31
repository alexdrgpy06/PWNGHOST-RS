# Parity Harness — Tasks

> Implement task-by-task. `- [ ]` steps track progress. Phases 0–1 are fully
> detailed (host-only, low-risk). Phases 2–5 are outlined; expand each into full
> TDD tasks **after Phase 0** resolves the qemu-headless feasibility question.

---

## Phase 0 — Feasibility spike (throwaway; answers go/no-go for the sim)

**Goal:** determine whether the tweaked `KEEP_PWNAGOTCHI` pwnagotchi can run
headless under `qemu-arm-static` against a mock bettercap and expose *any*
observable state (a rendered frame and/or its web API). This is exploratory —
the code here is disposable; only the **findings** matter.

**Files:** `tools/parity/sim/Dockerfile.parity-sim` (throwaway), a scratch
`tools/parity/sim/spike_notes.md`.

- [ ] **Step 1: Extract the armhf rootfs.** Reuse `build.sh`'s base-image
  download for `BASE_VERSION=2.8.9`; loop-mount the root partition and copy (or
  bind) it into a Docker build context. Confirm `qemu-arm-static` can execute an
  ARM binary from it: `chroot <rootfs> qemu-arm-static /usr/bin/python3 --version`.
  Expected: prints a Python 3.x version.

- [ ] **Step 2: Point pwnagotchi at a mock bettercap.** Start the existing
  `tools/mock_bettercap_full.py` on :8081. In the chroot, set pwnagotchi's
  config `bettercap.hostname=127.0.0.1 port=8081`, `main.iface=wlan0mon`, and
  the keep-pwnagotchi tweaks (pwngrid off, ai/brain off, personality only).
  Launch `pwnagotchi --manual` (or its module entrypoint) under qemu.

- [ ] **Step 3: Stub the display.** Set pwnagotchi's `ui.display.type` to a
  headless/dummy driver, or if none exists, patch its display factory to write
  each rendered frame to `/tmp/frame.png` (PIL image save). Confirm a PNG appears.

- [ ] **Step 4: Record findings in `spike_notes.md`.** For each subsystem —
  agent loop, mood/personality, display→PNG, web UI/API, bettercap client —
  mark **runs-headless** / **runs-with-stub** / **unsupported-in-sim**, with the
  exact blocker for anything unsupported.

- [ ] **Step 5: Go/no-go decision.** Write the verdict at the top of
  `spike_notes.md`:
  - **GO** if agent loop + at least one observable surface (frame or web API)
    run → Phase 2 `run_pwnagotchi.sh` captures via that surface.
  - **PARTIAL** → sim covers Rust fully + pwnagotchi on the surfaces that work;
    the rest is marked `unsupported-in-sim` and deferred to the hardware run.
  - **NO-GO** (nothing runs headless) → sim is Rust-only; Python parity comes
    entirely from the hardware harness (Phase 4). Update the design spec §5.

  **No commit** (spike is throwaway); carry `spike_notes.md` forward.

---

## Phase 1 — Shared foundation (host-only Python, no qemu)

### Task 1: Capture/session record schema

**Files:**
- Create: `tools/parity/schema.py`
- Test: `tools/parity/test_schema.py`

**Interfaces:**
- Produces: `Record` dataclass and `Verdict` enum used by mock, capture, and
  diff. Field names/types are the spec §7 schema verbatim.

- [ ] **Step 1: Write the failing test**

```python
# tools/parity/test_schema.py
import json
from schema import Record, Verdict, validate_record

def test_record_roundtrips_json():
    r = Record(impl="rust", source="sim", t=20, epoch=1, mood="Intense",
               channel=6, aps_seen=5, clients_seen=1, action="deauth",
               action_target="d8:ef:42:a8:a2:24", handshakes_total=1,
               mem_mb=146, temp_c=48.3,
               services={"capture_backend": "up", "web": "up"},
               errors=[], frame_png="frames/0001.png")
    line = r.to_json()
    back = Record.from_json(line)
    assert back == r

def test_validate_rejects_bad_impl():
    bad = '{"impl":"go","source":"sim","t":0,"epoch":0,"action":"none"}'
    try:
        validate_record(json.loads(bad)); assert False
    except ValueError as e:
        assert "impl" in str(e)

def test_verdict_values():
    assert {v.value for v in Verdict} == {"match", "benign_diff", "divergence", "unsupported_in_sim"}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd tools/parity && python -m pytest test_schema.py -v`
Expected: FAIL (`ModuleNotFoundError: schema`).

- [ ] **Step 3: Write minimal implementation**

```python
# tools/parity/schema.py
from __future__ import annotations
import json
from dataclasses import dataclass, field, asdict
from enum import Enum

IMPLS = {"rust", "pwnagotchi"}
SOURCES = {"sim", "hw"}
ACTIONS = {"recon", "deauth", "associate", "hop", "none"}

class Verdict(str, Enum):
    MATCH = "match"
    BENIGN_DIFF = "benign_diff"
    DIVERGENCE = "divergence"
    UNSUPPORTED_IN_SIM = "unsupported_in_sim"

@dataclass
class Record:
    impl: str
    source: str
    t: int
    epoch: int
    action: str = "none"
    mood: str | None = None
    channel: int | None = None
    aps_seen: int = 0
    clients_seen: int = 0
    action_target: str | None = None
    handshakes_total: int = 0
    mem_mb: float | None = None
    temp_c: float | None = None
    services: dict = field(default_factory=dict)
    errors: list = field(default_factory=list)
    frame_png: str | None = None

    def to_json(self) -> str:
        return json.dumps(asdict(self), sort_keys=True)

    @classmethod
    def from_json(cls, line: str) -> "Record":
        return cls(**json.loads(line))

def validate_record(d: dict) -> None:
    if d.get("impl") not in IMPLS:
        raise ValueError(f"impl must be one of {IMPLS}, got {d.get('impl')!r}")
    if d.get("source") not in SOURCES:
        raise ValueError(f"source must be one of {SOURCES}")
    if d.get("action", "none") not in ACTIONS:
        raise ValueError(f"action must be one of {ACTIONS}")
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cd tools/parity && python -m pytest test_schema.py -v`
Expected: PASS (3 tests).

- [ ] **Step 5: Commit**

```bash
git add tools/parity/schema.py tools/parity/test_schema.py
git commit -m "feat(parity): capture/session record schema + verdict enum"
```

### Task 2: Scenario loader + epoch-alignment assertion

**Files:**
- Create: `tools/parity/scenario.json`, `tools/parity/scenario.py`
- Test: `tools/parity/test_scenario.py`

**Interfaces:**
- Consumes: nothing.
- Produces: `load_scenario(path) -> Scenario` with `.events` (time-sorted) and
  `.assert_epoch(cfg_epoch_seconds)`; used by the mock (Task 3) and runners.

- [ ] **Step 1: Write the failing test**

```python
# tools/parity/test_scenario.py
import pytest
from scenario import load_scenario

def test_events_are_time_sorted():
    s = load_scenario("scenario.json")
    ts = [e["t"] for e in s.events]
    assert ts == sorted(ts)

def test_epoch_assertion_rejects_mismatch():
    s = load_scenario("scenario.json")
    with pytest.raises(ValueError):
        s.assert_epoch(s.epoch_seconds + 1)
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd tools/parity && python -m pytest test_scenario.py -v`
Expected: FAIL (`ModuleNotFoundError: scenario`).

- [ ] **Step 3: Write `scenario.json`** (spec §4, the baseline capture scenario)

```json
{
  "name": "baseline-capture-v1",
  "epoch_seconds": 15,
  "events": [
    {"t": 0,  "kind": "ap_appear",    "bssid": "d8:ef:42:a8:a2:24", "ssid": "MuggleNetworkThingy", "channel": 6, "rssi": -55, "wpa": 2},
    {"t": 5,  "kind": "client_join",  "bssid": "d8:ef:42:a8:a2:24", "station": "b2:68:e6:30:ab:3b"},
    {"t": 20, "kind": "handshake",    "bssid": "d8:ef:42:a8:a2:24"},
    {"t": 40, "kind": "ap_disappear", "bssid": "d8:ef:42:a8:a2:24"}
  ]
}
```

- [ ] **Step 4: Write minimal implementation**

```python
# tools/parity/scenario.py
import json
from dataclasses import dataclass

@dataclass
class Scenario:
    name: str
    epoch_seconds: int
    events: list

    def assert_epoch(self, cfg_epoch_seconds: int) -> None:
        if cfg_epoch_seconds != self.epoch_seconds:
            raise ValueError(
                f"config epoch {cfg_epoch_seconds}s != scenario {self.epoch_seconds}s "
                "-- timelines would desync (design R4)")

def load_scenario(path: str) -> Scenario:
    with open(path) as f:
        d = json.load(f)
    events = sorted(d["events"], key=lambda e: e["t"])
    return Scenario(name=d["name"], epoch_seconds=d["epoch_seconds"], events=events)
```

- [ ] **Step 5: Run test to verify it passes**

Run: `cd tools/parity && python -m pytest test_scenario.py -v`
Expected: PASS (2 tests).

- [ ] **Step 6: Commit**

```bash
git add tools/parity/scenario.json tools/parity/scenario.py tools/parity/test_scenario.py
git commit -m "feat(parity): shared scenario format + epoch-alignment assertion"
```

### Task 3: Extend mock bettercap to replay the scenario

**Files:**
- Modify: `tools/parity/mock_bettercap_full.py` (copy from `tools/mock_bettercap_full.py`, add replay)
- Test: `tools/parity/test_mock_replay.py`

**Interfaces:**
- Consumes: `load_scenario` (Task 2).
- Produces: a `--scenario scenario.json` mode where the mock's `session` API
  reflects the AP/client set implied by events whose `t <= now-start`, and
  `/inject_handshake` fires at handshake events. Both stacks poll this unchanged.

- [ ] **Step 1: Write the failing test** — drive the replay clock directly (no
  sleeping) and assert the session view at two times.

```python
# tools/parity/test_mock_replay.py
from mock_bettercap_full import ScenarioState
from scenario import load_scenario

def test_ap_visible_only_within_its_window():
    st = ScenarioState(load_scenario("scenario.json"))
    assert st.session_at(-1) == {"aps": []}          # before appear
    v = st.session_at(6)                              # after appear(0)+client_join(5)
    assert v["aps"][0]["bssid"] == "d8:ef:42:a8:a2:24"
    assert v["aps"][0]["clients"] == ["b2:68:e6:30:ab:3b"]
    assert st.session_at(41)["aps"] == []             # after disappear(40)

def test_handshake_pending_after_event_time():
    st = ScenarioState(load_scenario("scenario.json"))
    assert st.pending_handshakes(19) == []
    assert st.pending_handshakes(21) == ["d8:ef:42:a8:a2:24"]
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd tools/parity && python -m pytest test_mock_replay.py -v`
Expected: FAIL (`ImportError: cannot import name 'ScenarioState'`).

- [ ] **Step 3: Implement `ScenarioState`** in `mock_bettercap_full.py` — a pure
  clock→state function (kept separate from the HTTP server so it's unit-testable
  without a socket):

```python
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
                aps[k] = {"bssid": k, "ssid": e["ssid"], "channel": e["channel"],
                          "rssi": e["rssi"], "wpa": e["wpa"], "clients": []}
            elif e["kind"] == "client_join" and k in aps:
                aps[k]["clients"].append(e["station"])
            elif e["kind"] == "ap_disappear":
                aps.pop(k, None)
        return aps

    def session_at(self, now):
        return {"aps": list(self._active_aps(now).values())}

    def pending_handshakes(self, now):
        return [e["bssid"] for e in self.events
                if e["kind"] == "handshake" and e["t"] <= now]
```

  Then wire the HTTP `session` handler to call `session_at(time.time()-start)`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cd tools/parity && python -m pytest test_mock_replay.py -v`
Expected: PASS (2 tests).

- [ ] **Step 5: Commit**

```bash
git add tools/parity/mock_bettercap_full.py tools/parity/test_mock_replay.py
git commit -m "feat(parity): scenario replay in mock bettercap (clock->session state)"
```

---

## Phase 2 — Sim runners + capture *(expand after Phase 0)*

- Task: `run_rust.sh` — run armv7 `pwnghost-rs` under qemu, mock bettercap, PNG
  display, web :8080.
- Task: `capture.py` — poll a running stack's observable surface (web API and/or
  PNG) → `Record` `.jsonl`. Surface chosen per Phase 0 finding.
- Task: `run_pwnagotchi.sh` — same, for the tweaked pwnagotchi, via the surface
  Phase 0 proved; unsupported subsystems emit `unsupported_in_sim` records.

## Phase 3 — Diff engine *(expand after Phase 2)*

- Task: `diff_runs.py` — align two `.jsonl` runs by `t`, classify each field
  (match/benign_diff/divergence), pixel-diff frames with a threshold, emit
  `results/fidelity.json`. Benign-diff rules seeded from `GAP_MATRIX.md` (e.g.
  TTF vs PIL text, pcapng vs pcap).

## Phase 4 — Hardware trackers *(independent of sim; can start anytime)*

- Task: `crates/pwnghost-rs/src/session.rs` — periodic + event `.jsonl` to the
  FAT partition, reusing `bootcfg`'s writer; TDD the record serialization.
- Task: `tools/parity/hw/pwnghost-session-tracker` (+ `.service`) — Python
  tracker sampling the same schema from pwnagotchi's web API + bettercap;
  installed by the keep-pwnagotchi overlay branch of `build.sh`.
- Task: `README-hw-protocol.md` — the swap-card runbook (fixed duration, same
  location/time-of-day, pull-card-and-read).

## Phase 5 — Tracking doc *(expand after Phases 3–4)*

- Task: `docs/parity/PARITY_FIDELITY_TRACKING.md` Part A — code map, all 7
  domains + 24 plugins, py-module → rust-fn, status, reconciled with
  `GAP_MATRIX.md`.
- Task: Part B — populate the functional-fidelity matrix from the first
  `fidelity.json` (sim) + one hardware diff.
