# WebUI BlueDucky View — Tasks

## Global constraints (all tasks)

- Run `cargo test --workspace` after every step.
- `BlueduckyState`'s existing fields and their JSON shape are unchanged — this plan only adds a new `history` field, so every existing round-trip test in `crates/blueducky/src/state.rs` must keep passing byte-for-byte on the existing fields.

---

### Task 1: Attempt history ring buffer in `BlueduckyState`

**Files:**
- Modify: `crates/blueducky/src/state.rs`

**Interfaces:**
- Produces: `pub struct AttemptRecord { target_mac, target_name, action, error, unix_time }`, `BlueduckyState::record_attempt(&mut self, record: AttemptRecord)`.

- [ ] **Step 1: Write the failing tests**

Add to `crates/blueducky/src/state.rs`'s existing `#[cfg(test)] mod tests`:

```rust
#[test]
fn record_attempt_caps_history_length() {
    let mut st = BlueduckyState::default();
    for i in 0..25u64 {
        st.record_attempt(AttemptRecord {
            target_mac: format!("AA:BB:CC:DD:EE:{:02X}", i),
            target_name: "x".into(),
            action: "rickroll".into(),
            error: None,
            unix_time: i,
        });
    }
    assert_eq!(st.history.len(), 20);
    // Oldest 5 evicted -- the remaining oldest entry is #5.
    assert_eq!(st.history.front().unwrap().unix_time, 5);
}

#[test]
fn history_round_trips_through_json() {
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path().join("bd.json"));
    let mut st = BlueduckyState::default();
    st.record_attempt(AttemptRecord {
        target_mac: "AA:BB:CC:DD:EE:FF".into(),
        target_name: "Pixel".into(),
        action: "rickroll".into(),
        error: None,
        unix_time: 100,
    });
    store.save(&st).unwrap();
    let loaded = store.load().unwrap().unwrap();
    assert_eq!(loaded.history.len(), 1);
    assert_eq!(loaded.history[0].target_name, "Pixel");
}

#[test]
fn existing_fields_still_round_trip_unchanged() {
    // Guards against a regression in this plan's own change: the pre-existing
    // save/load test already covers this, but this makes the "history is
    // purely additive" claim explicit and independently checkable.
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(dir.path().join("bd2.json"));
    let st = BlueduckyState {
        success_count: 7,
        last_action: Some("rickroll".into()),
        last_target_mac: Some("AA:BB:CC:DD:EE:FF".into()),
        last_target_name: Some("Pixel".into()),
        last_attempt_unix: Some(1234),
        cycle_index: 3,
        last_error: None,
        history: Default::default(),
    };
    store.save(&st).unwrap();
    let loaded = store.load().unwrap().unwrap();
    assert_eq!(loaded, st);
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p blueducky record_attempt -- --nocapture`
Expected: FAIL — `AttemptRecord`/`record_attempt`/`history` field don't exist.

- [ ] **Step 3: Implement**

Modify `crates/blueducky/src/state.rs`:

```rust
use std::collections::VecDeque;

const HISTORY_LIMIT: usize = 20;

/// One past injection attempt, oldest evicted first once `HISTORY_LIMIT` is
/// reached. Added so the web UI can show a real timeline instead of only
/// the single latest result `BlueduckyState`'s other fields already
/// tracked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttemptRecord {
    pub target_mac: String,
    pub target_name: String,
    /// "rickroll" | "failed" | "scan-empty" -- same vocabulary as the
    /// existing `last_action` field.
    pub action: String,
    pub error: Option<String>,
    pub unix_time: u64,
}

/// Blueducky persistent state.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BlueduckyState {
    pub success_count: u64,
    pub last_action: Option<String>,
    pub last_target_mac: Option<String>,
    pub last_target_name: Option<String>,
    pub last_attempt_unix: Option<u64>,
    pub cycle_index: usize,
    pub last_error: Option<String>,
    /// `#[serde(default)]` so an existing state.json written before this
    /// field existed still loads cleanly (missing key = empty history, not
    /// a parse error).
    #[serde(default)]
    pub history: VecDeque<AttemptRecord>,
}

