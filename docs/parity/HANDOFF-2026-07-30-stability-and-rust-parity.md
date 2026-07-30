# Handoff — Pi Zero 2W Stability Campaign & Python→Rust Parity

_Date: 2026-07-30 · Author: this session · Audience: whoever continues this work
(human or agent) · Companion doc: [`STABILITY_SPEC.md`](./STABILITY_SPEC.md)_

---

## 0. TL;DR

We chased the Python "keep-pwnagotchi" build (`KEEP_PWNAGOTCHI=1`, base `2.8.9`,
32-bit, Pi Zero 2W) through **four** distinct root-caused failures. Three are
**fixed and confirmed on hardware**. The device now **genuinely works** — the
last flash captured **15 WPA handshakes (5 `.pcap` files on disk)** before it
stopped. The **one remaining blocker** is the SDIO/nexmon **monitor-mode
firmware destabilizing after ~20 minutes**, and pwnagotchi's built-in recovery
(`fix_services`) being **too shallow to rebuild the interface** — it restarts
bettercap but not the halted Wi-Fi driver, so the daemon comes back **blind**.

| # | Blocker | Status | Fix |
|---|---------|--------|-----|
| T8 | pwngrid **mesh crash-loop** (~40s reboot of pwnagotchi.service) | ✅ FIXED | `personality.advertise = false` (+ grid plugin off) |
| T9 | **AI brain** OOM/swap-thrash → EXT4 inode + page-map corruption → freeze at "waiting" | ✅ FIXED | `ai.enabled = false` |
| T1/T2 | overclock instability / Wi-Fi power-save | ✅ FIXED | overclock opt-in; udev forces `power_save off` |
| **T10** | **SDIO monitor-mode firmware halt after ~20 min → bettercap loses `wlan0mon` → permanent blind loop** | ❌ **OPEN** | Rebuild-the-interface recovery (see §4) |

**Net: we went from "stuck on init, crash-looping every 40s" to "captured 15
handshakes then went blind after 20 min."** That is a working pwnagotchi with
one endurance bug left.

---

## 1. The journey (what each flash taught us)

Each SD-card pull moved the failure one layer deeper — a textbook peel of an
onion. Recording the sequence because the *pattern* matters for the Rust port:
each layer was invisible until the one above it was removed.

1. **Flash A — crash-loop every ~40s.** pwnagotchi.service restarted forever,
   e-ink stuck on the "hack the world" init frame.
   → **Root cause:** `mesh/utils.py::_on_face_change` POSTs a mesh advert to
   pwngrid on `127.0.0.1:8666`; pwngrid (Go daemon) **panics on startup** on
   this board, so the port is dead; the unhandled `ConnectionError` crashes the
   whole daemon; systemd restarts it; next face change → same crash.
   → **Fix T8:** `personality.advertise = false` — pwnagotchi's
   `start_advertising` only *registers* that callback when advertise is true, so
   the crash path is **removed, not caught**. Also disabled the grid plugin.

2. **Flash B — got to `entering auto mode`, ran epoch 0, then froze at
   "waiting."** No crash-loop (T8 held), but dead-stopped.
   → **Root cause:** AI enabled by default (2.8.9). The TensorFlow-Lite brain
   load spiked memory on the 512 MB Pi, thrashed zram swap, and at the exact
   timestamp of `[AI] Deleting brain and restarting` the kernel logged a **single
   EXT4 inode-checksum corruption** + **bad page maps in the concurrent `iw`
   process** (`file:libc-2.31.so`). No under-voltage events → memory/swap
   pressure, not a bad PSU or card.
   → **Fix T9:** `ai.enabled = false`. The AI only tunes channel-hop policy via
   RL; capture works fine on the deterministic default. Removes the trigger.

3. **Flash C (this one) — WORKED, then went blind after ~20 min.** See §2 for the
   detailed analysis. This is where T10 surfaced.

**Lesson:** on constrained hardware, "the service crashes" can have *stacked*
independent causes. Fixing the loudest one just reveals the next. Do not assume
one fix = solved; re-pull the logs.

---

## 2. Detailed log analysis — Flash C (base `2.8.9`, image sha `8fc9695…0334`)

### 2a. What worked (proof the fixes landed)

From `pwnagotchi.log` (on zram, this-boot-only) and `/var/log/messages`
(persistent):

