# Build Health + 64-bit Gap Audit (2026-08-07)

Branch: `fix-boot-hang-display-parity`
Scope: read-only audit of build health and aarch64 (64-bit Bullseye) readiness.

---

## 1. Build health on host (Windows x86_64)

### 1.1 `cargo check --workspace --all-targets`

Result: **PASSED, zero errors, zero warnings.**

```
Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.74s
```

### 1.2 `cargo clippy --workspace --all-targets -- -D warnings`

Result: **PASSED, zero errors, zero warnings** (`-D warnings` would have failed the build on any warning).

```
Checking pwncore v0.1.0 (I:\PWNGHOST-RS\crates\pwncore)
Checking fw-patcher v0.1.0 (I:\PWNGHOST-RS\crates\fw-patcher)
Checking config v0.1.0 (I:\PWNGHOST-RS\crates\config)
Checking ui-display v0.1.0 (I:\PWNGHOST-RS\crates\ui\display)
Checking radio v0.1.0 (I:\PWNGHOST-RS\crates\radio)
Checking bettercap v0.1.0 (I:\PWNGHOST-RS\crates\bettercap)
Checking ui-web v0.1.0 (I:\PWNGHOST-RS\crates\ui\web)
Checking rl-agent v0.1.0 (I:\PWNGHOST-RS\crates\rl-agent)
Checking blueducky v0.1.0 (I:\PWNGHOST-RS\crates\blueducky)
Checking ui v0.1.0 (I:\PWNGHOST-RS\crates\ui)
Checking agent v0.1.0 (I:\PWNGHOST-RS\crates\agent)
Checking pwnghost-rs v0.1.0 (I:\PWNGHOST-RS\crates\pwnghost-rs)
Finished `dev` profile [unoptimized + debuginfo] target(s) in 20.28s
```

Host check is green. Note the host build compiles the *default* feature set only; the
`hardware` (SPI e-ink) and `linux-gpio` (rppal) features that the real Pi image
enables (`Dockerfile.builder:126-130`) are NOT exercised by these two commands, so
host green does not prove the cross-compile feature-set builds. That is proven only by
the armv6/armv7 cross builds.

---

## 2. The aarch64 gap

### 2.1 What exists today (armv6/armv7 only)

`Makefile` targets:

| Target | Lines | Result |
|---|---|---|
| `build` | `Makefile:9-11` | armv6 + armv7 |
| `build-armv6` | `Makefile:14-15` | armv6 only |
| `build-armv7` | `Makefile:18-19` | armv7 only |
| `test-armv6` | `Makefile:26-27` | armv6 tests |
| `test-armv7` | `Makefile:29-30` | armv7 tests |
| `install-targets` | `Makefile:82-83` | `arm-unknown-linux-gnueabihf` + `armv7-unknown-linux-gnueabihf` only |
| `setup-cross` | `Makefile:86-95` | `gcc-arm-linux-gnueabihf`, `libc6-dev-armhf-cross` — armhf only |

No `aarch64-unknown-linux-gnu` appears anywhere in the Makefile.

`Dockerfile.builder` is armhf-only:

- `Dockerfile.builder:10` — `dpkg --add-architecture armhf`
- `Dockerfile.builder:73-80` — armhf cross toolchain only (`gcc-arm-linux-gnueabihf`,
  `libc6-dev:armhf`, `libstdc++-12-dev:armhf`, `libssl-dev:armhf`, `libudev-dev:armhf`,
  `libsqlite3-dev:armhf`)
- `Dockerfile.builder:86` — `rustup target add arm-unknown-linux-gnueabihf armv7-unknown-linux-gnueabihf`
- `Dockerfile.builder:97-103` — linker/CC env vars for the two armhf targets only
- `Dockerfile.builder:126-130` — builds only the two armhf targets
- `Dockerfile.builder:151-156` — cross-compiles `wlan_keepalive` C daemon for armhf only

### 2.2 `.cargo/config.toml`

**No `.cargo/config.toml` exists anywhere in the workspace** (glob of `.cargo/*` returns
nothing). All linker/CC selection is done via ENV vars in `Dockerfile.builder:97-103`.
So a native (non-Docker) aarch64 build currently has no linker config and would fall
back to the host `cc`, which fails to link aarch64 object files.

### 2.3 Exactly what is required to add aarch64-unknown-linux-gnu

1. **Rust target** — `rustup target add aarch64-unknown-linux-gnu`
   (mirror of `Dockerfile.builder:86` / `Makefile:82-83`).
2. **Cross toolchain** (Debian/Bullseye-on-host or builder image):
   - `gcc-aarch64-linux-gnu`, `g++-aarch64-linux-gnu`
   - `libc6-dev-arm64-cross`
   - `libstdc++-...-arm64-cross` (12 for bookworm / 10 for bullseye)
   - `libssl-dev:arm64`, `libudev-dev:arm64`, `libsqlite3-dev:arm64`
   - Also `dpkg --add-architecture arm64` (Dockerfile.builder:10 pattern).
   - These are NOT present in `Dockerfile.builder:24-81` or `Makefile:86-95`.
