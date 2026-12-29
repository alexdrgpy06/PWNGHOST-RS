# PWNGHOST-RS

A pure-Rust [Pwnagotchi](https://github.com/jayofelony/pwnagotchi) for the Raspberry Pi
Zero W and Zero 2W: Wi-Fi handshake capture, an e-ink face and a web UI, built as a single
`systemd` service with no Python runtime. Flash the image, plug it into a battery, and it
wanders, captures WPA handshakes from networks you own or are authorized to test, and shows
its mood on the display.

> **Authorized use only.** This is a security-research and learning tool. Capturing
> handshakes or deauthenticating clients on networks you do not own or have written
> permission to test is illegal in most countries. You are responsible for how you use it.

## Why Rust

The reference Pwnagotchi is Python on a ~2 GB image. PWNGHOST-RS reimplements the same
behavior as a small set of Rust crates that cross-compile to ARMv6/ARMv7, boot quickly and run in a fraction of the memory, while staying config-compatible with
jayofelony's `config.toml`.

## What it does

- **Capture:** drives [bettercap](https://www.bettercap.org/) for recon, deauth/assoc and
  handshake capture, then validates and files `.pcapng` + `.22000` through a tmpfs pipeline
  that spares the SD card.
- **Display:** classic kaomoji mood faces rendered with a bundled DejaVu Sans Mono TTF on
  Waveshare e-ink panels (SSD1306 and 2.13"/2.7"/2.9" V4).
- **Web UI:** status, peers, handshakes and config on port 8080.
- **Three radio modes:** RAGE (monitor + attack), BT (tether over Bluetooth) and SAFE
  (managed Wi-Fi for SSH and uploads), switched atomically.
- **Self-healing:** BCM firmware crash detection, a Wi-Fi keepalive daemon and interface
  rebuild, so a wedged radio recovers without a reboot.
- **Learning:** a small reinforcement-learning agent chooses channels and actions.
- **Extensible:** Lua plugins via `mlua`, and an experimental BLE HID module.

## Workspace

Twelve crates under `crates/`: `pwncore` (domain types), `bettercap` (capture client),
`fw-patcher` (firmware stability), `agent` (main loop), `rl-agent` (RL policy), `radio`
(mode manager), `config`, `blueducky` (BLE HID), `ui/display`, `ui/web`, `ui`, and the
`pwnghost-rs` binary.

## Build and flash

```bash
# Host tools: Rust with the ARM targets, plus gcc-arm-linux-gnueabihf
make build            # cross-compile both targets
make test             # run the workspace tests
make image            # build the flashable SD image with Docker + pi-gen
```

Pre-built `.img.xz` images for the Pi Zero W and Zero 2W are attached to the
[releases](https://github.com/alexdrgpy06/PWNGHOST-RS/releases). Flash one with
`balenaEtcher` or `dd`, boot the Pi, and reach the web UI over USB at port 8080.

## Status

CI (`.github/workflows/test.yml`) runs `fmt`, `clippy -D warnings`, the test suite and an
ARMv6/ARMv7 cross-compile check on every push. The on-device hardware path (real radio,
e-ink, BLE injection) is validated on a Pi, not in CI, and is marked as such in the code.

## Credits

Builds on the work of the Pwnagotchi community, reimplemented in Rust: Pwnagotchi
(evilsocket, jayofelony), oxigotchi (CoderFX) for the Rust capture and firmware patterns,
and [bettercap](https://www.bettercap.org/) as the capture engine. The BLE HID module
reimplements the BlueDucky technique (CVE-2023-45866). Face glyphs use DejaVu Sans Mono.

## License

GPL-3.0, like the upstream Pwnagotchi it derives from. See [LICENSE](LICENSE).
