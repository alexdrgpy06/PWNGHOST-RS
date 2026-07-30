# Spec: Pi Zero 2W Stability + Cross-Variant Hardening

_Status: DRAFT for review · 2026-07-29 · Applies to BOTH image variants_

## Objective

Make **both** flashable variants run stably, unattended, on the user's Pi Zero 2W
hardware:

1. **`pwnghost-rs` (Rust)** — the reimplementation that replaces pwnagotchi.
2. **`pwnagotchi-hardened` (Python)** — stock jayofelony pwnagotchi (`KEEP_PWNAGOTCHI=1`)
   + our board/SD hardening (the "keep-pwnagotchi" build mode).

**Success = the device boots once, comes up on the e-ink, and keeps pwning for
hours without a service crash-loop or Pi reboot-loop.** Everything up to that
point is already proven on hardware (both variants init the V4 display; the
Python variant ran a real pwning epoch; the Rust variant deauths/associates).

### The concrete failure we are fixing (diagnosed from SD-card logs)

Python `2.8.9`, on real hardware (Pi stays up 5+ min — **not** a Pi reboot):

```
initializing waveshare v2in13_V4 display   ✓
entering auto mode ... [epoch 0] cpu=50% temp=46C ...   ✓ pwned once
bettercap: command failed: Operation not supported (-95)
bettercap: 'Set Tx Power' requests not supported: exit status 251
pwnagotchi: ConnectionError RemoteDisconnected  ← bettercap connection dropped
systemd: bettercap.service: Killing process ... SIGKILL   ← coordinated restart
→ pwnagotchi.service + bettercap.service restart every ~40s, forever
```

**Root cause chain:** the BCM43430/43436 nexmon firmware rejects some ops
bettercap issues (Tx-Power, `-95 EOPNOTSUPP`) → bettercap's API connection
drops → pwnagotchi's recovery (agent restart + `fix_services`) **restarts
bettercap and itself** → re-init → same rejection → **crash-loop**. The
display re-renders its init frame each cycle, so the panel looks frozen.

## Prior art we are building on (oxigotchi + this repo's own hardware work)

Read from `crates/fw-patcher/*`, `docs/parity/HARDWARE_BOOT_AUDIT.md`,
`pi-gen/stage3/00-kernel-nexmon`, and the vendored `wlan_keepalive.c`:

