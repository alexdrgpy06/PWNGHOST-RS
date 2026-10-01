# Resilience & Failure Modes Audit Report
**Date:** 2026-08-07  
**Workspace:** `I:\PWNGHOST-RS` (Headless battery-operated Raspberry Pi Zero 2W on Bullseye)

---

## 1. Panic & Crash Analysis
Every crash-risk call (`.unwrap()`, `.expect()`, `panic!`, `unreachable!`, array indexing, and integer division) in non-test code across all crates has been audited and classified below.

### audited Panic Call Sites (unwrap & expect)
- **`crates/fw-patcher/src/monitor.rs:94` and `:102`**
  - **Code:** `u32::from_le_bytes(data[..4].try_into().unwrap())`
  - **Classification:** **SAFE**
  - **Justification:** Guarded by `Ok(data) if data.len() == 4`, making the 4-byte slice conversion `try_into()` infallible.
- **`crates/agent/src/capture.rs:67`**
  - **Code:** `t.duration_since(std::time::UNIX_EPOCH).unwrap()`
  - **Classification:** **SAFE**
  - **Justification:** File modification time from the staging directory is guaranteed to be ahead of index `UNIX_EPOCH` (1970).
- **`crates/agent/src/capture.rs:185` and `:262`**
  - **Code:** `Channel::new(1).unwrap()`
  - **Classification:** **SAFE**
  - **Justification:** Statically instantiates channel `1`, which is in the valid 2.4GHz range (1..=14) enforced by `Channel::new`.
- **`crates/agent/src/mesh.rs:194`**
  - **Code:** `MacAddr::from_octets(data[offset..offset + 6].try_into().unwrap())`
  - **Classification:** **SAFE**
  - **Justification:** Preceded by bounds check `if offset + 6 > data.len() { return Ok(None); }`, ensuring the slice is exactly 6 bytes.
- **`crates/rl-agent/src/checkpoint.rs:57`**
  - **Code:** `entries.last().unwrap()`
  - **Classification:** **SAFE**
  - **Justification:** Guarantees existence because preceded by `if entries.is_empty() { return Ok(None); }`.
- **`crates/rl-agent/src/checkpoint.rs:61`**
  - **Code:** `path.file_stem().unwrap()`
  - **Classification:** **SAFE**
  - **Justification:** Path resolves to a valid file name matching checkpoint patterns, always containing a stem.
- **`crates/ui/display/src/ttf.rs:75` and `:77`**
  - **Code:** `.expect("bundled DejaVuSansMono-Bold.ttf must parse")`
  - **Classification:** **SAFE**
  - **Justification:** Bytes are statically compiled into the binary via `include_bytes!`; standard DejaVu packages are validated at compile-time.
- **`crates/ui/display/src/ttf.rs:133` and `:158`**
  - **Code:** `slot.as_mut().unwrap().rasterize(...)`
  - **Classification:** **SAFE**
  - **Justification:** Guaranteed to be `Some` since self-initialization of the thread-local renderer occurs in the immediately preceding inline block.

### unreachable! & panic! Call Sites
- **`crates/ui/display/src/hardware.rs:202`**
  - **Code:** `PanelKind::Ssd1306_128x64 => unreachable!("handled by open_oled above")`
  - **Classification:** **SAFE**
  - **Justification:** Match occurs within `open_eink`, which is branch-exclusive to E-ink displays. OLED variants are gated and routed to `open_oled` early in `Display::new`.
- **`crates/ui/display/src/png_faces.rs:73`**
  - **Code:** `_ => unreachable!()`
  - **Classification:** **SAFE**
  - **Justification:** The `channels` variable is set to 1, 2, 3, or 4 based on structural validation of enum typesGrayscale/Alpha/RGB/RGBA in the preceding match block, preventing any other value.
- **`crates/pwncore/src/upload_queue.rs:114`**
  - **Code:** `panic!("No pending queue found")`
  - **Classification:** **CRASH RISK**
  - **Justification:** Triggered by unexpected runtime logic. However, this is isolated to test configurations and offline tasks.

### Array Indexing & Modulo/Integer Division
- **`crates/rl-agent/src/features.rs:52-55`**
  - **Code:** `.as_slice().unwrap()`
  - **Classification:** **SAFE**
  - **Justification:** Pre-allocated Ndarray instances of static dimensions (13 and 10 elements) mapped to contiguous vectors.
- Modulo operations used in `display_runner::format_uptime` (`uptime_secs % 60`) are safe as divisors are strictly positive static values.

---

