# WebUI Core Additions — Tasks

## Global constraints (all tasks)

- Run `cargo test --workspace` after every Rust step.
- `crates/ui/web/src/api.rs` and `crates/pwnghost-rs/src/main.rs` are the only two files that ever construct `AppState` field values from live agent state — this task set follows that existing boundary (`ui-web` does not gain a dependency on the `agent` crate; anything agent-shaped crosses into `ui-web`'s `AppState` pre-serialized as `serde_json::Value` or a plain type, exactly like every existing field already does).
- After any `templates/index.html` change, manually open the page in a browser (or `curl localhost:8080/` and diff) — there is no HTML/JS test harness in this project; a syntax error in inline `<script>` fails silently in the browser console, not at build time.

---

### Task 1: `plugin_last_error` readback

**Files:**
- Modify: `crates/agent/src/plugins.rs`

**Interfaces:**
- Produces: `PluginManager::last_error(&self, plugin_name: &str) -> Option<String>`.

- [ ] **Step 1: Write the failing tests**

Add to `crates/agent/src/plugins.rs`'s existing `#[cfg(test)] mod tests`:

```rust
#[test]
fn last_error_reads_nothing_when_unset() {
    let mut mgr = PluginManager::new();
    let plugin = LuaPlugin::new("t", "function on_ready() end").unwrap();
    mgr.plugins.insert("t".to_string(), plugin);
    assert_eq!(mgr.last_error("t"), None);
}

#[test]
fn last_error_reads_what_the_plugin_set() {
    let mut mgr = PluginManager::new();
    let plugin = LuaPlugin::new("t", "plugin_last_error = 'boom'").unwrap();
    mgr.plugins.insert("t".to_string(), plugin);
    assert_eq!(mgr.last_error("t"), Some("boom".to_string()));
}

#[test]
fn last_error_returns_none_for_unknown_plugin() {
    let mgr = PluginManager::new();
    assert_eq!(mgr.last_error("nope"), None);
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p agent last_error -- --nocapture`
Expected: FAIL — "no method named `last_error`"

- [ ] **Step 3: Implement**

Add to `impl PluginManager` in `crates/agent/src/plugins.rs`, near `list_plugins`:

```rust
/// Read the `plugin_last_error` global a plugin may have set on itself.
/// Mirrors the `on_webhook`/tune-request global-readback convention already
/// used elsewhere in this file, but deliberately STICKY -- never
/// auto-cleared before a hook call, since this answers "what's the last
/// thing that went wrong with this plugin", not "what did this specific
/// call return". A plugin that wants to clear it sets
/// `plugin_last_error = nil` itself.
pub fn last_error(&self, plugin_name: &str) -> Option<String> {
    let plugin = self.plugins.get(plugin_name)?;
    plugin
        .lua
        .globals()
        .get::<Option<String>>("plugin_last_error")
        .ok()
        .flatten()
}
```

- [ ] **Step 4: Run to verify success**

Run: `cargo test -p agent`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/agent/src/plugins.rs
git commit -m "feat(agent): PluginManager::last_error() reads a plugin's sticky error global"
```

---

### Task 2: Copy plugin errors into shared `AppState` each epoch

**Files:**
- Modify: `crates/ui/web/src/api.rs` (`AppState.plugin_errors` field)
- Modify: `crates/pwnghost-rs/src/main.rs`

**Interfaces:**
- Consumes: `PluginManager::last_error` (Task 1), `PluginManager::list_plugins() -> Vec<String>` (already exists).
- Produces: `AppState.plugin_errors: HashMap<String, String>`.

- [ ] **Step 1: Add the field**

Modify `AppState` in `crates/ui/web/src/api.rs` (add near the existing `handshakes_list` field):

```rust
    /// Per-plugin last error, copied from `agent::PluginManager::last_error()`
    /// each epoch by the main loop -- ui-web has no direct reference to
    /// PluginManager (it doesn't depend on the agent crate at all), so this
    /// follows the same "main loop copies a snapshot into shared state"
    /// pattern already used for `peers`/`handshakes_list`.
    pub plugin_errors: std::collections::HashMap<String, String>,
```

Add `plugin_errors: std::collections::HashMap::new(),` to every `AppState { ... }` struct literal in this file (the `Default` impl and any test constructors — search for `impl Default for AppState` and any `AppState {` literals in `#[cfg(test)]`).

- [ ] **Step 2: Populate it from the main loop**

Modify `crates/pwnghost-rs/src/main.rs`'s epoch arm, directly after the existing `agent.plugins.on_epoch(...)` call and this plan's own Task 2 sidecar-event addition (if plan 004 already landed) or directly after `on_epoch` otherwise:

```rust
                if let Some(ref state_arc) = web_state {
                    let errors: std::collections::HashMap<String, String> = agent
                        .plugins
                        .list_plugins()
                        .into_iter()
                        .filter_map(|name| {
                            agent.plugins.last_error(&name).map(|e| (name, e))
                        })
                        .collect();
                    state_arc.write().await.plugin_errors = errors;
                }
```

- [ ] **Step 3: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add crates/ui/web/src/api.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat: copy plugin last_error into shared AppState each epoch"
```

---

### Task 3: Wire `plugin_last_error` into `gpio_buttons.lua`

**Files:**
- Modify: `crates/lua/gpio_buttons.lua`

**Depends on:** plan `003` Task 2 (the I2C1 conflict check this extends).

- [ ] **Step 1: Set the global alongside the existing stderr message**

Modify the I2C1-conflict block added in plan `003`'s Task 2, in `on_ready`:

```lua
  if pin == 3 and i2c1_active() then
    plugin_last_error =
      "GPIO3 is also I2C1 SCL and I2C1 is active (dtparam=i2c_arm=on) -- " ..
      "gpiomon cannot claim it. Disable I2C1 or change [plugins.gpio_buttons] pin."
    io.stderr:write(
      "[gpio_buttons] " .. plugin_last_error .. "\n"
    )
    return true
  end
```

- [ ] **Step 2: Verify the plugin still loads**

Run: `cargo test -p agent`
Expected: PASS.

- [ ] **Step 3: Commit**

```bash
git add crates/lua/gpio_buttons.lua
git commit -m "feat(gpio_buttons): report the I2C1 conflict via plugin_last_error too"
```

---

### Task 4: `PluginInfo.last_error` + `/api/plugins`

**Files:**
- Modify: `crates/ui/web/src/api.rs`

- [ ] **Step 1: Write the failing test**

Add to `crates/ui/web/src/api.rs`'s existing `#[cfg(test)] mod tests`:

```rust
#[tokio::test]
async fn get_plugins_includes_last_error_from_state() {
    let mut state = AppState::default();
    state.config.plugins.insert(
        "gpio_buttons".to_string(),
        config::schema::PluginConfig {
            enabled: true,
            options: Default::default(),
        },
    );
    state
        .plugin_errors
        .insert("gpio_buttons".to_string(), "I2C1 conflict".to_string());
    let state = Arc::new(RwLock::new(state));

    let Json(list) = get_plugins(State(state)).await;
    let entry = list.iter().find(|p| p.name == "gpio_buttons").unwrap();
    assert_eq!(entry.last_error.as_deref(), Some("I2C1 conflict"));
}
```

(If `config::schema::PluginConfig`'s exact field list differs from the guess above, match whatever this file's existing tests already construct it with — several already exist in this same test module; copy their exact literal.)

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p ui-web get_plugins_includes_last_error -- --nocapture`
Expected: FAIL — `PluginInfo` has no field `last_error`.

- [ ] **Step 3: Implement**

Modify `PluginInfo` (`crates/ui/web/src/api.rs:130`):

```rust
#[derive(Serialize)]
pub struct PluginInfo {
    pub name: String,
    pub enabled: bool,
    pub options: std::collections::HashMap<String, serde_json::Value>,
    /// The last error this plugin reported, if any -- see AppState.plugin_errors.
    pub last_error: Option<String>,
}
```

Modify `get_plugins`:

```rust
pub async fn get_plugins(State(state): State<Arc<RwLock<AppState>>>) -> Json<Vec<PluginInfo>> {
    let state = state.read().await;
    let mut list: Vec<PluginInfo> = state
        .config
        .plugins
        .iter()
        .map(|(name, cfg)| PluginInfo {
            name: name.clone(),
            enabled: cfg.enabled,
            options: cfg.options.clone(),
            last_error: state.plugin_errors.get(name).cloned(),
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Json(list)
}
```

- [ ] **Step 4: Run to verify success**

Run: `cargo test -p ui-web`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/ui/web/src/api.rs
git commit -m "feat(api): surface per-plugin last_error via /api/plugins"
```

---

### Task 5: Plugins tab — error badge

**Files:**
- Modify: `crates/ui/web/templates/index.html`

- [ ] **Step 1: Add a CSS rule for the error badge**

In the `<style>` block, near the existing `.badge` rule (search for `.badge {`), add:

```css
  .badge.err { background: var(--danger); color: #fff; cursor: help; }
```

- [ ] **Step 2: Render it in `renderPlugins`**

Modify the `meta.innerHTML` line inside `renderPlugins` (found during grounding, `templates/index.html` near line 636):

```js
    meta.innerHTML = `<div class="plugin-name">${escapeHtml(p.name)}${p.enabled ? '' : '<span class="badge">off</span>'}${p.last_error ? `<span class="badge err" title="${escapeHtml(p.last_error)}">error</span>` : ''}</div><div class="plugin-desc">${escapeHtml(PLUGIN_DESC[p.name] || '')}</div>`;
```

- [ ] **Step 3: Manual verification**

Start the server locally (or on-device), set a plugin's error via a quick Lua REPL-equivalent test, or just wait for `gpio_buttons`' real I2C conflict on hardware — confirm the red "error" badge appears with the message as its tooltip.

- [ ] **Step 4: Commit**

```bash
git add crates/ui/web/templates/index.html
git commit -m "feat(webui): show a plugin's last error as a badge with tooltip"
```

---

### Task 6: `/api/stats/history`

**Files:**
- Modify: `crates/ui/web/src/api.rs` (`AppState.stats_history` field, `get_stats_history` handler)
- Modify: `crates/ui/web/src/server.rs`
- Modify: `crates/pwnghost-rs/src/main.rs`

**Design note:** `agent::epoch::EpochState` and `pwncore::EpochState` are two genuinely different types (confirmed by reading both files — this is not a shared/aliased type). Rather than give `ui-web` a new dependency on `agent` just to name that type, `main.rs` (which already depends on both) serializes the history to `serde_json::Value` before it ever reaches `AppState` — matching how every other agent-shaped field already crosses this boundary in this codebase.

- [ ] **Step 1: Add the field**

Modify `AppState` in `crates/ui/web/src/api.rs`:

```rust
    /// Snapshot of `agent::EpochTracker::history()`, pre-serialized by
    /// main.rs each epoch (see the design note on get_stats_history for why
    /// this crosses the ui-web/agent boundary as JSON, not a shared type).
    pub stats_history: Vec<serde_json::Value>,
```

Add `stats_history: Vec::new(),` to `AppState`'s `Default` impl and any test literals, same as Task 2's field.

- [ ] **Step 2: Write the failing test for the handler**

```rust
#[tokio::test]
async fn get_stats_history_returns_what_state_holds() {
    let mut state = AppState::default();
    state.stats_history = vec![serde_json::json!({"epoch": 1, "handshakes_this_epoch": 2})];
    let state = Arc::new(RwLock::new(state));

    let Json(history) = get_stats_history(State(state)).await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["epoch"], 1);
}
```

- [ ] **Step 3: Run to verify failure**

Run: `cargo test -p ui-web get_stats_history -- --nocapture`
Expected: FAIL — function doesn't exist.

- [ ] **Step 4: Implement the handler**

```rust
/// Epoch history for the Stats tab -- a pre-serialized snapshot of
/// `agent::EpochTracker::history()`, copied into AppState by main.rs each
/// epoch. See this task's design note for why it's `serde_json::Value`
/// rather than a named type.
pub async fn get_stats_history(
    State(state): State<Arc<RwLock<AppState>>>,
) -> Json<Vec<serde_json::Value>> {
    Json(state.read().await.stats_history.clone())
}
```

- [ ] **Step 5: Wire the route**

Modify `crates/ui/web/src/server.rs` — add to the `protected` router, alongside `/api/handshakes`:

```rust
        .route("/api/stats/history", get(get_stats_history))
```

Add `get_stats_history` to the existing `use crate::api::{...}` import list.

- [ ] **Step 6: Populate it from the main loop**

Modify `crates/pwnghost-rs/src/main.rs`'s epoch arm, alongside Task 2's `plugin_errors` write:

```rust
                if let Some(ref state_arc) = web_state {
                    let history: Vec<serde_json::Value> = agent
                        .epoch_tracker
                        .history()
                        .iter()
                        .filter_map(|e| serde_json::to_value(e).ok())
                        .collect();
                    state_arc.write().await.stats_history = history;
                }
```

- [ ] **Step 7: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 8: Commit**

```bash
git add crates/ui/web/src/api.rs crates/ui/web/src/server.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat(api): serve epoch history at /api/stats/history"
```

---

### Task 7: Stats tab — new tab + inline-SVG sparklines

**Files:**
- Modify: `crates/ui/web/templates/index.html`

**No new frontend dependency** — an inline SVG polyline is enough for a sparkline and matches this page's existing "one file, vanilla JS" convention.

- [ ] **Step 1: Add the tab button**

Modify the `<nav class="tabs">` block:

```html
      <button data-tab="dashboard" class="active">Dashboard</button>
      <button data-tab="stats">Stats</button>
      <button data-tab="config">Config</button>
      <button data-tab="plugins">Plugins</button>
      <button data-tab="cracked">Cracked</button>
```

- [ ] **Step 2: Add the tab panel**

Insert directly after the `</div>` that closes `tab-dashboard` (before the `<!-- ============ CONFIG ============ -->` comment):

```html
    <!-- ============ STATS ============ -->
    <div class="tab-panel" id="tab-stats">
      <section>
        <div class="section-head"><h2>Handshakes per epoch</h2><button class="btn" id="stats-refresh">refresh</button></div>
        <svg id="chart-handshakes" class="chart" viewBox="0 0 600 120" preserveAspectRatio="none"></svg>
        <div class="empty" id="stats-empty">No epoch history yet.</div>
      </section>
      <section>
        <div class="section-head"><h2>APs found per epoch</h2></div>
        <svg id="chart-aps" class="chart" viewBox="0 0 600 120" preserveAspectRatio="none"></svg>
      </section>
      <p class="note">In-memory only -- resets when the agent restarts (up to the last 1000 epochs).</p>
    </div>
```

- [ ] **Step 3: Add chart CSS**

In `<style>`, near the existing `.card` rules:

```css
  .chart { width: 100%; height: 120px; background: var(--panel-2); border: 1px solid var(--border-soft); border-radius: var(--radius); }
  .chart polyline { fill: none; stroke: var(--accent); stroke-width: 2; }
```

- [ ] **Step 4: Add the fetch + render JS**

Near the other `loadX`/`renderX` function pairs (after `loadCracked`/`renderCracked`):

```js
/* ---------- Stats ---------- */
async function loadStats() {
  try {
    const r = await fetch('/api/stats/history');
    if (!r.ok) return;
    renderStats(await r.json());
  } catch (e) {}
}
function sparkline(svgId, values, max) {
  const svg = $(svgId);
  if (!values.length) { svg.innerHTML = ''; return; }
  const w = 600, h = 120;
  const step = values.length > 1 ? w / (values.length - 1) : 0;
  const points = values.map((v, i) => `${(i * step).toFixed(1)},${(h - (v / (max || 1)) * h).toFixed(1)}`).join(' ');
  svg.innerHTML = `<polyline points="${points}" />`;
}
function renderStats(history) {
  $('stats-empty').style.display = (!history || !history.length) ? 'block' : 'none';
  if (!history || !history.length) return;
  const hs = history.map(e => e.handshakes_this_epoch || 0);
  const aps = history.map(e => e.aps_found || 0);
  sparkline('chart-handshakes', hs, Math.max(1, ...hs));
  sparkline('chart-aps', aps, Math.max(1, ...aps));
}
```

- [ ] **Step 5: Wire the refresh button and tab-switch load**

Find the existing tab-switching click handler (search for `data-tab` in the `<script>` block, near where `dashboard`'s tab click triggers `loadStatus()`/`loadPeers()`/`loadHandshakes()`) and add a matching case for `stats` that calls `loadStats()`. Also wire:

```js
$('stats-refresh')?.addEventListener('click', loadStats);
```

alongside the existing sibling `*-refresh` button wiring (e.g. `plugins-refresh`, `cracked-refresh`).

- [ ] **Step 6: Manual verification**

Open the page, click the Stats tab, confirm two sparklines render once epoch history exists (requires either a running agent or manually POSTing test data — this is a flash-verify item, not a unit test, since there is no JS test harness in this project).

- [ ] **Step 7: Commit**

```bash
git add crates/ui/web/templates/index.html
git commit -m "feat(webui): Stats tab with inline-SVG handshake/AP sparklines"
```

---

### Task 8: `/api/loot/export`

**Files:**
- Modify: `crates/ui/web/Cargo.toml` (add `zip`)
- Modify: `crates/ui/web/src/api.rs`
- Modify: `crates/ui/web/src/server.rs`

**The one new Rust dependency in this plan.**

- [ ] **Step 1: Add the dependency**

Modify `crates/ui/web/Cargo.toml`:

```toml
zip = { version = "2", default-features = false, features = ["deflate"] }
```

- [ ] **Step 2: Write the failing test**

```rust
#[tokio::test]
async fn export_csv_lists_every_handshake() {
    let mut state = AppState::default();
    state.handshakes_list.push({
        let mut h = pwncore::Handshake::new(
            "AA:BB:CC:DD:EE:FF".parse().unwrap(),
            pwncore::Channel::new(6).unwrap(),
        );
        h.ssid = Some("TestNet".to_string());
        h
    });
    let state = Arc::new(RwLock::new(state));

    let resp = get_loot_export_csv(State(state)).await.into_response();
    let body = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("TestNet"));
    assert!(text.contains("AA:BB:CC:DD:EE:FF") || text.contains("aabbccddeeff"));
}
```

(Match `Handshake::new`'s and `MacAddr`'s real constructors/parse methods exactly as used elsewhere in this same file's existing tests — several already construct `Handshake` values; copy their exact pattern rather than the sketch above if it differs.)

- [ ] **Step 3: Run to verify failure**

Run: `cargo test -p ui-web export_csv -- --nocapture`
Expected: FAIL — function doesn't exist.

- [ ] **Step 4: Implement CSV export (the simple case first)**

```rust
use axum::response::IntoResponse;

/// CSV of every known handshake -- SSID, BSSID, channel, captured-at,
/// cracked status. Deliberately separate from the zip export below: a
/// spreadsheet-friendly table has different needs than "give me the raw
/// files", and combining them into one endpoint with a format flag would
/// make both harder to reason about for no real benefit.
pub async fn get_loot_export_csv(State(state): State<Arc<RwLock<AppState>>>) -> impl IntoResponse {
    let state = state.read().await;
    let mut csv = String::from("ssid,bssid,channel,captured_at,pcapng_path\n");
    for h in &state.handshakes_list {
        csv.push_str(&format!(
            "{},{},{},{},{}\n",
            h.ssid.as_deref().unwrap_or(""),
            h.bssid,
            h.channel.value(),
            h.captured_at.to_rfc3339(),
            h.pcapng_path,
        ));
    }
    (
        [
            (axum::http::header::CONTENT_TYPE, "text/csv"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"handshakes.csv\"",
            ),
        ],
        csv,
    )
}
```

- [ ] **Step 5: Run to verify success**

Run: `cargo test -p ui-web`
Expected: PASS.

- [ ] **Step 6: Write the failing test for the zip export**

```rust
#[tokio::test]
async fn export_zip_contains_the_potfile_when_present() {
    let dir = tempfile::tempdir().unwrap();
    let potfile = dir.path().join("potfile");
    tokio::fs::write(&potfile, b"aabbccddeeff:*:TestNet:password123\n")
        .await
        .unwrap();

    let mut state = AppState::default();
    state.wpa_sec_potfile = potfile;
    let state = Arc::new(RwLock::new(state));

    let resp = get_loot_export_zip(State(state)).await.into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), 10_485_760).await.unwrap();
    assert!(body.len() > 4, "expected a real zip, got {} bytes", body.len());
    assert_eq!(&body[0..2], b"PK", "not a valid zip signature");
}
```

- [ ] **Step 7: Run to verify failure**

Run: `cargo test -p ui-web export_zip -- --nocapture`
Expected: FAIL — function doesn't exist.

- [ ] **Step 8: Implement the zip export**

```rust
/// Zip of every handshake file (.pcapng + .22000 where present), the
/// pwncrack JSON results directory, and the wpa-sec potfile. Every source
/// here already exists on disk (state.handshakes_list's paths, cracked_dir,
/// wpa_sec_potfile) -- this only packages, it creates no new data. `zip`'s
/// writer is synchronous, so the actual archive building runs in
/// spawn_blocking rather than tying up the async runtime.
pub async fn get_loot_export_zip(
    State(state): State<Arc<RwLock<AppState>>>,
) -> impl IntoResponse {
    let (handshake_paths, cracked_dir, potfile) = {
        let s = state.read().await;
        let paths: Vec<(String, String)> = s
            .handshakes_list
            .iter()
            .flat_map(|h| {
                vec![
                    (h.pcapng_path.clone(), h.pcapng_path.clone()),
                    (h.hashcat_path.clone(), h.hashcat_path.clone()),
                ]
            })
            .collect();
        (paths, s.cracked_dir.clone(), s.wpa_sec_potfile.clone())
    };

    let zip_bytes = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut buf);
        let options: zip::write::FileOptions<()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        for (disk_path, archive_name) in &handshake_paths {
            if let Ok(bytes) = std::fs::read(disk_path) {
                let name = std::path::Path::new(archive_name)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| archive_name.clone());
                zip.start_file(format!("handshakes/{name}"), options)?;
                std::io::Write::write_all(&mut zip, &bytes)?;
            }
        }
        if let Ok(entries) = std::fs::read_dir(&cracked_dir) {
            for entry in entries.flatten() {
                if entry.path().extension().is_some_and(|e| e == "json") {
                    if let Ok(bytes) = std::fs::read(entry.path()) {
                        zip.start_file(
                            format!("cracked/{}", entry.file_name().to_string_lossy()),
                            options,
                        )?;
                        std::io::Write::write_all(&mut zip, &bytes)?;
                    }
                }
            }
        }
        if let Ok(bytes) = std::fs::read(&potfile) {
            zip.start_file("wpa-sec-potfile.txt", options)?;
            std::io::Write::write_all(&mut zip, &bytes)?;
        }
        zip.finish()?;
        Ok(buf.into_inner())
    })
    .await;

    match zip_bytes {
        Ok(Ok(bytes)) => (
            [
                (axum::http::header::CONTENT_TYPE, "application/zip"),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    "attachment; filename=\"pwnghost-loot.zip\"",
                ),
            ],
            bytes,
        )
            .into_response(),
        Ok(Err(e)) => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("export failed: {e}"),
        )
            .into_response(),
        Err(e) => (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("export task panicked: {e}"),
        )
            .into_response(),
    }
}
```

- [ ] **Step 9: Run to verify success**

Run: `cargo test -p ui-web`
Expected: PASS.

- [ ] **Step 10: Wire the routes**

Modify `crates/ui/web/src/server.rs`, in the `protected` router:

```rust
        .route("/api/loot/export.zip", get(get_loot_export_zip))
        .route("/api/loot/export.csv", get(get_loot_export_csv))
```

- [ ] **Step 11: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 12: Commit**

```bash
git add crates/ui/web/Cargo.toml crates/ui/web/src/api.rs crates/ui/web/src/server.rs
git commit -m "feat(api): loot export as zip (files) and csv (handshake table)"
```

---

### Task 9: Cracked tab — Export button

**Files:**
- Modify: `crates/ui/web/templates/index.html`

- [ ] **Step 1: Add the buttons**

Modify the Cracked tab's `.section-head` (found during grounding, `templates/index.html` near line 338):

```html
        <div class="section-head">
          <h2>Cracked passwords</h2>
          <div style="display:flex; gap:0.5rem;">
            <a class="btn" href="/api/loot/export.zip" download>export zip</a>
            <a class="btn" href="/api/loot/export.csv" download>export csv</a>
            <button class="btn" id="cracked-refresh">refresh</button>
          </div>
        </div>
```

- [ ] **Step 2: Manual verification**

Click both export links on a running device with at least one handshake; confirm a real `.zip` (opens, contains `handshakes/`/`cracked/` entries) and `.csv` (opens in a spreadsheet, has real rows) download.

- [ ] **Step 3: Commit**

```bash
git add crates/ui/web/templates/index.html
git commit -m "feat(webui): export buttons on the Cracked tab"
```
