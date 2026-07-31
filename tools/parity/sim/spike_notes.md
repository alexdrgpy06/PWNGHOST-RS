# Phase 0 spike — can tweaked pwnagotchi run headless under qemu?

**Verdict:** _(fill after running: GO / PARTIAL / NO-GO)_

**Date run:** _(pending — waiting for Docker to free after the image build)_

This spike is **throwaway**; only the findings below matter. It answers whether
the sim can drive the Python side at all, which shapes Phases 2–3 (design R1).

## Method

Reuse the existing `pwnghost-rebase-jayofelony` container (already has
`qemu-arm-static`, `losetup`, `kpartx`). Mount the armhf rootfs from the base
image `pwnagotchi-2.8.9-32bit.img.xz`, chroot into it under qemu, point
pwnagotchi's bettercap client at our mock (`mock_bettercap_full.py` on :8081),
apply the keep-pwnagotchi tweaks (pwngrid off, AI/brain off), and observe.
Driver: `tools/parity/sim/run_spike.sh` (run inside the container).

## Observable surfaces (what the sim could capture from)

- pwnagotchi's **web UI** serves the rendered frame at `/ui` (PNG) and state at
  `/` — same shape as pwnghost-rs. If the web server comes up headless, that is
  the capture surface, no display stub needed.

## Subsystem findings

Mark each: **runs-headless** / **runs-with-stub** / **unsupported-in-sim**
(+ exact blocker for anything unsupported — never faked, per design R1).

| Subsystem | Result | Blocker / notes |
|-----------|--------|-----------------|
| Python interpreter under qemu | _(tbd)_ | |
| pwnagotchi imports / entrypoint | _(tbd)_ | |
| agent main loop (epochs) | _(tbd)_ | |
| bettercap client → mock :8081 | _(tbd)_ | |
| mood / personality | _(tbd)_ | |
| web UI (`/`, `/ui` PNG) | _(tbd)_ | |
| display driver (dummy/headless) | _(tbd)_ | |
| plugins load | _(tbd)_ | |

## Go/No-Go rule (design tasks.md Phase 0 Step 5)

- **GO** — agent loop + ≥1 observable surface (frame or web API) run →
  Phase 2 `run_pwnagotchi.sh` captures via that surface.
- **PARTIAL** — sim covers Rust fully + pwnagotchi on the surfaces that work;
  the rest is `unsupported_in_sim`, deferred to the hardware run.
- **NO-GO** — nothing headless → sim is Rust-only; Python parity comes entirely
  from the hardware harness (Phase 4). Update design spec §5.

## Raw observations

_(paste key output from run_spike.sh here)_
