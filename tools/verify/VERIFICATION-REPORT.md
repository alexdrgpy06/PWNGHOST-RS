# Build Verification Harness — Verification Report

Date: 2026-07-08  ·  Branch: `fix-boot-hang-display-parity`

## Deliverables (new files, under `tools/verify/`)

| File | Purpose |
|------|---------|
| `verify-builds.sh`  | Canonical harness. Host mode drives Docker on Linux/WSL; `--in-container` mode runs the legs. Single source of truth for leg definitions. Shellcheck-clean, `bash -n` clean. |
| `verify-builds.ps1` | Windows entrypoint; same Docker invocation, forwards options. Parser-validated and executed end-to-end. |
| `README.md`         | How to run before flashing, exit-status contract, options, CI wiring. |

## What the harness runs (inside `pwnghost-rs-builder:latest`)

| Leg | Target | Features |
|-----|--------|----------|
| armv6 | `arm-unknown-linux-gnueabihf` | `pwnghost-rs/hardware, pwnghost-rs/linux-gpio` (exactly Dockerfile.builder:126-130) |
| armv7 | `armv7-unknown-linux-gnueabihf` | `pwnghost-rs/hardware, pwnghost-rs/linux-gpio` (exactly Dockerfile.builder:126-130) |
| aarch64 | `aarch64-unknown-linux-gnu` | same features — **runtime-detected**; runs only if the image has the target AND `aarch64-linux-gnu-gcc`, else reported SKIPPED |
| host-check | container host (x86_64) | default (`cargo check --workspace`) |
| cargo-test | container host (x86_64) | default (`cargo test --workspace`) |

- Checkout mounted **read-only** at `/workspace`; `CARGO_TARGET_DIR=/target`
  (named volume `pwnghost-verify-target`) → nothing written into the tree,
  incremental rebuilds.
