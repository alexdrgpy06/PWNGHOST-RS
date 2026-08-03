-- pisugarx plugin: PiSugar battery telemetry, where the board supports it.
--
-- # What this can and cannot do
-- PiSugar's own documentation for the S series states plainly that it "does
-- not support data communication": no I2C address, no fuel-gauge chip, no
-- telemetry of any kind. On a PiSugar S or S Plus, battery percentage is
-- simply not obtainable in software, and any plugin reporting one would be
-- fabricating it. The S is also indistinguishable from "no board attached"
-- over I2C -- because it has no I2C -- so the message below says so honestly
-- rather than claiming a detection it cannot make.
--
-- PiSugar 2 (0x75, IP5209/IP5312) and PiSugar 3 (0x57) do answer, and are
-- read normally.
--
-- # Why detection is one-shot
-- The previous version probed every epoch and wrote a failure line to stderr
-- every epoch. On an S board -- which can never respond -- that meant
-- unbounded log growth into a 50MB RAM-backed mount, forever, plus pointless
-- I2C traffic on a bus the button shares.

local M = { name = "pisugarx", enabled = true }

local I2C_BUS = 1

-- PiSugar 3: battery percentage at 0x2A, power status at 0x02 (bit 7 =
-- external power connected). Confirmed against PiSugar's own I2C datasheet.
-- PiSugar 2: IP5209-class gauge at 0x75. That register is taken from the
-- IP5209 documentation and is UNVERIFIED on hardware -- it sits behind a
-- successful probe of 0x75, so a wrong constant cannot affect an S or a 3.
local BOARDS = {
  { name = "PiSugar 3", addr = "0x57", pct_reg = "0x2A", status_reg = "0x02" },
  { name = "PiSugar 2", addr = "0x75", pct_reg = "0xA4", status_reg = "0x02" },
}
local POWER_SUPPLY_BIT = 0x80

local detected = nil      -- board table once found
local detect_done = false -- true after the one-shot probe, found or not
local i2cget_path = nil

local function detect_i2cget()
  local p = io.popen("command -v i2cget 2>/dev/null")
  if not p then
    return nil
  end
  local out = p:read("*a")
  p:close()
  out = out and out:gsub("%s+$", "") or ""
  return out ~= "" and out or nil
end

local function read_byte(addr, reg)
  local cmd = string.format("i2cget -y %d %s %s 2>/dev/null", I2C_BUS, addr, reg)
  local p = io.popen(cmd)
  if not p then
    return nil
  end
  local out = p:read("*a")
  p:close()
  -- `tonumber(nil, 16)` errors (a base argument requires a real string), so
  -- the no-match case -- device not responding, wrong address -- must be
  -- checked before calling it, not fall through into it.
  local hex = (out or ""):match("0x(%x+)")
  if not hex then
    return nil
  end
  return tonumber(hex, 16)
end

function on_ready()
  detect_done = true
  i2cget_path = detect_i2cget()
  if not i2cget_path then
    io.stderr:write("[pisugarx] i2cget not found on PATH; no battery telemetry\n")
    return true
  end

  for _, board in ipairs(BOARDS) do
    if read_byte(board.addr, board.pct_reg) ~= nil then
      detected = board
      io.stderr:write(string.format(
        "[pisugarx] detected %s at %s, reporting battery each epoch\n",
        board.name, board.addr))
      return true
    end
  end

  io.stderr:write(
    "[pisugarx] PiSugar S series or no board detected: no battery telemetry " ..
    "available (the S series has no I2C at all). Going quiet.\n")
  return true
end

function on_epoch()
  -- No board: no probe, no log line, ever again. That is the whole point --
  -- the old version did both, every epoch, on hardware that cannot answer.
  if not detected then
    if not detect_done then
      on_ready()
    end
    return true
  end

  local percent = read_byte(detected.addr, detected.pct_reg)
  if percent == nil then
    return true
  end
  local status = read_byte(detected.addr, detected.status_reg)
  local charging_str = "unknown"
  if status then
    charging_str = ((status & POWER_SUPPLY_BIT) ~= 0) and "yes" or "no"
  end

  -- Exposed for the display/web layers.
  battery_percent = percent
  battery_charging = charging_str

  io.stderr:write(string.format(
    "[pisugarx] battery=%d%% charging=%s\n", percent, charging_str))
  return true
end

function on_loaded()
  return true
end

return M
