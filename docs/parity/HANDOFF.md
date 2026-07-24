# Handoff — Runtime Parity & Pre-Flash Testing

_Session date: 2026-07-24. Branch: `master`._

## Context summary

Goal: make PWNGHOST-RS behave like (or better than) real jayofelony pwnagotchi,
and be verifiable **before flashing hardware**. The device had been "booting but
never pwning" (idle looking-face, no attacks). Root-caused and fixed, then swept
the whole parity surface, then hardened the simulation harness for pre-flash
testing.

**Everything is verified against the real pwnagotchi clone** (`pwnagotchi/`,
v2.9.5.5) — the earlier auto-generated `GAP_MATRIX.md` proved unreliable (≥4
false claims), so treat it only as leads; `VERIFY_SWEEP.md` / `RUNTIME_PARITY_FIXES.md`
hold the source-verified truth.

## Done (committed to `master`)

**`d9126a7` — restored reliable pwning + closed the bettercap recon race:**
1. RL bandit (ε=1.0, 100% random) was driving action selection with no trained
   model → device flailed, never attacked. Now `Agent::rl_drives_actions` gates
   RL to trained-model-only; deterministic heuristic drives by default.
2. Heuristic gated attacks on cosmetic mood → now attack-first regardless of mood.
3. `wifi.recon on` was sent once at startup → if bettercap (re)starts later, recon
   stayed off forever. Now re-asserted on every bettercap reconnect (`main.rs`).
4. Mood/interaction thresholds aligned to pwnagotchi (bored 15, sad 25, bond
   20000, max_interactions 3).

**`346ffec` — WebUI Basic auth + min_rssi (-80→-200).**

**`5824e49` — verify-and-improve sweep:** auth-flag gating fix (was gating on
username-emptiness → would lock users out given shipped `auth=false`; now gates on
`ui.web.auth`); A-2 recon backoff (`num_missed`/`max_misses_for_recon`); removed
phantom plugins `pwnstore_ui`/`webgpsmap` (no `.lua`, dead toggles).

`cargo test --workspace`: **209 passing, 0 failing.**

Verified live in-container earlier: agent perceives 3 APs → deauths/associates the
correct client-bearing AP → mood/status change (before fix: 0 attacks).

## Done (UNCOMMITTED — in working tree, review before committing)

Pre-flash testing harness upgrade:
- `crates/pwnghost-rs/src/main.rs`: **env overrides** `BETTERCAP_HOSTNAME/PORT/
  USERNAME/PASSWORD`. The key enabler — the compose harness set these but the
  daemon ignored them, so it could never reach the mock without a baked config.
  Now `docker compose up` runs the daemon against the mock with zero config hacks.
  (This is a genuine product fix, worth committing regardless of the e2e below.)
- `tools/parity/compose/docker-compose.yml`: staging switched from a per-container
  tmpfs named volume (NOT shared between containers) to a plain shared volume, so
  the mock's pcaps reach the daemon's capture scanner.
- `tools/parity/mock_bettercap/server.py`: return ALL accumulated APs (real
  bettercap behavior, was filtering to current channel); process `;`-separated
  commands independently and treat `wifi.handshakes.file` as the output directory
  the daemon scans (was `dirname()` → wrote one level up).
- `tools/parity/e2e_test.py` (NEW): one-command pre-flash gate. Brings up the
  stack and asserts the full loop: bootstrap → perceive APs → emit attacks →
  capture handshake → mood/status change. `python tools/parity/e2e_test.py`.

## Tests status

- Unit/integration: **220 passing.**
- Pre-flash e2e (`e2e_test.py`): **5/5 PASS** ✅ (was 4/5). All green: bootstrap,
  APs perceived, attacks emitted, **handshake captured end-to-end**, mood/status
  changed.

### The capture red — RESOLVED (root cause was NOT the dir path)

The earlier "pcaps land in the wrong dir" theory was **wrong**. The pcaps were
landing in the scanned staging dir all along. The real cause, visible in the
daemon logs, was a **cross-device rename**: `CaptureManager::move_to_final` used
`fs::rename` to move the validated capture from the zram-backed staging dir
(`/var/tmp/pwnghost`, via `zram-data.service`) to the SD-card final dir
(`/etc/pwnghost/handshakes`) — different filesystems → `EXDEV` (os error 18) → every
handshake was scanned, validated, then failed to persist. **This was a real
on-hardware bug**, not a harness artifact: the device's tmpfs→SD move would have
lost every capture. Fixed with a copy+delete fallback (`move_across_fs` in
`crates/agent/src/capture.rs`). A second, harness-only issue then surfaced — the
e2e early-exit broke on the first capture before mood variety was observed — fixed
by gating the break on all five assertions. See `RUNTIME_PARITY_FIXES.md`
"Session 3" for the full write-up.

## Missing / next steps

1. **(DONE) e2e capture check** — green; see above.
2. **(DONE) Harness + product fixes committed** — env-overrides, shared volume,
   mock `;`-split/output-dir, the EXDEV capture fix, and the e2e early-exit gate.
3. **Optional fidelity upgrade:** the mock's synthetic pcap is a minimal
   SHB+beacon stub that only passes the size heuristic; `hcxpcapngtool` is absent
   in the container. To validate capture *faithfully*, add `hcxtools` to
   `Dockerfile.pwnghost` AND replace the stub with a recorded/anonymized real
   4-way-handshake fixture (the current stub yields 0 handshakes under real
   hcxpcapngtool). Not required for the loop gate, which is now green.
4. **Hardware confirmation** (unchanged): on the Pi, run the commands in
   `HARDWARE_BOOT_AUDIT.md` to confirm the recon-race fix resolved the on-device
   symptom (`journalctl -u bettercap -u pwnghost-rs`, `iw dev`,
   `curl -su pwnghost:pwnghost http://127.0.0.1:8081/api/session/wifi`).
4. **Architectural (feature-scale, need product decisions — NOT quick fixes):**
   mesh peers/friends (bettercap REST has no raw-frame data — needs a separate
   capture source); plugin-drawn on-screen widgets (battery/temp — our Lua API has
   no display-draw path). GPS explicitly out of scope per user.

## Decisions / gotchas

- Auth default stays as shipped (`auth=false`, `changeme`) per user.
- Gaze animation intentionally NOT continuously animated (e-ink panel wear); the
  face changes per-epoch + per-event, which is appropriate.
- Idle voice `"..."` is faithful (`voice.py::on_normal` returns `''`/`'...'`).
- git-bash mangles container-absolute paths (`/cfg/...` → `C:/Program Files/Git/...`);
  use `MSYS_NO_PATHCONV=1` for `docker run ... <abs-path>` args.
- tmpfs named volumes are per-container (not shared) — a real gotcha for the harness.

## Suggested skills for next agent
- `systematic-debugging` — for the e2e capture red (root-cause the file/scan path).
- `subagent-orchestrator` — if resuming the broad parity/feature work.