impl BlueduckyState {
    pub fn record_attempt(&mut self, record: AttemptRecord) {
        if self.history.len() >= HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(record);
    }
}
```

This replaces the existing `BlueduckyState` struct definition entirely (same fields, `history` added, plus the new `record_attempt` method and `AttemptRecord` type above it).

- [ ] **Step 4: Run to verify success**

Run: `cargo test -p blueducky`
Expected: PASS, including all pre-existing tests unmodified.

- [ ] **Step 5: Commit**

```bash
git add crates/blueducky/src/state.rs
git commit -m "feat(blueducky): capped attempt-history ring buffer"
```

---

### Task 2: `Inject` CLI gains `--target`; `inject_once` records history

**Files:**
- Modify: `crates/blueducky/src/lib.rs`

**Depends on:** Task 1.

- [ ] **Step 1: Extend the CLI enum**

Modify `BlueduckyCli::Inject` (`crates/blueducky/src/lib.rs:35-44`):

```rust
    Inject {
        /// Inject into the local machine (no Bluetooth scan).
        #[arg(long)]
        local: bool,
        /// Inject into a specific MAC instead of the auto-picked target --
        /// e.g. one chosen via the web UI's scan + target picker (plan
        /// 007). Skips the scan+score+cycle step entirely, same as --local
        /// does for its synthetic target.
        #[arg(long)]
        target: Option<String>,
    },
```

- [ ] **Step 2: Update the match arm**

Modify the `BlueduckyCli::Inject` arm in `run_cli`:

```rust
        BlueduckyCli::Inject { local, target } => {
            if !opts.enabled {
                println!("blueducky: disabled ([plugins.blueducky].enabled = false), no-op");
                return Ok(0);
            }
            let forced = if *local {
                Some(smart::Target {
                    mac: "00:00:00:00:00:00".into(),
                    name: "local".into(),
                    rssi: None,
                })
            } else if let Some(mac) = target {
                Some(smart::Target {
                    mac: mac.clone(),
                    name: "user-selected".into(),
                    rssi: None,
                })
            } else {
                None
            };
            match inject_once(&opts, &store, forced.as_ref()).await {
                Ok(()) => Ok(0),
                Err(e) => {
                    eprintln!("blueducky: {e:#}");
                    Ok(1)
                }
            }
        }
```

- [ ] **Step 3: Record history at both existing save points in `inject_once`**

Modify the `scan-empty` early return (`crates/blueducky/src/lib.rs:196-201`):

```rust
            if devices.is_empty() {
                st.last_action = Some("scan-empty".into());
                st.last_error = Some("no Bluetooth devices found".into());
                st.record_attempt(state::AttemptRecord {
                    target_mac: String::new(),
                    target_name: String::new(),
                    action: "scan-empty".into(),
                    error: Some("no Bluetooth devices found".into()),
                    unix_time: now_unix(),
                });
                store.save(&st)?;
                return Err(anyhow::anyhow!("no Bluetooth devices found"));
            }
```

Modify the final result handling (`crates/blueducky/src/lib.rs`, directly after the `match ok { Ok(()) => {...} Err(ref e) => {...} }` block found during grounding — the `store.save(&st)?; Ok(())` that follows it):

```rust
    let ok = inject_target(&target.mac, &steps).await;
    match ok {
        Ok(()) => {
            st.success_count += 1;
            st.last_action = Some("rickroll".into());
            println!(
                "rickroll delivered to {} {} (total={})",
                target.mac, target.name, st.success_count
            );
        }
        Err(ref e) => {
            st.last_action = Some("failed".into());
            st.last_error = Some(format!("{e:#}"));
            eprintln!(
                "blueducky: injection to {} {} failed: {e:#}",
                target.mac, target.name
            );
        }
    }
    st.record_attempt(state::AttemptRecord {
        target_mac: target.mac.clone(),
        target_name: target.name.clone(),
        action: st.last_action.clone().unwrap_or_default(),
        error: st.last_error.clone(),
        unix_time: now,
    });
    store.save(&st)?;
    ok
```

(The exact trailing `store.save(&st)?; ok` or equivalent return expression must match whatever this function's current final lines actually are — insert the `record_attempt` call immediately before whatever the existing final `store.save` call is, using the same `st`/`ok` bindings already in scope at that point.)

- [ ] **Step 4: Run to verify success**

Run: `cargo test -p blueducky`
Expected: PASS.

- [ ] **Step 5: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/blueducky/src/lib.rs
git commit -m "feat(blueducky): --target flag for a specific MAC, record every attempt to history"
```

---

### Task 3: `/api/blueducky/scan` + targeted trigger