- **SDIO firmware halts when the monitor iface goes idle** ("Firmware has
  halted", WiFi dies every 1–3 min). Fix: `wlan_keepalive` drains frames +
  sends probes. **But bettercap's `wifi.recon` already provides this while
  running** — so keepalive matters mainly in the *gaps* between bettercap
  restarts and when nothing is reading frames.
- **GPIO `WL_REG_ON` power-cycle is FORBIDDEN on BCM43436B0** — it reverts the
  chip to stock (non-nexmon) firmware, losing monitor mode until a physical
  unplug. oxigotchi *removed* auto-GPIO recovery for this. (`gpio.rs` doc.)
- **Safe recovery = SoftRecover only**: report firmware health, reset PSM/DPC/RSSI
  watchdog counters preventively, restart the interface at most — never
  power-cycle automatically. (`monitor.rs` doc, mirrors oxigotchi's
  `SoftRecover`/`HardRecover` split.)
- **WiFi power-save must be OFF** (`iw dev … set power_save off`): power-save lets
  the SDIO radio sleep and is a known crash trigger; the Python log shows
  `brcmf_cfg80211_set_power_mgmt` flapping on/off.
- **Overclock/over-voltage raises peak current** — flagged in `build.sh` as
  worsening an "unresolved reboot-loop"; the Pi Zero 2W + e-ink + WiFi is
  already power-marginal, especially off a PC USB port.
- **wlan_keepalive proven**: "14 real APs, ~20k frames/3min via wlan_keepalive"
  on real hardware (`REWORK_PLAN.md`).

## Tech Stack / where changes live

- Build pipeline: `tools/rebase-jayofelony/build.sh` (both variants; `KEEP_PWNAGOTCHI`
  gate already added), overlay under `tools/rebase-jayofelony/overlay/`.
- Rust: `crates/pwnghost-rs`, `crates/ui/display`, `crates/fw-patcher`, `crates/bettercap`.
- Images built via `Dockerfile.crosscompile` (cross-compile) + surgery image;
  bases: `bullseye64` (arm64 v2.6.4) and `2.8.9` (armhf).

## Commands

```
# Rust variant (needs cross-compiled artifacts first):
docker build -t pwnghost-crosscompile-bullseye -f tools/rebase-jayofelony/Dockerfile.crosscompile .
docker create --name x pwnghost-crosscompile-bullseye && docker cp x:/workspace/artifacts ./tools/rebase-jayofelony/artifacts && docker rm x
docker run --rm --privileged --memory=8g --memory-swap=8g --cpus=4 \
  -e BOARD=pi-zero-2w -e BASE_VERSION=bullseye64 \
  -v "<abs>/tools/rebase-jayofelony:/work" pwnghost-rebase-jayofelony bash build.sh

# Python "keep pwnagotchi" variant (no cross-compile needed):
docker run --rm --privileged --memory=8g --memory-swap=8g --cpus=4 \
  -e BOARD=pi-zero-2w -e BASE_VERSION=2.8.9 -e KEEP_PWNAGOTCHI=1 \
  -v "<abs>/tools/rebase-jayofelony:/work" pwnghost-rebase-jayofelony bash build.sh

# Rust unit tests + display preview:
cargo test --workspace
cargo run -q --example render_preview -p ui-display   # writes /tmp/*.png

# On-device diagnosis (no display/net needed): pull SD card, read
#   <boot>/bootlog.txt  and  <root>/etc/pwnagotchi/log/pwnagotchi.log + /var/log/syslog
```

## Scope: fixes to bake in

### A. WiFi/SDIO firmware stability (the crash-loop root cause) — BOTH variants

- **A1. Disable WiFi power-save** on the monitor path (`iw dev wlan0mon set
  power_save off`, and on `wlan0`). Add to `monstart`/`wifi-country` and ensure
  it's re-applied after any interface bring-up. (Both variants; Python via a
  small overlay unit since we don't own its monstart.)
- **A2. Stop bettercap issuing the unsupported Tx-Power op.** The `-95`/`exit
  251` is bettercap trying `wifi.txpower`/set-tx-power the nexmon firmware
  rejects. Investigate + neutralize: (Rust) never send tx-power in our bettercap
  bootstrap/caplet; (Python) pin bettercap's caplet / pwnagotchi config so it
  doesn't set tx-power, or patch the `pwnagotchi-auto` caplet in the image.
  **This is the single highest-value fix** — it removes the trigger.
- **A3. `wlan_keepalive` as insurance in the restart gap** — install + enable it
  in the Python variant too (Rust already ships it). It's ~20KB, harmless when
  bettercap is also reading, and keeps the SDIO bus alive during the window when
  bettercap is being restarted (exactly our failure window).
- **A4. NEVER auto GPIO power-cycle** (WL_REG_ON) — enforce oxigotchi's rule.
  Firmware `Critical` → surface status only; leave physical recovery to a human.
- **A5. Preventive nexmon watchdog-counter reset** (Rust `fw-patcher::monitor`)
  already exists; confirm it's wired and running. Consider exposing the same
  PSM/DPC reset as a tiny periodic unit for the Python variant if feasible.
- **A6. Evaluate `PWNGHOST_ENABLE_BCM43436B0_PATCH=0`** for the Rust/pi-gen path
  — the upstream reference disabled this patch citing SDIO crashes from a
  firmware/kernel mismatch. (Python uses the base image's own firmware, so N/A
  there.) Gate behind hardware confirmation.

### B. Power / thermal — BOTH variants

- **B1. Make the overclock opt-in, default OFF.** Guard the `config.txt`
  over_voltage/arm_freq block behind an env flag (`PWNGHOST_OVERCLOCK=0` default).
  It raises peak current on an already power-marginal board.
- **B2. Document the power requirement** (5V/2.5A+, PWR port, not PC USB) in the
  image `bootlog`/README, since USB-powered runs brown out under WiFi load.

### C. Restart-storm damping (turn a crash into a graceful degrade) — BOTH

- **C1. Rate-limit restarts.** Add `StartLimitIntervalSec`/`StartLimitBurst` +
  exponential `RestartSec` backoff to `bettercap.service` (Rust) so a transient
  bettercap failure degrades instead of hammering. For Python, add drop-ins that
  cap pwnagotchi/bettercap restart frequency.
- **C2. Don't let a transient bettercap error trigger a full restart.** Rust: on
  a bettercap connection drop, reconnect + re-assert `wifi.recon on` (already
  done for recon race) rather than crash. Python: reduce `fix_services`
  aggressiveness (config it, or a drop-in) so a single `RemoteDisconnected`
  doesn't cycle both services.
- **C3. No hardware watchdog reboot on app hang** — confirm `RuntimeWatchdogSec`
  stays disabled (it is on 2.8.9) so an app stall shows a frozen face, not a
  reboot loop.

### D. Rust e-ink display (from the photo feedback) — Rust only

- **D1. Pin the idle face** — stop `compute_mood` alternating LookR/LookL per
  epoch (the stacked ghost-eyes). Idle shows one fixed face; gaze/mood change
  only on real state changes. (User already chose "calm".)
- **D2. Fix or drop the gray full-refresh** — the periodic `FULL_REFRESH_EVERY`
  renders as a gray-speckle flash on hardware. Either make the full refresh do a
  proper `Clear(0xFF)`+redraw, or drop periodic full-refresh entirely and accept
  minimal ghosting (matches pwnagotchi fps=0). Verify via `render_preview` + a
  hardware read.
- **D3. Keep** the bold DejaVuSansMono text (already verified legible).

### E. USB networking — per variant

- **E1. Rust:** keep NCM+ACM composite (Win11 binds `usbncm.sys`; RNDIS shows
  COM4). Ensure the gadget service is boot-safe (no `systemctl` from inside its
  own oneshot — already fixed) and never gates boot.
- **E2. Python:** leave stock RNDIS untouched (pwnagotchi manages usb0). Offer an
  opt-in NCM swap only if the user asks.

### F. Bluetooth — per variant

- **F1. Rust:** `bluez-tools` for `bt-agent` (already added); pairing agent runs.
- **F2. Python:** pwnagotchi owns BT tethering; do NOT install our bt-agent
  (would conflict). Tethering still needs the user's phone MAC in
  `[plugins.bt_tether] mac`.

### G. SD-card longevity — status

- **G1. Python 2.8.9 already ships zram** (`/dev/zram1 → /etc/pwnagotchi/log`,
  `/dev/zram2 → /var/tmp/pwnagotchi`) — nothing to add; **do not** double-mount.
- **G2. Rust** ships its own zram (`/var/log/pwnghost`, `/var/tmp/pwnghost`) +
  safe-shutdown — keep.
- **G3.** 64-bit `2.6.4` base has no zram, but that base is deprioritized (its
  stock pwnagotchi segfaults on arm64 — see Boundaries).

## Boundaries

- **Always:** keep the default (Rust) build path byte-identical when adding
  `KEEP_PWNAGOTCHI` branches; `bash -n` build.sh after every edit; verify a
  keep-mode marker + the base's own zram before shipping; read the SD card to
  confirm a fix on hardware before declaring done.
- **Ask first:** changing bettercap version; changing the nexmon patch default;
  any config change to stock pwnagotchi beyond display + power-save + restart
  damping.
- **Never:** auto GPIO WL_REG_ON power-cycle (corrupts BCM43436B0); double-mount
  a dir the base already zram-mounts; commit the multi-GB `.img.xz`/`artifacts/`
  (gitignored); add `Co-Authored-By`/`Claude-Session` trailers (user preference).

## Success Criteria (testable)

1. **No crash-loop:** on hardware, `systemctl` shows `pwnagotchi.service` (Python)
   or `pwnghost-rs.service` + `bettercap.service` (Rust) with **restart counter
   staying ≤ 2 over 15 minutes** (currently climbs continuously).
2. **No `-95`/tx-power storm:** `journalctl -u bettercap` shows no repeating
   `Operation not supported (-95)` / `Set Tx Power` errors driving reconnects.
3. **Keeps pwning:** `pwnagotchi.log` (Python) advances past epoch 0 to epoch ≥ 5
   without a service restart; Rust `/api/session` shows increasing epochs.
4. **Display stable:** panel updates without the gray-speckle flash; Rust idle
   face does not ghost-stack (hardware photo).
5. **Boots unattended** on a proper 5V/2.5A supply with no reboot-loop; and does
   not reboot-loop even on marginal power once B1 (no overclock) is applied.
6. **Both bases** build clean via `build.sh` with the fixes; default Rust path
   unchanged (regression: existing Rust image still builds identically).

## Findings (updated during implementation)

- **T10 — the endurance blocker (open): SDIO monitor-mode firmware halt.** After
  T8+T9, the device WORKED (captured 15 handshakes / 5 pcaps) then went blind
  after ~20 min. The BCM43430/1 SDIO firmware destabilizes under sustained
  monitor mode: bettercap's endpoint (:8081) dies, then every epoch reports
  `error 400: wifi.interface not set or not found` (blind=1, hops=0). pwnagotchi's
  `fix_services` recovery is **process-level only** — it restarts bettercap but
  does not rebuild the halted interface, so bettercap comes back blind. **Fix:**
  prevent (oxigotchi `wlan_keepalive`) + detect + **rebuild the interface**
  (rmmod/modprobe brcmfmac → monstart → verify wlan0mon UP → restart bettercap),
  with backoff (T3). NO GPIO WL_REG_ON power-cycle, NO auto-reboot. Applies to
  BOTH variants; Rust must build this natively (it skips T8/T9 for free but not
  T10). Full analysis: `docs/parity/HANDOFF-2026-07-30-stability-and-rust-parity.md`.
- **T9 — AI brain corruption (fixed): `ai.enabled = false`.** On 512MB the
  TensorFlow-Lite brain load thrashed zram swap and triggered a single EXT4
  inode-checksum corruption + bad page maps in `iw`, freezing at "waiting". No
  under-voltage. AI only tunes channel-hop policy, so disabling it is lossless.
- **ACTUAL crash-loop root cause (32-bit, after T1+T2): the pwngrid mesh, not
  bettercap/firmware.** The `pwnagotchi.log` shows an unhandled traceback:
  `mesh/utils.py::_on_face_change → grid.set_advertisement_data → POST
  127.0.0.1:8666/api/v1/mesh/data → ConnectionError [Errno 111] refused`.
  `pwngrid` (the Go mesh peer) **panics on startup on this board** (`status=2`),
  so :8666 is dead; pwnagotchi POSTs a mesh advertisement on every face change
  and the unhandled error **crashes the daemon**, restarted by systemd every
  ~40s. T1 (no overclock) + T2 (power-save off) were confirmed working (Pi up
  8+ min, no reboot) but did not touch this. **Fix (T8, baked in):**
  `personality.advertise = false` (unregisters the crashing callback --
  `start_advertising` only registers it when advertise is true) + disable the
  grid plugin + mask `pwngrid-peer`. Standalone pwning is unaffected. This
  supersedes T3/T7 as the blocker for this variant.

- **T7/A2 resolved: the tx-power `-95` is a symptom, not the root.** Confirmed by
  mounting the 2.8.9 base: neither the `pwnagotchi-auto` caplet (`set
  wifi.interface wlan0mon` only) nor pwnagotchi's Python sets tx-power. It comes
  from **bettercap's own `wifi.recon` module** (built-in) and is logged as a
  non-fatal `[war]`. The actual trigger of the crash-loop is bettercap going
  **unresponsive under load on the slow Pi Zero 2W** (`RemoteDisconnected`),
  which pwnagotchi's recovery over-reacts to by restarting bettercap + itself.
  → **The priority root fix is now T3 (damp the restart), not T7.** A2 downgrades
  to "optional: patch bettercap to skip the tx-power set" (Go binary, harder).

## Open Questions
- Does the user's specific board report BCM43430 or BCM43436B0? (Log showed
  `BCM43430/1` — affects whether A6/keepalive tuning applies.)
