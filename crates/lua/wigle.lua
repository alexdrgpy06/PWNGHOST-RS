-- wigle plugin: uploads discovered WiFi networks to wigle.net for
-- wardriving crowdsourcing.
--
-- # Why this spools ROWS, not file paths
-- The other upload plugins queue a path to a capture file and upload that
-- file later. wigle cannot work that way: it uploads neither the pcap nor the
-- hash file, but a CSV row built from a **live gpsd fix taken at the moment of
-- capture**. That fix does not exist any more by the time a queue drains
-- hours later at home, and this plugin refuses to fabricate coordinates (see
-- the note in `init`). Queuing a file path would therefore either lose the
-- location or invent one.
--
-- So the row -- with its real coordinates and real timestamp -- is appended to
-- a durable spool at capture time, and only the *upload* is deferred to
-- `on_internet_available`. That is the same offline-capture/online-later fix
-- the other plugins got, applied to the artifact wigle actually sends.
--
-- Hooks: on_ready, on_handshake, on_internet_available.

local CONFIG_PATH = "/etc/pwnghost/config.toml"
local TMP_CSV = "/var/tmp/pwnghost/wigle_upload.csv"
-- Durable: on the SD card, not the 10MB zram data mount. A spool that does
-- not survive a power cut defeats the entire point of spooling.
local SPOOL_DIR = "/var/lib/pwnghost/wigle"
local SPOOL_PATH = SPOOL_DIR .. "/spool.csv"
-- WigleWifi CSV preamble. Written only into the assembled upload, never into
-- the spool, so the spool stays a plain list of data rows.
local CSV_HEADER =
  "WigleWifi-1.4,appRelease=1.0,model=pwnghost-rs,release=1.0,device=pwnghost,display=headless,board=RaspberryPi,brand=pwnghost\n" ..
  "MAC,SSID,AuthMode,FirstSeen,Channel,RSSI,CurrentLatitude,CurrentLongitude,AltitudeMeters,AccuracyMeters,Type\n"
local uploading = false

local initialized = false
local api_key = nil
local have_gps = false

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

  return body:match(key .. '%s*=%s*"([^"]*)"') or body:match(key .. "%s*=%s*([%d%.]+)")
end

