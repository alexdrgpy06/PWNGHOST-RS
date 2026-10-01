#!/usr/bin/env bash
# verify-builds.sh -- PWNGHOST-RS build-verification harness (Linux/WSL entrypoint)
#
# Runs EVERY shipping build leg for the Raspberry Pi images inside the
# pwnghost-rs-builder:latest container and prints a pass/fail/skip table.
#
# This is the single source of truth for the leg definitions. It has two modes:
#
#   1. Host mode (default, run from the repo checkout):
#        tools/verify/verify-builds.sh [options]
#      Validates Docker + the builder image, mounts this checkout READ-ONLY
#      into the container at /workspace, and re-executes itself in
#      --in-container mode.  CARGO_TARGET_DIR points at the named volume
#      'pwnghost-verify-target' so artifacts are cached between runs and
#      nothing is ever written into your checkout.
#
#   2. In-container mode (--in-container, invoked by the wrappers above):
#      Runs the actual legs against the mounted /workspace.
#
# The Windows entrypoint (tools/verify/verify-builds.ps1) drives Docker and
# lands in --in-container mode too, so the leg definitions never diverge.
#
# Options (accepted in both modes, forwarded to the container by host mode):
#   --skip-cross   skip armv6 / armv7 / aarch64 cross builds (fast smoke)
#   --skip-test    skip the `cargo test --workspace` leg
#   --only <csv>   run only the named legs (host-check,armv6,armv7,aarch64,cargo-test)
#   --image <name> override the builder image (default pwnghost-rs-builder:latest)
#   --volume <name> override the cargo target volume (default pwnghost-verify-target)
#
# Exit status: 0 if every leg passed (skips are not failures), 1 if any leg
# failed, 2 on harness/usage errors.  Safe to use as a pre-flash gate and in CI.
set -u

# ---------------------------------------------------------------------------
# Option parsing (shared by both modes)
# ---------------------------------------------------------------------------
IMAGE="pwnghost-rs-builder:latest"
TARGET_VOLUME="pwnghost-verify-target"
SKIP_CROSS=0
SKIP_TEST=0
ONLY=""
IN_CONTAINER=0

while (( $# > 0 )); do
    case "$1" in
        --in-container) IN_CONTAINER=1 ;;
        --skip-cross)   SKIP_CROSS=1 ;;
        --skip-test)    SKIP_TEST=1 ;;
        --only)         shift; ONLY="${1:-}" ;;
        --image)        shift; IMAGE="${1:-$IMAGE}" ;;
        --volume)       shift; TARGET_VOLUME="${1:-$TARGET_VOLUME}" ;;
        -h|--help)
            sed -n '2,40p' "$0"
            exit 0
            ;;
        *)
            echo "verify-builds.sh: unknown option '$1'" >&2
            sed -n '2,40p' "$0" >&2
            exit 2
            ;;
    esac
    shift
done

# ---------------------------------------------------------------------------
# HOST MODE: wrap everything in one docker run against the builder image.
# ---------------------------------------------------------------------------
if (( IN_CONTAINER == 0 )); then
    REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
    SELF_REL="tools/verify/verify-builds.sh"

    command -v docker >/dev/null 2>&1 || {
        echo "verify-builds.sh: ERROR: 'docker' not found on PATH" >&2
        exit 2
    }

    if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
        echo "verify-builds.sh: ERROR: builder image '$IMAGE' not found." >&2
        echo "Build it with:  docker build -t $IMAGE -f Dockerfile.builder ." >&2
        exit 2
    fi

    echo "[verify] host:  $REPO_ROOT"
    echo "[verify] image: $IMAGE"
    echo "[verify] mount: $REPO_ROOT -> /workspace (READ-ONLY)"
    echo "[verify] cargo target dir: /target (named volume '$TARGET_VOLUME')"
    echo "[verify] launching container..."

    # Build the option forwarding list.
    EXTRA_ARGS=()
    (( SKIP_CROSS )) && EXTRA_ARGS+=(--skip-cross)
    (( SKIP_TEST ))  && EXTRA_ARGS+=(--skip-test)
    [[ -n "$ONLY" ]] && EXTRA_ARGS+=(--only "$ONLY")

    # -v <repo>:/workspace:ro      -- current checkout, never written to
    # -v <volume>:/target          -- cargo artifacts cached across runs
    # -e CARGO_TARGET_DIR=/target  -- keep all build output out of the checkout
    # The image already bakes CARGO_BUILD_JOBS=2, CARGO_HOME, PATH and the
    # cross-linker env (Dockerfile.builder:89-111), so we inherit those.
    exec docker run --rm \
        -v "$REPO_ROOT:/workspace:ro" \
        -v "$TARGET_VOLUME:/target" \
        -e CARGO_TARGET_DIR=/target \
        "$IMAGE" \
        /bin/bash "/workspace/$SELF_REL" --in-container "${EXTRA_ARGS[@]}"