- Is the 64-bit `2.6.4` Python variant worth salvaging (stock arm64 pwnagotchi
  segfaults), or do we commit to 32-bit `2.8.9` as the Python target?
- Is a proper power supply available for the acceptance test, or must every fix
  survive PC-USB power?

---

## Implementation Plan (Phase 2)

Ordered by impact on the *current* blocker (Python crash-loop + power-marginal
reboot), then by risk. Each is independently flashable/testable.

1. **Power headroom first (B1)** — overclock opt-in, default OFF. Biggest,
   lowest-risk lever on the power-marginality that underlies both the reboot
   sensitivity and the SDIO firmware stress. One `build.sh` guard, both variants.
2. **SDIO stability (A1)** — guarantee `power_save off` on the Python variant's
   monitor path (our monstart already does it for Rust; keep-mode doesn't ship
   monstart). Small overlay oneshot, idempotent, re-applies after bring-up.
3. **Restart-storm damping (C1/C2)** — drop-ins that rate-limit
   pwnagotchi/bettercap restarts so a transient `-95`/`RemoteDisconnected`
   degrades to a slow reconnect instead of a 40s crash-loop. Converts "frozen
   panel" into "keeps running with an occasional blip."
4. **Rust display (D1/D2)** — pin the idle face + drop/repair the gray
   full-refresh; verify in `render_preview` before any reflash.
