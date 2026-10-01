# Build Verification Harness

Catches the class of failure where the **Windows host build is green but the
shipping Raspberry Pi build is broken**.

Real example (why this exists): `crates/pwnghost-rs/src/buttons/gpio_rppal.rs`
imported a `GestureMachine` that had been deleted. `cargo check` on Windows
never compiles that file because it is gated behind the `linux-gpio` feature,
so a build break survived for weeks -- and only the pi-gen image build (a ~50
minute run) would have caught it.

This harness runs **every shipping build leg inside Docker** using the exact
image (`pwnghost-rs-builder:latest`) and the exact feature flags
(`Dockerfile.builder:126-130`) that produce the flashed binaries, so a broken
shipping feature-set surfaces in minutes, not after a full image bake.

## What it runs

| Leg        | Target                          | Features                               |
|------------|---------------------------------|----------------------------------------|
| `armv6`    | `arm-unknown-linux-gnueabihf`   | `pwnghost-rs/hardware, pwnghost-rs/linux-gpio` |
| `armv7`    | `armv7-unknown-linux-gnueabihf` | `pwnghost-rs/hardware, pwnghost-rs/linux-gpio` |
| `aarch64`  | `aarch64-unknown-linux-gnu`     | `pwnghost-rs/hardware, pwnghost-rs/linux-gpio` (**SKIPPED** until the image has the target + cross-gcc) |
| `host-check` | container host (x86_64)       | `default` (`cargo check --workspace`)   |
| `cargo-test` | container host (x86_64)       | `default` (`cargo test --workspace`)    |

The armv6/armv7 commands are byte-for-byte the ones in `Dockerfile.builder`
lines 126-130. The aarch64 leg is *detected at runtime*: it runs only when
`rustup target list --installed` contains `aarch64-unknown-linux-gnu` **and**
`aarch64-linux-gnu-gcc` is on the image PATH; otherwise it prints a clear
`SKIPPED` row. If a parallel agent adds aarch64 to `Dockerfile.builder` and the
image is rebuilt, the leg starts running automatically -- no harness edit needed.

## Requirements

- **Docker** (Docker Desktop on Windows; engine >= 20.10).
- The builder image must exist:
  `docker image inspect pwnghost-rs-builder:latest`
  If it does not, build it once with:
  `docker build -t pwnghost-rs-builder -f Dockerfile.builder .`
- The repo drive must be shared with Docker Desktop (Windows: Docker Desktop ->
  Settings -> Resources -> File Sharing). The harness mounts the checkout
  **read-only**, so the host tree is never written to.

## Run it before flashing

Windows (PowerShell):

```powershell
cd I:\PWNGHOST-RS
powershell -ExecutionPolicy Bypass -File tools\verify\verify-builds.ps1
```

Linux / WSL / CI:

```bash
cd /path/to/PWNGHOST-RS
tools/verify/verify-builds.sh
```

Both entrypoints converge on the same in-container runner
(`verify-builds.sh --in-container`), so the leg definitions never diverge.

**Exit status** (both entrypoints propagate the container's exit code):

- `0` -- every leg passed (a `SKIPPED` aarch64 is not a failure)
- `1` -- at least one leg failed. **Do not flash this tree.** The failing
  leg's compiler errors are printed, not swallowed.
- `2` -- harness/usage error (missing docker, missing image, bad option)

On a failure the harness prints the compiler errors (grep of the log) plus the
last log lines, and the table row shows `FAIL`. For a permanent log, capture
stdout, e.g. `... | Tee-Object verify.log` or `> verify.log`.

## Caching and isolation

- The checkout is mounted **read-only** at `/workspace`.
- Cargo artifacts go to `CARGO_TARGET_DIR=/target`, which is the named Docker
  volume `pwnghost-verify-target`. Subsequent runs rebuild only what changed,
  and nothing lands in your working tree. Delete/reset it with
  `docker volume rm pwnghost-verify-target`.
- The image already bakes `CARGO_BUILD_JOBS=2` (OOM protection), the Rust
  toolchain + cross targets, and the armhf cross-linker env
  (`Dockerfile.builder:89-111`); the harness inherits all of it.
- The build runs as root in the container; no `--privileged` is needed because
  this is pure cross-compilation (no qemu execution).

## Options

| Option (both entrypoints)  | PowerShell equivalent     | Meaning                                        |
|----------------------------|---------------------------|------------------------------------------------|
| `--skip-cross`             | `-SkipCross`              | skip armv6/armv7/aarch64 (fast host-only smoke) |
| `--skip-test`              | `-SkipTest`               | skip the `cargo test --workspace` leg           |
| `--only host-check,armv7`  | `-Only "host-check,armv7"`| run only the named legs                        |
| `--image <name>`           | `-Image <name>`           | override builder image                          |
| `--volume <name>`          | `-TargetVolume <name>`    | override the cargo target volume                |

## CI wiring

Run `tools/verify/verify-builds.sh` as a job step on an Ubuntu runner. Because
the image is large, push/pull it from a registry and reference it with
`--image your-registry/pwnghost-rs-builder:latest`. The script exits non-zero
on any failed leg, which fails the job.