```
[INFO] initializing waveshare v2in13_V4 display          ← display OK
[INFO] entering auto mode ...
[INFO] ai disabled                                        ← T9 confirmed
[INFO] found monitor interface: wlan0mon
[INFO] supported channels: [1..11]
[WARNING] advertising is disabled                         ← T8 confirmed
[epoch 0] ... cpu=42% mem=20% temperature=49C
[INFO] sending association frame to Flia Elizalde ... channel 6 ...
[WARNING] !!! captured new handshake on channel 6, -67 dBm ... !!!
[INFO] CHANNEL 1 ... CHANNEL 11 ...
```

- **15× `captured new handshake`**, **5 `.pcap` files** in `/root/handshakes/`
  (FliaElizalde, MuggleNetworkThingy ×2, Insaurralde, FliaElizalde_piso1).
- Association + **deauth** frames sent correctly; channel hopping 6→1→11 worked.
- Temp 48–52 °C, mem 20 %, **no under-voltage/throttle events** anywhere.
- **This is a fully functional pwnagotchi.** The hardware, nexmon monitor mode,
  bettercap capture path, and our config are all correct.

### 2b. How it stopped (the T10 blocker)

The log shows a clean two-phase story:

```
# Phase A (working): captures on ch 6/1/11 ...
# Phase B (dead): bettercap endpoint disappears, then the NIC is gone
[bettercap] nobody seems to be listening at the bettercap endpoint...
ConnectionError HTTPConnectionPool(host='127.0.0.1', port=8081) ... refused
[epoch N] blind=1 ... hops=0 ...
error 400: wifi.interface not set or not found
[ERROR] main loop exception due to unavailable wifi device, likely
        programmatically disabled (error 400: wifi.interface not set or not found)
```

And in `/var/log/messages` around the transition:

```
brcmfmac: ... Firmware: BCM43430/1 wl0 ... version 7.45.41.46 (r666254 CY)
usbcore: deregistering interface driver brcmfmac   ← driver being reloaded
usbcore: registered new interface driver brcmfmac
kernel: Booting Linux on physical CPU 0x0          ← a REBOOT happened (uptime 0)
device wlan0mon entered promiscuous mode
device wlan0mon left promiscuous mode              ← bettercap grabbed it, lost it
```

**Reconstruction:**

1. After ~20 min of sustained monitor-mode use, the **BCM43430/1 SDIO firmware
   destabilized** (the known nexmon endurance problem — same silicon family as
   the `-95 EOPNOTSUPP` / Tx-Power issues in `STABILITY_SPEC.md`).
2. **bettercap died** — port 8081 stopped listening (`nobody listening at the
   bettercap endpoint`). This is the first symptom in `pwnagotchi.log`.
3. pwnagotchi's **`fix_services` plugin (enabled in `default.toml`) tried to
   recover** — it restarted bettercap and/or reloaded the `brcmfmac` driver, and
   at some point the board **rebooted** (uptime 0 in messages).
4. **Recovery was insufficient.** After the restart, `wlan0mon` briefly entered
   then **left** promiscuous mode, and every subsequent epoch reported
   `wifi.interface not set or not found`, `blind=1`, `hops=0`. bettercap was
   running but pointed at a monitor interface that the halted firmware never
   properly rebuilt. **Permanent blind loop** = the user's "stopped and didn't do
   anything else."

**Key insight:** `fix_services` restarts *processes*; it does **not** guarantee a
*healthy monitor interface*. On this SDIO firmware, once the radio halts you must
**rebuild the interface** (`rmmod/modprobe brcmfmac` → recreate `wlan0mon` via
`monstart`/`iw`) **before** restarting bettercap, or bettercap comes back blind.
That ordering is the heart of T10.

### 2c. Secondary (benign) findings — do not chase these

- **pwngrid is still running** (`pid … :8666`). Our `systemctl mask
  pwngrid-peer` in the chroot **did not take** (the `multi-user.target.wants`
  symlink survived — `systemctl` mask/disable is unreliable inside a
  non-booted chroot). **It no longer matters:** with `advertise=false` pwnagotchi
  never POSTs to it, and there is no crash-loop. Cosmetic cleanup only.
- **`agent._fetch_stats → update_advertisements`** still pokes `:8666` once at
  startup even with advertise off (a *different* code path than the crashing
  callback). It's caught and logged, non-fatal. Cosmetic.
- The chroot `systemctl mask` should be replaced by a **filesystem-level**
  removal (delete the wants symlink directly, or `ln -sf /dev/null` the unit) so
  it's deterministic without a running systemd. Low priority.

---

