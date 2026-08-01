-- auto_tune plugin: Auto-tunes recon/attack timing
-- Hooks are optional globals invoked by the agent's plugin manager.
-- Available globals when a hook runs: `epoch` (number), `status_json` (string).
--
-- This plugin requests a live hop-timing adjustment by setting the
-- `tune_hop_recon_time` global each epoch. The agent's main loop reads it
-- back via `PluginManager::tune_requests()` and applies it through
-- `Personality::apply_tuning()`, clamped into `[min_recon_time,
-- max_recon_time]` -- see `crates/agent/src/plugins.rs` and
-- `crates/agent/src/personality.rs`.

local M = { name = "auto_tune", enabled = true }

local last_signal = nil

local function extract_number(json, field)
  local v = json:match('"' .. field .. '":(%d+)')
  return tonumber(v)
end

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

-- Called when the plugin is first loaded.
function on_loaded()
  return true
end

return M
