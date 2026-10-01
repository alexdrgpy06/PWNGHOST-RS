# TASK P1 — Field-impacting behaviour fixes (implementation report)

**Date:** 2026-08-07 · **Branch:** `fix-boot-hang-display-parity` · **Status:** all 5 landed, not committed
**Acting on:** `docs/audit/2026-08-07-jay-parity-delta.md` §6 (P1) and `docs/audit/2026-08-07-resilience.md` §2

Verification: `cargo check --workspace` clean, `cargo test --workspace` **all green**
(9 new tests added, 0 pre-existing failures), `cargo clippy --workspace --all-targets`
emits zero warnings.

Files touched — strictly the ownership list, nothing else:

| File | + / − |
|---|---|
| `crates/pwnghost-rs/src/main.rs` | +293 / −24 |
| `crates/config/src/schema.rs` | +60 |
| `crates/config/src/defaults.toml` | +8 |
| `crates/ui/web/src/api.rs` | +30 |
| `crates/ui/web/src/server.rs` | +11 / −2 |
| `crates/ui/web/templates/index.html` | +12 |

`crates/pwnghost-rs/src/buttons/{gesture,mod}.rs` show as modified in `git status`;
those were **already dirty before this task started** (confirmed against the
session-start snapshot) and were not touched here.

---

## 1. Privacy — whitelisted networks were uploaded to wpa-sec

**Was:** `main.rs` enqueued every capture unconditionally. `Agent::is_targetable`
gated *targeting* only, and handshakes also arrive from passive capture, so a
user who whitelisted their own home SSID still had that handshake queued and,
on the next time the unit saw the internet, shipped to `wpa-sec.stanev.org`.
Upstream filters this at `pwnagotchi/plugins/default/wpa-sec.py:72`.

**Now:** new module-level `handshake_is_uploadable(&[String], &pwncore::Handshake)`
in `main.rs`, applied ahead of the enqueue loop so it covers **both** upload
services (`wpa-sec` and `ohcapi`), not just wpa-sec. Matching rules deliberately
mirror `Agent::is_targetable`: exact SSID string match first, then MAC-parsing
entries against the BSSID — real pwnagotchi's `main.whitelist` mixes the two in
one list. It could not call `is_targetable` directly: that method is private to
`Agent` and takes an `AccessPoint`, and a `Handshake` is not one.

A whitelisted handshake is still kept locally and still counts for the epoch and
the panel; only the outbound queue is skipped, with an `info!` line naming the
network so the behaviour is visible rather than silent.

Edge case handled: a handshake with **no** SSID (hidden AP) is still checked
against the MAC entries — the MAC is the only thing a user could have
whitelisted it by.

6 regression tests in `main.rs::upload_whitelist_tests`, including the
allow-list-inversion case (a set whitelist must not silently stop *every*
upload) and exact-vs-substring SSID matching.

## 2. `bettercap.silence` is now actually applied

**Was:** 13 tags parsed into config and read by nothing — zero `events.ignore`
calls existed anywhere in `crates/`. bettercap kept emitting a session event per
client probe, per new AP, per lost AP, into a 50 MB zram log mount that shares
RAM with the capture pipeline.

**Now:** `apply_bettercap_silence(&BettercapClient, &[String])` issues each tag as
`events.ignore <tag>`, mirroring `pwnagotchi/agent.py:66-72`.

Design points worth flagging for review:

- **One request per tag, not one semicolon-chained command.** `run_command` POSTs
  a single `cmd` string and bettercap answers a chained command with a single
  status, so one rejected tag would take the whole batch down. Upstream wraps
  each tag in its own `try/except` with `verbose_errors=False` for the same
  reason. Rejections log at `debug`, not `warn`.
- **A timeout aborts the remaining tags** rather than paying `BETTERCAP_JOIN_TIMEOUT`
  13 times over. Event filtering is best-effort; the main-loop watchdog budget
  is not.
- **Applied on every bootstrap path**, not just at boot: initial bootstrap,
  the reconnect re-assert, the healer's `RestartCapture` soft-reset, and
  `RebuildInterface`. A bettercap restart drops its event filters along with
  everything else, so a single restart would otherwise put the spam back for the
  remainder of uptime.
- Skipped on the boot path when bettercap never answered, so it is not 13
  guaranteed-failing requests during startup.

## 3. `ap_ttl` / `sta_ttl` added and actually sent

**Schema:** `PersonalityConfig.ap_ttl: u32` and `.sta_ttl: u32`, defaults 120 / 300,
matching `pwnagotchi/defaults.toml:155-156`. Both use `#[serde(default = "fn")]`
rather than a bare `#[serde(default)]` — a bare one would yield `u32::default()`
(0) for any config predating the keys, which tells bettercap to expire every AP
instantly. That exact landmine is documented three fields up in this same struct
for `deauth`/`associate`. 3 tests pin the values, the absent-key path, and the
override path.