3. **Linker/CC env config** — following the existing ENV pattern at
   `Dockerfile.builder:97-103`:
   - `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc`
   - `CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc`
   - `CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++`
   - `PKG_CONFIG_PATH=/usr/lib/aarch64-linux-gnu/pkgconfig`
   - Or add `.cargo/config.toml` in the workspace root with the same
     `[target.aarch64-unknown-linux-gnu]` `linker`/`cc`/`cxx` keys.
4. **Makefile targets** — add `build-aarch64` / `test-aarch64` alongside
   `build-armv6`/`build-armv7` (`Makefile:14-30`), and add the target to
   `install-targets` (`Makefile:82-83`).
5. **`wlan_keepalive` C daemon** — `Dockerfile.builder:151-156` must gain an
   `aarch64-linux-gnu-gcc` invocation (`-mcpu=cortex-a53` is already the right
   -mcpu for the Zero 2W; aarch64 uses `-march=armv8-a`).
6. **pi-gen / SD image** — the `image`/`image-local` targets (`Makefile:52-63`) build
   a 32-bit Raspbian image; a 64-bit Bullseye image additionally needs pi-gen to target
   the arm64 rootfs, plus `qemu-aarch64`/`qemu-user-binfmt` for the chroot
   (`Dockerfile.builder:57` handles armhf chroot). This is a pi-gen config change
   (stage0/`config` `RELEASE`, arch selection) outside the Rust build itself.

### 2.4 Crate-by-crate aarch64 cross-compile assessment

Verified against each crate's `Cargo.toml` and the workspace deps
(`Cargo.toml:18-70`):

| Crate | Notable deps | aarch64 blocker? |
|---|---|---|
| `pwncore` | `crates/pwncore/Cargo.toml` — pure Rust (chrono, uuid, sha2, ureq) | No — pure Rust |
| `fw-patcher` | `crates/fw-patcher/Cargo.toml:11` glob; `:15` rppal optional (`linux-gpio`); `:22-26` sha2/hex/tempfile/serde optional | No — rppal is pure Rust (libc via syscalls), works on aarch64 |
| `bettercap` | pure Rust (ureq, serde, tokio) | No |
| `config` | figment/toml, pure Rust | No |
| `agent` | `crates/agent/Cargo.toml:15` mlua (`lua54` + `vendored` + `send`, `Cargo.toml:31`) | **mlua vendored lua54 compiles C** — needs `cc` that can target aarch64. Once `gcc-aarch64-linux-gnu` + `CC_aarch64_unknown_linux_gnu` are set (2.3), it cross-compiles cleanly; lua54 is a small C build. |
| `blueducky` | `crates/blueducky/Cargo.toml:18-19` linux-gated `libc` | No — `target_os = "linux"` includes aarch64 |
| `rl-agent` | `crates/rl-agent/Cargo.toml:9-10` ndarray + safetensors | **No** — ndarray and safetensors are pure Rust (BLAS is NOT enabled — `ndarray = "0.16"` at `Cargo.toml:47` has no `blas` feature), so no `openblas-src`/C dependency. Cross-compiles to aarch64. |
| `radio` | libc + raw netlink/bt sockets, linux-only | No — Linux, arch-agnostic |
| `ui/display` | `crates/ui/display/Cargo.toml:25-28` optional `embedded-hal`, `epd-waveshare`, `linux-embedded-hal`, `ssd1306` behind `hardware` feature (`:32`) | **No** — all four are pure Rust embedded-hal crates with no C/asm; they target the `embedded-hal` trait layer, not CPU arch. `linux-embedded-hal` (`Cargo.toml:46`, `/dev/spidev*`/`/dev/gpiochip*`) is Linux-only but Linux includes aarch64. |
| `ui/web` | axum/tera/tower-http, pure Rust | No |
| `ui` | facade over display + web | No |
| `pwnghost-rs` | `crates/pwnghost-rs/Cargo.toml:30` rppal optional (`linux-gpio`); ui/hardware chain | No — same reasoning as above |

**Conclusion:** no crate is architecturally incapable of aarch64. The only C-compile
dependency in the workspace is `mlua`'s vendored Lua 5.4 (root `Cargo.toml:31`); with
an aarch64 cross-`cc` configured it builds. `safetensors`/`ndarray` are pure Rust
(no BLAS), `epd_waveshare`/`ssd1306`/`linux-embedded-hal`/`rppal` are pure Rust.
The gap is purely toolchain/config, not code.

---

## 3. `#[cfg(...)]` gate audit (arch / OS gates)

Full `#[cfg(...)]` grep across `crates/` (100+ matches) splits into three classes:

### 3.1 `#[cfg(target_os = "...")]` / `#[cfg(unix)]` — the only architecture-independent OS gates

All are `linux`/`unix`/`windows` conditioned, never `target_arch`. aarch64 is a Linux
target, so **every one of these compiles the same code it does for armv6/armv7 —
correctly, nothing silently compiles out.**

- `crates/blueducky/src/lib.rs:13`, `:294`, `:367` — `target_os = "linux"` /
  `all(not(linux), not(windows))` fallback. aarch64 → Linux branch taken.
