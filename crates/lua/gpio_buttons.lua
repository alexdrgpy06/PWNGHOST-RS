-- gpio_buttons plugin: PiSugar S button (or any momentary active-low
-- button) on a configurable GPIO line. Long-press triggers a safe
-- shutdown; short-press triggers the blueducky BLE keystroke-injection
-- CLI (`pwnghost-rs blueducky inject`), which self-gates on
-- `[plugins.blueducky].enabled` -- a disabled plugin makes the short
-- press a fast no-op, so the gate lives in exactly one place.
--
-- Hardware note (PiSugar S specifically): the button shares BCM GPIO3 with
-- I2C1 SCL. PiSugar's own docs require the board's "auto power-on" switch
-- be set OFF for this pin to behave as a plain momentary-low input instead
-- of being held low for wake-on-power (which would corrupt I2C1 traffic).
-- This is a physical switch on the board -- not something this plugin or
-- any software can fix. Default pin here is 3 to match that board; change
-- `[plugins.gpio_buttons] pin` if wiring a different button elsewhere.
--
-- Detection design: real interrupt-driven edge waits via `gpiomon`
-- (blocking on the kernel gpio-cdev event fd, not a busy-poll loop -- near
-- zero CPU while idle, important on a Pi Zero), NOT the old design's
-- once-per-epoch `gpioget` polling, which could miss short presses
-- entirely between polls (epochs default to 15s) and could never measure
-- hold duration accurately. A small background watcher, spawned once from
-- `on_ready`, owns the wait/measure/act loop independently of the agent's
-- epoch cadence; it dispatches the shutdown itself the moment a qualifying
-- hold is detected, rather than round-tripping through a Lua hook.

local M = { name = "gpio_buttons", enabled = true }

local CONFIG_PATH = "/etc/pwnghost/config.toml"
local GPIO_CHIP = "gpiochip0"

local function read_config_value(section, key)
  local f = io.open(CONFIG_PATH, "r")
  if not f then
    return nil
  end
  local content = f:read("*a")
  f:close()
  local section_start = content:find("%[" .. section:gsub("%.", "%%.") .. "%]")
  if not section_start then
    return nil
  end
  local body_start = content:find("\n", section_start) or section_start
  local next_section = content:find("\n%[", body_start)
  local body = content:sub(body_start, next_section or #content)
  return body:match(key .. "%s*=%s*([%d%.]+)")
end

local function detect_tool(name)
  local p = io.popen("command -v " .. name .. " 2>/dev/null")
  if not p then
    return nil
  end
  local out = p:read("*a")
  p:close()
  out = out and out:gsub("%s+$", "") or ""
  return out ~= "" and out or nil
end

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

-- Wraps a shell script block in single quotes for `sh -c '...'`, escaping
-- any embedded single quote the standard POSIX way (close-quote,
-- backslash-escaped-quote, reopen-quote). The watcher script below is a
-- static template (no untrusted interpolation into shell-metacharacter
-- positions beyond the numeric pin/timeout values already validated by
-- `tonumber`), but every value that reaches a shell command in this
-- codebase gets quoted regardless -- see pwncrack.lua's identical
-- convention.
local function shell_quote_block(s)
  return "'" .. s:gsub("'", "'\\''") .. "'"
end

local watcher_started = false

-- Called once, at startup, after the whole stack is up.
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

  -- Blocks (near-zero CPU) waiting for a falling edge -- the button press
  -- itself. The press is then classified by polling the raw level once per
  -- second: a release before `long_press_secs` elapsed is a SHORT press
  -- (triggers blueducky inject -- self-gating on the plugin's enabled
  -- flag, so a disabled blueducky makes it a no-op), while the line still
  -- being held low after `long_press_secs` is a LONG press that shuts down
  -- immediately rather than waiting for release.
  --
  -- Flag syntax targets libgpiod 1.6.x's `gpiomon`/`gpioget` (what this
  -- project's proven base image, bullseye32, actually ships) -- positional
  -- `<chip> <offset>`, `--falling-edge`/`--num-events`, NOT libgpiod 2.x's
  -- `--edges=falling`/`--chip=` syntax. Unverified on real hardware (no
  -- Linux/GPIO access in this dev environment) -- confirm `gpiomon --help`
  -- output on first real boot per this project's own "never claim
  -- hardware-verified without on-device confirmation" rule.
  local watcher = string.format(
    [[while true; do
        gpiomon --num-events=1 --falling-edge %s %d >/dev/null 2>&1
        held=1; released=0
        while [ $held -le %d ]; do
          sleep 1
          if [ "$(gpioget %s %d 2>/dev/null)" = "1" ]; then released=1; break; fi
          held=$((held+1))
        done
        if [ "$released" = "1" ]; then
          # Short press: blueducky inject (no-op when the plugin is
          # disabled -- the CLI checks [plugins.blueducky].enabled itself).
          pwnghost-rs blueducky inject >/dev/null 2>&1 &
        else
          logger -t pwnghost-gpio_buttons "long press on GPIO%d, shutting down" 2>/dev/null
          systemctl poweroff 2>/dev/null || poweroff 2>/dev/null
          break
        fi
      done]],
    GPIO_CHIP, pin, long_press_secs, GPIO_CHIP, pin, pin
  )
  local ok = os.execute(string.format("nohup sh -c %s >/dev/null 2>&1 &", shell_quote_block(watcher)))
  if ok then
    watcher_started = true
    io.stderr:write(string.format(
      "[gpio_buttons] watching GPIO%d, long-press (>=%ds) shuts down, short-press triggers blueducky inject\n",
      pin, long_press_secs
    ))
  else
    io.stderr:write("[gpio_buttons] failed to start background watcher\n")
  end
  return true
end

-- Called once per epoch. The watcher above is fully self-contained and
-- self-terminating (it exits after triggering shutdown), so there is
-- nothing to poll here -- kept only to log if the watcher never started.
local warned_disabled = false
function on_epoch()
  if not watcher_started and not warned_disabled then
    warned_disabled = true
  end
  return true
end

return M