**defaults.toml:** both keys added under `[personality]` with the rationale.

**Wire-up:** `bootstrap_cmd` now leads with
`set wifi.ap.ttl {}; set wifi.sta.ttl {};` before the existing settings.

**Bonus consolidation (in-scope, `main.rs` only):** the bootstrap string was
duplicated in three places — the bootstrap itself and two healer paths — and had
already drifted apart once. The two healer copies now reuse `bootstrap_cmd`, so
the TTL and silence settings cannot be the ones that go missing on a heal. This
also fixes a latent bug those copies carried: they never re-applied anything
added to the bootstrap after they were written.

## 4. Watchdog hang — SAFE-mode connection chain is now bounded

**Was:** `HealingAction::EnterSafeMode` called `radio.switch_to(RadioMode::Safe, ..)`
directly on the main event loop. That descends into `radio::safe::connect_known_wifi`,
which shells out to `nmcli device wifi connect` and then `dhclient`, neither with
an internal deadline. A router that accepts the association but stalls the 4-way
handshake, or a DHCP server that never answers, parks the `select!` arm past
`MAIN_LOOP_STALL_LIMIT_SECS` (90s) and into a watchdog-forced reboot — the
opposite of what a heal is for.

**Now:** wrapped in a 30s `tokio::time::timeout`, following the
`internet.rs:33-36` pattern. Generous (an honest WPA2 association plus DHCP is
single-digit seconds) but finite; the healer simply retries on a later tick. All
three outcomes are logged distinctly, including the stall case naming
nmcli/dhclient as the likely culprit.

### ⚠️ Follow-up required in a crate I do not own

**`crates/radio/src/safe.rs` still needs `kill_on_drop(true)`.** The timeout above
bounds the *await*; it does **not** reap the children. `connect_known_wifi`
(`nmcli`, line ~11), `connect_wpa_supplicant` (`wpa_supplicant` ~50, `dhclient`
~60) and `disconnect_wifi` (`nmcli`, `wpa_cli`) all spawn via
`tokio::process::Command` with no `kill_on_drop`, so an abandoned child lingers
in the cgroup until it exits on its own. On repeated heal attempts these
accumulate. This is called out inline in the `main.rs` comment as well, so the
next reader of that code finds it.

**`hcxpcapngtool` `kill_on_drop` is likewise not mine.** The audit
(`resilience.md` §2 item 3) puts the orphan risk at `crates/agent/src/capture.rs:96-101`.
Only the *wait* is in `main.rs` (already bounded by `CAPTURE_PROCESS_TIMEOUT`,
30s); the `Command` that needs the flag is in the agent crate. **Not fixed here.**

## 5. Web `/shutdown` endpoint

**Was:** the image ships `safe-shutdown.service` plus the
`/lib/systemd/system-shutdown/safe-shutdown.sh` hook to rsync the zram-backed
log/data mounts to the SD card before the kernel goes down, and the only clean
triggers were the physical long-press and SSH. Someone already looking at the
dashboard over the USB/BT link had no clean route, so the realistic way to end a
field session was pulling power — which skips the hook entirely and loses
whatever the periodic rsync timer had not flushed.

**Now:** `shutdown_system()` in `api.rs` runs `systemctl poweroff` — the same
command the physical long-press binds to (`ButtonAction::Shutdown`), and the same
indirection rationale as `reboot_system`: `systemctl` asks PID 1 over D-Bus
rather than calling `reboot(2)` here, which the unit's `CapabilityBoundingSet`
(no `CAP_SYS_BOOT`) would refuse.

Registered on **both** `/api/shutdown` (matching this project's `/api/reboot`)
and `/shutdown` (matching upstream's route name in
`pwnagotchi/ui/web/handler.py`), inside the `protected` router — so it is behind
the same HTTP Basic auth as reboot, not open.

Dashboard gets a `shutdown` button next to `reboot`, with a deliberately
harsher confirm ("You will need physical access to turn it back on") — a stray
reboot costs a minute, a stray shutdown costs a walk to the device.

---

## Additional finding, out of scope, not fixed

**The same whitelist leak exists for wigle.** `crates/lua/wigle.lua:111`'s
`on_handshake` spools a CSV row containing the SSID, BSSID and a live GPS fix for
every capture, with no whitelist check — so a whitelisted home network's name,
MAC and **street-level coordinates** still go to wigle.net. The Rust-side gate
added in §1 does not cover it, because wigle deliberately does not use the upload
queue (it needs the GPS fix from the moment of capture, which no longer exists
when a queue drains). Fixing it needs an edit in `crates/lua/wigle.lua`, which is
outside this task's ownership. Both `wpa_sec.lua` and `ohcapi.lua`'s
`on_handshake` are bare `return true` no-ops, so for those two services the
Rust-side gate is the complete fix.