**Files:**
- Modify: `crates/ui/web/src/api.rs`
- Modify: `crates/ui/web/src/server.rs`

**Interfaces:**
- Produces: `pub async fn scan_blueducky_targets() -> Json<serde_json::Value>`; `trigger_blueducky` gains an optional `target` query parameter.

**Design note:** `ui-web` does not depend on the `blueducky` crate (same crate-boundary reasoning as plans `005`/`006`) — both new endpoints shell out to the already-installed `pwnghost-rs` binary's own `blueducky` subcommands, exactly like the existing `trigger_blueducky` already does for `inject`, rather than linking the crate directly.

- [ ] **Step 1: Implement the scan endpoint**

Add to `crates/ui/web/src/api.rs`, near `get_blueducky`:

```rust
/// Run `pwnghost-rs blueducky scan` and return its plain-text output as
/// JSON lines, for the web UI's target picker. Same spawn pattern as
/// `trigger_blueducky` (own binary, own subcommand) -- ui-web has no direct
/// dependency on the blueducky crate.
pub async fn scan_blueducky_targets() -> Json<serde_json::Value> {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    };
    let output = tokio::process::Command::new(exe)
        .arg("blueducky")
        .arg("scan")
        .env_remove("NOTIFY_SOCKET")
        .output()
        .await;

    match output {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            // Parses "score=NNN rssi=N MAC Name" lines (blueducky::run_cli's
            // Scan output format) into structured entries.
            let targets: Vec<serde_json::Value> = text
                .lines()
                .filter_map(|line| {
                    let mac = line.split_whitespace().find(|w| w.matches(':').count() == 5)?;
                    let name = line.splitn(2, mac).nth(1)?.trim();
                    Some(serde_json::json!({"mac": mac, "name": name}))
                })
                .collect();
            Json(serde_json::json!({"status": "ok", "targets": targets}))
        }
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}
```

- [ ] **Step 2: Extend `trigger_blueducky` with an optional target**

Modify the existing `trigger_blueducky` (`crates/ui/web/src/api.rs:466-479`):

```rust
pub async fn trigger_blueducky(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<serde_json::Value> {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    };
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("blueducky").arg("inject").env_remove("NOTIFY_SOCKET");
    if let Some(target) = params.get("target") {
        cmd.arg("--target").arg(target);
    }
    match cmd.spawn() {
        Ok(_) => Json(serde_json::json!({"status": "ok", "message": "blueducky inject started"})),
        Err(e) => Json(serde_json::json!({"status": "error", "message": e.to_string()})),
    }
}
```

- [ ] **Step 3: Write the failing test for the target parameter**

Add to `crates/ui/web/src/api.rs`'s existing `#[cfg(test)] mod tests`:

```rust
#[tokio::test]
async fn trigger_blueducky_accepts_an_optional_target_param() {
    // Smoke test: confirms the extractor accepts both an empty query and a
    // populated one without panicking. A real end-to-end spawn is a
    // flash-verify item (it shells out to this binary's own current_exe(),
    // which is the test runner binary in this context, not a real
    // pwnghost-rs with a blueducky subcommand).
    let empty = axum::extract::Query(std::collections::HashMap::new());
    let _ = trigger_blueducky(empty).await;

    let mut with_target = std::collections::HashMap::new();
    with_target.insert("target".to_string(), "AA:BB:CC:DD:EE:FF".to_string());
    let _ = trigger_blueducky(axum::extract::Query(with_target)).await;
}
```

- [ ] **Step 4: Run to verify success**

Run: `cargo test -p ui-web`
Expected: PASS.

- [ ] **Step 5: Wire the new route**

Modify `crates/ui/web/src/server.rs`, in the `protected` router:

```rust
        .route("/api/blueducky/scan", get(scan_blueducky_targets))
```

Add `scan_blueducky_targets` to the existing `use crate::api::{...}` import list. The existing `/api/blueducky` route's `.post(trigger_blueducky)` needs no change — the handler signature change (adding the `Query` extractor) is backward compatible with a bare POST that supplies no query string.

- [ ] **Step 6: Run the full workspace suite**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/ui/web/src/api.rs crates/ui/web/src/server.rs
git commit -m "feat(api): blueducky target scan + targeted trigger"
```

---

### Task 4: BlueDucky tab

**Files:**
- Modify: `crates/ui/web/templates/index.html`

- [ ] **Step 1: Add the tab button**

```html
      <button data-tab="blueducky">BlueDucky</button>
