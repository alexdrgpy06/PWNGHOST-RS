# Phase 0 spike — can tweaked pwnagotchi run headless under qemu?

**Verdict:** _(fill after re-running with the fixed config -- see below)_

**Date run:** 2026-07-31 (first attempt; config bug found and fixed, not yet re-run)

## Progress so far (real signal, not guesses)

- qemu-arm-static successfully executes the ARM Python 3.9.2 interpreter from
  the decompressed base rootfs -- confirmed (`python3 --version` under chroot).
- The console script entrypoint is `/usr/local/bin/pwnagotchi` (not
  `python3 -m pwnagotchi` -- that fails with "pwnagotchi is a package and
  cannot be directly executed"; `pwnagotchi.cli` doesn't exist either).
- Launched via the console script under qemu with `PYTHONUNBUFFERED=1`: it
  ran far enough to load plugins ([update], webcfg, Fix_Services,
  Session-stats), warn about `ui.fps is 0`, and start generating
  `/etc/pwnagotchi/id_rsa` -- i.e. real startup logic executes under qemu.
- **Blocker found and fixed**: my config injection appended dotted-key
  overrides (`main.iface = ...`, `bettercap.hostname = ...`) onto the base
  image's own `/etc/pwnagotchi/config.toml`, which already defines those same
  tables via `[main]`/`[bettercap]`/etc headers (confirmed by reading
  `pwnagotchi/pwnagotchi/defaults.toml` in this repo's vendored checkout) --
  a genuine TOML duplicate-key conflict (`Duplicate keys! (line 18 column 1
  char 505)`), which aborted config load before the agent could fully start.
  Fixed: `run_spike.sh` now OVERWRITES `config.toml` with one self-contained
  document (backing up the original to `config.toml.orig` first), validated
  parseable with `tomllib` on the host before being trusted in-script.
- Not yet re-run with the fix (Docker was occupied by the image rebuild this
  session; re-run when free, one Docker job at a time per session policy).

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
