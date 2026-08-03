-- wpa_sec plugin: uploads captured handshakes to wpa-sec.stanev.org and
-- downloads the account's cracked potfile.
--
-- # Why this drains a queue instead of uploading at capture time
-- A pwnagotchi is offline while capturing, by definition. The previous
-- version uploaded once, inside on_handshake -- the exact moment the device
-- is least likely to have connectivity -- with no retry and no record. Every
-- handshake captured while roaming was silently lost from wpa-sec forever.
--
-- Now the Rust capture path enqueues every capture unconditionally, and this
-- plugin drains that queue whenever connectivity actually exists. Queue state
-- is owned by Rust (see crates/pwncore/src/upload_queue.rs) and reached
-- through the `queue_claim` / `queue_report` / `queue_progress` globals;
-- transport stays here because curl has a working TLS stack on-device and the
-- workspace's ureq is deliberately pinned without one.
--
-- Hooks: on_ready, on_internet_available, on_epoch, on_handshake.

local CONFIG_PATH = "/etc/pwnghost/config.toml"
local QUEUE_SERVICE = "wpa-sec"
-- Durable, on the SD card. NOT /var/tmp/pwnghost, which is a 10MB zram mount
-- shared with bettercap's pcap staging.
local POTFILE_DIR = "/var/lib/pwnghost/wpa-sec"
local POTFILE_PATH = POTFILE_DIR .. "/potfile"
local STATUS_PATH = POTFILE_DIR .. "/sync-status.json"
-- Bound each drain so one very large backlog cannot monopolise the link or
-- hold the plugin hook for minutes.
local MAX_PER_DRAIN = 10
-- Minimum seconds between potfile downloads, matching upstream's
-- `download_interval` default.
local DOWNLOAD_INTERVAL = 3600

local initialized = false
local api_key = nil
local api_url = "https://wpa-sec.stanev.org/"
local last_download = 0
local draining = false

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

-- Quote a value for `sh -c`, escaping embedded single quotes the POSIX way.
-- Every value reaching a shell command in this codebase gets quoted, without
-- exception -- api_key and file paths both come from outside this file.
local function shq(s)
  return "'" .. tostring(s):gsub("'", "'\\''") .. "'"
end

local function init()
  if initialized then
    return
  end
  initialized = true

  api_key = read_config_value("plugins.wpa_sec", "api_key")
  api_url = read_config_value("plugins.wpa_sec", "api_url") or api_url

  os.execute("mkdir -p " .. shq(POTFILE_DIR) .. " 2>/dev/null")

  if not api_key or api_key == "" then
    io.stderr:write("[wpa_sec] no api_key under [plugins.wpa_sec]; uploads/downloads disabled\n")
  else
    io.stderr:write("[wpa_sec] ready, draining queue to " .. api_url .. "\n")
  end
end

-- Upload one capture. Returns (http_code, first_line_of_body).
--
-- The body matters: wpa-sec returns HTTP 200 with an error body for an
-- unusable capture, so a 200 alone must never be recorded as success. The
-- classification itself lives in Rust (queue_report), not here.
local function upload(path)
  local body_file = os.tmpname()
  local cmd = string.format(
    "curl -s -m 60 -o %s -w '%%{http_code}' --cookie %s -F %s %s 2>/dev/null",
    shq(body_file),
    shq("key=" .. api_key),
    shq("file=@" .. path),
    shq(api_url)
  )
  local handle = io.popen(cmd)
  local http_code = handle and handle:read("*a") or ""
  if handle then
    handle:close()
  end

  local body = ""
  local bf = io.open(body_file, "r")
  if bf then
    body = bf:read("*l") or ""
    bf:close()
  end
  os.remove(body_file)

  return tonumber((http_code or ""):match("%d+") or "0") or 0, body
end

local function write_status(claimed, uploaded, rejected)
  local f = io.open(STATUS_PATH, "w")
  if not f then
    return
  end
  f:write(string.format(
    '{"last_sync":%d,"uploaded":%d,"rejected":%d,"claimed":%d}\n',
    os.time(), uploaded, rejected, claimed
  ))
  f:close()
end

