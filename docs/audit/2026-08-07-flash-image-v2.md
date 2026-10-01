# Audit: Flash + Image Pipeline (v2, rigorous re-audit)

**Date:** 2026-08-07
**Branch:** `fix-boot-hang-display-parity` @ `89bcd59`
**Scope:** read-only. No source changed. `cargo check --workspace` run at the end: **clean (exit 0)**.

**Why v2 exists:** `docs/audit/2026-08-07-flash-image.md` (2.5 KB) was produced by a degraded
worker and several of its claims are wrong. Every correction is called out in
[§7 Corrections to the v1 report](#7-corrections-to-the-v1-report). Every claim below carries
`file:line` evidence, and everything that could **not** be verified is listed in
[§8 Not verified](#8-what-i-could-not-verify).

---

## 1. The two image pipelines, end to end

There are two independent, non-overlapping pipelines. They do not share stage scripts, overlay
trees, or output names. Only one of them has ever produced a shipped artifact.

### 1.1 Pipeline A — pi-gen (from-scratch OS build)

**Entry points** (`Makefile`):

| Target | Line | What it does |
|---|---|---|
| `binfmt` | `Makefile:42-43` | `docker run --rm --privileged multiarch/qemu-user-static --reset -p yes` — registers qemu-user handlers with the persistent (`F`) flag so they survive into a fresh `docker run` mount namespace. |
| `image` | `Makefile:52-59` | Depends on `binfmt`. Builds `Dockerfile.builder`, then runs it privileged with `pi-gen/` and `build/` bind-mounted, mounting `binfmt_misc` inside the container before `cd /pi-gen && ./build.sh`. |
| `image-local` | `Makefile:62-63` | `cd pi-gen && ./build.sh` — no Docker, requires pi-gen deps on the host. |

**Config** (`pi-gen/config`), sourced by `pi-gen/build.sh:158-161`:

- `PWNGHOST_BOARD` default `pi-zero-2w` (`pi-gen/config:17`), switch at `pi-gen/config:19-30` maps
  it to `RUST_TARGET_TRIPLE` — **only** `arm-unknown-linux-gnueabihf` (`:21`) or
  `armv7-unknown-linux-gnueabihf` (`:24`). No aarch64 branch exists.
- `RELEASE="bookworm"` (`pi-gen/config:38`). **Not bullseye.**
- `IMG_NAME="pwnghost-rs-${PWNGHOST_BOARD}"` (`:40`), `DEPLOY_COMPRESSION="xz"` (`:41`).
- `FIRST_USER_NAME=pi` / `FIRST_USER_PASS=raspberry` (`:50-51`),
  `DISABLE_FIRST_BOOT_USER_RENAME=1` (`:54`), `ENABLE_SSH=1` (`:56`), `ENABLE_CLOUD_INIT=0` (`:65`).

**`ARCH` is hardcoded and config cannot override it:** `pi-gen/build.sh:180` reads
`export ARCH=armhf` — no `${ARCH:-...}` default, and it runs *after* `config` is sourced, so it
clobbers anything config sets. Contrast `pi-gen/build.sh:181`, which does honour config
(`export RELEASE=${RELEASE:-trixie}`). This single line is the primary blocker for arm64 (§5).

**Stage driver:** `run_stage`/`run_sub_stage` (`pi-gen/build.sh:4-126`) walks `stage*` in order,
executing per-substage `NN-debconf`, `NN-packages-nr`, `NN-packages`, `NN-patches`, `NN-run.sh`
(only if executable — `:67-73`), `NN-run-chroot.sh`. Loop at `:330-333`. `EXPORT_IMAGE` marker files
collected at `:96-100`, exported at `:336-350`.

**Stages as they exist today:**

| Stage | Files | Produces |
|---|---|---|
| `stage0` | `00-configure-apt`, `01-locale`, `02-firmware`, `prerun.sh` | debootstrap of `$RELEASE` from `http://raspbian.raspberrypi.com/raspbian/` (`stage0/prerun.sh:9`). `prerun.sh:3-6` warns if `RELEASE != bookworm`. |
| `stage1` | `00-boot-files` (cmdline.txt, config.txt), `01-sys-tweaks`, `02-net-tweaks`, `03-install-packages` | boot partition files + minimal bootable rootfs |
| `stage2` | `00-copies-and-fills`, `01-sys-tweaks`, `02-net-tweaks`, `03-set-timezone`, `04-pwnghost-base` | Lite-equivalent userland + pwnghost runtime packages (`stage2/04-pwnghost-base/00-run.sh:26-40`), userconf wizard disabled (`:59-62`), `/boot/firmware/ssh` (`:69`), `wpa_supplicant.conf.example` (`:80-93`), `country.txt.example` (`:97-99`), MOTD (`:109-128`) |
| `stage3` | `00-kernel-nexmon/00-run.sh` | clones `DrSchottky/nexmon` (`stage3/00-kernel-nexmon/00-run.sh:57`), builds **firmware blobs only** (stock `brcmfmac` driver kept — see its header, `:11-18`); bcm43430a1 + bcm43436b0, latter gated by `PWNGHOST_ENABLE_BCM43436B0_PATCH` (`pi-gen/config:35`) |
| `stage4` | `00-install-artifacts/00-run.sh` | `install -m 755` of the pre-cross-compiled `pwnghost-rs` (`:29`) and `wlan_keepalive` (`:45`) from `${RUST_ARTIFACTS_DIR}/${RUST_TARGET_TRIPLE}/`; **hard-fails** if absent (`:21-26`, `:40-44`) |
| `stage5` | `00-install-pwnghost`, `01-runtime-overlay`, `EXPORT_IMAGE` | `/etc/pwnghost/config.toml` + `pwnghost-rs.service` + `wlan_keepalive.service` + `monstart`/`monstop` (heredocs into the chroot, `stage5/00-install-pwnghost/00-run.sh:18-299`), then the rootfs overlay rsync (`stage5/01-runtime-overlay/00-run.sh:34`) |
| `export-image` | `prerun.sh`, `00-allow-rerun` … `05-finalise` | partitions the `.img` (`export-image/prerun.sh:12-33`), makes fs, rsyncs both rootfs and boot (`:72-73`); `05-finalise/01-run.sh` compresses per `DEPLOY_COMPRESSION` (`xz` branch present) into `${DEPLOY_DIR}` |

`stage5/EXPORT_IMAGE:5` sets `IMG_SUFFIX=""` — stage5 is the **only** exporting stage, so exactly one
image ships.

**CI:** `.github/workflows/release.yml`, matrix `board: [pi-zero-w, pi-zero-2w]` (`:24-25`), passes
`PWNGHOST_BOARD` and a dated `IMG_NAME` (`:76-77`), bind-mounts `pi-gen/deploy` (`:78`), uploads
`pi-gen/deploy/*.img.xz` (`:86`).

**What Pipeline A produces today: nothing.** There is no `pi-gen/deploy/` directory in the tree,
`build/` is empty, and the only local run left `pi-gen/work/pwnghost-rs-pi-zero-2w/` containing just
`build.log` + `stage0/`. That log ends at:

```
[16:59:43] Failed to unmount /pi-gen. Do not try to delete this directory while it contains mountpoints!
[17:01:08] Begin /pi-gen
[17:01:08] Begin /pi-gen/stage0
[17:01:08] Begin /pi-gen/stage0/prerun.sh
```

i.e. it aborted in stage0. There is no evidence in-tree that this pipeline has ever completed.

### 1.2 Pipeline B — `tools/rebase-jayofelony/build.sh` (rebase onto a released image)

Single 1002-line script. Downloads a released jayofelony image, strips the Python stack, splices in
`pwnghost-rs`, shrinks and recompresses.

**Preconditions and guards, in order:**

| Step | Lines | Detail |
|---|---|---|
| `BASE_VERSION` default | `build.sh:42` | `2.8.9` (32-bit bullseye). Bookworm `2.9.5.3` is explicitly *not* the default (`:35-41`). |
| 64-bit detection | `:49-52` | `bullseye64` ⇒ `IS_64BIT=1` |
| loop-node creation | `:61-63` | `mknod` `/dev/loop0..15` — Docker only pre-populates a few |
| binfmt registration | `:74-80` | registers both `qemu-arm` and `qemu-aarch64` every run |
| board/arch guard | `:89-104` | 64-bit base rejected on `pi-zero-w` (`:90-93`); `RUST_TARGET` ⇒ `arm-…gnueabihf` / `armv7-…gnueabihf` / `aarch64-unknown-linux-gnu` |
| `KEEP_PWNAGOTCHI` | `:112-115` | `1` builds a *hardening-only* variant that keeps the stock Python stack |
| binfmt handler discovery | `:121-152` | probes `/proc/sys/fs/binfmt_misc/{qemu-arm,arm}` or `{qemu-aarch64,aarch64}`, reads the registration's own `interpreter` path (`:149`) |
| build lock | `:173-178` | `flock -n` on `$WORK_DIR/.build.lock`, refuses to race |
| image table | `:225-245` | `2.9.5.3` / `2.8.9` / `bullseye64` (v2.6.4 arm64 from `jayofelony/pwnagotchi-bullseye`), each with a pinned SHA256 |

**Body:**

1. Download + `sha256sum -c` (`:266-271`), decompress (`:273-275`).
2. Parse MBR in inline Python, extract boot (FAT) + root (0x83) offsets (`:279-298`).
3. `losetup` both partitions, mount, with the cleanup trap registered *before* any mount (`:308-328`).
4. Chroot setup: copy `qemu-{arm,aarch64}-static` into the rootfs, plus a second copy at whatever
   path the live binfmt registration names (`:332-343`); bind `/proc`, `/sys`, `/dev` (`:344-346`).
5. Strip the Python pwnagotchi stack (`:374-400`) — **skipped entirely under `KEEP_PWNAGOTCHI=1`**
   (`:370-372`). `bettercap`'s binary is *kept* (`:359-369`); `pwngrid` is *kept* (`:379-387`).
6. Splice: `install -m 755` `pwnghost-rs` and `wlan_keepalive` (`:406-407`), `cp -r` the `static/`
   web assets next to the binary (`:415-419`).
7. `apt-get install hcxtools iw bluez-tools` in-chroot with 5× retry/backoff (`:444-467`).
8. Boot-partition edits: comment out `dtoverlay=spi1-3cs` (frees GPIO17 for e-ink RST) (`:480`);
   disable `i2c_arm` so GPIO3 is free for the PiSugar button (`:493-497`); install
   `pwnghost.conf` **only if absent** (`:509-518`); strip `quiet` and add
   `loglevel=8 ignore_loglevel` to `cmdline.txt` (`:536-541`); append commented diagnostics
   (`:551-568`); with `PWNGHOST_LAB_DIAGNOSTICS=1` (the **default**, `:577`) actively enable
   `dtparam=watchdog=on` + `dtoverlay=ramoops` (`:578-597`) and set `RuntimeWatchdogSec=15`
   (`:606-613`). Overclock is opt-in, default off (`:646-668`).
9. Overlay install: `rsync -a -K "$OVERLAY_DIR/" "$ROOT_MNT/"` (`:783`), `sync` (`:794`), then an
   idempotent chroot block retried 5× (`:809-922`) doing `chmod +x`, `chmod 644`, and
   `systemctl enable`.
10. Unmount, `e2fsck -f -y` (`:934`), bounded `zerofree` (`:944`), `resize2fs` to minimum + 256 MB
    slack (`:946-955`), rewrite the MBR root entry + truncate in place (`:963-983`), `xz -T0 -9`
    (`:997`).

**What Pipeline B produces today — and it demonstrably has:**

| Output | Size | Date |
|---|---|---|
| `pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz` | 960 MB | Aug 1 |
| `pwnghost-rs-rebased-pi-zero-2w-bullseye64.img.xz` | 714 MB | Jul 31 |
| `pwnagotchi-hardened-pi-zero-2w-2.8.9.img.xz` (`KEEP_PWNAGOTCHI=1`) | 962 MB | Aug 1 |
| `pwnagotchi-hardened-pi-zero-2w-bullseye64.img.xz` (`KEEP_PWNAGOTCHI=1`) | 724 MB | Jul 28 |

`tools/rebase-jayofelony/SHA256SUMS.txt` covers the two `pwnghost-rs-rebased-*` images only.

**CI:** `.github/workflows/rebase-jayofelony.yml` sets up QEMU for armhf + aarch64 (`:101`), extracts
cross artifacts from the builder container (`:124-127`), and builds
`BOARD=pi-zero-w BASE_VERSION=2.8.9` (`:145-146`) and
`BOARD=pi-zero-2w BASE_VERSION=bullseye64` (`:150-155`).

**Bottom line:** Pipeline B is the only pipeline that currently ships. Pipeline A is aspirational
today.

---

## 2. World-writable systemd units / privilege escalation — VERDICT: **PARTIALLY FIXED**

### 2.1 The premise is sound

Every overlay file in **both** trees is recorded in git as mode `100644` — including every shell
script. Verified with `git ls-files -s`:

```
100644 … tools/rebase-jayofelony/overlay/usr/local/bin/wifi-country.sh
100644 … tools/rebase-jayofelony/overlay/lib/systemd/system-shutdown/safe-shutdown.sh
100644 … pi-gen/stage5/01-runtime-overlay/files/usr/local/bin/usb-gadget-setup.sh
```

(39 files under `tools/rebase-jayofelony/overlay` + `bootfiles`, 29 under
`pi-gen/stage5/01-runtime-overlay/files`, all `100644`.)

That is why both pipelines must `chmod +x` scripts at build time — and it confirms that the source
tree carries no useful mode information for rsync to preserve. On a Windows host under a Docker
Desktop bind mount the effective mode presented to `rsync -a` is not the git mode either.

**First-party evidence that this actually manifested**, `tools/rebase-jayofelony/build.sh:824-836`:

> The overlay is bind-mounted in from a Windows/NTFS host, whose file modes do not survive the
> Docker Desktop bind-mount + rsync chain reliably -- confirmed the hard way: systemd warned these
> two were "marked executable"/"marked world-writable" on a real run despite the source files being
> 644 on disk.

and `build.sh:854-861`:

> The four units above were missing from this list … a real boot logged all four:
> `Configuration file /etc/systemd/system/bt-pan@.service is marked world-writable`

So: files that are not given an **explicit absolute mode** at build time land world-writable.
Note that `chmod +x` does **not** fix this — it adds the `x` bits without clearing `g+w`/`o+w`, so a
0666 file becomes **0777**.

### 2.2 Pipeline B (rebase) — systemd units: FIXED

`tools/rebase-jayofelony/build.sh:837-853` chmods an explicit, named list to 644. Cross-checked
against every file under `tools/rebase-jayofelony/overlay/etc/systemd/system/`:

| Unit shipped in overlay | Covered by the `chmod 644` list? | Resulting mode |
|---|---|---|
| `bettercap.service` | yes (`:838`) | 644 |
| `bluetooth.service.d/override.conf` | yes (`:853`) | 644 |
| `bootlog.service` | yes (`:847`) | 644 |
| `bt-agent.service` | yes (`:849`) | 644 |
| `bt-pan@.service` | yes (`:850`) | 644 |
| `buffer-cleaner.service` | yes (`:845`) | 644 |
| `buffer-cleaner.timer` | yes (`:846`) | 644 |
| `healthbeat.service` | yes (`:851`) | 644 |
| `healthbeat.timer` | yes (`:852`) | 644 |
| `pwnghost-rs.service` | yes (`:837`) | 644 |
| `rsync-zram.service` | yes (`:843`) | 644 |
| `rsync-zram.timer` | yes (`:844`) | 644 |
| `safe-shutdown.service` | yes (`:848`) | 644 |
| `wifi-country.service` | yes (`:840`) | 644 |
| `wlan_keepalive.service` | yes (`:839`) | 644 |
| `zram-data.service` | yes (`:842`) | 644 |
| `zram-log.service` | yes (`:841`) | 644 |

**17 / 17 units covered.** For unit files specifically, the v1 report's claim is correct.

### 2.3 Pipeline B — everything else root executes: STILL OPEN

The overlay contains eleven more files that are read or executed **as root** and receive no absolute
mode. Nine of them are then `chmod +x`'d, which strictly worsens the mode:

| Overlay path | Build.sh treatment | Root consumer | Consequence if world-writable |
|---|---|---|---|
| `usr/local/bin/*.sh` (9 scripts) | `chmod +x` only, `:813` | systemd units above, all root | **root code execution** — 0666→0777 |
| `usr/local/bin/pwnghost-monstart-if-needed` | `chmod +x` only, `:814` | `bettercap.service` `ExecStartPre=` | **root code execution** |
| `lib/systemd/system-shutdown/safe-shutdown.sh` | `chmod +x` only, `:815` | systemd runs every `system-shutdown/` binary as root | **root code execution at every shutdown** |
| `usr/local/bin/bt-pan-connect`, `bt-pan-disconnect` | `chmod +x` only, `:819` | `bt-pan@.service` | **root code execution** |
| `usr/bin/monstart`, `monstop` | `chmod +x` only, `:813` | invoked by monstart-if-needed as root | **root code execution** |
| `etc/update-motd.d/01-motd` | `chmod +x` only, `:823` | `run-parts` via `pam_motd`, as root on every login | **root code execution on login** |
| `etc/udev/rules.d/70-wifi-powersave-off.rules` | **no chmod at all** in the default branch | udevd (root); file contains two `RUN+="/usr/sbin/iw …"` (`:8-9`) | **root code execution** — attacker rewrites `RUN+=` |
| `etc/network/interfaces.d/usb0` | **no chmod at all** | ifupdown as root; `iface` stanzas accept `up <command>` | **root code execution on hotplug** |
| `etc/dnsmasq.d/usb0.conf` | **no chmod at all** | dnsmasq (root); accepts `dhcp-script=` | **root code execution** |
| `etc/logrotate.d/pwnghost-rs` | **no chmod at all** | logrotate as root | logrotate ≥3.18 *skips* group/other-writable configs → **logs silently never rotate** (functional, not privesc) |
| `etc/pwnghost/config.toml` | **no chmod at all** | read by `pwnghost-rs` (root) | attacker controls daemon config |

Note the asymmetry: the `KEEP_PWNAGOTCHI=1` branch **does** install the udev rule correctly with
`install -D -m 644` (`build.sh:712`) — but the default (pwnghost-rs) branch, which is what ships,
does not.

### 2.4 Pipeline A (pi-gen) — systemd units: STILL FULLY OPEN

`pi-gen/stage5/01-runtime-overlay/00-run.sh:34` does the same `rsync -a -K files/ "${ROOTFS_DIR}/"`,
then sets **only** these modes:

- `:36` `chmod 755 …/usr/local/bin/*.sh`  ← absolute, correct
- `:37-38` `chmod 755` bt-pan-connect / bt-pan-disconnect  ← absolute, correct
- `:39` `chmod 755 …/lib/systemd/system-shutdown/safe-shutdown.sh`  ← absolute, correct
- `:44-45` `chmod 600` + `chown root:root` on `usb0.nmconnection`  ← absolute, correct

**There is no chmod of any kind on `files/etc/systemd/system/`.** All fourteen overlay units keep
whatever mode rsync produced:

`bootlog.service`, `bt-agent.service`, `bt-pan@.service`, `buffer-cleaner.service`,
`buffer-cleaner.timer`, `nm-watchdog.service`, `rsync-zram.service`, `rsync-zram.timer`,
`safe-shutdown.service`, `usb-gadget-setup.service`, `usb-net.service`, `wifi-country.service`,
`zram-data.service`, `zram-log.service`.

Also unhandled: `files/etc/NetworkManager/conf.d/99-bt-pan.conf`.

The two units pi-gen writes with in-chroot heredocs — `pwnghost-rs.service`
(`stage5/00-install-pwnghost/00-run.sh:150`) and `wlan_keepalive.service` (`:263`) — are created by
the chroot's own shell under root's umask 022 and therefore land at 644. Those two are fine.

### 2.5 Verdict

| Pipeline | systemd units | root-executed scripts | other root-read configs |
|---|---|---|---|
| B — rebase (ships today) | **fixed** (17/17 at 644) | **open** (13 files, `chmod +x` only) | **open** (udev rule, ifupdown stanza, dnsmasq conf, logrotate conf, config.toml) |
| A — pi-gen | **open** (14 units + 1 NM conf, no chmod) | fixed (absolute `chmod 755`) | `usb0.nmconnection` fixed (600); nothing else present |

**The privilege escalation is PARTIALLY fixed, not fixed.** The v1 report's "resolved" is wrong as a
global statement; it happens to be true for exactly one of the four cells above.

**Minimum correct fix** (not applied — this audit changes no source):

- Pipeline B: add an explicit `chmod 755` (absolute, not `+x`) for the script list at
  `build.sh:813-823`, and `chmod 644` for the udev rule, `interfaces.d/usb0`, `dnsmasq.d/usb0.conf`,
  `logrotate.d/pwnghost-rs`, and `etc/pwnghost/config.toml`.
- Pipeline A: add a `chmod 644` block for the fourteen units + `99-bt-pan.conf` in
  `pi-gen/stage5/01-runtime-overlay/00-run.sh`, mirroring `build.sh:837-853`. Use an explicit named
  list, not a glob — `build.sh:831-836` documents why a glob aborts on the base image's dangling
  `dbus-org.freedesktop.ModemManager1.service` symlink under `set -e`.

---

## 3. Boot-hang gates — VERIFIED STILL IN PLACE

### 3.1 Boot-partition kill-switches

`tools/rebase-jayofelony/bootfiles/pwnghost.conf`:

- `:24` `display=1`
- `:38` `fw_monitor=0` ✅
- `:52` `healer_rebuild=0` ✅

Rationale documented at `:11-16` (the hard hang on both 32- and 64-bit images), with the bisect
procedure at `:72-81`.

The installer **does not clobber an operator's edits**: `build.sh:509-518` installs
`pwnghost.conf` with `install -m 644` only when `$BOOT_MNT/pwnghost.conf` is absent, logging
"Keeping existing pwnghost.conf on boot partition" otherwise.

### 3.2 The daemon honours them

`crates/pwnghost-rs/src/bootcfg.rs`:

- `Default` impl `:84-93` — `fw_monitor: false` (`:88`), `healer_rebuild: false` (`:89`),
  `display: true` (`:87`), `buttons: true` (`:90`).
- Parser `:128-152`; unknown keys ignored (`:147`); unparseable value leaves the default (`:139-141`);
  a missing or unreadable file yields defaults (`:120-123`) — a malformed file cannot prevent boot.
- Aliases accepted: `monitor` → `fw_monitor`, `healer` → `healer_rebuild` (`:144-145`).
- Boot mounts probed `/boot` then `/boot/firmware` (`:35`) — covers both bullseye and bookworm layouts.
- Regression tests: `:224-238` (`defaults_keep_every_sdio_path_disabled`), `:246-260`, `:286-289`.

`crates/pwnghost-rs/src/main.rs`:

- `:512-524` — `begin_trail()` + breadcrumb, then `BootCfg::load()`, **before any subsystem is
  touched**, and the resolved flags are both logged and written to `bootstage.txt`.
- `:551-563` — `if boot_cfg.fw_monitor { … tokio::spawn(fw_patcher::run_monitor(…)) } else { info!("Firmware crash monitor disabled (default; …)") }`, followed by
  `breadcrumb("fw-monitor: decided")`. ✅
- `:726-732` — `agent.set_healing_config(agent::HealingConfig { enable_interface_rebuild: boot_cfg.healer_rebuild, ..Default::default() })`, with a `warn!` if enabled. ✅
- `:662` — display construction additionally gated on `boot_cfg.display`.

Downstream the flag reaches the healer: `crates/agent/src/lib.rs:157-159`
(`set_healing_config` replaces the healer), `crates/agent/src/healing.rs:76`
(`enable_interface_rebuild: false` in `Default`), `:212-220` (the escalation is inside
`if self.config.enable_interface_rebuild`), with tests at `:351-353` and `:372-374`.
`crates/fw-patcher/src/recovery.rs:27` carries the matching note.

**Both gates are intact end to end.**

### 3.3 Search for new unguarded boot-blocking paths

Every subprocess on the startup path is now bounded:

- `check_internet()` — `crates/pwnghost-rs/src/internet.rs:31-51`: Linux `ping` flags
  (`-n -c 1 -W 2 -w 3`, `:34`), plus a 5 s `tokio::time::timeout` (`:32`, `:37`) and
  `kill_on_drop(true)` (`:35`). The Windows-flag regression that caused the 45 s watchdog kills is
  fixed and documented at `:7-30`.
- `detect_supported_channels()` — `main.rs:254-274`: 5 s timeout, `kill_on_drop`, returns `None` on
  any failure.
- Display init — `main.rs:894-902`: wrapped, and a failure sets `display = None` rather than
  aborting. Breadcrumbs bracket it on both sides.
- Watchdog is pinged from a dedicated task, not a `select!` arm (`main.rs:990-1023` and the
  `liveness` module), so a long-but-bounded arm cannot starve it.

**One residual risk, unguarded (flagging, not asserting a live bug):** the bettercap bootstrap loop
at `main.rs:617-650` runs up to 10 attempts, each a blocking `ureq` call whose agent timeout is 10 s
(`crates/bettercap/src/client.rs:45-46`) plus a 2 s sleep between attempts — and it sits **before**
`sd_notify::ready()` at `main.rs:998-1001`. Worst case is ~120 s before `READY=1`.
`tools/rebase-jayofelony/overlay/etc/systemd/system/pwnghost-rs.service` sets `Type=notify` (`:21`)
and `WatchdogSec=45` (`:36`) but **no `TimeoutStartSec=`**, so Debian's `DefaultTimeoutStartSec=90s`
applies. In the common failure mode (bettercap not listening ⇒ connection refused ⇒ instant error)
the loop costs only ~20 s and nothing goes wrong. The 90 s ceiling is only reachable if bettercap
accepts connections but stalls. `After=`/`Wants=bettercap.service` (`:10-11`) is deliberately not a
`Requires=` (`:4-9`), so this is a soft dependency by design. Recommended: add
`TimeoutStartSec=180` to both `pwnghost-rs.service` copies, or move the bootstrap retry loop after
`sd_notify::ready()`.

I found **no new SDIO-touching or unbounded path** added since the gates were introduced.

---

## 4. USB gadget — the two pipelines DISAGREE

### 4.1 Pipeline B (rebase, ships today): plain `g_ether`/RNDIS ✅

- `build.sh:615-630` is a comment block only — **there is no `sed` on `cmdline.txt` for gadget
  modules anywhere in the script.** The base image's own
  `modules-load=dwc2,g_ether` is left byte-for-byte intact. The only `cmdline.txt` edits are the
  `quiet` strip and `loglevel=8 ignore_loglevel` append (`:536-541`).
- The comment records why: *"A previous revision … replaced g_ether with a hand-rolled libcomposite
  NCM+ACM gadget … on the actual test machine, BOTH that NCM gadget AND a from-scratch RNDIS attempt
  enumerated as 'unknown device' … Leaving cmdline.txt untouched here (no sed strip) is the fix."*
- `tools/rebase-jayofelony/overlay/` contains **no** `usb-gadget-setup.sh`, no
  `usb-gadget-setup.service`, no `usb-net.service`, and no libcomposite/configfs code — confirmed by
  full recursive listing and by grepping for `libcomposite|rndis|usb_f_ncm` (only hits are the
  descriptive comments in `dnsmasq.d/usb0.conf:1`, `network/interfaces.d/usb0:1-2`, and diagnostic
  grep patterns in `usr/local/bin/bootlog.sh:36-46`).
- The consumers assume `g_ether`: `overlay/etc/network/interfaces.d/usb0:1-10` sets the device
  static at `10.0.0.2`; `overlay/etc/dnsmasq.d/usb0.conf:6-15` leases `10.0.0.1` to the host with no
  gateway/DNS options. `dnsmasq.service` is enabled at `build.sh:911`.
- `build.sh:219` also records that the `bullseye64` base's `cmdline.txt`/`config.txt` already carry
  `dwc2/g_ether`, same as the 32-bit bases.

**Verdict for the shipping pipeline: confirmed plain `g_ether`/RNDIS, no NCM, no custom
libcomposite gadget.**

### 4.2 Pipeline A (pi-gen): NOT g_ether — hand-rolled configfs RNDIS+ACM ❌

This directly contradicts the v1 report and the project's own stated decision.

- `pi-gen/stage1/00-boot-files/files/cmdline.txt:1` — the full, single line is:

  ```
  console=serial0,115200 console=tty1 root=ROOTDEV rootfstype=ext4 fsck.repair=yes rootwait resize modules-load=dwc2
  ```

  **`modules-load=dwc2` only. There is no `g_ether`.**
- `pi-gen/stage1/00-boot-files/files/config.txt:14-27` sets `dtoverlay=dwc2` and its comment states
  explicitly: *"the actual gadget composition (RNDIS network function + ACM serial console) is built
  via configfs at boot by usb-gadget-setup.service … not the legacy g_ether kernel module"*.
- `pi-gen/stage5/01-runtime-overlay/files/usr/local/bin/usb-gadget-setup.sh` builds the gadget by
  hand: `modprobe libcomposite`/`usb_f_rndis`/`usb_f_acm` (`:27-29`), configfs gadget at
  `/sys/kernel/config/usb_gadget/pwnghost` (`:33`), `idVendor=0x1d6b`/`idProduct=0x0104` (`:42-43`),
  IAD device class (`:48-50`), `functions/rndis.usb0` with fixed MACs (`:63-65`), Microsoft OS
  descriptor `compatible_id=RNDIS` / `sub_compatible_id=5162001` (`:66-68`), `functions/acm.GS0`
  (`:73-74`), gadget-level `os_desc` (`:79-83`), bind to UDC (`:85-90`).
- It is enabled at boot: `usb-gadget-setup.service` (`WantedBy=sysinit.target`,
  `Before=sysinit.target NetworkManager.service usb-net.service`) and `usb-net.service`
  (`Requires=usb-gadget-setup.service`), both enabled at
  `pi-gen/stage5/01-runtime-overlay/00-run.sh:63-67`.
- The stage script's own header (`00-run.sh:9-12`) and `usb-net-setup.sh:3-5,19,24,31` still *claim*
  the g_ether path, so the pi-gen tree is internally inconsistent with itself as well.

So the technical approach the project explicitly abandoned in Pipeline B — a hand-rolled
libcomposite gadget that enumerated as "unknown device" on the real test machine — is still exactly
what Pipeline A ships. If Pipeline A is ever revived, this is a known-bad path that must be
reverted to `modules-load=dwc2,g_ether` first.

---

## 5. What pi-gen needs for a 64-bit arm64 Bullseye image

**Framing correction first:** pi-gen today targets **bookworm**, not bullseye
(`pi-gen/config:38`, and `pi-gen/stage0/prerun.sh:3-6` warns on anything else). An "arm64 bullseye"
pi-gen image is a **two-axis** change: architecture *and* release.

**Already supported elsewhere:** `tools/rebase-jayofelony` handles `bullseye64`/`aarch64` end to end
today — `build.sh:49-52`, `:90-104` (`aarch64-unknown-linux-gnu`), `:236-240` (v2.6.4 arm64 base,
pinned SHA), `:121-127` + `:332-343` (aarch64 binfmt/qemu),
`tools/rebase-jayofelony/Dockerfile.crosscompile:26-116` (arm64 dpkg architecture, aarch64 GCC,
`rustup target add … aarch64-unknown-linux-gnu`, separate per-target `PKG_CONFIG_PATH` at `:63-73`),
`.github/workflows/rebase-jayofelony.yml:101,150-172`. A real artifact exists
(`pwnghost-rs-rebased-pi-zero-2w-bullseye64.img.xz`, 714 MB). **For a 64-bit image today, use
Pipeline B.**

**Blockers to make pi-gen do it:**

| # | Blocker | Evidence | Required change |
|---|---|---|---|
| 1 | `ARCH` is hardcoded and un-overridable | `pi-gen/build.sh:180` `export ARCH=armhf` (no `${ARCH:-…}`), executed *after* `config` is sourced at `:158-161` | `export ARCH=${ARCH:-armhf}`, and `export ARCH=arm64` in `pi-gen/config` |
| 2 | Page-size guard | `pi-gen/build.sh:266-275` aborts an `armhf` build on a non-4 K-page host | resolves itself once `ARCH=arm64` |
| 3 | `arch-test` | `pi-gen/build.sh:277-284` tests `$ARCH` | `Makefile:42-43` and `release.yml`'s QEMU step must register `qemu-aarch64` (rebase's workflow already does, `rebase-jayofelony.yml:101`) |
| 4 | debootstrap mirror is armhf-only | `pi-gen/stage0/prerun.sh:9` bootstraps from `http://raspbian.raspberrypi.com/raspbian/` — Raspbian has no arm64 | point at `http://deb.debian.org/debian` for arm64, plus `archive.raspberrypi.com/debian` for the RPi kernel/firmware, matching upstream pi-gen's arm64 path |
| 5 | apt sources are Raspbian | `pi-gen/stage0/00-configure-apt/files/raspbian.sources` (+ `raspi.sources`) | arm64 variants required |
| 6 | Release guard warns on non-bookworm | `pi-gen/stage0/prerun.sh:3-6` | update if bullseye is genuinely wanted; note the "package pins in stage2/stage3 are tested against bookworm only" caveat |
| 7 | No aarch64 board→triple mapping | `pi-gen/config:19-30` — only armhf/armv7 branches | add an `aarch64-unknown-linux-gnu` branch for `pi-zero-2w` when `ARCH=arm64` |
| 8 | Builder produces no aarch64 artifact | `Dockerfile.builder:86` (`rustup target add` — armhf/armv7 only), `:100-102` (armhf CC/CXX only), `:127-135` (two `cargo build`s, two artifact dirs), `:155` (`wlan_keepalive` for armhf/armv7 only) | port the aarch64 stanzas from `tools/rebase-jayofelony/Dockerfile.crosscompile:26-116` |
| 9 | stage4 hard-fails without it | `pi-gen/stage4/00-install-artifacts/00-run.sh:21-26`, `:40-44` | consequence of #8 |
| 10 | Boot config lacks 64-bit kernel selection | `pi-gen/stage1/00-boot-files/files/config.txt` has no `arm_64bit=1` and no `kernel=kernel8.img` | required on bullseye; bookworm arm64 images set it via the arm64 firmware package |
| 11 | Pi Zero W must be excluded | `tools/rebase-jayofelony/build.sh:90-93` already fails fast on this; pi-gen has **no equivalent guard** | add the same board/arch guard — ARM1176JZF-S cannot boot aarch64 |
| 12 | stage3 nexmon under arm64 | `pi-gen/stage3/00-kernel-nexmon/00-run.sh:36-43` installs the toolchain **inside** the chroot | firmware blobs are built with `gcc-arm-none-eabi` and are CPU-arch-independent, but the arm64 chroot's package set is untested here — see §8 |

Items 1, 4, 5, 8 are the substantive ones. 1 and 8 are mechanical; 4 and 5 mean re-basing stage0 on
Debian proper rather than Raspbian, which is the real work.

---

## 6. Other findings surfaced while auditing

1. **`PWNGHOST_LAB_DIAGNOSTICS` defaults to `1`** (`build.sh:577`), so every image built today ships
   `dtparam=watchdog=on` + `dtoverlay=ramoops` (`:580-596`) and `RuntimeWatchdogSec=15`
   (`:606-613`). Its own comment (`:570-576`) says this is *"not something to ship by default once
   the cause is found."* Still on.
2. **`--log-level debug` is force-injected** into the shipped unit (`build.sh:890`), with a comment
   at `:886-889` marking it explicitly temporary.
3. **The build is not per-invocation isolated.** `RAW_IMG`/`BOOT_MNT`/`ROOT_MNT` are fixed paths
   under `WORK_DIR` (`build.sh:247-249`). The `flock` at `:173-178` mitigates but only within one
   `WORK_DIR`.
4. **The `chmod 644` list is hand-maintained.** Nothing checks that a newly added unit gets added to
   `build.sh:837-853` — precisely the failure recorded at `:854-861`. A `find … -name '*.service' -o -name '*.timer'`-driven list scoped to the overlay tree (not the whole `/etc/systemd/system`) would
   close this permanently.
5. `tools/rebase-jayofelony;C` exists as a stray directory next to `tools/rebase-jayofelony` — looks
   like a shell-quoting accident. Not investigated further.

---

## 7. Corrections to the v1 report

| v1 claim | Status | Correction |
|---|---|---|
| "`build.sh` now explicitly performs `chmod 644` on these paths, **resolving** the privilege-escalation risk." | **Partly wrong** | True for the 17 systemd units in Pipeline B only (`build.sh:837-853`). Pipeline A chmods **zero** of its 14 units. And in Pipeline B, 13 root-executed scripts get only `chmod +x` (which turns 0666 into **0777**), while the udev rule, `interfaces.d/usb0`, `dnsmasq.d/usb0.conf`, `logrotate.d/pwnghost-rs` and `etc/pwnghost/config.toml` get no mode at all. See §2. |
| "My audit of the `v0.1.5-2w` image confirms … the *current* CI-built image artifacts correctly ship `0644` (root:root) for all `etc/systemd/system/` units." | **Unsupportable** | No `v0.1.5-2w` artifact exists in this tree. The only images present are the six `.img.xz` files in `tools/rebase-jayofelony/` (§1.2). No image was mounted or inspected in producing v1 or v2. |
| "`usb-gadget-setup.sh` correctly builds a stable RNDIS gadget **without** using the legacy `g_ether` module" — framed as correct | **Wrong framing** | That script belongs to **pi-gen**, and building the gadget by hand is exactly the approach `build.sh:620-630` records as *abandoned* after it enumerated as "unknown device" on real hardware. It is a divergence, not a feature. See §4.2. |
| "the kernel boot parameters (`cmdline.txt`) still include `modules-load=dwc2,g_ether`" | **False for pi-gen** | `pi-gen/stage1/00-boot-files/files/cmdline.txt:1` contains `modules-load=dwc2` and nothing else. `g_ether` appears only in Pipeline B, via the untouched base image. |
| "`pi-gen/config`: Needs `ARCH=arm64`" | **Incomplete** | Setting it in `config` has no effect: `pi-gen/build.sh:180` hardcodes `export ARCH=armhf` *after* config is sourced. Also missing from v1: the Raspbian debootstrap mirror has no arm64 (§5 item 4), and `Dockerfile.builder` produces no aarch64 artifact so stage4 hard-fails (§5 items 8–9). |
| "`pi-gen/stage1/00-boot-files/files/config.txt`: Kernel configuration must be updated for 64-bit (`kernel8.img`)" | **Correct** | Confirmed — no `arm_64bit=1` / `kernel=` line present. |
| "`Dockerfile.builder`: Needs the `aarch64-linux-gnu` cross-compiler and target" | **Correct but understated** | Also needs `dpkg --add-architecture arm64`, the arm64 `-dev` libs, and a **separate** per-target `PKG_CONFIG_PATH` — see `Dockerfile.crosscompile:63-73` for why a shared one cross-contaminates. |
| "`pwnghost.conf` correctly gates … at `0`" and "`main.rs:551` and `bootcfg.rs` confirm" | **Correct** | Re-verified; exact lines in §3. |
| "No new unguarded paths were found." | **Mostly correct** | Re-verified. One residual risk v1 missed: the pre-`READY=1` bettercap bootstrap loop vs. `DefaultTimeoutStartSec=90s` with no `TimeoutStartSec=` in the unit — §3.3. |
| "**Production:** 64-bit support currently exists *only* in the rebase pipeline" | **Correct** | Confirmed, with an actual 714 MB artifact on disk (§1.2). |

---

## 8. What I could NOT verify

Stated explicitly rather than glossed:

1. **No image was mounted or inspected.** Every mode claim in §2 is derived from build-script source
   + `git ls-files -s` + the first-party failure reports embedded as comments in
   `build.sh:824-861`. The definitive check is
   `ls -l /etc/systemd/system/ /usr/local/bin/ /etc/udev/rules.d/` inside a loop-mounted
   `pwnghost-rs-rebased-pi-zero-2w-2.8.9.img.xz`. That requires Linux loop-mount, unavailable on this
   Windows host.
2. **What mode `rsync -a` actually yields** through Docker Desktop's Windows bind mount is
   environment-dependent (virtiofs vs. 9p, Docker version, drive-sharing settings). The comments at
   `build.sh:824-836` and `:854-861` are the evidence that it has produced world-writable files in
   practice; I could not reproduce it here.
3. **Neither pipeline was executed.** Both need Linux + privileged Docker + loop devices.
4. **The bettercap-bootstrap start-timeout risk (§3.3) is a code-reading inference**, not an
   observed failure. It requires bettercap to accept a connection and then stall; a plain refusal
   fails fast and the loop costs ~20 s.
5. **The nexmon stage under arm64** (§5 item 12) — firmware blobs *should* be CPU-arch-independent,
   but the arm64 chroot's build-dependency availability was not tested.
6. **Whether the current `pwnagotchi-hardened-*` and `pwnghost-rs-rebased-*` images boot** on real
   hardware. `build.sh:220-224` states the `bullseye64` base's real-hardware validation on
   Pi Zero 2W is still pending.
7. **`logrotate`'s exact world-writable-config behaviour on this base image's logrotate version** —
   the group/other-writable skip exists in logrotate ≥3.18 (bullseye ships 3.18.0), but I did not
   confirm the installed version inside the image.

---

## 9. Verification performed

- `cargo check --workspace` — **exit 0**, `Finished \`dev\` profile`. Workspace not broken.
- No source file was modified. The only file written by this task is this document.