local function init()
  if initialized then
    return
  end
  initialized = true

  api_key = read_config_value("plugins.wigle", "api_key")
  have_gps = os.execute("command -v gpspipe >/dev/null 2>&1") == true

  if not api_key or api_key == "" then
    io.stderr:write("[wigle] no api_key configured under [plugins.wigle]; uploads disabled\n")
    return
  end

  -- Real wigle uploads need a per-AP GPS fix (bettercap's .gps.json/
  -- .geo.json sidecar files); this project only tracks AP *counts*
  -- (status_json's aps_found/aps_seen), not individual records, and has no
  -- GPS daemon wired up anywhere Lua can reach. The only real per-AP data
  -- available here at all is BSSID/SSID for networks that actually
  -- yielded a handshake (via on_handshake's globals) -- everything
  -- discovered-but-not-cracked is invisible to this plugin. We refuse to
  -- fabricate GPS coordinates, channel, or encryption details for a
  -- WigleWifi CSV row, so a row is only ever uploaded when a real fix is
  -- obtainable from `gpspipe` (a gpsd client) at the moment of capture.
  if have_gps then
    io.stderr:write("[wigle] ready; will upload handshake-captured networks with a live gpsd fix (gpspipe found)\n")
  else
    io.stderr:write("[wigle] gpspipe/gpsd not found; no real GPS source available, uploads will be skipped rather than faked\n")
  end
end

local function get_gps_fix()
  local handle = io.popen("gpspipe -w -n 10 2>/dev/null")
  if not handle then
    return nil
  end
  local out = handle:read("*a")
  handle:close()

  for line in out:gmatch("[^\n]+") do
    local lat = line:match('"lat":(%-?[%d%.]+)')
    local lon = line:match('"lon":(%-?[%d%.]+)')
    if lat and lon then
      return lat, lon
    end
  end
  return nil
end

function on_ready()
  init()
  return true
end

function on_handshake()
  init()

  if not api_key or api_key == "" or not have_gps then
    return true
  end

  local lat, lon = get_gps_fix()
  if not lat or not lon then
    io.stderr:write("[wigle] no live GPS fix; skipping upload for " .. tostring(handshake_ssid) ..
      " rather than fabricate coordinates\n")
    return true
  end

  local now = os.date("!%Y-%m-%d %H:%M:%S")
  -- AuthMode is inferred, not fabricated: only WPA/WPA2/WPA3-PSK networks
  -- produce a crackable 4-way handshake, so "[WPA]" is a safe generic tag;
  -- channel/RSSI are left blank since this build has no real source for
  -- them at handshake time.
  --
  -- Commas in an SSID would shift every later column, so they are stripped --
  -- the SSID is attacker-controlled and this is a positional CSV.
  local ssid = tostring(handshake_ssid):gsub("[,\r\n]", " ")
  local row = string.format(
    "%s,%s,[WPA],%s,,,%s,%s,,,WIFI\n", handshake_bssid, ssid, now, lat, lon)

  -- Append to the durable spool. The upload happens later, when there is
  -- actually a link; the fix has to be recorded NOW because it is gone by then.
  os.execute("mkdir -p '" .. SPOOL_DIR .. "' 2>/dev/null")
  local spool = io.open(SPOOL_PATH, "a")
  if not spool then
    io.stderr:write("[wigle] could not append to spool " .. SPOOL_PATH .. "\n")
    return true
  end
  spool:write(row)
  spool:close()

  io.stderr:write(string.format("[wigle] spooled %s (%s) at %s,%s\n",
    ssid, tostring(handshake_bssid), lat, lon))
  return true
end

-- Fired on a cadence while online (see InternetTrigger in main.rs). Uploads
-- every spooled row in one CSV, then clears the spool -- but only on a
-- confirmed 200, so a failed upload keeps the rows for the next attempt
-- rather than discarding wardriving data that cannot be recaptured.
function on_internet_available()
  init()

  if not api_key or api_key == "" or uploading then
    return true
  end

  local spool = io.open(SPOOL_PATH, "r")
  if not spool then
    return true
  end
  local rows = spool:read("*a") or ""
  spool:close()
  if rows:match("^%s*$") then
    return true
  end

  uploading = true
  local ok, err = pcall(function()
    local out = io.open(TMP_CSV, "w")
    if not out then
      io.stderr:write("[wigle] could not write temp csv file " .. TMP_CSV .. "\n")
      return
    end
    out:write(CSV_HEADER)
    out:write(rows)
    out:close()

    local cmd = string.format(
      "curl -s -m 60 -o /dev/null -w '%%{http_code}' -H 'Authorization: Basic %s' -H 'Accept: application/json' -F 'donate=false' -F 'file=@%s;type=text/csv' https://api.wigle.net/api/v2/file/upload 2>/dev/null",
      api_key, TMP_CSV)

    local handle = io.popen(cmd)
    local http_code = handle and handle:read("*a")
    if handle then
      handle:close()
    end
    os.remove(TMP_CSV)

    local _, row_count = rows:gsub("\n", "")
    if (http_code or ""):match("200") then
      -- Cleared only after a confirmed success. Note rows spooled *during*
      -- this upload would be lost by a blind truncate, so remove exactly what
      -- was sent by rewriting whatever arrived since.
      local after = io.open(SPOOL_PATH, "r")
      local current = after and after:read("*a") or ""
      if after then
        after:close()
      end
      local remainder = current:sub(#rows + 1)
      local rewrite = io.open(SPOOL_PATH, "w")
      if rewrite then
        rewrite:write(remainder)
        rewrite:close()
      end
      io.stderr:write(string.format("[wigle] uploaded %d spooled row(s)\n", row_count))
    else
      io.stderr:write(string.format(
        "[wigle] upload failed (http=%s), keeping %d spooled row(s) for retry\n",
        tostring(http_code), row_count))
    end
  end)

  uploading = false
  if not ok then
    io.stderr:write("[wigle] upload failed: " .. tostring(err) .. "\n")
  end
  return true
end