## 3. What we learned (durable facts — carry these forward)

1. **The hardware and capture pipeline are proven good.** 15 handshakes on a
   fresh flash. Any future "it doesn't work" is a *stability/endurance* problem,
   not a "can it pwn at all" problem.
2. **No under-voltage.** Across every flash, zero throttle/voltage events. Stop
   blaming the PSU. (A worn SD card from repeated re-flashing remains a *possible*
   confounder — worth one test on a fresh card — but logs point to firmware, not
   media.)
3. **The fake clock lies.** No RTC + NTP fails offline → `fake-hwclock` restores a
   canned time (`Mar 12 2024`). **Never trust wall-clock timestamps across
   boots**; use kernel monotonic uptime (`[ 332.15]`) and `/var/log/messages`
   (persistent) to order events. `pwnagotchi.log` lives on **zram** and is
   **wiped every boot** — pull it *before* power-cycling if you need this session.
4. **Stacked root causes.** Mesh crash → AI corruption → firmware halt were three
   independent bugs masking each other. Peel, re-pull, repeat.
5. **`fix_services` is process-level, not interface-level.** This is the single
   most important architectural lesson for the Rust port (see §5).
6. **`ai.enabled = false` is mandatory on 512 MB.** Not optional tuning — the
   brain load actively corrupts the filesystem under swap pressure here.
7. **Config gates matter more than daemons.** Disabling `personality.advertise`
   (a config gate that prevents callback registration) beat trying to kill
   pwngrid (a daemon that resists masking in chroot). Prefer "don't register the
   failing path" over "clean up after it fails."

---

## 4. The remaining blocker (T10) — design for the fix

**Problem:** sustained monitor mode on the BCM43430/43436 SDIO radio halts the
firmware after ~20 min; the interface (`wlan0mon`) is lost; restarting bettercap
alone does not restore it → permanent blind.

**Constraints (hard rules — from `STABILITY_SPEC.md` and prior hardware damage):**

- 🚫 **NEVER GPIO-toggle `WL_REG_ON`** to power-cycle the radio. It corrupts the
  BCM43436B0 → reverts to stock firmware → **loses monitor mode permanently**.
  Soft recovery only.
- 🚫 No auto-reboot as a "fix" — that's what happened here and it still came back
  blind. Reboot is a last resort, not a recovery strategy.

**Fix approach (applies to BOTH variants):**

1. **Prevent the halt (oxigotchi `wlan_keepalive`).** The firmware halts when the
   monitor path goes idle. A lightweight keepalive (periodic benign command / scan
   nudge on the monitor interface) keeps it warm. This is the *preventive* half —
   port `crates/fw-patcher/vendor/wlan_keepalive.c` behavior.
2. **Detect the halt precisely.** Signal = bettercap `error 400: wifi.interface
   not set or not found` **or** the bettercap endpoint (`:8081`) going
   unreachable **or** N consecutive `blind`/`hops=0` epochs.
3. **Rebuild the interface, in order (the part `fix_services` skips):**
   `stop bettercap → rmmod brcmfmac → modprobe brcmfmac → recreate wlan0mon
   (monstart/iw monitor) → verify wlan0mon is UP + promisc → start bettercap →
   verify :8081 answers + wifi.interface present`. Only then resume. This is the
   **SoftRecover** in the spec.
4. **Damp the recovery** (T3): exponential backoff + a cap on rebuilds/hour so a
   truly dead radio doesn't hot-loop. If M rebuilds fail in a window, park in a
   clearly-signalled "degraded" UI state rather than thrash.

---

## 5. How the Python variant works → what to port to Rust

This is the parity payload. The Python stack is the reference; the Rust
`pwnghost-rs` must reproduce these *behaviors*, not the code.

### 5a. Process/architecture model (Python)

- **bettercap** is a separate process (`/usr/local/bin/bettercap -caplet
  pwnagotchi-auto -iface wlan0mon`), exposing a REST+WebSocket API on `:8081`.
  pwnagotchi is a **client** of it. All Wi-Fi actions (recon, assoc, deauth,
  channel hop, handshake capture) are bettercap commands issued over that API.
- pwnagotchi's **main loop** = "epochs": recon → pick targets → assoc/deauth →
  collect handshakes → compute mood/reward → update UI → sleep. One epoch is one
  `[epoch N]` log line with its stats block.
- **Recovery** = the `fix_services` plugin + agent restart. **Process-level
  only** (the T10 gap).
