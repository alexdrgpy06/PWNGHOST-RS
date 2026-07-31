# Parity & Fidelity Test Harness — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development
> (recommended) or executing-plans to implement this plan task-by-task. Steps
> use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a harness that runs `pwnghost-rs` (Rust) and the tweaked
`KEEP_PWNAGOTCHI` pwnagotchi (Python) through identical scenarios — simulated
under qemu and on real hardware — and a living doc tracking code + functional
parity.

**Architecture:** A shared, deterministic `scenario.json` feeds a mock
bettercap that both stacks talk to. A simulated harness runs both under
`qemu-arm-static` over the real armhf rootfs (Docker); a hardware harness has
both images write a common-schema session log to the FAT partition. A diff
engine classifies every observed field match / benign-diff / divergence, and
a tracking doc maps code locations + functional fidelity.

**Tech Stack:** Python 3 (harness/mock/diff), Docker + qemu-user-static, the
jayofelony armhf rootfs, Rust (`pwnghost-rs` session tracker), systemd (Python
tracker unit), Pillow (frame PNG diff).

## Global Constraints

- Target board: **Raspberry Pi Zero 2W, 32-bit (armhf)**, jayofelony 2.8.9 base.
- The Python side is the existing **`KEEP_PWNAGOTCHI=1`** variant — no new
  tweaks invented; pwngrid off, AI brain off, power-save off.
- **Best-effort sim (user-approved):** any pwnagotchi subsystem that cannot run
  headless under qemu is recorded as `unsupported-in-sim`, **never faked**.
- **Hardware compares aggregate/event metrics, not frame-for-frame** (RF is not
  reproducible run-to-run).
- Capture/session records use the schema in the design spec §7 verbatim.
- Both configs must share `epoch_duration` and iface names; the harness asserts
  this at startup (design §10 R4).
- No commits to `master`; work on a branch. No Co-Authored-By/Claude-Session
  trailers (repo convention).
- Reference spec: `docs/superpowers/specs/2026-07-31-parity-fidelity-test-harness-design.md`.

## File Structure

```
tools/parity/
  scenario.json                 # shared timeline (Phase 1)
  schema.py                     # capture/session record dataclass + validation (Phase 1)
  mock_bettercap_full.py        # extended replay engine (Phase 1; from tools/)
  sim/
    Dockerfile.parity-sim       # qemu + armhf rootfs (Phase 0/2)
    run_rust.sh                 # run pwnghost-rs armv7 under qemu (Phase 2)
    run_pwnagotchi.sh           # run tweaked pwnagotchi under qemu (Phase 0/2)
    capture.py                  # poll a running stack -> capture records (Phase 2)
    diff_runs.py                # align + classify -> fidelity.json (Phase 3)
  hw/
    pwnghost-session-tracker    # python tracker (Phase 4)
    pwnghost-session-tracker.service
    README-hw-protocol.md       # swap-card runbook (Phase 4)
crates/pwnghost-rs/src/session.rs  # Rust session tracker (Phase 4)
docs/parity/PARITY_FIDELITY_TRACKING.md  # tracking doc (Phase 5)
```

## Phasing (rationale: de-risk before detail)

| Phase | Deliverable | Why here |
|-------|-------------|----------|
| **0** | **R1 feasibility spike**: can tweaked pwnagotchi run headless under qemu against mock bettercap and emit a frame + web state? | The entire sim design rests on this. A throwaway spike answers go/no-go before any diff-engine or tracking work is built on sand. |
| **1** | Shared foundation: `scenario.json`, `schema.py`, extended `mock_bettercap_full.py` | Both harnesses depend on it; pure Python, testable on the host with no qemu. |
| **2** | Sim runners + capture (Rust first, then pwnagotchi per Phase 0 result) | Runs both stacks through the scenario, emits capture records. |
| **3** | Diff engine → `fidelity.json` | Consumes Phase 2 records; classifies fields. |
| **4** | Hardware trackers (Rust `session.rs` + Python unit) + runbook | Independent of sim; enables the swap-card comparison. |
| **5** | Tracking doc: Part A code map (all 7 domains + 24 plugins) + Part B from a first sim run | Consumes everything; the durable deliverable. |

**Only Phase 0 and Phase 1 are fully task-detailed below** — they are host-only,
low-risk, and unblock everything. Phases 2–5 are outlined with their task lists;
each will be expanded into full TDD tasks **after Phase 0 tells us whether the
Python side runs headless**, because the runner/capture/diff shapes depend on
that answer (e.g. if pwnagotchi's web API is the only headless surface, capture
scrapes it rather than a native hook).

See `tasks.md` for the task breakdown.

## Self-review notes

- Spec coverage: §4 scenario → Phase 1; §5 sim → Phases 0,2,3; §6 hardware →
  Phase 4; §7 schema → Phase 1; §8 tracking doc → Phase 5. All covered.
- The `unsupported-in-sim` handling (spec R1) is the explicit output of Phase 0
  and a first-class enum value in `schema.py` (Phase 1), so it propagates.