local function drain()
  if not api_key or api_key == "" or draining then
    return
  end
  draining = true

  -- pcall so an error mid-drain cannot leave `draining` stuck true (which
  -- would silently disable uploads for the rest of the process lifetime) or
  -- leave a stale progress string pinned on the e-ink panel.
  local ok, err = pcall(function()
    local claimed = queue_claim(QUEUE_SERVICE, MAX_PER_DRAIN)
    if not claimed or #claimed == 0 then
      return
    end

    io.stderr:write(string.format("[wpa_sec] draining %d queued capture(s)\n", #claimed))

    local uploaded, rejected = 0, 0
    for i, path in ipairs(claimed) do
      -- A capture whose file has since been deleted is terminal, not a retry.
      local probe = io.open(path, "r")
      if not probe then
        queue_mark(QUEUE_SERVICE, path, "gone", "source file missing")
      else
        probe:close()
        -- Surfaced on the e-ink panel while the drain runs. Goes through the
        -- Rust-owned shared cell, not a bare Lua global -- the display lives
        -- in the main loop and cannot see this plugin's Lua state.
        queue_progress(QUEUE_SERVICE, i, #claimed)
        local code, body = upload(path)
        -- Rust classifies and marks in one call: the rules for "is HTTP 200
        -- actually success" live in exactly one tested place, never mirrored
        -- here where they could drift unnoticed.
        local status = queue_report(QUEUE_SERVICE, path, code, body)
        if status == "done" then
          uploaded = uploaded + 1
        elseif status == "rejected" then
          rejected = rejected + 1
        end
      end
    end

    write_status(#claimed, uploaded, rejected)
    io.stderr:write(string.format(
      "[wpa_sec] drain complete: %d uploaded, %d rejected, %d left pending\n",
      uploaded, rejected, #claimed - uploaded - rejected
    ))
  end)

  -- total == 0 clears the panel status, on every exit path including error.
  queue_progress(QUEUE_SERVICE, 0, 0)
  draining = false

  if not ok then
    io.stderr:write("[wpa_sec] drain failed: " .. tostring(err) .. "\n")
  end
end

-- Download the account potfile and merge it into the durable store.
-- `pwnghost-rs potfile-merge` performs the merge, so the merge logic has
-- exactly one tested implementation (crates/pwncore/src/potfile.rs) rather
-- than a second, untested one written in Lua.
local function download_potfile()
  if not api_key or api_key == "" then
    return
  end
  local now = os.time()
  if last_download > 0 and (now - last_download) < DOWNLOAD_INTERVAL then
    return
  end

  local tmp = os.tmpname()
  local cmd = string.format(
    "curl -s -m 60 -o %s -w '%%{http_code}' --cookie %s %s 2>/dev/null",
    shq(tmp), shq("key=" .. api_key), shq(api_url .. "?api&dl=1")
  )
  local handle = io.popen(cmd)
  local http_code = handle and handle:read("*a") or ""
  if handle then
    handle:close()
  end

  if (http_code or ""):match("200") then
    local ok = os.execute(string.format(
      "pwnghost-rs potfile-merge --input %s --potfile %s >/dev/null 2>&1",
      shq(tmp), shq(POTFILE_PATH)
    ))
    if ok then
      last_download = now
      io.stderr:write("[wpa_sec] merged cracked potfile\n")
    else
      io.stderr:write("[wpa_sec] potfile merge failed\n")
    end
  else
    io.stderr:write(string.format("[wpa_sec] potfile download failed (http=%s)\n",
      tostring(http_code)))
  end
  os.remove(tmp)
end

function on_ready()
  init()
  return true
end

-- Fired on a cadence while online (see InternetTrigger in main.rs). This is
-- the only place uploads happen -- it is the only moment we know the link is
-- actually up.
function on_internet_available()
  init()
  drain()
  download_potfile()
  return true
end

function on_epoch()
  init()
  return true
end

-- Kept so the hook exists, but deliberately does nothing: enqueueing is the
-- Rust capture path's job now, precisely so a capture is recorded whether or
-- not this plugin ran or the link happened to be up.
function on_handshake()
  return true
end