5. **wlan_keepalive insurance (A3)** — install in the Python keep-mode (needs the
   cross-compiled `wlan_keepalive` artifact; keeps SDIO alive during the restart
   gap). After 1–3 land and are confirmed on hardware.
6. **tx-power neutralization (A2)** — research bettercap/caplet source, then
   suppress the unsupported op. Highest-value *root* fix but needs the source
   pinned first; sequence after the damping (C) makes the device usable meanwhile.

**Risks:** all keep-mode edits must not alter the default Rust build (guard on
`KEEP_PWNAGOTCHI`); everything is untested-on-hardware until an SD-card read
confirms it (the established playbook); power fixes may need a real PSU to fully
validate. **Parallelizable:** D (Rust display) is independent of A–C (Python
stability). **Sequential:** A3/A2 after 1–3 confirmed.

## Tasks (Phase 3)

- [ ] **T1 — Overclock opt-in (B1).** Guard the `config.txt` over_voltage/arm_freq
  block on `PWNGHOST_OVERCLOCK` (default 0). Applies to both variants.
  - Verify: `bash -n build.sh`; a keep build's `config.txt` has no over_voltage
    lines unless `-e PWNGHOST_OVERCLOCK=1`. Files: `build.sh`.
- [ ] **T2 — power_save off on Python (A1).** Overlay oneshot
  `wlan-powersave-off.service` → `iw dev wlan0mon set power_save off` (+ wlan0),
  installed + enabled only in keep-mode. Files: overlay unit + script, `build.sh`.
  - Verify: keep build enables it; on hardware `iw dev wlan0mon get power_save` = off.
