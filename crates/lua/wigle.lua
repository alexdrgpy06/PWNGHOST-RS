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
-- # Why this plugin has to enforce `main.whitelist` itself
-- The Rust capture path gates outbound uploads with `handshake_is_uploadable`
-- (crates/pwnghost-rs/src/main.rs), but that gate sits on the *upload queue*,
-- and this plugin deliberately does not use the queue (see above). So the
-- whitelist never reached it, and a user's own home network -- SSID, BSSID and
-- a **street-level GPS fix** -- was published to wigle.net anyway. That is a
-- strictly worse disclosure than the wpa-sec one the Rust gate fixed, since it
-- discloses physical location, so the same rule is reimplemented here with
-- deliberately identical semantics (see `is_uploadable`). The two must not
-- drift: if `handshake_is_uploadable` changes, change this too.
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
-- `main.whitelist` as written in config.toml, verbatim. Mirrors the Rust
-- side's `&config.main.whitelist`: one flat list that mixes SSID strings and
-- MAC addresses, exactly as real pwnagotchi's `main.whitelist` does.
local whitelist = {}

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

-- `read_config_value` only understands scalars; `main.whitelist` is an array,
-- so it needs its own reader. Returns the entries in order, or an empty table
-- when the key is absent/empty -- which is the same "no whitelist configured"
-- state the Rust side treats as "everything is uploadable".
--
-- Handles both the inline (`whitelist = ["a", "b"]`) and multi-line array
-- forms, and both TOML string flavours (basic `"..."` and literal `'...'`).
-- `.-` spans newlines in a Lua pattern, so the non-greedy capture up to the
-- first `]` picks up a multi-line array intact.
local function read_whitelist()
  local f = io.open(CONFIG_PATH, "r")
  if not f then
    return {}
  end
  local content = f:read("*a")
  f:close()

  -- Slice out [main]'s body the same way read_config_value does. `whitelist`
  -- is a direct key of [main], so it always precedes [main.<sub>] tables and
  -- the "stop at the next line beginning with [" rule is safe here (array
  -- *elements* are quoted strings, never a bare line-leading bracket).
  local section_start = content:find("%[main%]")
  if not section_start then
    return {}
  end
  local body_start = content:find("\n", section_start) or section_start
  local next_section = content:find("\n%[", body_start)
  local body = content:sub(body_start, next_section or #content)

  -- Anchored to a line start (with optional indentation) so the word
  -- "whitelist" inside a comment or a longer key name cannot match.
  local arr = body:match("\n%s*whitelist%s*=%s*%[(.-)%]")
  if not arr then
    return {}
  end

  local out = {}
  for entry in arr:gmatch('"([^"]*)"') do
    out[#out + 1] = entry
  end
  for entry in arr:gmatch("'([^']*)'") do
    out[#out + 1] = entry
  end
  return out
end

-- Normalise a MAC to lowercase colon-separated 2-digit form, or nil if the
-- string is not a MAC.
--
-- This mirrors the `mac_addr` crate's `FromStr` (which is what the Rust gate's
-- `w.parse::<pwncore::MacAddr>()` calls) rather than being merely "close":
-- exactly six colon-separated components, each a non-empty hex number that
-- fits in a u8 -- so "a:b:c:d:e:f" is accepted and equals "0a:0b:...", and
-- case is irrelevant. Normalising both sides reproduces the Rust comparison,
-- which is on parsed values, not on text. `handshake_bssid` arrives already in
-- this exact form (`MacAddr`'s Display is lowercase, colon-separated,
-- zero-padded), but it is normalised too rather than assumed.
local function normalize_mac(s)
  if type(s) ~= "string" then
    return nil
  end
  local octets = {}
  for part in (s .. ":"):gmatch("([^:]*):") do
    if not part:match("^%x+$") then
      return nil
    end
    local n = tonumber(part, 16)
    if not n or n > 255 then
      return nil
    end
    octets[#octets + 1] = string.format("%02x", n)
    if #octets > 6 then
      return nil
    end
  end
  if #octets ~= 6 then
    return nil
  end
  return table.concat(octets, ":")
end

-- The Lua twin of `handshake_is_uploadable` in crates/pwnghost-rs/src/main.rs.
-- Kept rule-for-rule identical, in the same order:
--
--   1. An empty whitelist means "upload everything" -- NOT "allow nothing".
--      Getting this inverted would silently disable the plugin for every user
--      who never set a whitelist, i.e. almost all of them.
--   2. An exact SSID string match blocks. Exact, not substring and not
--      case-insensitive: "Home" must not whitelist "HomeDepot_Guest".
--   3. Any whitelist entry that parses as a MAC is compared against the BSSID.
--      One flat list holds both kinds, so entries that are not MACs simply
--      fail to parse and fall through, exactly as `filter_map(..ok())` does.
--
-- Hidden APs: main.rs passes `hs.ssid.unwrap_or("")`, so "no SSID" reaches Lua
-- as an empty string. It is treated as absent (skip rule 2 and rely on rule 3)
-- to match the Rust side, where a `None` SSID is never string-compared -- the
-- MAC is the only thing such a network could have been whitelisted by.
local function is_uploadable(ssid, bssid)
  if #whitelist == 0 then
    return true
  end

  if ssid and ssid ~= "" then
    for _, entry in ipairs(whitelist) do
      if entry == ssid then
        return false
      end
    end
  end

  local mac = normalize_mac(bssid)
  if mac then
    for _, entry in ipairs(whitelist) do
      if normalize_mac(entry) == mac then
        return false
      end
    end
  end

  return true
end

local function init()
  if initialized then
    return
  end
  initialized = true

  api_key = read_config_value("plugins.wigle", "api_key")
  have_gps = os.execute("command -v gpspipe >/dev/null 2>&1") == true
  -- Read once, like the Rust side, which loads config at startup: a whitelist
  -- edit takes effect on restart, not mid-session, and the two behave the same.
  whitelist = read_whitelist()
  if #whitelist > 0 then
    io.stderr:write(string.format(
      "[wigle] %d whitelist entr(y/ies) loaded from [main].whitelist; matching networks will not be uploaded\n",
      #whitelist))
  end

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

  -- Checked BEFORE the GPS fix is even taken, let alone written down: a
  -- whitelisted network's coordinates must not reach the spool at all, not
  -- merely be withheld at upload time. This is the authoritative gate -- it
  -- sees the raw SSID, before the CSV comma-stripping below can alter it.
  if not is_uploadable(handshake_ssid, handshake_bssid) then
    io.stderr:write(string.format(
      "[wigle] %s (%s) is whitelisted -- not spooling its location for upload\n",
      tostring(handshake_ssid), tostring(handshake_bssid)))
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

-- Remove exactly the `sent` bytes from the head of the spool, preserving
-- anything appended while we were busy.
--
-- A blind truncate would lose rows spooled *during* an upload (a handshake can
-- land at any moment), and those coordinates cannot be recaptured -- so the
-- file is re-read and only the remainder is written back.
local function drop_spooled_prefix(sent)
  local after = io.open(SPOOL_PATH, "r")
  local current = after and after:read("*a") or ""
  if after then
    after:close()
  end
  local remainder = current:sub(#sent + 1)
  local rewrite = io.open(SPOOL_PATH, "w")
  if rewrite then
    rewrite:write(remainder)
    rewrite:close()
  end
end

-- Second, defence-in-depth pass of the whitelist over already-spooled rows.
--
-- `on_handshake` is the authoritative gate and stops whitelisted networks from
-- ever being written down. This one exists because the spool is durable and
-- outlives both the process and this fix: rows spooled by an older build (or
-- before the user added an entry to `main.whitelist`) are sitting on the SD
-- card right now, and without this they would be uploaded on the next link.
--
-- Rows are `MAC,SSID,[WPA],...`; the SSID had commas stripped when it was
-- written, so splitting on comma is sound here, but an SSID that *did* contain
-- a comma will no longer string-match its whitelist entry -- for those, only
-- the MAC form of the entry catches it. That is precisely why the capture-time
-- gate, which sees the raw SSID, is the primary one.
--
-- Returns the rows to upload, and how many were dropped.
local function filter_whitelisted_rows(rows)
  if #whitelist == 0 then
    return rows, 0
  end
  local kept, dropped = {}, 0
  for row in rows:gmatch("[^\n]+") do
    local bssid, ssid = row:match("^([^,]*),([^,]*)")
    if is_uploadable(ssid, bssid) then
      kept[#kept + 1] = row
    else
      dropped = dropped + 1
      io.stderr:write(string.format(
        "[wigle] dropping spooled row for whitelisted %s (%s) instead of uploading it\n",
        tostring(ssid), tostring(bssid)))
    end
  end
  if #kept == 0 then
    return "", dropped
  end
  return table.concat(kept, "\n") .. "\n", dropped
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

  -- Scrub whitelisted networks out of whatever the spool accumulated before
  -- doing anything with it. `rows` (everything read) stays the unit of spool
  -- bookkeeping; `sendable` is what actually leaves the device.
  local sendable, dropped = filter_whitelisted_rows(rows)
  if sendable == "" then
    -- Nothing left to upload: the dropped rows still have to leave the spool,
    -- or they are re-examined and re-logged on every single connectivity tick.
    if dropped > 0 then
      drop_spooled_prefix(rows)
      io.stderr:write(string.format(
        "[wigle] discarded %d whitelisted spooled row(s); nothing to upload\n", dropped))
    end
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
    out:write(sendable)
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

    local _, row_count = sendable:gsub("\n", "")
    if (http_code or ""):match("200") then
      -- Cleared only after a confirmed success, and cleared by the length of
      -- everything READ (`rows`), not of what was sent: the whitelisted rows
      -- filtered out above must go too, or they would be re-read forever.
      drop_spooled_prefix(rows)
      if dropped > 0 then
        io.stderr:write(string.format(
          "[wigle] uploaded %d spooled row(s), discarded %d whitelisted\n", row_count, dropped))
      else
        io.stderr:write(string.format("[wigle] uploaded %d spooled row(s)\n", row_count))
      end
    else
      -- Keeps the whitelisted rows too, for now: they leave on the next
      -- successful drain (or via the `sendable == ""` path). Rewriting the
      -- spool on a failure would risk losing unrelated rows to a partial write
      -- for no benefit, and nothing was disclosed -- the upload did not happen.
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
