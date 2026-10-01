# PWNGHOST-RS Makefile

.PHONY: build build-armv6 build-armv7 build-aarch64 image image-local \
        image-rebase image-rebase-64 artifacts-rebase binfmt \
        test test-armv6 test-armv7 test-aarch64 clean

# Default target
all: build

# Cross-compile for both Pi Zero W (ARMv6) and Pi Zero 2W (ARMv7)
build:
	cargo build --release --target arm-unknown-linux-gnueabihf --workspace
	cargo build --release --target armv7-unknown-linux-gnueabihf --workspace

# Build for Pi Zero W only
build-armv6:
	cargo build --release --target arm-unknown-linux-gnueabihf --workspace

# Build for Pi Zero 2W only
build-armv7:
	cargo build --release --target armv7-unknown-linux-gnueabihf --workspace

# Build for Pi Zero 2W running a 64-bit OS (bullseye64 base image).
#
# NOT part of the default `build` target: the 32-bit armv6/armv7 images are
# the validated ones, and only the Pi Zero 2W (BCM2710A1, Cortex-A53) can run
# an aarch64 kernel at all -- the Pi Zero W's ARM1176JZF-S is ARMv6, 32-bit
# only. `make build` deliberately still means "the two shipping 32-bit
# targets"; ask for this one explicitly.
build-aarch64:
	cargo build --release --target aarch64-unknown-linux-gnu --workspace

# Run all tests
test:
	cargo test --workspace

# Run tests with cross-compilation
test-armv6:
	cargo test --target arm-unknown-linux-gnueabihf --workspace

test-armv7:
	cargo test --target armv7-unknown-linux-gnueabihf --workspace

test-aarch64:
	cargo test --target aarch64-unknown-linux-gnu --workspace

# Register qemu binfmt_misc handlers so the ARM chroot can execute.
#
# pi-gen builds an ARM rootfs on an x86 host, so every binary it runs inside
# the chroot needs qemu-user + binfmt_misc. `-p yes` sets the persistent (F)
# flag, which is what makes the registration survive into a *different mount
# namespace* -- and a fresh `docker run` is exactly that. This mirrors what
# .github/workflows/release.yml and rebase-jayofelony.yml already do; without
# it, build.sh dies at `arch-test` with "Module binfmt_misc not loaded in
# host". GitHub runners get this from docker/setup-qemu-action; locally you
# need this target.
binfmt:
	docker run --rm --privileged multiarch/qemu-user-static --reset -p yes

# Build SD card image (requires Docker and pi-gen)
#
# The container mounts binfmt_misc itself before build.sh: registering the
# handlers on the host (see the `binfmt` target) puts them in the kernel, but
# `arch-test` still has to be able to *read* /proc/sys/fs/binfmt_misc from
# inside the container to detect them. Verified on Docker Desktop/WSL2, where
# neither the registration nor the mount is present by default.
image: binfmt
	docker build -t pwnghost-rs-builder -f Dockerfile.builder .
	mkdir -p build
	docker run --rm --privileged \
		-v $(PWD)/pi-gen:/pi-gen \
		-v $(PWD)/build:/build \
		pwnghost-rs-builder \
		/bin/bash -c "mount -t binfmt_misc binfmt_misc /proc/sys/fs/binfmt_misc 2>/dev/null || true; cd /pi-gen && ./build.sh"

# Build image locally (requires pi-gen dependencies)
image-local:
	cd pi-gen && ./build.sh

# ---------------------------------------------------------------------------
# 64-bit (aarch64 / bullseye64) SD card image
# ---------------------------------------------------------------------------
#
# The 64-bit image goes through the rebase pipeline, NOT pi-gen. pi-gen's own
# build.sh hardcodes `export ARCH=armhf` (pi-gen/build.sh:180) *after* it
# sources pi-gen/config, so pi-gen/config cannot select an arm64 rootfs at
# all -- a 64-bit pi-gen image would need a patched vendored pi-gen, which is
# a much larger change than reusing the rebase path that already works.
# tools/rebase-jayofelony/build.sh already understands BASE_VERSION=bullseye64
# end to end (aarch64 rust target, qemu-aarch64 binfmt handler, the
# Pi-Zero-2W-only guard, and the arm64 base image + checksum), and
# tools/rebase-jayofelony/Dockerfile.crosscompile already cross-compiles the
# aarch64 artifacts. These two targets just make that path reachable from
# `make` instead of only from the README's copy-paste blocks.
#
# Two-step, because the surgery container needs the artifacts on disk first:
#   make artifacts-rebase     # cross-compile all three targets, extract them
#   make image-rebase-64      # loop-mount + chroot the bullseye64 base image
#
# Run these ONE AT A TIME, never concurrently -- each is sized to fit inside
# Docker Desktop's WSL2 VM on its own (see tools/rebase-jayofelony/README.md's
# resource-limits section; a real local run froze the host machine).

# Cross-compile armv6 + armv7 + aarch64 against bullseye's older glibc and
# stage them under tools/rebase-jayofelony/artifacts/<triple>/.
# --memory/--cpus are deliberately absent: the default buildx builder rejects
# them as `docker build` flags. Peak RSS is capped by CARGO_BUILD_JOBS=2
# inside the Dockerfile instead.
artifacts-rebase:
	docker build -t pwnghost-crosscompile-bullseye -f tools/rebase-jayofelony/Dockerfile.crosscompile .
	docker create --name pwnghost-artifact-extract pwnghost-crosscompile-bullseye
	docker cp pwnghost-artifact-extract:/workspace/artifacts ./tools/rebase-jayofelony/artifacts
	docker rm pwnghost-artifact-extract