- **Persistence:** handshakes → `/root/handshakes/*.pcap`; logs → zram
  (`/etc/pwnagotchi/log`, volatile) + `/var/log` (persistent); config →
  `/etc/pwnagotchi/config.toml` overlaying `default.toml`.

### 5b. Behaviors the Rust port must match (parity checklist)

| Python behavior | Rust target | Notes |
|---|---|---|
| Epoch loop w/ mood/reward + `[epoch N]` stats line | `crates/agent` personality + main loop | Rust already deauths/associates; verify epoch cadence + stats parity |
| bettercap over REST/WS `:8081` | `crates/bettercap` client | Match caplet `pwnagotchi-auto`, iface `wlan0mon` |
| Handshake capture → `.pcap` per AP, **copy+delete across zram→SD** | `crates/agent/src/capture.rs` | ✅ already ported (EXDEV `move_across_fs`) — this exact boundary bug is in memory `capture-exdev-tmpfs-sd-boundary` |
| `ai.enabled=false` equivalent | Rust has **no** TF brain | ✅ inherently avoided — Rust dodges T9 by construction |
| `personality.advertise=false` / no mesh | Rust must **not** implement a crashing mesh POST | ✅ inherently avoided — don't add a pwngrid client |
| `fix_services` (process restart) | `crates/fw-patcher` monitor.rs / gpio.rs | ⚠️ **must go further than Python** — do the T10 interface rebuild, not just restart |
| Waveshare V4 (`waveshare_4`, rot 180, fps 0) | `crates/ui/display/epd_v4.rs` | ✅ ported; ghosting fixes T4/T5 applied |
| Wi-Fi power-save off, no overclock | udev rule + no overclock | ✅ shared overlay, both variants |

### 5c. The parity *advantage* Rust has

Two of our four blockers (**T9 AI, T8 mesh**) **cannot happen in Rust** because
the Rust reimplementation simply doesn't have a TensorFlow brain or a pwngrid
mesh client. So the Rust variant starts two layers ahead. **The one that
absolutely must be built into Rust is T10** — the SDIO monitor-mode
rebuild-and-recover logic — because that's a *hardware/firmware* problem the
Rust rewrite does **not** get for free. Put T10 at the top of the Rust backlog.

---

## 6. Concrete next steps

**Python variant (`KEEP_PWNAGOTCHI=1`):**
- [ ] **T10:** ship a small recovery plugin/service that does the §4 interface
      rebuild (driver reload + monstart + verify) on `wifi.interface not set`
      / bettercap-endpoint-down, with backoff (T3). This is the last blocker.
- [ ] **T10-prevent:** add oxigotchi-style `wlan_keepalive` to keep the SDIO
      firmware warm.
- [ ] (cosmetic) Make pwngrid removal deterministic: delete the
      `multi-user.target.wants/pwngrid-peer.service` symlink at the filesystem
      level in `build.sh` instead of chroot `systemctl mask`.

**Rust variant (`pwnghost-rs`):**
- [ ] **T10 (top priority):** implement the same rebuild-and-recover +
      keepalive in `crates/fw-patcher` (monitor.rs). Rust skips T8/T9 for free
      but **owns** T10.
- [ ] Verify epoch/stats parity and capture→SD boundary against §5b.

**Verification target (both):** flash → boot once → capture handshakes → **run
> 1 hour** across at least one firmware-halt event **without going permanently
blind** (recovery rebuilds the interface and resumes).

---

## 7. Artifacts & references

- Latest Python image: `tools/rebase-jayofelony/pwnagotchi-hardened-pi-zero-2w-2.8.9.img.xz`
  (sha256 `8fc9695be15316a89a16d58c2f6d35cdd33c4b7e215242688fd5e3ad38910334`).
- Build entry: `tools/rebase-jayofelony/build.sh` (`KEEP_PWNAGOTCHI=1`,
  `BASE_VERSION=2.8.9`, `BOARD=pi-zero-2w`).
- Spec: `docs/parity/STABILITY_SPEC.md` (T1–T9 findings; T10 added by this doc).
- Prior art in-repo: `crates/fw-patcher/vendor/wlan_keepalive.c`,
  `crates/fw-patcher/src/{gpio.rs,monitor.rs}` (oxigotchi-derived; GPIO
  power-cycle forbidden).
- Evidence this session: `/root/handshakes/*.pcap` (5 files),
  `pwnagotchi.log` (15 handshakes), `/var/log/messages` (driver reload + reboot).
