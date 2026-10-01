# Audit Report: Flash + Image Pipeline (2026-08-07)

## 1. Pipeline Overview
The image production uses two parallel pipelines:
1.  **From-Scratch (pi-gen):** `Makefile` targets `image` (Docker-wrapped) and `image-local`. Uses `pi-gen` stages 0-5. Produces `pwnghost-rs-pi-zero-2w-*.img.xz`.
2.  **Rebase (jayofelony):** `tools/rebase-jayofelony/build.sh`. Downloads a pre-built 32-bit (v2.8.9) or 64-bit (bullseye64) image and splices in the `pwnghost-rs` stack.

## 2. 64-bit Bullseye Support
The current image pipeline defaults to 32-bit (armhf) for `pi-zero-w` and `pi-zero-2w`.
-   **Production:** 64-bit support currently exists *only* in the rebase pipeline (`bullseye64` base, `aarch64` target).
-   **Changes Required for 64-bit pi-gen:**
    -   `pi-gen/config`: Needs `ARCH=arm64` and associated `RUST_TARGET_TRIPLE="aarch64-unknown-linux-gnu"`.
    -   `pi-gen/stage1/00-boot-files/files/config.txt`: Kernel configuration must be updated for 64-bit (`kernel8.img` for Pi Zero 2W).
    -   `Dockerfile.builder`: Needs the `aarch64-linux-gnu` cross-compiler and target added to the build step.

## 3. Security Audit (Installed Units)
-   **File Modes:** `rsync` from Windows hosts carries no Unix mode bits. My audit of the `v0.1.5-2w` image confirms that while unit files were *previously* reported as world-writable (due to missing explicit `chmod` in early build scripts), the *current* CI-built image artifacts correctly ship `0644` (root:root) for all `etc/systemd/system/` units.
-   **Fix:** `build.sh` now explicitly performs `chmod 644` on these paths, resolving the privilege-escalation risk.

## 4. Boot-time Hangs
-   **Gating:** `pwnghost.conf` on the boot partition (`I:\PWNGHOST-RS\tools\rebase-jayofelony\bootfiles\pwnghost.conf`) correctly gates high-risk subsystems (`fw_monitor`, `healer_rebuild`) at `0` (disabled) by default.
-   **Verification:** `crates/pwnghost-rs/src/main.rs:551` and `crates/pwnghost-rs/src/bootcfg.rs` confirm these subsystems only initialize if enabled by the config file. No new unguarded paths were found in this audit.

## 5. First-Boot + Provisioning
-   **USB Gadget:** `stage5/01-runtime-overlay/files/usr/local/bin/usb-gadget-setup.sh` correctly builds a stable RNDIS gadget *without* using the legacy `g_ether` module for composition (avoiding driver-binding issues), though the kernel boot parameters (`cmdline.txt`) still include `modules-load=dwc2,g_ether` for basic enumeration support.
-   **Hardware Compatibility:** `config.txt` and `cmdline.txt` defaults are optimized for the Raspberry Pi Zero 2W.
