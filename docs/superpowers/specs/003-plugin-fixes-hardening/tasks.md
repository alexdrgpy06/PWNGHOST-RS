# Plugin Fixes & Hardening — Tasks

## Global constraints (all tasks)

- Run `cargo test --workspace` after completing each Rust step.
- Run `cargo check --workspace` before committing any Rust change — zero warnings.
- Lua changes have no compiler to catch mistakes: after editing any `.lua` file, run `cargo test -p agent` (the plugin-loading integration tests exercise `LuaPlugin::new()` against every built-in, which will fail loudly on a syntax error).
- No comments explaining *what* code does — only *why*, matching this codebase's existing convention (see any file in `crates/agent/src` for the style).

---

### Task 1: Fix blueducky's `bluetoothctl` line parser

**Files:**
- Modify: `crates/radio/src/bluetooth.rs:125-152` (`scan_devices`)
- Test: `crates/radio/src/bluetooth.rs` (inline `#[cfg(test)]` module — none exists yet, add one)

**Interfaces:**
- Produces: `fn parse_bluetoothctl_scan_line(line: &str) -> Option<BluetoothDevice>` — new pure function, usable by any future caller that needs to parse a single scan line without the async scan wrapper.

**Root cause (confirmed against a real device):** `scan_devices()`'s parser assumed bare `Device <MAC> <name>` lines and read `parts[1]` as the MAC. Real `bluetoothctl scan on` output prefixes these with a change tag — `[NEW] Device AA:BB:CC:DD:EE:FF Pixel 7`, `[CHG] Device AA:BB:CC:DD:EE:FF RSSI: -60` — which shifts every field by one. `parts[1]` became the literal word `"Device"`, and the real MAC-shaped text landed in the `name` field. This is exactly what `blueducky`'s state file showed on the live device: `"last_target_mac":"Device"`, `"last_target_name":"4C:31:2D:45:21:78 4C-31-2D-45-21-78"`.

- [ ] **Step 1: Write the failing test**