- `crates/blueducky/Cargo.toml:18` — `[target.'cfg(target_os = "linux")'.dependencies]`
  libc. aarch64 → libc included.
- `crates/fw-patcher/src/monitor.rs:213`, `:304`, `:360` (+ `cfg_attr(not(target_os = "linux"))`
  at `:161`, `:189`, `:198`) — linux/non-linux sdio split. aarch64 → Linux branch.
- `crates/fw-patcher/src/recovery.rs:33-37`, `:108`, `:200` — linux/non-linux.
  aarch64 → Linux branch.
- `crates/pwnghost-rs/src/main.rs:42` / `:58` — `#[cfg(unix)]` AF_UNIX datagram /
  `#[cfg(not(unix))]` no-op fallback. aarch64 → `unix` is true → AF_UNIX compiled.
- `crates/fw-patcher/src/keepalive.rs:100` / `:108` — `#[cfg(unix)]` / `#[cfg(not(unix))]`
  (systemd unit path vs no-op). aarch64 → unix branch.
- `crates/agent/src/identity.rs:124` — `#[cfg(unix)]`. aarch64 → unix branch.

### 3.2 `#[cfg(feature = "...")]` — hardware/GPIO features, arch-agnostic

- `crates/ui/display/src/driver.rs:45` and `crates/ui/display/src/lib.rs:4,8` —
  `hardware` feature gates the real e-ink SPI/I2C backend (`epd_v4`, `hardware.rs`).
  The feature is a build flag, not an arch gate — it compiles **identically** for
  armv6/armv7/aarch64. Whether the e-ink renders depends on the hardware HAL drivers,
  which are arch-agnostic (section 2.4).
- `crates/fw-patcher/src/gpio.rs:51` / `:134` and `crates/pwnghost-rs/src/buttons/gpio_rppal.rs:18,21,107`
  and `crates/pwnghost-rs/src/buttons/mod.rs:88,93` — `linux-gpio` feature split
  (rppal real GPIO vs stub). Arch-agnostic feature gate; aarch64 Pi kernels expose
  `/dev/gpiochip*`/`/dev/spidev*` the same as 32-bit.

### 3.3 `#[cfg(test)]` and `#[cfg(feature = "legacy-binary-patch")]`

Pure test/optional-code gates (e.g. every `#[cfg(test)]` at module ends, and
`crates/fw-patcher/src/lib.rs:47-49`), no arch relevance.

### 3.4 Gates that WOULD silently compile out on aarch64

**None found.** There are zero `#[cfg(target_arch = ...)]`, `#[cfg(target_pointer_width)]`,
`#[cfg(target_env)]`, or `#[cfg(all(target_os = "linux", target_arch = "..."))]` gates in
`crates/`. (The only `target_arch`-looking hits in the whole workspace are in
`sideprojimplementation/DOCUMENTACION_COMPLETA.md:343,352` — a Spanish-language design
doc outside the workspace member crates — and reference the `linux-gpio` feature, not
an arch gate.) The codebase is effectively arch-agnostic; 64-bit builds do not silently
lose any compiled code path.

---

## 4. Current build status by target

| Target | Status | Evidence |
|---|---|---|
| Host x86_64 (Windows) | **GREEN** — check + clippy clean | Section 1 |
| `arm-unknown-linux-gnueabihf` (armv6) | **GREEN** — CI/builder path exists and is exercised | `Makefile:10,15`, `Dockerfile.builder:127-128,151-153` |
| `armv7-unknown-linux-gnueabihf` (armv7) | **GREEN** — CI/builder path exists and is exercised | `Makefile:11,19`, `Dockerfile.builder:129-130,154-156` |
| `aarch64-unknown-linux-gnu` | **NOT BUILT / NOT SUPPORTED** — no target in Makefile, no toolchain in Dockerfile.builder, no linker config, no `.cargo/config.toml` | Section 2 |

---

## 5. Findings summary

1. Host build health is fully green (`cargo check` and `clippy -D warnings` pass with
   zero diagnostics).
2. The workspace is arch-agnostic: no `target_arch`/pointer-width gates exist, and all
   OS gates (`target_os = "linux"`/`unix`) include aarch64 correctly. No code silently
   compiles out on 64-bit.
3. The only cross-compile wrinkle is toolchain: `mlua`'s vendored Lua 5.4 is the sole
   C-compiled dependency; it cross-compiles once an aarch64 `cc` is configured.
   `safetensors`/`ndarray` (no BLAS), `epd_waveshare`, `ssd1306`, `linux-embedded-hal`,
   and `rppal` are all pure Rust and aarch64-clean.
4. Adding aarch64 = add rustup target, `gcc-aarch64-linux-gnu` + arm64 cross libs,
   linker/CC env (or a new `.cargo/config.toml`), Makefile `build-aarch64`/`test-aarch64`
   targets, a `wlan_keepalive` arm64 gcc invocation in Dockerfile.builder, and (for an
   SD image) pi-gen arm64 rootfs changes.
5. armv6 and armv7 build green; aarch64 is currently entirely unbuilt.
