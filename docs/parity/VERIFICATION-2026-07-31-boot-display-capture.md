# Verification record — boot stability, capture, display (2026-07-31)

Consolidated test evidence for the boot-hang fix, the display work, and the
capture pipeline, across **three independent streams**: real hardware (both
image variants), simulated host runs, and a side-by-side parity comparison
against upstream pwnagotchi. Each claim below cites the artifact it rests on so
nothing here is memory or inference.

Status key: **[HW]** confirmed on real Pi Zero 2W · **[SIM]** confirmed in host
emulation · **[AUTO]** covered by an automated test · **[UNVERIFIED]** not yet
proven on hardware.

---

## 1. Real hardware — both variants boot clean, no hang

Both cards were read by pulling the SD and reading the FAT boot partition
(`bootstage.txt` / `bootlog.txt`), the recovery channel added this session.

### 64-bit (`pwnghost-rs-rebased-pi-zero-2w-bullseye64.img.xz`)
- **[HW]** `bootstage.txt`: clean run through every milestone, `start` at +14.47s
  → `main loop: entering` +14.97s → `systemd: sending READY=1` +14.98s. No stall.
- **[HW]** `bootlog.txt`: `usb0` up at 10.0.0.2, `wlan0mon` UP, bettercap
  listening on 127.0.0.1:8081, pwnghost-rs on 0.0.0.0:8080, ssh listening on 22.
- Kernel: `Linux 6.1.21-v8+` (arm64).

### 32-bit (`pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz`)
- **[HW]** `bootstage.txt`: `start` +11.98s → `READY=1` +14.57s. Plus
  `bootstage.prev.txt` from an earlier boot (+11.42s → +14.22s) — both clean.
- **[HW]** `bootlog.txt` shows the **full capture pipeline working end to end**:
  - `INFO pwnghost_rs: Deauthing d8:ef:42:a8:a2:24`
  - `INFO pwnghost_rs: Captured handshake: d8:ef:42:a8:a2:24 (WPA2)`
  - `INFO agent::capture: Moved capture to final: ".../unknown_d8ef42a8a224_20240312-011444.pcapng"`
  - Real recon: `auto_tune epoch 1: channel busy (aps_found=5, ...)`
  - Display flush timings on real silicon: full refresh 2.77s, partial 0.75s.
  - Clean `pwnghost-rs.service: Succeeded` before a deliberate power-cycle (not a crash).
- Kernel: `Linux 6.1.21-v7+` (armhf).

**Conclusion [HW]:** the ~60s boot hang is gone on both variants, and the
recon→deauth→capture→validate→store pipeline is confirmed on real hardware.

---

## 2. Simulated host runs — daemon loop exercised off-device

pwnghost-rs run on the dev host against a mock bettercap
(`tools/mock_bettercap.py`, `tools/mock_bettercap_full.py`), logs in
`tools/pwnghost-emu.log` and `tools/pwnghost-audit.log` (runs 2026-07-22,
07-23, 07-31).

- **[SIM]** Full startup path: identity, capture-manager init, plugin load,
  RL/heuristic policy init, recovery-state restore (`epoch 5121`), web server,
  `Entering main loop`.
- **[SIM]** Display path drives to a flush: `Initializing WaveshareV4 display
  (250x122)` → `Flushing 3813 bytes to display (partial=false/true)`.
- **[SIM]** Channel hopping and bettercap client bootstrap/re-assert exercised
  (bettercap command failures are expected against the mock, not a defect).

**Conclusion [SIM]:** the daemon's control flow, plugin loading, recovery
persistence, and display-render path run to completion off-device, which is why
the on-device runs above had no surprises in that logic.

---

## 3. Parity comparison vs upstream pwnagotchi

- `comparison.html`, `comparison-detailed.html` (2026-07-21) and
  `artifacts/side_by_side_comparison.png` (2026-07-22): side-by-side render
  comparison of the pwnghost-rs UI against upstream pwnagotchi, produced by
  `tools/compare_side_by_side.py` / `tools/run_side_by_side_test.py`.
- Broader functional parity is tracked continuously in `GAP_MATRIX.md`
  (~79% of plugins ported; open functional items enumerated there).

---

## 4. Automated tests

- **[AUTO]** `cargo test --workspace`: 24 test binaries, all passing.
- **[AUTO]** New this session:
  - Healer: `interface_rebuild_is_gated_off_by_default`,
    `interface_rebuild_fires_only_when_explicitly_enabled` (regression guard for
    the boot-hang cause).
  - Boot config: 6 `bootcfg` tests (safe defaults, malformed-file tolerance,
    SDIO paths default-off).
  - Display: `invert_packed` (flip + involution), `PanelKind::resolve` V4 vs V3
    dispatch.

---

## 5. What is NOT yet hardware-verified

- **[UNVERIFIED]** The wired-in V4 e-ink driver (`epd_v4.rs`) and `ui.invert`.
  The `hardware` feature only compiles under ARM cross-compile (Linux-only
  spidev/gpio-cdev); logic is unit-tested but the on-panel result — and the PWR
  pin (GPIO18) assumption — needs a real boot. Non-fatal: display init failure
  falls back to headless, and `display=0` in `pwnghost.conf` disables it.
- **[UNVERIFIED]** bt-agent fix (`bluetoothctl power on` before `discoverable
  on`). Root cause confirmed from `bootlog.txt` on both cards
  (`Powered: no` → `org.bluez.Error.Failed`); the fix ships but hasn't booted yet.
- **[UNVERIFIED / OPEN]** `brcmf_cfg80211_nexmon_set_channel: Set Channel
  failed: -110 (ETIMEDOUT)` flood seen on the HDMI console. The widened
  `bootlog.sh` (brcmfmac/nexmon/SDIO + regulatory domain) will capture it on the
  next boot; not yet root-caused.