fi


# ===========================================================================
# IN-CONTAINER MODE: the real work.  /workspace is the mounted checkout.
# ===========================================================================
cd /workspace || { echo "ERROR: /workspace not mounted" >&2; exit 2; }

# The builder image bakes the right PATH/CARGO_HOME (Dockerfile.builder:89-90),
# but source them anyway so this also works if someone runs it ad hoc.
if [ -f "$HOME/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi

echo "[verify] container: $(uname -m), rustc $(rustc --version 2>/dev/null || echo 'unknown')"
echo "[verify] CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-unset} (image bakes 2 to avoid OOM)"
echo "[verify] CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-unset}"

# ---------------------------------------------------------------------------
# aarch64 detection: a parallel agent is adding aarch64-unknown-linux-gnu to
# Dockerfile.builder right now.  If/when the image is rebuilt with that target
# AND an aarch64 cross-gcc, this leg runs; until then it is reported SKIPPED.
# ---------------------------------------------------------------------------
AARCH64_READY=0
if rustup target list --installed 2>/dev/null | grep -qx 'aarch64-unknown-linux-gnu'; then
    if command -v aarch64-linux-gnu-gcc >/dev/null 2>&1; then
        AARCH64_READY=1
    else
        echo "[verify] note: aarch64 target is installed but aarch64-linux-gnu-gcc is missing -> SKIPPED"
    fi
else
    echo "[verify] note: aarch64-unknown-linux-gnu not installed in '$IMAGE' -> SKIPPED"
fi

# ---------------------------------------------------------------------------
# Leg definitions -- the armv6/armv7 commands mirror Dockerfile.builder:126-130
# exactly (release build, --workspace, both hardware features).
# ---------------------------------------------------------------------------
declare -a LEG_NAME=() LEG_TARGET=() LEG_FEAT=() LEG_CMD=()

add_leg() { # name target features command...
    LEG_NAME+=("$1"); LEG_TARGET+=("$2"); LEG_FEAT+=("$3")
    local cmd=""
    shift 3
    for piece in "$@"; do cmd="$cmd $(printf '%q' "$piece")"; done
    LEG_CMD+=("$cmd")
}

CROSS_FEATS="pwnghost-rs/hardware, pwnghost-rs/linux-gpio"
CROSS_BUILD=(cargo build --release --workspace)

add_leg host-check  "(host)"   "default"                  cargo check --workspace
if (( SKIP_TEST == 0 )); then
    add_leg cargo-test "(host)" "default"                cargo test --workspace
fi
if (( SKIP_CROSS == 0 )); then
    add_leg armv6   "arm-unknown-linux-gnueabihf"   "$CROSS_FEATS" \
        "${CROSS_BUILD[@]}" --target arm-unknown-linux-gnueabihf \
        --features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio
    add_leg armv7   "armv7-unknown-linux-gnueabihf" "$CROSS_FEATS" \
        "${CROSS_BUILD[@]}" --target armv7-unknown-linux-gnueabihf \
        --features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio
    if (( AARCH64_READY == 1 )); then
        add_leg aarch64 "aarch64-unknown-linux-gnu"   "$CROSS_FEATS" \
            "${CROSS_BUILD[@]}" --target aarch64-unknown-linux-gnu \
            --features pwnghost-rs/hardware --features pwnghost-rs/linux-gpio
    fi
fi

# --only filtering (comma-separated leg names)
if [[ -n "$ONLY" ]]; then
    declare -a F_NAME=() F_TARGET=() F_FEAT=() F_CMD=()
    IFS=',' read -r -a wanted <<< "$ONLY"
    for i in "${!LEG_NAME[@]}"; do
        for w in "${wanted[@]}"; do
            if [[ "${LEG_NAME[$i]}" == "$w" ]]; then
                F_NAME+=("${LEG_NAME[$i]}"); F_TARGET+=("${LEG_TARGET[$i]}")
                F_FEAT+=("${LEG_FEAT[$i]}");  F_CMD+=("${LEG_CMD[$i]}")
            fi
        done
    done
    LEG_NAME=("${F_NAME[@]}"); LEG_TARGET=("${F_TARGET[@]}")
    LEG_FEAT=("${F_FEAT[@]}"); LEG_CMD=("${F_CMD[@]}")
fi

if (( ${#LEG_NAME[@]} == 0 )); then
    echo "verify-builds.sh: no legs selected to run" >&2
    exit 2
fi


# ---------------------------------------------------------------------------
# Runner
# ---------------------------------------------------------------------------
declare -a ROW_NAME=() ROW_TARGET=() ROW_FEAT=() ROW_RESULT=()
FAILURES=0
SKIPPED=0

run_leg() { # index
    local i="$1"
    local name="${LEG_NAME[$i]}" target="${LEG_TARGET[$i]}" feat="${LEG_FEAT[$i]}"
    echo ""
    echo "================================================================================"
    echo "  LEG [$name]  target=$target  features=$feat"
    echo "================================================================================"
    echo "  \$ ${LEG_CMD[$i]}"
    echo ""
    local log
    log="$(mktemp)"
    bash -c "${LEG_CMD[$i]}" >"$log" 2>&1
    local rc=$?
    if (( rc == 0 )); then
        ROW_NAME+=("$name"); ROW_TARGET+=("$target"); ROW_FEAT+=("$feat"); ROW_RESULT+=("PASS")
        echo "  RESULT: PASS"
    else
        ROW_NAME+=("$name"); ROW_TARGET+=("$target"); ROW_FEAT+=("$feat"); ROW_RESULT+=("FAIL")
        FAILURES=$((FAILURES + 1))
        echo "  RESULT: FAIL (exit $rc)"
        echo ""
        echo "  ---------------------- compiler errors (first 40) ----------------------"
        grep -nE '^error|error\[|error:|cannot find|could not compile|^warning: unused' "$log" \
            | head -n 40 || true
        echo "  ---------------------- last 25 log lines ------------------------------"
        tail -n 25 "$log"
        echo "  ------------------------------------------------------------------------"
        echo "  Full log was NOT saved. Re-run and capture stdout to a file to inspect it."
    fi
    rm -f "$log"
}

for i in "${!LEG_NAME[@]}"; do
    run_leg "$i"
done

# If aarch64 was not available, append a visible SKIPPED row to the table.
if (( SKIP_CROSS == 0 )) && (( AARCH64_READY == 0 )); then
    ROW_NAME+=("aarch64"); ROW_TARGET+=("aarch64-unknown-linux-gnu")
    ROW_FEAT+=("$CROSS_FEATS"); ROW_RESULT+=("SKIPPED")
    SKIPPED=1
fi


# ---------------------------------------------------------------------------
# Summary table
# ---------------------------------------------------------------------------
echo ""
echo "================================================================================"
echo "  PWNGHOST-RS BUILD VERIFICATION SUMMARY  (image: $IMAGE)"
echo "================================================================================"
printf '  %-12s %-28s %-36s %s\n' "LEG" "TARGET" "FEATURES" "RESULT"
printf '  %s\n' "------------------------------------------------------------------------------"
for i in "${!ROW_NAME[@]}"; do
    printf '  %-12s %-28s %-36s %s\n' "${ROW_NAME[$i]}" "${ROW_TARGET[$i]}" "${ROW_FEAT[$i]}" "${ROW_RESULT[$i]}"
done
printf '  %s\n' "------------------------------------------------------------------------------"
TOTAL=${#ROW_NAME[@]}
if (( FAILURES == 0 )); then
    printf '  RESULT: ALL %d LEGS PASSED  (skipped: %d)%s\n' "$TOTAL" "$SKIPPED" \
        "$([[ $SKIPPED -gt 0 ]] && echo '  -- aarch64 will run once the image has the target + cross-gcc')"
    echo "================================================================================"
    exit 0
else
    printf '  RESULT: %d OF %d LEGS FAILED  (skipped: %d)  -- DO NOT FLASH THIS TREE\n' \
        "$FAILURES" "$TOTAL" "$SKIPPED"
    echo "================================================================================"
    exit 1
fi