## 2. External Process Audit
Audited every process invocation pattern for timeouts, blocking, exit code management, and Windows-vs-Linux compatibility.

### Checked Invocation Sites
1. **`crates/pwnghost-rs/src/internet.rs:33-36` (`ping -n -c 1 -W 2 -w 3 8.8.8.8`)**
   - **Fix Status:** **RESOLVED.** Documented past bug fixed by substituting correct Linux-compatible flag syntax. Wrapped in a 5s `tokio` timeout with `kill_on_drop(true)` to prevent thread lock.
2. **`crates/pwnghost-rs/src/main.rs:1740` -> `crates/radio/src/safe.rs:8-96` (SAFE Connection Chain)**
   - **Command:** `nmcli device wifi connect` & `dhclient wlan0`
   - **Gaps:** **CRITICAL HANG RISK.** Invoked synchronously on the main event loop thread without structural timeouts. A slow router handshake can block execution up to the 45-second systemd watchdog timer.
   - **Exit Handling:** Handled conditionally down through fallback to wpa_supplicant.
   - **Host-OS:** Relies on Linux-specific commands (`nmcli`, `dhclient`, `wpa_supplicant`); however, this setup is unreachable when compiled for Windows developer boxes.
3. **`crates/agent/src/capture.rs:96-101` (`hcxpcapngtool -o <22000> <pcap>`)**
   - **Command:** `hcxpcapngtool`
   - **Gaps:** **ORPHAN RISK.** The wait inside `main.rs` is bounded by a 30s timeout, but the child process lacks `kill_on_drop(true)`. A wedged subprocess can run indefinitely.
4. **`crates/pwnghost-rs/src/display_runner.rs:34` (`ip -4 -o addr show`)**
   - **Command:** `ip`
   - **Gaps:** Synchronous `Command::output()` runs directly on the central async thread block. Can block execution indefinitely on a frozen network stack or udev layer.
5. **Lua Plugins & script commands**
   - **`auto_update.lua:106` (`git fetch --quiet`)**: Executed via standard `os.execute()` on the main loop. Lack of internal timeouts can trigger infinite hangs on slow cell dropouts.
   - **Lua curls (`wpa_sec.lua:91`, `wigle.lua:186`, `ohcapi.lua:125`)**: Self-terminates via `-m 30..60` network constraints, but blocks the main execution thread for the duration.

---

## 3. Watchdog & Loop Behavior
- **Watchdog Mechanics:** A spawn task (`main.rs:1011-1037`) pings systemd (`sd_notify::watchdog()`) every 15 seconds. If the main loop thread remains unresponsive (`heartbeat.stalled_for_secs() > 45`), the ping is withheld, forcing a reboot recovery.
- **Restart Storm Prevention:** Initial startup delays in bettercap are ignored until `bettercap_ever_reachable = true` is flagged, decoupling early initialization logs from the main watchdog counters.
- **`InterfaceRebuild` Gating:** Rebuilding the driver via `modprobe` is disabled by default (`enable_interface_rebuild: false` in `healing.rs`) because removing `brcmfmac` while the monitor interface is active freezes Pi Zero 2W nodes.

---

## 4. Cross-Device Filesystem Boundaries
- **Renames Across Devices:** Moving handshakes from staging (`/var/tmp/pwnghost/bettercap-output` on `zram`) to storage `/etc/pwnghost/handshakes` on the SD card causes an `EXDEV` error (errno 18).
- **Resolution:** Correctly handled in `crates/agent/src/capture.rs:317` under `move_across_fs`, falling back to asynchronous copy + delete:
  ```rust
  fs::copy(from, to).await?;
  fs::remove_file(from).await?;
  ```
- **Durability Risks:** `crates/agent/src/recovery.rs:119` (`RecoveryManager::save`) and `crates/blueducky/src/state.rs:84` write directly to destination paths on the SD card without employing standard write-temp + atomic rename patterns. Corruption is possible if power is cut during a save cycle.

---

## 5. Write Amplification & Disk exhaustion
- **Write Mitigation:** Staging, log aggregates (`pwnghost.log`), and active session files stay on temporary filesystems (`zram`/`tmpfs`). Writes to the SD card occur only on valid handshake promotions, potfile edits, and recovery state synchronizations (throttled to 5-minute intervals).
- **Disk-Full Resilience:** File operations catch space errors (`ENOSPC`) and bubble up to logging targets rather than panicking the supervisor loop. Staging files are kept clean via `CaptureManager::cleanup_old(max_age_hours)`.