- Exit code 0 = all passed (skips don't fail), 1 = a leg failed (gate),
  2 = harness/usage error. Compiler errors printed on failure, not swallowed.

## Real run output (full harness, both entrypoints verified)

Run 1 — Windows entrypoint (`verify-builds.ps1`, all legs):

```
[verify] host:  I:\PWNGHOST-RS
[verify] image: pwnghost-rs-builder:latest
[verify] mount: I:/PWNGHOST-RS -> /workspace (READ-ONLY)
[verify] cargo target dir: /target (named volume 'pwnghost-verify-target')
[verify] launching container...
[verify] container: x86_64, rustc rustc 1.97.1 (8bab26f4f 2026-07-14)
[verify] CARGO_BUILD_JOBS=2 (image bakes 2 to avoid OOM)
[verify] CARGO_TARGET_DIR=/target
[verify] note: aarch64-unknown-linux-gnu not installed in 'pwnghost-rs-builder:latest' -> SKIPPED

================================================================================
  LEG [host-check]  target=(host)  features=default
================================================================================
  $  cargo check --workspace
  RESULT: PASS

================================================================================
  LEG [cargo-test]  target=(host)  features=default
================================================================================
  $  cargo test --workspace
  RESULT: FAIL (exit 101)
  ---------------------- compiler errors (first 40) ----------------------
  error: test failed, to rerun pass `-p fw-patcher --lib`
  ---------------------- last 25 log lines ------------------------------
  test recovery::tests::test_rebuild_stub_runs_without_error_off_device ... FAILED
  thread 'recovery::tests::test_rebuild_stub_runs_without_error_off_device' (6962)
      panicked at crates/fw-patcher/src/recovery.rs:226:9:
  assertion failed: result.is_ok()
  test result: FAILED. 15 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out

================================================================================
  LEG [armv6]  target=arm-unknown-linux-gnueabihf  features=pwnghost-rs/hardware, pwnghost-rs/linux-gpio
================================================================================
  $  cargo build --release --workspace --target arm-unknown-linux-gnueabihf --features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio
  RESULT: PASS

================================================================================
  LEG [armv7]  target=armv7-unknown-linux-gnueabihf  features=pwnghost-rs/hardware, pwnghost-rs/linux-gpio
================================================================================
  $  cargo build --release --workspace --target armv7-unknown-linux-gnueabihf --features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio
  RESULT: PASS
```

```
================================================================================
  PWNGHOST-RS BUILD VERIFICATION SUMMARY  (image: pwnghost-rs-builder:latest)
================================================================================
  LEG          TARGET                       FEATURES                             RESULT
  ------------------------------------------------------------------------------
  host-check   (host)                       default                              PASS
  cargo-test   (host)                       default                              FAIL
  armv6        arm-unknown-linux-gnueabihf  pwnghost-rs/hardware, pwnghost-rs/linux-gpio PASS
  armv7        armv7-unknown-linux-gnueabihf pwnghost-rs/hardware, pwnghost-rs/linux-gpio PASS
  aarch64      aarch64-unknown-linux-gnu    pwnghost-rs/hardware, pwnghost-rs/linux-gpio SKIPPED
  ------------------------------------------------------------------------------
  RESULT: 1 OF 5 LEGS FAILED  (skipped: 1)  -- DO NOT FLASH THIS TREE
================================================================================
[verify] container exit code: 1
```

Binary sanity (cross legs really linked):

```
/target/arm-unknown-linux-gnueabihf/release/pwnghost-rs:   ELF 32-bit LSB pie executable, ARM, EABI5 version 1 (SYSV), dynamically linked, interpreter /lib/ld-linux-armhf.so.3, stripped
/target/armv7-unknown-linux-gnueabihf/release/pwnghost-rs: ELF 32-bit LSB pie executable, ARM, EABI5 version 1 (SYSV), dynamically linked, interpreter /lib/ld-linux-armhf.so.3, stripped
```

Run 2 — bash runner invoked standalone in-container (`--only host-check`, cached):
exit 0, table printed, host-check PASS, aarch64 SKIPPED. Shellcheck clean.
Run 3 — smoke (`-Only host-check` via .ps1): PASS, exit 0.

## Findings

1. **The shipping legs are GREEN**: armv6 and armv7 release builds with the exact
   `Dockerfile.builder:126-130` feature set (`pwnghost-rs/hardware`,
   `pwnghost-rs/linux-gpio`) compile and link real ARM ELF binaries. The
   original `GestureMachine` class of break is no longer present in this tree
   and would now be caught by this gate.
2. **`cargo test --workspace` FAILS on Linux** (exit 101) — a real, pre-existing
   repo bug the Windows-only dev workflow has been hiding:
   `crates/fw-patcher/src/recovery.rs:226` —
   `recovery::tests::test_rebuild_stub_runs_without_error_off_device` has no
   `#[cfg]` OS gate, so on Linux it runs the *real* `rebuild_monitor_interface()`
   (`modprobe`/`iw`/`ip` + `/sys/class/net` check) which cannot succeed without
   actual WiFi hardware; on Windows only the `#[cfg(not(target_os = "linux"))]`
   stub compiles, so the test passes there. It would also fail on the GitHub
   Actions `cargo test --workspace` step. **The gate is correctly RED.**
3. **aarch64 is SKIPPED** as designed: the image has no
   `aarch64-unknown-linux-gnu` target and no `aarch64-linux-gnu-gcc` yet. The
   harness detects this at runtime and will start running the leg automatically
   once a parallel agent's Dockerfile.builder change is baked into a rebuilt
   image — no harness edit required.

## What's left

- The failing test lives in `crates/fw-patcher/src/recovery.rs` (owned by
  another agent; deliberately NOT modified here). Fix options for that owner:
  gate the test `#[cfg(not(target_os = "linux"))]` (it tests the stub), or make
  it assert against a mock/injected interface-recovery trait. Either way it
  must pass inside this harness for the pre-flash gate to go green.
- Run `tools/verify/verify-builds.sh` (or `.ps1`) as the pre-flash gate and in
  CI; once the aarch64 image lands, the leg will be exercised automatically.