# 32-bit rebase image (Pi Zero 2W, bullseye v2.8.9) -- the validated default.
image-rebase: artifacts-rebase
	docker build -t pwnghost-rebase-jayofelony tools/rebase-jayofelony
	docker run --rm --privileged \
		--memory=6g --memory-swap=6g --cpus=4 \
		-e BOARD=pi-zero-2w -e BASE_VERSION=2.8.9 \
		-v "$(PWD)/tools/rebase-jayofelony:/work" \
		pwnghost-rebase-jayofelony bash build.sh

# 64-bit rebase image (Pi Zero 2W only, bullseye64 / v2.6.4-arm64).
# --memory=8g, not 6g: the larger decompressed arm64 image hits page-cache
# pressure at 6g that intermittently corrupts the bind-mount read into xz
# even when the base .img.xz is intact (see README.md).
image-rebase-64: artifacts-rebase
	docker build -t pwnghost-rebase-jayofelony tools/rebase-jayofelony
	docker run --rm --privileged \
		--memory=8g --memory-swap=8g --cpus=4 \
		-e BOARD=pi-zero-2w -e BASE_VERSION=bullseye64 \
		-v "$(PWD)/tools/rebase-jayofelony:/work" \
		pwnghost-rebase-jayofelony bash build.sh

# Check formatting
fmt:
	cargo fmt --all --check

# Run clippy
clippy:
	cargo clippy --workspace -- -D warnings

# Full CI pipeline
ci: fmt clippy test build

# Clean build artifacts
clean:
	cargo clean
	rm -rf build/

# Install cross-compilation targets
install-targets:
	rustup target add arm-unknown-linux-gnueabihf armv7-unknown-linux-gnueabihf aarch64-unknown-linux-gnu

# Setup cross-compilation environment
#
# The armhf half is unchanged. The arm64 half is what makes `build-aarch64`
# work on a Debian/Ubuntu host: gcc-aarch64-linux-gnu provides the linker
# .cargo/config.toml points `[target.aarch64-unknown-linux-gnu]` at, and
# g++-aarch64-linux-gnu + libc6-dev-arm64-cross give the `cc` crate what it
# needs to build mlua's vendored Lua 5.4 -- the workspace's only
# C-compiled dependency (docs/audit/2026-08-07-build-dual-arch.md).
#
# The `:armhf` runtime -dev packages below need `dpkg --add-architecture
# armhf` first (see Dockerfile.builder); add `arm64` the same way if you
# also want the `:arm64` variants. They are not listed here because nothing
# in the workspace currently links against system OpenSSL/udev/sqlite for
# the aarch64 target -- the *-cross packages cover the C toolchain, which is
# all mlua needs.
setup-cross:
	apt-get update && apt-get install -y \
		gcc-arm-linux-gnueabihf \
		g++-arm-linux-gnueabihf \
		libc6-dev-armhf-cross \
		libstdc++-12-dev-armhf-cross \
		gcc-aarch64-linux-gnu \
		g++-aarch64-linux-gnu \
		libc6-dev-arm64-cross \
		pkg-config \
		libssl-dev:armhf \
		libudev-dev:armhf \
		libsqlite3-dev:armhf

# Generate Cargo.lock
lock:
	cargo generate-lockfile

# Update dependencies
update:
	cargo update

# Build documentation
doc:
	cargo doc --workspace --no-deps

# Check for security vulnerabilities
audit:
	cargo audit

# Show outdated dependencies
outdated:
	cargo outdated

# Generate SBOM
sbom:
	cargo sbom

# Default help
help:
	@echo "PWNGHOST-RS Makefile targets:"
	@echo "  build        - Cross-compile for ARMv6 and ARMv7"
	@echo "  build-armv6  - Cross-compile for Pi Zero W (ARMv6)"
	@echo "  build-armv7  - Cross-compile for Pi Zero 2W (ARMv7)"
	@echo "  build-aarch64 - Cross-compile for Pi Zero 2W 64-bit (aarch64)"
	@echo "  test         - Run all tests"
	@echo "  test-aarch64 - Run tests against the aarch64 target"
	@echo "  binfmt       - Register qemu binfmt handlers (needed once per Docker restart)"
	@echo "  image        - Build SD card image (requires Docker; runs binfmt first)"
	@echo "  image-local  - Build SD card image locally"
	@echo "  artifacts-rebase - Cross-compile armv6+armv7+aarch64 for the rebase pipeline"
	@echo "  image-rebase - Build the 32-bit rebased image (Pi Zero 2W, bullseye 2.8.9)"
	@echo "  image-rebase-64 - Build the 64-bit rebased image (Pi Zero 2W, bullseye64)"
	@echo "  fmt          - Check formatting"
	@echo "  clippy       - Run clippy lints"
	@echo "  ci           - Full CI pipeline"
	@echo "  clean        - Clean build artifacts"
	@echo "  install-targets - Install Rust cross-compilation targets"
	@echo "  setup-cross  - Setup cross-compilation environment (Debian/Ubuntu)"