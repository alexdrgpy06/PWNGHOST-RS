# Flashing PWNGHOST-RS to a Raspberry Pi Zero 2W

Built 2026-08-07 from branch `fix-boot-hang-display-parity`.

## The two images

Both are produced by `tools/rebase-jayofelony/build.sh`, which rebases this
project's Rust stack onto a jayofelony/pwnagotchi release image. That base is
kept because it already carries working nexmon monitor-mode/injection support
for the BCM43436B0 in the Zero 2W; the Python pwnagotchi/bettercap/pwngrid
stack is stripped out and replaced with the compiled `pwnghost-rs` binary and
this project's systemd units.

| | 32-bit (default) | 64-bit (opt-in) |
|---|---|---|
| File | `pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz` | `pwnghost-rs-rebased-pi-zero-2w-bullseye64.img.xz` |
| Size | 917 MiB (6385 MiB uncompressed) | 688 MiB (6033 MiB uncompressed) |
| sha256 | `f0d41c0db6bcb327b0cd7abff4916d61c666636e247ff28893c55b1c20a15c94` | `c09b29476f458de273ff86c5b04e5dd59a601cb0cb6231a789bf61223cac5b76` |
| Base | jayofelony 2.8.9, 32-bit Bullseye | jayofelony 2.6.4-arm64, Bullseye64 |
| Binary | `armv7-unknown-linux-gnueabihf` | `aarch64-unknown-linux-gnu` |
| Board | Pi Zero 2W (also Pi Zero W) | **Pi Zero 2W only** |

Both live in `tools/rebase-jayofelony/`.

**Start with the 32-bit image.** It is the validated default: 2.8.9 is the
base version confirmed working on real hardware for both boards. The 64-bit
image is the opt-in variant and has had less hardware exposure.

The Pi Zero W cannot run the 64-bit image at all — its BCM2835/ARM1176JZF-S is
ARMv6 and physically cannot boot an aarch64 kernel. `build.sh` refuses that
combination early rather than failing partway through.

## Verify before flashing

```bash
sha256sum -c <<'EOF'
f0d41c0db6bcb327b0cd7abff4916d61c666636e247ff28893c55b1c20a15c94 *pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz
c09b29476f458de273ff86c5b04e5dd59a601cb0cb6231a789bf61223cac5b76 *pwnghost-rs-rebased-pi-zero-2w-bullseye64.img.xz
EOF

xz -t pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz
```

## Flash

Raspberry Pi Imager or balenaEtcher both read `.img.xz` directly — do not
decompress first. Choose "Use custom image".

Do **not** apply Imager's OS customisation (hostname, Wi-Fi, SSH, locale). It
rewrites `cmdline.txt`, `config.txt` and first-boot state that this image
already configures, and will break USB gadget networking.

Command line alternative, on Linux/macOS:

```bash
xzcat pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz | sudo dd of=/dev/sdX bs=4M status=progress conv=fsync
```

`/dev/sdX` is the whole disk, not a partition (`/dev/sdb`, not `/dev/sdb1`).
Confirm it with `lsblk` first — the wrong target destroys the wrong drive.

Minimum card size is 8 GB; the root filesystem is shipped shrunk and resizes on
first boot.

## First boot

Use the **data** USB port (the inner one, marked `USB`), not `PWR`. The gadget
needs a data-capable cable — a charge-only cable enumerates nothing.

Powering from a PSU *and* a data cable at once has caused VBUS contention on
this hardware. Use the data port alone for the first boot.

The unit comes up as a USB Ethernet gadget via `g_ether` (`modules-load=dwc2,g_ether`
in `cmdline.txt`). On the host it appears as an RNDIS/CDC-ECM adapter:

- **Windows** binds RNDIS with the inbox driver
- **Linux/macOS** use CDC-ECM natively

Then:

```bash
ssh pi@10.0.0.2      # or the address your host's usb0 subnet assigns
```

Web UI is on port 8080.

First boot is slower than later ones — the filesystem resizes and first-boot
provisioning runs.

## If it does not come up

`cmdline.txt` is on the FAT boot partition, so it is readable and editable from
any card reader. That is deliberate: it is the one file you can fix when USB
networking is what is broken. Check it still reads:

```
modules-load=dwc2,g_ether
```

and that `config.txt` has `dtoverlay=dwc2` in its unconditional section.

`healthbeat.txt` is written to the same FAT boot partition and is the only
diagnostic that survives a power-off. Read it from the card reader.

## Safe shutdown

Do not just pull power — the log and data mounts are zram-backed and are
flushed to the SD card by `safe-shutdown.service`. Trigger it with any of:

- the physical button long-press
- `POST /api/shutdown` on the web UI
- `sudo systemctl poweroff` over SSH

## What was verified, and what was not

Verified at build time:

- `cargo check`, `clippy -D warnings`, and `cargo test --workspace` (434 passed,
  0 failed) all green
- both images cross-compile with the real shipping feature set
  (`--features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio`)
- `file` confirms the correct architecture binary in each image
  (ELF 32-bit ARM EABI5 / ELF 64-bit ARM aarch64)
- `e2fsck` passed clean on both root filesystems before compression
- the overlay permission gate passed on both: nothing the overlay installs is
  group- or other-writable, and root-executed scripts are `0755 root:root`
- `xz -t` integrity verified on both archives

**Not verified: neither image has been booted on real hardware.** Everything
above is build-time and static verification. Treat first boot as the real test.

## Rebuilding

```bash
make image-rebase      # 32-bit
make image-rebase-64   # 64-bit
```

Both depend on `make artifacts-rebase`, which cross-compiles armv6, armv7 and
aarch64 in Docker and stages them under `tools/rebase-jayofelony/artifacts/`.
The image build itself needs a privileged container for loop-mount and chroot.

Before flashing anything you built yourself, run the pre-flash gate:

```bash
tools/verify/verify-builds.sh      # or verify-builds.ps1 on Windows
```

It compiles every shipping leg in Docker and exits non-zero if any fails. It
exists because a host `cargo check` on Windows never compiles the `linux-gpio`
branch, which is how a build break once survived undetected.