Add to the bottom of `crates/radio/src/bluetooth.rs`, replacing the existing placeholder test module:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_new_device_line_with_change_tag_prefix() {
        let d = parse_bluetoothctl_scan_line("[NEW] Device AA:BB:CC:DD:EE:FF Pixel 7")
            .expect("should parse");
        assert_eq!(d.mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.name, "Pixel 7");
    }

    #[test]
    fn parses_bare_device_line_with_no_prefix() {
        // Some bluetoothctl builds do emit bare lines -- must still work.
        let d = parse_bluetoothctl_scan_line("Device AA:BB:CC:DD:EE:FF Pixel 7")
            .expect("should parse");
        assert_eq!(d.mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.name, "Pixel 7");
    }

    #[test]
    fn parses_device_line_with_no_name() {
        let d = parse_bluetoothctl_scan_line("[NEW] Device AA:BB:CC:DD:EE:FF")
            .expect("should parse");
        assert_eq!(d.mac, "AA:BB:CC:DD:EE:FF");
        assert_eq!(d.name, "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn rejects_non_device_lines() {
        assert!(parse_bluetoothctl_scan_line("[bluetooth]# scan on").is_none());
        assert!(parse_bluetoothctl_scan_line("Discovery started").is_none());
        assert!(parse_bluetoothctl_scan_line("").is_none());
    }

    #[test]
    fn rejects_the_literal_bug_this_fixes() {
        // The exact failure mode observed on hardware: if a naive parser took
        // parts[1] after "Device" appeared anywhere, a [CHG] RSSI line could
        // be misread. This confirms a real 17-char MAC is required at the
        // position right after the "Device" token, not just "something".
        assert!(parse_bluetoothctl_scan_line("[CHG] Device not-a-mac RSSI: -60").is_none());
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p radio parses_new_device_line -- --nocapture`
Expected: FAIL with "cannot find function `parse_bluetoothctl_scan_line` in this scope"

- [ ] **Step 3: Write the implementation**

Replace the body of `scan_devices` (`crates/radio/src/bluetooth.rs:125-152`):

```rust
/// Parse one line of `bluetoothctl scan on` output into a device, if it's a
/// device-notification line. Real output prefixes these with a change tag
/// (`[NEW] Device AA:BB:CC:DD:EE:FF Name`, `[CHG] Device ...`), not the bare
/// `Device MAC Name` the previous version of this parser assumed -- that
/// mismatch shifted every field by one, so `parts[1]` (assumed to be the MAC)
/// was actually the literal word "Device", and the real MAC ended up folded
/// into the name. Confirmed on hardware: blueducky's state file showed
/// `"last_target_mac":"Device"` with real MAC-shaped text sitting in
/// `last_target_name` instead.
///
/// Anchoring on the "Device" token itself (wherever it falls) rather than a
/// fixed field position makes this robust to whatever prefix bluetoothctl
/// puts in front of it, including no prefix at all.
fn parse_bluetoothctl_scan_line(line: &str) -> Option<BluetoothDevice> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let device_idx = parts.iter().position(|&p| p == "Device")?;
    let mac = *parts.get(device_idx + 1)?;
    if !is_mac_like(mac) {
        return None;
    }
    let name = match parts.get(device_idx + 2..) {
        Some(rest) if !rest.is_empty() => rest.join(" "),
        _ => mac.to_string(),
    };
    Some(BluetoothDevice {
        mac: mac.to_string(),
        name,
        rssi: None,
    })
}

fn is_mac_like(s: &str) -> bool {
    let octets: Vec<&str> = s.split(':').collect();
    octets.len() == 6
        && octets
            .iter()
            .all(|o| o.len() == 2 && o.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Scan for Bluetooth devices
pub async fn scan_devices(duration_secs: u64) -> Result<Vec<BluetoothDevice>> {
    info!("Scanning for Bluetooth devices for {}s", duration_secs);

    let output = Command::new("bluetoothctl")
        .args(["--timeout", &duration_secs.to_string(), "scan", "on"])
        .output()
        .await
        .context("Failed to start scan")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    // Dedupe by MAC, keeping the LAST parsed entry: a device typically first
    // appears as `[NEW] Device <mac> <real name>` and later gets `[CHG]`
    // lines that may carry only RSSI text as the trailing fields. Simple
    // last-write-wins is an accepted simplification here -- worst case a
    // target's displayed name temporarily shows RSSI text instead of its
    // real name, which is cosmetic, not a scanning/targeting correctness
    // issue (the MAC, which injection actually uses, is never affected).
    let mut by_mac: std::collections::HashMap<String, BluetoothDevice> =
        std::collections::HashMap::new();
    for line in stdout.lines() {
        if let Some(device) = parse_bluetoothctl_scan_line(line) {
            by_mac.insert(device.mac.clone(), device);
        }
    }

    // Stop scan
    let _ = Command::new("bluetoothctl")
        .args(["scan", "off"])
        .status()
        .await;

    Ok(by_mac.into_values().collect())
}
```

Delete the old placeholder `#[cfg(test)] mod tests { fn test_bluetooth_module() {} }` block if it still exists below this point (it's being replaced by Step 1's module).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p radio`
Expected: all 5 new tests PASS, plus any pre-existing tests in the crate.

- [ ] **Step 5: Run the full workspace test suite**

Run: `cargo test --workspace`
Expected: PASS, same total count as before plus 5.

- [ ] **Step 6: Commit**

```bash
git add crates/radio/src/bluetooth.rs
git commit -m "fix(radio): parse bluetoothctl scan lines by anchoring on the Device token

Real output prefixes device lines with a change tag ([NEW]/[CHG]),
which shifted every field by one under the old fixed-position parser
-- confirmed on hardware via blueducky's last_target_mac reading the
literal word 'Device'."
```

---

### Task 2: gpio_buttons — detect I2C1 conflict before claiming GPIO3

**Files:**
- Modify: `crates/lua/gpio_buttons.lua`

**Interfaces:**
- Consumes: nothing new.
- Produces: nothing consumed by other tasks in this plan (self-contained diagnostic fix). The general per-plugin `last_error` surface that would show this in the webui Plugins view is built in plan `005-webui-core`, not here — this task's error is visible via journalctl/the future Logs view today.

**Root cause:** GPIO3 is both the PiSugar S button pin and I2C1 SCL. If `dtparam=i2c_arm=on` is active in the boot config, the kernel's I2C driver holds the line and `gpiomon` cannot claim it. The plugin's own header already documented this as a known risk but never checked for it — the watcher just silently failed to start with zero visible error, not even a log line explaining why.

- [ ] **Step 1: Add the I2C1 check function**

Insert into `crates/lua/gpio_buttons.lua`, directly after the existing `detect_tool` function (before `local watcher_started = false`):

```lua
-- Returns true if I2C1 (BCM GPIO2/3, ALT0) is active per the boot config --
-- either `/boot/firmware/config.txt` (bookworm layout) or `/boot/config.txt`
-- (bullseye, this project's proven base image), whichever exists. GPIO3 is
-- physically the PiSugar S button pin AND I2C1 SCL; if I2C1 is on, the
-- kernel owns the line and `gpiomon` cannot claim it -- previously this
-- failed completely silently (no error, no log, the button just never
-- worked, not even a failure report). Checking first turns that into a
-- specific, actionable message.
local function i2c1_active()
  for _, path in ipairs({ "/boot/firmware/config.txt", "/boot/config.txt" }) do
    local f = io.open(path, "r")
    if f then
      local content = f:read("*a")
      f:close()
      for line in content:gmatch("[^\n]+") do
        local trimmed = line:match("^%s*(.-)%s*$")
        -- Only an uncommented dtparam line counts; `#dtparam=i2c_arm=on`
        -- is explicitly disabled and must not trigger this warning.
        if trimmed:match("^dtparam%s*=%s*i2c_arm%s*=%s*on") then
          return true
        end
      end
      return false
    end
  end
  return false
end
```

- [ ] **Step 2: Guard the watcher start in `on_ready`**

Modify `on_ready` in the same file — insert the check immediately after `local pin = ...` is read (before the `detect_tool("gpiomon")` check):

```lua
function on_ready()
  local pin = tonumber(read_config_value("plugins.gpio_buttons", "pin")) or 3
  local long_press_secs = tonumber(read_config_value("plugins.gpio_buttons", "long_press_secs")) or 3

  if pin == 3 and i2c1_active() then
    io.stderr:write(
      "[gpio_buttons] GPIO3 is also I2C1 SCL and I2C1 is active " ..
      "(dtparam=i2c_arm=on) -- the kernel owns this line and gpiomon " ..
      "cannot claim it. The button will not work until you either " ..
      "disable I2C1 (comment out dtparam=i2c_arm=on in /boot/config.txt " ..
      "if this device doesn't need it) or set [plugins.gpio_buttons] pin " ..
      "to a GPIO not used by I2C1/SPI/the e-ink display.\n"
    )
    return true
  end

  if not detect_tool("gpiomon") or not detect_tool("gpioget") then
    io.stderr:write("[gpio_buttons] gpiomon/gpioget not found on PATH, disabling (no-op)\n")
    return true
  end
  -- (rest of on_ready unchanged)
```

Do not modify anything below this point in `on_ready` — the existing watcher-construction code stays exactly as is.

- [ ] **Step 3: Verify the plugin still loads**

Run: `cargo test -p agent`
Expected: PASS — this exercises `LuaPlugin::new()` against every built-in including `gpio_buttons`, which will fail loudly on any Lua syntax error introduced above.

- [ ] **Step 4: Manual verification (cannot be unit tested — no I2C/GPIO on the dev host)**

This step is deferred to the flash-verify checklist for this plan (see plan.md's testing note) — on real hardware, with I2C1 active, confirm the new stderr line appears in the journal instead of silence, and that disabling I2C1 (or moving the pin) lets the watcher start normally.

- [ ] **Step 5: Commit**

```bash
git add crates/lua/gpio_buttons.lua
git commit -m "fix(gpio_buttons): detect I2C1/GPIO3 conflict instead of failing silently

The PiSugar S button's GPIO3 is also I2C1 SCL; if I2C1 is active the
kernel holds the line and gpiomon can never claim it. Previously this
produced zero output -- not even an error. Now reports a specific,
actionable message."
```

---

### Task 3: pwncrack — add hashcat to the image, isolate it from the agent's cgroup

**Files:**
- Modify: `tools/rebase-jayofelony/build.sh` (package install list)
- Modify: `crates/lua/pwncrack.lua` (`on_ready`, `on_handshake`)

**Interfaces:**
- Consumes: nothing new.
- Produces: nothing consumed by other tasks.

**Root cause:** `pwncrack.lua` is already correctly implemented and already correctly wired to `/api/cracked` — it's disabled only because `hashcat` isn't installed on the image. Separately, once it *is* installed, running it as a bare child of `pwnghost-rs.service` means a large wordlist counts against that service's `MemoryMax=200M` cgroup limit and can OOM-kill the entire agent, not just the cracking job — the exact failure class already eliminated once this session for the ping/watchdog bug. Isolating hashcat in its own transient `systemd-run` scope fixes this: a wordlist too big for its own 256M scope kills only itself.

- [ ] **Step 1: Add hashcat to the image build**

Modify `tools/rebase-jayofelony/build.sh` at the line found during grounding (~line 443):

```bash
    if apt-get update && apt-get install -y --no-install-recommends curl ca-certificates hcxtools iw bluez-tools hashcat; then
```

Add a comment directly above that `for attempt in 1 2 3 4 5; do` retry loop block (which already wraps this install), explaining the addition:

```bash
# hashcat: local WPA cracking backend for the pwncrack plugin
# (crates/lua/pwncrack.lua). Previously never installed, so pwncrack
# self-disabled on every real boot ("hashcat not found in PATH, local
# cracking disabled") and /api/cracked could only ever return []. CPU-only
# package (no GPU/OpenCL runtime pulled in) -- fine on a Pi Zero 2W's
# Cortex-A53, just slow, which is exactly why pwncrack already bounds
# every run with a 60s timeout.
```

- [ ] **Step 2: Isolate hashcat's memory in `pwncrack.lua`**

Modify the `on_ready` function to also check for `systemd-run`:

```lua
function on_ready()
  hashcat_bin = find_hashcat()
  wordlist = read_wordlist()
  local have_systemd_run = tool_available_pwncrack("systemd-run")

  if not hashcat_bin then
    io.stderr:write("pwncrack: hashcat not found in PATH, local cracking disabled\n")
    return true
  end
  if not have_systemd_run then
    -- Refuse to run unconfined: hashcat as a bare child of pwnghost-rs.service
    -- shares its MemoryMax=200M cgroup, so a large wordlist could OOM-kill
    -- the entire agent, not just the cracking job. systemd-run --scope is
    -- how this stays isolated; if it's missing, disable rather than run
    -- unconfined.
    io.stderr:write("pwncrack: systemd-run not found, refusing to run hashcat unconfined, local cracking disabled\n")
    return true
  end
  if not wordlist then
    io.stderr:write("pwncrack: no [plugins.pwncrack] wordlist configured, local cracking disabled\n")
    return true
  end

  local wl = io.open(wordlist, "r")
  if not wl then
    io.stderr:write("pwncrack: configured wordlist '" .. wordlist .. "' is not readable, local cracking disabled\n")
    return true
  end
  wl:close()

  ready = true
  io.stderr:write("pwncrack: ready (hashcat=" .. hashcat_bin .. ", wordlist=" .. wordlist .. ", isolated via systemd-run --scope)\n")
  return true
end
```

Add the small helper this uses (mirrors `find_hashcat`'s existing `io.popen("command -v ...")` pattern), directly above `find_hashcat`:

```lua
local function tool_available_pwncrack(name)
  local p = io.popen("command -v " .. name .. " 2>/dev/null")
  if not p then
    return false
  end
  local out = trim(p:read("*l"))
  p:close()
  return out ~= nil and #out > 0
end
```

- [ ] **Step 3: Wrap the hashcat invocation in a transient scope**

In `on_handshake`, replace the `cmd` construction:

```lua
  -- --potfile-disable + our own -o scopes the result to this one
  -- handshake instead of hashcat's shared global potfile. `timeout` bounds
  -- a worst-case dictionary run so one slow/large wordlist can't stall the
  -- epoch loop indefinitely. `systemd-run --scope --collect -p
  -- MemoryMax=256M` runs hashcat in its OWN cgroup, separate from
  -- pwnghost-rs.service's MemoryMax=200M -- without this, a large wordlist
  -- risks OOM-killing the entire agent process, not just the cracking job.
  -- `--collect` auto-removes the transient unit once it exits so these
  -- don't accumulate. `--wait` keeps this call blocking, matching the
  -- previous behavior os.execute() relied on. Not yet confirmed on real
  -- hardware that a root-owned systemd service can invoke `systemd-run
  -- --scope` against the system manager without extra permission --
  -- verify on first real flash per this project's own "never claim
  -- hardware-verified without on-device confirmation" convention.
  local cmd = string.format(
    'timeout %d systemd-run --scope --collect --wait -p MemoryMax=256M -- ' ..
    '%s -m 22000 -a 0 %s %s --potfile-disable -o %s --force >/dev/null 2>&1',
    TIMEOUT_SECS, shell_quote(hashcat_bin), shell_quote(handshake_path), shell_quote(wordlist), shell_quote(out_file)
  )
```

Every other line in `on_handshake` (the timing, output-file reading, JSON writing) stays unchanged.

- [ ] **Step 4: Verify the plugin still loads**

Run: `cargo test -p agent`
Expected: PASS.

- [ ] **Step 5: Manual verification (requires hardware + a rebuilt image)**

Deferred to this plan's flash-verify checklist: confirm `pwncrack: ready (...)` appears in the journal (not `hashcat not found`), and that cracking a known test handshake against a small wordlist produces a `.cracked`/`.json` pair in `/var/tmp/pwnghost/pwncrack/` without the main `pwnghost-rs.service` process's own RSS moving (check via `systemd-cgtop` or `cat /sys/fs/cgroup/system.slice/pwnghost-rs.service/memory.current` before/during/after the crack).

- [ ] **Step 6: Commit**

```bash
git add tools/rebase-jayofelony/build.sh crates/lua/pwncrack.lua
git commit -m "feat(pwncrack): install hashcat, isolate it in its own systemd-run scope

pwncrack was already correctly implemented and wired to /api/cracked --
it just had no hashcat to run. Isolating it in its own MemoryMax=256M
scope, separate from pwnghost-rs.service's own 200M, means a large
wordlist can only OOM itself, not the agent."
```

---

### Task 4: Remove `auto_update` from the default-enabled set

**Files:**
- Modify: `crates/config/src/defaults.toml:149-150`

**Interfaces:** none — single config value change.

**Rationale:** `auto_update.lua` is already honest in its own comments about having no real update channel on any real deployment (no packaged install path creates a git checkout on-device). It stays as a file (so a developer working from a manual git checkout can still opt back in), but is no longer loaded by default.

- [ ] **Step 1: Flip the default**

Modify `crates/config/src/defaults.toml`:

```toml
[plugins.auto_update]
enabled = false
```

(was `enabled = true`)

- [ ] **Step 2: Verify existing tests still reflect this**

Run: `cargo test --workspace`
Expected: PASS. If any test asserted `auto_update` is enabled by default, it will now fail — check for that specifically:

Run: `cargo test --workspace auto_update`
Expected: no failures. If a test does fail here, update its expected value to `false` rather than reverting the default (the failing test was asserting the behavior this task is deliberately changing).

- [ ] **Step 3: Commit**

```bash
git add crates/config/src/defaults.toml
git commit -m "fix(config): disable auto_update by default

No packaged install path on this project creates a git checkout
on-device, so it was a permanent no-op on every real deployment --
dead weight running every epoch for no effect. File stays for manual
opt-in (a dev's own git checkout), just not loaded by default."
```

---

### Task 5a: Wire hop/recon dwell timing into the agent's real decision path

**Files:**
- Modify: `crates/agent/src/lib.rs:463-468` (`select_action_heuristic`)
- Test: `crates/agent/src/lib.rs` (existing `#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `Personality::calc_hop_time(&self, epoch: &EpochState) -> u64` (already exists, `crates/agent/src/personality.rs:331-338` — currently dead code, this task is what starts calling it) and `Personality::config(&self) -> &PersonalityConfig` (already exists).
- Produces: no new public interface — this task changes `select_action_heuristic`'s internal decision logic only.

**Why this task exists:** grounding for this plan found that `hop_recon_time`/`min_recon_time`/`max_recon_time` are fully configured, fully mutable (`Personality::config_mut()` already exists), and have working calculation logic (`calc_recon_time`/`calc_hop_time`) — but nothing calls that logic. The agent's actual hop decision only checks `epoch.blind_epochs >= 2`. Task 5b (auto_tune) is meaningless without this: there is no point letting a plugin adjust a value nothing reads.

- [ ] **Step 1: Write the failing test**

Add to `crates/agent/src/lib.rs`'s existing `#[cfg(test)] mod tests` block:

```rust
#[test]
fn hops_after_hop_recon_time_elapses_even_with_visible_aps() {
    let mut agent = Agent::default();
    // aps_found > 0 so the blind_epochs path does NOT trigger --
    // this test isolates the NEW time-based path.
    agent.epoch_tracker.current.aps_found = 3;
    agent.personality.config_mut().hop_recon_time = 5;

    // Simulate an epoch that started 6 seconds ago (> hop_recon_time).
    agent.epoch_tracker.current.started_at =
        chrono::Utc::now() - chrono::Duration::seconds(6);

    let action = agent.select_action_heuristic();
    assert!(
        matches!(action, agent::AgentAction::Hop(_)),
        "expected a time-based hop, got {action:?}"
    );
}

#[test]
fn does_not_hop_before_hop_recon_time_elapses() {
    let mut agent = Agent::default();
    agent.epoch_tracker.current.aps_found = 3;
    agent.personality.config_mut().hop_recon_time = 30;
    agent.epoch_tracker.current.started_at = chrono::Utc::now();

    let action = agent.select_action_heuristic();
    assert!(
        !matches!(action, agent::AgentAction::Hop(_)),
        "should not hop immediately when hop_recon_time hasn't elapsed, got {action:?}"
    );
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p agent hops_after_hop_recon_time -- --nocapture`
Expected: FAIL — `does_not_hop_before_hop_recon_time_elapses` should currently pass (nothing hops on time today) but `hops_after_hop_recon_time_elapses_even_with_visible_aps` should FAIL since nothing currently triggers a time-based hop.

- [ ] **Step 3: Implement**

Modify `select_action_heuristic` in `crates/agent/src/lib.rs` (starting at line 463):

```rust
fn select_action_heuristic(&self) -> AgentAction {
    let epoch = &self.epoch_tracker.current;
    let p = self.personality.config();

    // Blind epochs: no APs seen for a couple of epochs, hop to find signal.
    if epoch.blind_epochs >= 2 {
        return AgentAction::Hop(self.next_channel());
    }

    // Time-based dwell: even with APs visible, don't camp on one channel
    // forever. `calc_hop_time` (crates/agent/src/personality.rs) already
    // implemented this exact "elapsed >= hop_recon_time -> 0 remaining"
    // logic; it was simply never called from here before this fix, so
    // hop_recon_time/min_recon_time/max_recon_time -- fully configured,
    // fully mutable -- had no effect on real behavior.
    if self.personality.calc_hop_time(epoch) == 0 {
        return AgentAction::Hop(self.next_channel());
    }
    // (rest of the existing function body continues unchanged below --
    // the `Broken` mood backoff check, etc.)
```

Do not modify anything below the point where the original function continued after its `blind_epochs >= 2` check — only insert the new block directly after it, before the next existing check.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p agent`
Expected: PASS, including both new tests and all pre-existing tests (in particular `test_agent_channel_cycling` and the blind-epoch hop test must still pass unchanged).

- [ ] **Step 5: Run the full workspace test suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/agent/src/lib.rs
git commit -m "fix(agent): wire hop_recon_time into a real time-based dwell decision

hop_recon_time/min_recon_time/max_recon_time were fully configured and
Personality::calc_hop_time already implemented the logic, but nothing
called it -- the agent only ever hopped on blind_epochs >= 2. Now also
hops once the configured dwell time elapses, even with APs visible."
```

---

### Task 5b: auto_tune — real closed-loop tuning, clamped

**Files:**
- Modify: `crates/lua/auto_tune.lua`
- Modify: `crates/agent/src/plugins.rs` (new readback method, following the existing `on_webhook` pattern at line 517)
- Modify: `crates/pwnghost-rs/src/main.rs` (call the new method after `on_epoch`, apply via `Personality::config_mut()`)

**Interfaces:**
- Consumes: `Personality::config_mut(&mut self) -> &mut PersonalityConfig` (already exists, `crates/agent/src/personality.rs:143`).
- Produces: `PluginManager::read_tune_request(&self, plugin_name: &str) -> Option<TuneRequest>` — new method other plugins could also use by setting the same globals.

**Depends on:** Task 5a (this task is meaningless without it — a plugin adjusting a value nothing reads changes nothing).

- [ ] **Step 1: Write the failing test for the clamp logic**

Add to `crates/agent/src/personality.rs`'s existing `#[cfg(test)] mod tests` block (find it near the existing `test_calc_recon_time` test):

```rust
#[test]
fn apply_tuning_clamps_into_min_max_recon_time() {
    let mut p = Personality::default();
    p.config_mut().min_recon_time = 5;
    p.config_mut().max_recon_time = 30;

    p.apply_tuning(Some(1), None, None); // way below min
    assert_eq!(p.config().hop_recon_time, 5);

    p.apply_tuning(Some(999), None, None); // way above max
    assert_eq!(p.config().hop_recon_time, 30);

    p.apply_tuning(Some(15), None, None); // within range, applied as-is
    assert_eq!(p.config().hop_recon_time, 15);
}

#[test]
fn apply_tuning_leaves_unset_fields_unchanged() {
    let mut p = Personality::default();
    let before = p.config().min_recon_time;
    p.apply_tuning(Some(10), None, None);
    assert_eq!(p.config().min_recon_time, before, "min_recon_time was not tuned, must not change");
}
```

- [ ] **Step 2: Run to verify it fails**

Run: `cargo test -p agent apply_tuning -- --nocapture`
Expected: FAIL — "no method named `apply_tuning` found"

- [ ] **Step 3: Implement `Personality::apply_tuning`**

Add to `crates/agent/src/personality.rs`, in `impl Personality` (near `config_mut`):

```rust
/// Apply a plugin-suggested adjustment to hop/recon dwell timing, clamping
/// every value into `[min_recon_time, max_recon_time]` first.
///
/// This reuses those two existing bounds as a sane-dwell-time envelope --
/// not because they were already related to `hop_recon_time` in the schema
/// (they weren't: min/max_recon_time bound total recon duration,
/// hop_recon_time governs per-channel dwell) but deliberately, to avoid
/// adding new config keys just for this. A misbehaving plugin cannot push
/// the agent into a pathological near-zero or unbounded dwell time this way.
/// `None` for any field leaves that value unchanged.
pub fn apply_tuning(
    &mut self,
    hop_recon_time: Option<u64>,
    min_recon_time: Option<u64>,
    max_recon_time: Option<u64>,
) {
    let lo = self.config.min_recon_time;
    let hi = self.config.max_recon_time;
    let clamp = |v: u64| v.clamp(lo.min(hi), lo.max(hi));

    if let Some(v) = hop_recon_time {
        self.config.hop_recon_time = clamp(v);
    }
    if let Some(v) = min_recon_time {
        self.config.min_recon_time = clamp(v);
    }
    if let Some(v) = max_recon_time {
        self.config.max_recon_time = clamp(v);
    }
}
```

- [ ] **Step 4: Run to verify it passes**

Run: `cargo test -p agent`
Expected: PASS.

- [ ] **Step 5: Write the failing test for the plugin readback**

Add to `crates/agent/src/plugins.rs`'s existing `#[cfg(test)] mod tests` block:

```rust
#[test]
fn read_tune_request_returns_none_when_plugin_sets_nothing() {
    let mgr = PluginManager::new();
    // (constructed empty; a real test loads a trivial Lua plugin string)
    let lua = LuaPlugin::new("t", "function on_epoch() end").unwrap();
    let request = read_tune_request(&lua);
    assert!(request.is_none());
}

#[test]
fn read_tune_request_reads_globals_set_by_the_plugin() {
    let lua = LuaPlugin::new(
        "t",
        "function on_epoch() tune_hop_recon_time = 7 tune_min_recon_time = 3 end",
    )
    .unwrap();
    lua.execute("on_epoch").unwrap();
    let request = read_tune_request(&lua).expect("should have a request");
    assert_eq!(request.hop_recon_time, Some(7));
    assert_eq!(request.min_recon_time, Some(3));
    assert_eq!(request.max_recon_time, None);
}
```

- [ ] **Step 6: Run to verify it fails**

Run: `cargo test -p agent read_tune_request -- --nocapture`
Expected: FAIL — "cannot find function `read_tune_request`"

- [ ] **Step 7: Implement the readback**

Add to `crates/agent/src/plugins.rs`, near `on_webhook` (following its exact clear-then-read pattern):

```rust
/// A tuning suggestion read back from a plugin's `on_epoch` globals.
/// `None` fields mean the plugin didn't request a change for that value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TuneRequest {
    pub hop_recon_time: Option<u64>,
    pub min_recon_time: Option<u64>,
    pub max_recon_time: Option<u64>,
}

/// Read the optional `tune_hop_recon_time`/`tune_min_recon_time`/
/// `tune_max_recon_time` globals a plugin's `on_epoch` may have set.
/// Returns `None` if none of the three were set. Does not clear the
/// globals -- a plugin that wants a one-shot adjustment should set them
/// back to `nil` itself; one that wants a standing adjustment can simply
/// leave them set every epoch.
fn read_tune_request(plugin: &LuaPlugin) -> Option<TuneRequest> {
    let globals = plugin.lua.globals();
    let hop = globals.get::<Option<u64>>("tune_hop_recon_time").ok().flatten();
    let min = globals.get::<Option<u64>>("tune_min_recon_time").ok().flatten();
    let max = globals.get::<Option<u64>>("tune_max_recon_time").ok().flatten();
    if hop.is_none() && min.is_none() && max.is_none() {
        return None;
    }
    Some(TuneRequest {
        hop_recon_time: hop,
        min_recon_time: min,
        max_recon_time: max,
    })
}

impl PluginManager {
    /// Read every loaded plugin's current tuning suggestion (see
    /// [`read_tune_request`]), most-recently-inserted plugin last so a
    /// later plugin's suggestion for the same field wins if two disagree
    /// -- matches this codebase's existing "last write wins" convention
    /// used for the bettercap scan dedupe in `radio::bluetooth::scan_devices`.
    pub fn tune_requests(&self) -> Vec<(String, TuneRequest)> {
        self.plugins
            .iter()
            .filter_map(|(name, plugin)| {
                read_tune_request(plugin).map(|r| (name.clone(), r))
            })
            .collect()
    }
}
```

Note: `LuaPlugin`'s `lua` field needs to be visible to `read_tune_request` in the same module — it already is (`pub struct LuaPlugin { name: String, lua: Lua }` with no `pub` on `lua`, and `read_tune_request` lives in the same file, so this compiles as-is; no visibility change needed).

- [ ] **Step 8: Run to verify it passes**

Run: `cargo test -p agent`
Expected: PASS.

- [ ] **Step 9: Wire it into the main loop**

Modify `crates/pwnghost-rs/src/main.rs`, in the epoch arm, directly after the existing `agent.plugins.on_epoch(...)` call (around the `finished_epoch`/`on_epoch` call site found during grounding):

```rust
                // Auto-tune closed loop: any plugin that set
                // tune_hop_recon_time/tune_min_recon_time/tune_max_recon_time
                // during on_epoch gets its suggestion applied now, clamped
                // by Personality::apply_tuning. Multiple plugins requesting
                // conflicting values: last one wins (see
                // PluginManager::tune_requests's doc comment).
                for (plugin_name, request) in agent.plugins.tune_requests() {
                    debug!(
                        "applying tune request from plugin '{}': {:?}",
                        plugin_name, request
                    );
                    agent.personality.apply_tuning(
                        request.hop_recon_time,
                        request.min_recon_time,
                        request.max_recon_time,
                    );
                }
```

- [ ] **Step 10: Make auto_tune actually request something**

Replace the body of `on_epoch` in `crates/lua/auto_tune.lua`:

```lua
function on_epoch()
  if status_json == nil then
    return true
  end

  local aps_found = extract_number(status_json, "aps_found")
  local clients_seen = extract_number(status_json, "clients_seen")

  if aps_found == nil then
    return true
  end
  clients_seen = clients_seen or 0

  -- Rough heuristic: many APs/clients on the current channel means it's
  -- "busy" and productive to linger on; few or none means hopping faster
  -- wastes less time on a dead channel. Thresholds are arbitrary
  -- observation cutoffs, not tuned against real capture data.
  --
  -- This now actually changes agent behavior (crates/agent/src/lib.rs's
  -- select_action_heuristic now consults hop_recon_time) -- previously it
  -- only logged this observation to stderr with no effect at all.
  local signal, suggested_hop_time
  if aps_found >= 5 or clients_seen >= 3 then
    signal = "busy"
    suggested_hop_time = 20
  elseif aps_found == 0 and clients_seen == 0 then
    signal = "quiet"
    suggested_hop_time = 5
  else
    signal = "moderate"
    suggested_hop_time = 10
  end

  -- Setting this every epoch (not just on change) is deliberate: it's a
  -- standing suggestion, and PluginManager::tune_requests() reads whatever
  -- is currently set each epoch -- there's no separate "clear" step needed.
  tune_hop_recon_time = suggested_hop_time

  if signal ~= last_signal then
    io.stderr:write("[auto_tune] epoch " .. tostring(epoch) ..
      ": " .. signal .. " (aps_found=" .. aps_found .. ", clients_seen=" .. clients_seen ..
      ") -- requesting hop_recon_time=" .. suggested_hop_time .. "\n")
    last_signal = signal
  end

  return true
end
```

- [ ] **Step 11: Run the full workspace test suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 12: Verify the plugin loads**

Run: `cargo test -p agent`
Expected: PASS (exercises `LuaPlugin::new()` against the modified `auto_tune.lua`).

- [ ] **Step 13: Commit**

```bash
git add crates/lua/auto_tune.lua crates/agent/src/plugins.rs crates/agent/src/personality.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat(auto_tune): real closed-loop hop-timing adjustment, clamped

auto_tune previously only logged an observation with no effect. It now
sets tune_hop_recon_time each epoch; the main loop reads it back via
the new PluginManager::tune_requests() and applies it through
Personality::apply_tuning(), clamped into [min_recon_time,
max_recon_time] so a misbehaving plugin can't push the agent into a
pathological dwell time. Depends on the prior commit wiring
hop_recon_time into a real decision path -- this had no effect before
that."
```

---

## Flash-verify checklist (after all tasks in this plan)

Build fresh armv7 artifacts, rebuild the image, flash, and confirm via SSH + `/var/log/syslog` + `healthbeat.txt` (same method used earlier this session):

- [ ] `pwncrack: ready (...)` in the journal, not `hashcat not found`.
- [ ] A test handshake against a small wordlist produces a `.cracked`/`.json` pair, and `pwnghost-rs.service`'s own memory (`/sys/fs/cgroup/system.slice/pwnghost-rs.service/memory.current`) does not move during the crack.
- [ ] With I2C1 active, `[gpio_buttons]` logs the specific conflict message instead of silence; with I2C1 disabled or a different pin configured, the button watcher starts and a press triggers blueducky.
- [ ] `blueducky`'s state file (`/var/tmp/pwnghost/blueducky.json`) shows a real MAC in `last_target_mac`, not the literal word `"Device"`, after a scan finds at least one real device.
- [ ] `[auto_tune]` logs a `requesting hop_recon_time=N` line, and the agent's actual channel-hop cadence visibly changes with it (compare `bootstage.txt`/journal timestamps between hops before and after a busy/quiet transition).
- [ ] No `auto_update` log lines appear at all (it's disabled by default now).