- [ ] **T3 — Restart damping (C1/C2).** systemd drop-ins for pwnagotchi.service +
  bettercap.service (keep-mode) with `StartLimitIntervalSec`/`Burst` +
  `RestartSec` backoff; same hardening on Rust `bettercap.service`.
  - Verify: restart counter ≤ 2 / 15 min on hardware. Files: overlay drop-ins, `build.sh`.
- [ ] **T4 — Rust idle face pinned (D1).** `compute_mood` Recon → fixed face (no
  per-epoch LookR/LookL). Files: `crates/agent/src/personality.rs`.
  - Verify: `cargo test -p agent`; `render_preview` unchanged frame; hardware photo.
- [ ] **T5 — Rust full-refresh (D2).** Make `FULL_REFRESH_EVERY` full refresh a
  real `Clear`+redraw, or drop it. Files: `crates/ui/display/src/{driver,epd_v4}.rs`.
  - Verify: `cargo test -p ui-display`; hardware read (no gray speckle).
- [ ] **T6 — wlan_keepalive in Python (A3).** Install the cross-compiled
  `wlan_keepalive` + unit in keep-mode. Files: `build.sh`.
  - Verify: keep build ships `/usr/local/bin/wlan_keepalive` + enabled unit.
- [ ] **T7 — tx-power source + fix (A2).** Pin where the `-95`/Set-Tx-Power op
  originates (bettercap default vs `pwnagotchi-auto` caplet); suppress it.
  - Verify: no repeating `-95` in `journalctl -u bettercap` on hardware.
```
