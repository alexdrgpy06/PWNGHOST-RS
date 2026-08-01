# BlueDucky: BLE HID Keystroke Injection — Design

Date: 2026-07-31
Status: Approved (design + amendments: success counter, phone-first targets, YouTube payload)

## What it is

A Bluetooth "rubber ducky" built into PWNGHOST-RS. A button press (or WebUI
trigger) scans for nearby Bluetooth devices, cycles through connectable
targets, and injects keystrokes via HID-over-L2CAP (the classic BlueDucky
technique) — by default opening YouTube (rickroll) on the target. The last
action + a persistent success counter are shown in the e-ink panel sector
that previously displayed "AUTO", and in the WebUI.

This is an opt-in, explicitly offensive capability for an already offensive
device (pwnagotchi). Gated behind `[plugins.blueducky].enabled = false` by
default.

## Architecture

One new lib crate, `crates/blueducky`, invoked as a **subcommand of the
existing `pwnghost-rs` binary** (`pwnghost-rs blueducky scan|inject|status`).
No new binary, no Dockerfile.builder change, no stage4 install change — the
daemon binary already ships to `/usr/local/bin/pwnghost-rs`.

### crates/blueducky modules

- `hid.rs` — HID boot-keyboard report encoder. ASCII → (modifier, keycode)
  table covering letters/digits/punctuation needed for URLs; DuckyScript
  subset parser: `STRING <text>`, `ENTER`, `DELAY <ms>`, `GUI` (Win/Home
  key, opens launcher/search on Android). Pure functions, unit-tested.
- `smart.rs` — target scoring + cycling. **Phone-first**: name hints
  (android/iphone/pixel/galaxy/huawei/xiaomi/redmi/phone) score highest,
  keyboards next, generic lowest; +RSSI bonus; +prior-success bonus;
  cooldown penalty. Round-robin pick over the sorted list, skip targets in
  cooldown. `max_targets` cap.
- `state.rs` — persistent state at `/var/tmp/pwnghost/blueducky.json`:
  `success_count`, `last_action`, `last_target`, `last_time_unix`,
  `cycle_index`, `last_error`. Single source for e-ink + WebUI.
- `inject.rs` — `#[cfg(target_os = "linux")]` raw L2CAP (AF_BLUETOOTH,
  BTPROTO_L2CAP) via `libc`: connect PSM 0x11 (interrupt), write HID report
  bytes with inter-keystroke delays. Ports BlueDucky's Python socket flow.
  **Not executable from the Windows dev box — hardware path validated
  on-device (project rule: never claim hardware-verified without
  on-device confirmation).**
- `cli.rs` — `run_cli()`: loads config via `config::load_config(path)`,
  reads `[plugins.blueducky]` options (`payload`, `scan_seconds`,
  `cooldown_secs`, `max_targets`), **checks `enabled` itself** (single
  source of truth — Lua/WebUI never re-implement the gate). `inject`:
  pause WiFi link (reuse `radio::wifi::set_link_state` via the radio
  crate), `radio::bluetooth::scan_devices`, score, pick next, inject,
  update state, resume WiFi.

### Integration points

1. **CLI** — `Args` in `pwnghost-rs/src/main.rs` gains
   `#[command(subcommand)] cmd: Option<BlueduckyCli>`; `main()` dispatches
   to `blueducky::run_cli` before daemon init and returns.
2. **Button** — `crates/lua/gpio_buttons.lua` watcher: after the falling
   edge, poll release; released before `long_press_secs` = short press →
   run `pwnghost-rs blueducky inject`. Long press still = safe shutdown.
   CLI self-gates on `enabled` (disabled → immediate no-op exit).
3. **E-ink** — `main.rs` display loop, mode slot `(225,109)`: `MANU` when
   manual; else if blueducky state fresh (<60s) show action code
   `RL{count}` (success) or `ERR` (failed inject), capped at `RL99` to fit
   the slot; else `AUTO`. Count comes from `success_count` — the
   persistent counter. Added to `DisplaySnap` for dirty detection.
4. **WebUI** — `crates/ui/web/src/api.rs`:
   - `GET /api/blueducky` → state JSON (counter, last target, last time).
   - `POST /api/blueducky/trigger` → spawn `std::env::current_exe()`
     `blueducky inject` detached → 202.
   - `index.html`: small status card + trigger button (polls
     `/api/blueducky`).
5. **Config** — `default_plugins()` in `schema.rs`: `blueducky` opt-in,
   `enabled: false`, options `payload` (default YouTube rickroll URL),
   `scan_seconds: 8`, `cooldown_secs: 60`, `max_targets: 10`. Same in
   `defaults.toml` + stage5 shipped `config.toml`.

### Coexistence with bt_tether / WiFi

Same BlueZ adapter, profiles multiplex — no PAN teardown. The inject scan
briefly pauses the monitor interface (`ip link set ... down/up`) via the
same primitive the agent's `RadioManager::pause_for_bt_scan` uses, since
BCM43436B0 shares the radio between WiFi and BT.

### Success definition

"Successful rickroll" = L2CAP connect + full payload write completed
without error (no visual confirmation possible over the wire; noted in the
CLI output and state as `last_error` on failure).

## Testing

- `hid.rs`: report encoding for every table char, shift handling,
  DuckyScript parse (STRING/ENTER/DELAY/GUI, unknown directive error).
- `smart.rs`: phone scores above keyboard above generic; RSSI ordering;
  round-robin advance; cooldown skip; max_targets cap.
- `state.rs`: load/save round-trip, increment persists.
- Gate: `cargo test --workspace --lib` stays green (191 + new).
- L2CAP path: compile-checked via `cfg(linux)`; runtime validated on
  device, never claimed from dev box.

## Out of scope (ponytail)

- No BR/EDR pairing flow beyond BlueZ defaults (BlueDucky's unauthenticated
  HID path is the point — pairing would defeat it).
- No multi-payload library; one `payload` option. Add a payload-file list
  when the user asks for variety.
- No scheduling/auto-fire; button + WebUI only.
