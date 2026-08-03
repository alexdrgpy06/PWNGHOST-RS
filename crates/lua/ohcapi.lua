-- ohcapi plugin: uploads captured handshakes to onlinehashcrack.com's V2
-- task API.
--
-- # Why this drains a queue
-- Uploading from `on_handshake` meant uploading at the one moment a roaming
-- pwnagotchi is guaranteed to be offline, with no retry and no record -- so
-- captures made while walking were lost. The Rust capture path now enqueues
-- the `.hc22000` path for this service (OnlineHashCrack takes hashcat 22000
-- lines directly, so it wants the hash file, NOT the raw pcap that wpa-sec
-- wants), and this plugin drains that queue when the link is actually up.
--
-- Hooks: on_ready, on_internet_available, on_handshake.

local CONFIG_PATH = "/etc/pwnghost/config.toml"
local TMP_PAYLOAD = "/var/tmp/pwnghost/ohcapi_payload.json"
local QUEUE_SERVICE = "ohcapi"
-- Bound each drain so a large backlog cannot monopolise the link.
local MAX_PER_DRAIN = 10
local draining = false

local initialized = false
local api_key = nil
local receive_email = "yes"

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

  api_key = read_config_value("plugins.ohcapi", "api_key")
  receive_email = read_config_value("plugins.ohcapi", "receive_email") or receive_email

  if not api_key or api_key == "" then
    io.stderr:write("[ohcapi] no api_key configured under [plugins.ohcapi]; handshake uploads disabled\n")
  else
    io.stderr:write("[ohcapi] ready, will upload handshakes to onlinehashcrack.com\n")
  end
end

-- Only characters that can plausibly show up in an API key/hashcat line
-- (quotes, backslashes, control chars) need escaping for our hand-rolled
-- JSON -- there's no JSON library available to Lua 5.4 stdlib here.
local function json_escape(s)
  return (s:gsub('[%c"\\]', function(c)
    if c == '"' then
      return '\\"'
    elseif c == "\\" then
      return "\\\\"
    end
    return string.format("\\u%04x", string.byte(c))
  end))
end

function on_ready()
  init()
  return true
end

-- Enqueueing is the Rust capture path's job now (see upload_queue.rs), so a
-- capture is recorded whether or not this plugin ran or the link was up.
function on_handshake()
  return true
end

-- Upload one already-captured .hc22000 file. Returns the HTTP status code, or
-- nil when the file is unreadable/empty (a terminal condition, not a retry).
local function upload_one(hash_path)
  local f = io.open(hash_path, "r")
  if not f then
    io.stderr:write("[ohcapi] could not read handshake file: " .. tostring(hash_path) .. "\n")
    return nil
  end

  local hashes = {}
  for line in f:lines() do
    if line:match("%S") then
      table.insert(hashes, '"' .. json_escape(line) .. '"')
    end
  end
  f:close()

  if #hashes == 0 then
    io.stderr:write("[ohcapi] no hash lines found in " .. tostring(hash_path) .. "\n")
    return nil
  end

  -- OnlineHashCrack's V2 API takes hashcat 22000-format lines directly, so
  -- no further conversion is needed -- the queued path is already validated
  -- hashcat output from this project's capture pipeline.
  local payload = string.format(
    '{"api_key":"%s","agree_terms":"yes","action":"add_tasks","algo_mode":22000,"hashes":[%s],"receive_email":"%s"}',
    json_escape(api_key), table.concat(hashes, ","), json_escape(receive_email))

  local out = io.open(TMP_PAYLOAD, "w")
  if not out then
    io.stderr:write("[ohcapi] could not write temp payload file " .. TMP_PAYLOAD .. "\n")
    -- Local failure, not the server's verdict: leave it retryable.
    return 0
  end
  out:write(payload)
  out:close()

  local cmd = string.format(
    "curl -s -m 30 -o /dev/null -w '%%{http_code}' -X POST -H 'Content-Type: application/json' --data @%s https://api.onlinehashcrack.com/v2 2>/dev/null",
    TMP_PAYLOAD)

  local handle = io.popen(cmd)
  local http_code = handle and handle:read("*a")
  if handle then
    handle:close()
  end
  os.remove(TMP_PAYLOAD)

  local code = tonumber((http_code or ""):match("%d+") or "0") or 0
  if code == 200 then
    io.stderr:write(string.format("[ohcapi] uploaded %d hash(es) from %s\n", #hashes, hash_path))
  else
    io.stderr:write("[ohcapi] upload failed (http=" .. tostring(code) .. ")\n")
  end
  return code
end

-- Fired on a cadence while online (see InternetTrigger in main.rs). The only
-- moment we know the link is actually up.
function on_internet_available()
  init()

  if not api_key or api_key == "" or draining then
    return true
  end
  draining = true

  -- pcall so an error mid-drain cannot leave `draining` stuck true, which
  -- would silently disable uploads for the rest of the process lifetime.
  local ok, err = pcall(function()
    local claimed = queue_claim(QUEUE_SERVICE, MAX_PER_DRAIN)
    for _, path in ipairs(claimed or {}) do
      local code = upload_one(path)
      if code == nil then
        -- Unreadable or empty hash file: terminal, retrying cannot help.
        queue_mark(QUEUE_SERVICE, path, "gone", "hash file missing or empty")
      else
        -- Rust classifies and marks: no local copy of the rules to drift.
        queue_report(QUEUE_SERVICE, path, code, "http " .. tostring(code))
      end
    end
  end)

  draining = false
  if not ok then
    io.stderr:write("[ohcapi] drain failed: " .. tostring(err) .. "\n")
  end

  return true
end
