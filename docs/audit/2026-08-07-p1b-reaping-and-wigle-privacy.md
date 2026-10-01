# TASK P1b — Child reaping + the second privacy leak (implementation report)

**Date:** 2026-08-07 · **Branch:** `fix-boot-hang-display-parity` · **Status:** all 3 landed, not committed
**Acting on:** `docs/audit/2026-08-07-p1-field-fixes-report.md` §4 ("Follow-up required in a
crate I do not own" + "Additional finding, out of scope") and
`docs/audit/2026-08-07-resilience.md` §2 items 2 and 3.

These are the three items the P1 worker identified but could not fix, because each
lives in a crate it did not own.

Verification: `cargo check --workspace --all-targets` clean,
`cargo clippy --workspace --all-targets -- -D warnings` clean,
`cargo test --workspace` **all green** (2 new tests, 0 pre-existing failures).

| File | + / − |
|---|---|
| `crates/lua/wigle.lua` | +243 / −16 |
| `crates/radio/src/lib.rs` | +61 |
| `crates/radio/src/safe.rs` | +40 / −5 |
| `crates/radio/src/bluetooth.rs` | +20 / −4 |
| `crates/radio/src/wifi.rs` | +16 |
| `crates/radio/src/patchram.rs` | +9 |
| `crates/agent/src/capture.rs` | +50 |

Strictly the ownership list. Every other path in `git status` belongs to another
agent working the same worktree concurrently.

---

## 1. Privacy — wigle uploaded whitelisted networks *and their coordinates*

**Was:** `wigle.lua`'s `on_handshake` spooled a WigleWifi CSV row — SSID, BSSID and a
live gpsd fix — for **every** capture, with no whitelist check. A user who whitelisted
their own home SSID still had its name, MAC and **street-level coordinates** published
to wigle.net. Same class as the wpa-sec leak fixed in P1 §1, but worse: that one
disclosed a network, this one discloses where the user lives.

The Rust-side gate does not reach it. `handshake_is_uploadable` sits on the *upload
queue*, and wigle deliberately does not use the queue (it needs the GPS fix from the
moment of capture, which no longer exists when a queue drains). So the rule had to be
reimplemented in Lua.

**Now:** three new local helpers in `wigle.lua`:

- `read_whitelist()` — `read_config_value` only understands scalars and
  `main.whitelist` is an array. Handles inline and multi-line arrays, both TOML string
  flavours, and is anchored to a line start so a commented-out line or a longer key
  name cannot match. Absent/empty key ⇒ empty list.
- `normalize_mac(s)` — mirrors the `mac_addr` crate's `FromStr`, which is what the Rust
  gate's `w.parse::<pwncore::MacAddr>()` actually calls: exactly six colon-separated
  components, each a non-empty hex number fitting in a `u8`. So `"a:b:c:d:e:f"` is
  accepted and equals `"0a:0b:…"`, and case is irrelevant. Both sides are normalised
  because the Rust comparison is on parsed values, not on text.
- `is_uploadable(ssid, bssid)` — the Lua twin of `handshake_is_uploadable`, rule for
  rule and in the same order: empty whitelist ⇒ upload everything (**not** "allow
  nothing"); exact — not substring, not case-insensitive — SSID match blocks; any entry
  that parses as a MAC is compared against the BSSID, non-MAC entries simply failing to
  parse exactly as `filter_map(..ok())` drops them.

**Two enforcement points, deliberately:**

1. **`on_handshake`, before the GPS fix is even taken.** A whitelisted network's
   coordinates must never reach the spool, not merely be withheld at upload time. This
   is the authoritative gate: it sees the raw SSID, before the CSV comma-stripping can
   alter it.
2. **`on_internet_available`, over the already-spooled rows.** The spool is durable and
   outlives both the process and this fix. Rows written by an older build, or before the
   user added a whitelist entry, are sitting on the SD card right now and would have gone
   out on the next link. Whitelisted rows are dropped rather than uploaded, and are still
   removed from the spool (otherwise they'd be re-read and re-logged on every tick).

Spool bookkeeping stays keyed on everything **read** (`rows`), not on what was sent, so
the filtered-out rows leave the spool with the uploaded ones and the "preserve anything
appended mid-upload" logic is unchanged — that logic is now the shared
`drop_spooled_prefix` helper instead of being inlined in the success branch.

Hidden APs: `main.rs` passes `hs.ssid.unwrap_or("")`, so "no SSID" reaches Lua as an
empty string. It is treated as absent — skip the SSID rule, rely on the MAC rule — to
match the Rust side, where a `None` SSID is never string-compared.

### Verification of the parity claim

Two implementations of one rule in two languages is exactly the thing that drifts, so
the claim was tested rather than asserted. A scratch `mlua` harness loaded the real
`wigle.lua` (appended in the same chunk, so the file-locals stay in scope) alongside a
verbatim Rust copy of `handshake_is_uploadable`, and ran both over a
**120-case matrix** — 8 whitelists × 5 SSIDs × 3 BSSIDs, covering the empty whitelist,
SSID-only, MAC-only (upper/lower/short-form), mixed, empty-string and non-MAC entries.
**All 120 agreed.** 30 further Lua assertions pinned `normalize_mac`, `read_whitelist`
and the row filter.

The harness is not in the repo: the only place a Lua test could live is
`crates/agent/`'s test tree, which this task does not own. **This is the one gap** —
the parity is verified as of today but nothing in CI will catch a future drift. The
in-file comments on both `is_uploadable` and the module header name the counterpart
explicitly so the next reader of either finds the other. A permanent test belongs in
`crates/agent/tests/` and is worth a follow-up.

### Other Lua uploaders — audited, no other leak

- `wpa_sec.lua`, `ohcapi.lua` — `on_handshake` is a bare `return true`; both drain the
  Rust upload queue, which the P1 gate already covers. Complete as-is.
- `grid.lua` — uploads aggregate session counters only (epoch, totals, mood). No SSID,
  BSSID or location. Not the same pattern; untouched (and disabled by default).
- `cache.lua` — writes SSID/BSSID to a *local* file, never uploads.
- `gps.lua` — writes a fix to a local path, never uploads.
- `bt_tether.lua` — explicitly out of scope (owned by another agent this run). It is a
  tethering plugin, not an uploader.

## 2 & 3. Child reaping — `kill_on_drop(true)` across `crates/radio/` and `capture.rs`

**Was:** P1 added a 30s `tokio::time::timeout` around the SAFE-mode connection chain,
and `CAPTURE_PROCESS_TIMEOUT` (30s) around `hcxpcapngtool`. A timeout bounds the
**await**; it does not reap the child. Tokio's default on dropping a `Child` is to
*detach* it. So the timeout fires, the future is dropped, and the wedged `nmcli` —
still holding `wlan0` — keeps running. The healer retries on a later tick and spawns
another one. The interface the orphans are sitting on is the one the next attempt needs.

**Now:** `kill_on_drop(true)` on **every** spawn in `crates/radio/` (22 call sites
across `safe.rs`, `bluetooth.rs`, `wifi.rs`, `patchram.rs`) and on `hcxpcapngtool` in
`capture.rs`. Applied beyond the specific sites named in the audit, not just them: the
flag is inert on a child that exits normally, so there is no reason to leave a future
timeout with nothing to reap. Follows `crates/pwnghost-rs/src/internet.rs:33-36`.

Sites worth naming, because the orphan is not merely a wasted process slot:

- `brcm_patchram_plus` (`patchram.rs`) holds `/dev/ttyAMA0` open while pushing firmware.
  An orphan keeps the UART busy and every later load attempt fails against a device
  owned by a process nobody is waiting on.
- `iw dev <iface> scan` (`wifi.rs`) holds the netlink scan lock for its whole run, so an
  orphan blocks the *next* mode transition.
- `bluetoothctl` (`bluetooth.rs`) is an interactive REPL that sits forever when its
  D-Bus peer stalls; `dhclient` on `bnep0` blocks on a DHCP server that may never answer.
- `hcxpcapngtool` (`capture.rs`) runs on the **3s bettercap poll**, and most of the time
  it is invoked against a file bettercap is still appending to — i.e. a truncated
  pcapng, the input most likely to wedge it. A detached child here is one leak per poll
  per capture file, on a 512 MB board.

Rationale is documented at module level in `safe.rs` (the full version) with the other
three modules pointing at it, and inline on `extract_handshake`.

### Regression tests

`kill_on_drop` has no observable effect unless a child actually outlives the future that
awaited it, which needs a genuinely wedged `nmcli`/`iw`/`hcxpcapngtool` plus a
caller-side timeout firing — the exact field condition a unit test cannot stage. So the
test guards the thing that *is* reachable: the flag silently going missing again when
someone adds the next command, which is how it went missing the first time.

- `radio::tests::every_spawn_in_this_crate_is_reaped_on_drop` — scans all four module
  sources (test modules stripped) and asserts one `kill_on_drop(true)` per
  `.status()`/`.output()`/`.spawn()`.
- `capture::tests::every_spawn_in_this_file_is_reaped_on_drop` — the same for `capture.rs`.

Counting terminators rather than `Command::new` means a builder split across a `let`
binding still has to carry the flag. Both were **mutation-checked**: removing one
`kill_on_drop` from `patchram.rs` fails the radio test with
`patchram.rs: 2 process spawn(s) but only 1 kill_on_drop(true)`; restored and re-run green.

---

## Notes for the reviewer

- **Pre-existing `cargo fmt` diff in `crates/radio/src/bluetooth.rs`** (two `let d = …`
  test bindings, ~line 238). Confirmed present at `HEAD` — reproduced by running
  `rustfmt --check` against `git show HEAD:crates/radio/src/bluetooth.rs`. Not introduced
  here and left alone rather than reformatting untouched test code mid-run.
- **`cargo check --workspace` failed transiently mid-task** on
  `main.rs:1145 no method named save_recovery` — another agent's in-flight refactor of a
  file this task does not own. It resolved on its own; the final full-workspace
  check/clippy/test runs above are all clean.