```

- [ ] **Step 2: Add the tab panel**

```html
    <!-- ============ BLUEDUCKY ============ -->
    <div class="tab-panel" id="tab-blueducky">
      <section>
        <div class="section-head"><h2>Nearby targets</h2><button class="btn" id="bd-scan">scan</button></div>
        <div class="scroll-x"><table>
          <thead><tr><th>MAC</th><th>Name</th><th></th></tr></thead>
          <tbody id="bd-targets-body"></tbody>
        </table></div>
        <div class="empty" id="bd-targets-empty">No scan yet.</div>
      </section>
      <section>
        <div class="section-head"><h2>Attempt history</h2><button class="btn" id="bd-history-refresh">refresh</button></div>
        <div class="scroll-x"><table>
          <thead><tr><th>When</th><th>Target</th><th>Result</th><th>Error</th></tr></thead>
          <tbody id="bd-history-body"></tbody>
        </table></div>
        <div class="empty" id="bd-history-empty">No attempts yet.</div>
      </section>
    </div>
```

- [ ] **Step 3: Add the JS**

Near the other `loadX`/`renderX` pairs:

```js
/* ---------- BlueDucky ---------- */
async function scanBlueducky() {
  const body = $('bd-targets-body'); body.innerHTML = '<tr><td colspan="3">scanning…</td></tr>';
  try {
    const r = await fetch('/api/blueducky/scan');
    const b = await r.json();
    renderBlueduckyTargets(b.targets || []);
  } catch (e) { body.innerHTML = ''; }
}
function renderBlueduckyTargets(targets) {
  const body = $('bd-targets-body'); body.innerHTML = '';
  $('bd-targets-empty').style.display = targets.length ? 'none' : 'block';
  targets.forEach(t => {
    const tr = document.createElement('tr');
    const btn = document.createElement('button');
    btn.className = 'btn primary'; btn.textContent = 'target';
    btn.addEventListener('click', () => triggerBlueduckyTarget(t.mac));
    const actionTd = document.createElement('td'); actionTd.appendChild(btn);
    tr.innerHTML = `<td>${escapeHtml(t.mac)}</td><td>${escapeHtml(t.name)}</td>`;
    tr.appendChild(actionTd);
    body.appendChild(tr);
  });
}
function triggerBlueduckyTarget(mac) {
  fetch('/api/blueducky?target=' + encodeURIComponent(mac), { method: 'POST' })
    .then(() => setTimeout(loadBlueduckyHistory, 3000))
    .catch(() => {});
}
async function loadBlueduckyHistory() {
  try {
    const r = await fetch('/api/blueducky'); if (!r.ok) return;
    const s = await r.json();
    renderBlueduckyHistory(s.history || []);
  } catch (e) {}
}
function renderBlueduckyHistory(history) {
  const body = $('bd-history-body'); body.innerHTML = '';
  $('bd-history-empty').style.display = history.length ? 'none' : 'block';
  [...history].reverse().forEach(h => {
    const tr = document.createElement('tr');
    tr.innerHTML = `<td>${h.unix_time ? fmtAgo(h.unix_time) : '—'}</td><td>${escapeHtml(h.target_name || h.target_mac || '—')}</td><td>${escapeHtml(h.action || '—')}</td><td>${escapeHtml(h.error || '')}</td>`;
    body.appendChild(tr);
  });
}
$('bd-scan')?.addEventListener('click', scanBlueducky);
$('bd-history-refresh')?.addEventListener('click', loadBlueduckyHistory);
```

- [ ] **Step 4: Trigger load on tab switch**

Add a case for `blueducky` in the existing tab-switch handler calling `loadBlueduckyHistory()` (not `scanBlueducky()` — scanning is a deliberate user action via the button, not something to fire automatically on every tab open, since it pauses the WiFi radio during the BT scan per `inject_once`'s existing `pause_for_bt_scan` behavior).

- [ ] **Step 5: Manual verification**

On a running device: click "scan", confirm real nearby devices appear (or a real "no devices found" state, not silence); click "target" on one, confirm the history table gets a new row within a few seconds with a real result (`rickroll` or `failed` with a real error message, not a placeholder).

- [ ] **Step 6: Commit**

```bash
git add crates/ui/web/templates/index.html
git commit -m "feat(webui): BlueDucky tab with target picker and attempt history"
```
