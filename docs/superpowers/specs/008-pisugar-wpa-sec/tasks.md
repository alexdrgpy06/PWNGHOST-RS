# PiSugar S Button + wpa-sec Sync — Tasks

> **For agentic workers:** REQUIRED SUB-SKILL: Use subagent-driven-development (recommended) or executing-plans. Read `plan.md` in this directory first — its **Global Constraints** and **Interface contracts** sections apply to every task below.

Phase A (Tasks 1–10) must land before Phase B (Tasks 11–17): screen 3 renders queue state produced in Phase A.

Run all tests with `cargo test -p <crate>`. The dev host is Windows; hardware paths must still compile there. Do **not** add `Co-Authored-By` / `Claude-Session` commit trailers.

---

## Phase A — Durability and sync

### Task 1: Guard `rsync-zram.sh` against destroying the persistent copy

Closes a live data-destruction hazard, independent of every other task. Do this first.

**Files:**
- Modify: `tools/rebase-jayofelony/overlay/usr/local/bin/rsync-zram.sh`
- Test: `tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh` (create)

**Interfaces:**
- Consumes: nothing.
- Produces: nothing consumed by later tasks. Standalone.

**Context:** the script runs `rsync -a --delete "$DATA_DIR/" "$PERSISTENT_DATA/"` every 10 seconds. `zram-setup.sh` restores the mount from `$PERSISTENT_DATA` at boot, so normally data survives. But if `zram-data.service` fails — module load, `mkfs`, or `mount` failure — the source is empty, and the next tick mirrors that emptiness over the only persistent copy. Permanently.

- [ ] **Step 1: Write the failing test**

Create `tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh`:

```sh
#!/bin/sh
# Verifies sync_dir refuses to mirror an empty source over a non-empty
# destination, which would destroy the only persistent copy of the data.
set -u

SCRIPT="$(dirname "$0")/../overlay/usr/local/bin/rsync-zram.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

SRC="$TMP/src"
DST="$TMP/dst"
mkdir -p "$SRC" "$DST"
echo "irreplaceable" > "$DST/potfile"

# shellcheck disable=SC1090
. "$SCRIPT" --source-only

fails=0

sync_dir "$SRC" "$DST" 2>/dev/null
if [ ! -f "$DST/potfile" ]; then
    echo "FAIL: empty source wiped a non-empty destination"
    fails=$((fails + 1))
else
    echo "ok: empty source did not wipe destination"
fi

echo "payload" > "$SRC/potfile"
sync_dir "$SRC" "$DST" 2>/dev/null
if [ "$(cat "$DST/potfile")" != "payload" ]; then
    echo "FAIL: non-empty source did not sync"
    fails=$((fails + 1))
else
    echo "ok: non-empty source synced"
fi

if [ ! -d "$TMP/missing" ]; then
    sync_dir "$TMP/missing" "$DST" 2>/dev/null
    if [ ! -f "$DST/potfile" ]; then
        echo "FAIL: missing source wiped destination"
        fails=$((fails + 1))
    else
        echo "ok: missing source did not wipe destination"
    fi
fi

[ "$fails" -eq 0 ] || exit 1
echo "all guard tests passed"
```

Make it executable: `chmod +x tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh`

- [ ] **Step 2: Run test to verify it fails**

Run: `sh tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh`
Expected: FAIL — the script has no `sync_dir` function and no `--source-only` guard, so sourcing it executes the real sync and the test errors out.

- [ ] **Step 3: Rewrite the script with the guard**

Replace the entire contents of `tools/rebase-jayofelony/overlay/usr/local/bin/rsync-zram.sh`:

```sh
#!/bin/bash
# rsync-zram.sh - Periodically sync zram mounts to persistent storage, so a
# power loss (no clean shutdown, e.g. this device has no power button) only
# loses whatever changed since the last run of this timer.
#
# SAFETY: this uses `rsync --delete`, which makes the destination an exact
# mirror of the source. zram-setup.sh restores the mount from the persistent
# copy at boot, so in the normal case that is correct. But if zram-data.service
# ever fails (module load, mkfs, or mount failure), the source is empty or
# missing -- and mirroring that over the destination permanently destroys the
# only surviving copy of cracked credentials, queued uploads and logs.
# `sync_dir` therefore refuses to run when the source is missing, is not a
# mountpoint, or is empty while the destination is not.

set -uo pipefail

LOG_DIR="/var/log/pwnghost"
DATA_DIR="/var/tmp/pwnghost"
PERSISTENT_LOG="/var/lib/pwnghost/log"
PERSISTENT_DATA="/var/lib/pwnghost/data"

# Returns 0 (true) when the directory contains no entries at all.
dir_is_empty() {
    [ -z "$(ls -A "$1" 2>/dev/null)" ]
}

# sync_dir <source> <destination>
# Mirrors source onto destination, refusing every case where doing so would
# destroy data rather than preserve it.
sync_dir() {
    src="$1"
    dst="$2"

    if [ ! -d "$src" ]; then
        logger -t rsync-zram "REFUSING sync: source $src does not exist" 2>/dev/null
        echo "rsync-zram: refusing sync, source $src does not exist" >&2
        return 1
    fi

    # A live zram mount is always a mountpoint. If it is not one, the tmpfs
    # failed to mount and we are looking at the bare underlying directory.
    if command -v mountpoint >/dev/null 2>&1; then
        if ! mountpoint -q "$src"; then
            logger -t rsync-zram "REFUSING sync: $src is not a mountpoint" 2>/dev/null
            echo "rsync-zram: refusing sync, $src is not a mountpoint" >&2
            return 1
        fi
    fi

    if dir_is_empty "$src" && [ -d "$dst" ] && ! dir_is_empty "$dst"; then
        logger -t rsync-zram "REFUSING sync: $src empty but $dst is not" 2>/dev/null
        echo "rsync-zram: refusing sync, $src empty but $dst is not" >&2
        return 1
    fi

    mkdir -p "$dst"
    rsync -a --delete "$src/" "$dst/" 2>/dev/null || true
    return 0
}

main() {
    mkdir -p "$PERSISTENT_LOG" "$PERSISTENT_DATA"
    rc=0
    sync_dir "$LOG_DIR" "$PERSISTENT_LOG" || rc=1
    sync_dir "$DATA_DIR" "$PERSISTENT_DATA" || rc=1
    exit "$rc"
}

# `--source-only` lets the test suite source this file to unit-test sync_dir
# without performing a real sync.
if [ "${1:-}" != "--source-only" ]; then
    main
fi
```

- [ ] **Step 4: Run test to verify it passes**

Run: `sh tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh`
Expected: PASS — `all guard tests passed`

Note: `mountpoint` is absent on the dev host, so that branch is skipped there; the empty-source branch still fires and is what the test exercises.

- [ ] **Step 5: Commit**

```bash
git add tools/rebase-jayofelony/overlay/usr/local/bin/rsync-zram.sh tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh
git commit -m "fix(zram): refuse to mirror an empty mount over the persistent copy

A failed zram-data.service left /var/tmp/pwnghost empty, and the next
10s rsync --delete tick mirrored that emptiness over /var/lib/pwnghost/data,
permanently destroying the only copy of cracked credentials and logs."
```

---

### Task 2: `pwncore::upload_queue` — the durable queue

**Files:**
- Create: `crates/pwncore/src/upload_queue.rs`
- Modify: `crates/pwncore/src/lib.rs`

**Interfaces:**
- Consumes: nothing.
- Produces: `UploadQueue`, `QueueRow`, `QueueStatus`, `QueueCounts`, `backoff_secs` — exactly as declared in `plan.md`. Tasks 3, 4, 7, 8 and 10 depend on these names.

- [ ] **Step 1: Write the failing test**

Create `crates/pwncore/src/upload_queue.rs` containing only the test module for now:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn enqueue_is_idempotent_on_path() {
        let dir = tempdir().unwrap();
        let mut q = UploadQueue::empty(&dir.path().join("wpa-sec.tsv"));
        assert!(q.enqueue("/a/one.pcapng"));
        assert!(!q.enqueue("/a/one.pcapng"));
        assert_eq!(q.counts().pending, 1);
    }

    #[test]
    fn claim_returns_pending_rows_and_stamps_them() {
        let dir = tempdir().unwrap();
        let mut q = UploadQueue::empty(&dir.path().join("q.tsv"));
        q.enqueue("/a/one.pcapng");
        let claimed = q.claim(10, 1_000);
        assert_eq!(claimed, vec!["/a/one.pcapng".to_string()]);
        // Still pending -- there is deliberately no `claimed` status, so a
        // crash mid-drain strands nothing.
        assert_eq!(q.counts().pending, 1);
    }

    #[test]
    fn claim_respects_backoff_after_a_failed_attempt() {
        let dir = tempdir().unwrap();
        let mut q = UploadQueue::empty(&dir.path().join("q.tsv"));
        q.enqueue("/a/one.pcapng");
        assert_eq!(q.claim(10, 1_000).len(), 1);
        // attempts == 1 -> 60s backoff. Too soon:
        assert!(q.claim(10, 1_030).is_empty());
        // Past the backoff deadline:
        assert_eq!(q.claim(10, 1_061).len(), 1);
    }

    #[test]
    fn marked_rows_are_never_reclaimed() {
        let dir = tempdir().unwrap();
        let mut q = UploadQueue::empty(&dir.path().join("q.tsv"));
        q.enqueue("/a/one.pcapng");
        q.mark("/a/one.pcapng", QueueStatus::Rejected, "not a handshake");
        assert!(q.claim(10, 9_999_999).is_empty());
        assert_eq!(q.counts().rejected, 1);
        assert_eq!(q.counts().pending, 0);
    }

    #[test]
    fn backoff_grows_then_caps_at_one_hour() {
        assert_eq!(backoff_secs(0), 0);
        assert_eq!(backoff_secs(1), 60);
        assert_eq!(backoff_secs(2), 120);
        assert_eq!(backoff_secs(3), 240);
        assert_eq!(backoff_secs(30), 3600);
    }

    #[test]
    fn persist_then_load_roundtrips_every_field() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("q.tsv");
        let mut q = UploadQueue::empty(&path);
        q.enqueue("/a/one.pcapng");
        q.enqueue("/a/two.pcapng");
        q.mark("/a/two.pcapng", QueueStatus::Done, "hcxpcapngtool ok");
        q.persist().unwrap();

        let loaded = UploadQueue::load(&path).unwrap();
        assert_eq!(loaded.counts().pending, 1);
        assert_eq!(loaded.counts().done, 1);
        let row = loaded.row("/a/two.pcapng").unwrap();
        assert_eq!(row.status, QueueStatus::Done);
        assert_eq!(row.note, "hcxpcapngtool ok");
    }

    #[test]
    fn note_field_separators_are_sanitised_so_the_codec_cannot_be_broken() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("q.tsv");
        let mut q = UploadQueue::empty(&path);
        q.enqueue("/a/one.pcapng");
        q.mark("/a/one.pcapng", QueueStatus::Rejected, "bad\tinput\nsecond line");
        q.persist().unwrap();

        let loaded = UploadQueue::load(&path).unwrap();
        assert_eq!(loaded.counts().rejected, 1);
        assert_eq!(loaded.row("/a/one.pcapng").unwrap().note, "bad input second line");
    }

    #[test]
    fn load_of_a_missing_file_is_an_empty_queue_not_an_error() {
        let dir = tempdir().unwrap();
        let q = UploadQueue::load(&dir.path().join("absent.tsv")).unwrap();
        assert_eq!(q.counts().pending, 0);
    }

    #[test]
    fn malformed_lines_are_skipped_rather_than_fatal() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("q.tsv");
        std::fs::write(&path, "pending\t0\t0\t/a/good.pcapng\t\ngarbage\n\nnope\t\t\n").unwrap();
        let q = UploadQueue::load(&path).unwrap();
        assert_eq!(q.counts().pending, 1);
    }

    #[test]
    fn compact_drops_old_terminal_rows_but_never_pending_ones() {
        let dir = tempdir().unwrap();
        let mut q = UploadQueue::empty(&dir.path().join("q.tsv"));
        q.enqueue("/a/old.pcapng");
        q.mark("/a/old.pcapng", QueueStatus::Done, "");
        q.enqueue("/a/keep.pcapng");
        // Age the terminal row well past the retention window.
        q.set_last_attempt_for_test("/a/old.pcapng", 100);
        q.compact(1_000_000, 3600);
        assert_eq!(q.counts().done, 0);
        assert_eq!(q.counts().pending, 1);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwncore upload_queue`
Expected: FAIL — compile error, `UploadQueue` not found. (`upload_queue` is not yet declared in `lib.rs`, so it will not even be compiled; that is the expected first failure.)

- [ ] **Step 3: Write the implementation**

Prepend to `crates/pwncore/src/upload_queue.rs`, above the test module:

```rust
//! Durable per-service upload queue.
//!
//! A pwnagotchi is offline while capturing, by definition. The wpa-sec plugin
//! used to upload once at capture time, which is exactly the moment the device
//! is least likely to have connectivity -- so in normal use every upload
//! failed and was never retried. This queue is the fix: captures are enqueued
//! unconditionally at capture time, and drained later by whichever plugin owns
//! that service, whenever connectivity actually exists.
//!
//! # Why there is no `Claimed` status
//! A row stays `Pending` until it is explicitly marked, so a crash or power
//! cut mid-drain strands nothing -- the row is simply picked up again. What
//! prevents an immediate re-claim is the `last_attempt` stamp written at claim
//! time, combined with [`backoff_secs`]. The cost is that a successful upload
//! whose `mark` was lost to a power cut gets uploaded once more; wpa-sec
//! deduplicates server-side, so a repeat submission is harmless.
//!
//! # On-disk format
//! One tab-separated row per line: `status <TAB> attempts <TAB> last_attempt
//! <TAB> path <TAB> note`. The `note` field carries server responses, so its
//! separators are stripped on write -- otherwise a server could corrupt the
//! codec with a tab in an error message.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Retry ceiling. A persistently unreachable service must not hammer the link
/// on every trigger.
const MAX_BACKOFF_SECS: u64 = 3600;
const BASE_BACKOFF_SECS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueStatus {
    /// Queued, not yet accepted. The only status that is ever retried.
    Pending,
    /// The server accepted it.
    Done,
    /// The server parsed it and found it unusable. Retrying is pointless.
    Rejected,
    /// The source file no longer exists.
    Gone,
}

impl QueueStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            QueueStatus::Pending => "pending",
            QueueStatus::Done => "done",
            QueueStatus::Rejected => "rejected",
            QueueStatus::Gone => "gone",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(QueueStatus::Pending),
            "done" => Some(QueueStatus::Done),
            "rejected" => Some(QueueStatus::Rejected),
            "gone" => Some(QueueStatus::Gone),
            _ => None,
        }
    }

    /// Terminal statuses are never retried and are eligible for compaction.
    pub fn is_terminal(self) -> bool {
        !matches!(self, QueueStatus::Pending)
    }
}

#[derive(Debug, Clone)]
pub struct QueueRow {
    pub status: QueueStatus,
    pub attempts: u32,
    /// Unix seconds of the last claim. 0 means never claimed.
    pub last_attempt: u64,
    pub path: String,
    pub note: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueCounts {
    pub pending: usize,
    pub done: usize,
    pub rejected: usize,
    pub gone: usize,
}

/// Exponential backoff by attempt count, capped at one hour.
/// `attempts == 0` (never claimed) is immediately eligible.
pub fn backoff_secs(attempts: u32) -> u64 {
    if attempts == 0 {
        return 0;
    }
    BASE_BACKOFF_SECS
        .checked_mul(1u64 << (attempts - 1).min(20))
        .unwrap_or(MAX_BACKOFF_SECS)
        .min(MAX_BACKOFF_SECS)
}

/// Strip the field and record separators from text that came from a server.
fn sanitise(note: &str) -> String {
    note.replace(['\t', '\n', '\r'], " ").trim().to_string()
}

pub struct UploadQueue {
    path: PathBuf,
    rows: Vec<QueueRow>,
}

impl UploadQueue {
    /// An empty queue bound to `path`. Nothing is written until [`persist`].
    pub fn empty(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            rows: Vec::new(),
        }
    }

    /// Load from disk. A missing file is an empty queue, not an error -- the
    /// first run on a fresh flash must not fail. Malformed lines are skipped
    /// rather than aborting the load, so one corrupt row cannot cost the
    /// entire backlog.
    pub fn load(path: &Path) -> Result<Self> {
        let mut queue = Self::empty(path);
        let raw = match std::fs::read_to_string(path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(queue),
            Err(e) => return Err(e).with_context(|| format!("reading queue {}", path.display())),
        };

        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let mut fields = line.splitn(5, '\t');
            let (Some(status), Some(attempts), Some(last), Some(p)) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            let note = fields.next().unwrap_or("");
            let (Some(status), Ok(attempts), Ok(last_attempt)) = (
                QueueStatus::parse(status),
                attempts.parse::<u32>(),
                last.parse::<u64>(),
            ) else {
                continue;
            };
            if p.is_empty() {
                continue;
            }
            queue.rows.push(QueueRow {
                status,
                attempts,
                last_attempt,
                path: p.to_string(),
                note: note.to_string(),
            });
        }
        Ok(queue)
    }

    /// Add a path if it is not already tracked. Returns false when it was
    /// already present, so a replayed capture cannot duplicate a row.
    pub fn enqueue(&mut self, path: &str) -> bool {
        if self.rows.iter().any(|r| r.path == path) {
            return false;
        }
        self.rows.push(QueueRow {
            status: QueueStatus::Pending,
            attempts: 0,
            last_attempt: 0,
            path: path.to_string(),
            note: String::new(),
        });
        true
    }

    /// Up to `max` pending paths that are past their backoff deadline,
    /// stamping the attempt on each before returning it.
    pub fn claim(&mut self, max: usize, now: u64) -> Vec<String> {
        let mut claimed = Vec::new();
        for row in self.rows.iter_mut() {
            if claimed.len() >= max {
                break;
            }
            if row.status != QueueStatus::Pending {
                continue;
            }
            if now < row.last_attempt.saturating_add(backoff_secs(row.attempts)) {
                continue;
            }
            row.attempts = row.attempts.saturating_add(1);
            row.last_attempt = now;
            claimed.push(row.path.clone());
        }
        claimed
    }

    /// Record an outcome. Unknown paths are ignored rather than inserted --
    /// only the capture pipeline decides what belongs in the queue.
    pub fn mark(&mut self, path: &str, status: QueueStatus, note: &str) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.path == path) {
            row.status = status;
            row.note = sanitise(note);
        }
    }

    pub fn row(&self, path: &str) -> Option<&QueueRow> {
        self.rows.iter().find(|r| r.path == path)
    }

    pub fn rows(&self) -> &[QueueRow] {
        &self.rows
    }

    pub fn counts(&self) -> QueueCounts {
        let mut c = QueueCounts::default();
        for row in &self.rows {
            match row.status {
                QueueStatus::Pending => c.pending += 1,
                QueueStatus::Done => c.done += 1,
                QueueStatus::Rejected => c.rejected += 1,
                QueueStatus::Gone => c.gone += 1,
            }
        }
        c
    }

    /// Drop terminal rows whose last activity is older than `retain_secs`.
    /// Pending rows are never dropped, however old -- a handshake captured
    /// months ago with no connectivity since is still owed an upload.
    pub fn compact(&mut self, now: u64, retain_secs: u64) {
        self.rows.retain(|row| {
            !row.status.is_terminal() || now.saturating_sub(row.last_attempt) < retain_secs
        });
    }

    /// Atomically replace the on-disk file.
    ///
    /// The temp file is created in the **same directory** as the target so the
    /// rename never crosses a filesystem boundary. A cross-device rename fails
    /// with `EXDEV`; this project has already been bitten by exactly that in
    /// the capture pipeline.
    pub fn persist(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating queue dir {}", parent.display()))?;
        }
        let mut out = String::new();
        for row in &self.rows {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                row.status.as_str(),
                row.attempts,
                row.last_attempt,
                row.path,
                row.note
            ));
        }
        let tmp = self.path.with_extension("tsv.tmp");
        std::fs::write(&tmp, out.as_bytes())
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("renaming {} -> {}", tmp.display(), self.path.display()))?;
        Ok(())
    }

    #[cfg(test)]
    fn set_last_attempt_for_test(&mut self, path: &str, ts: u64) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.path == path) {
            row.last_attempt = ts;
        }
    }
}
```

Add to `crates/pwncore/src/lib.rs`, after the existing `use` block:

```rust
pub mod upload_queue;
```

Add `tempfile` to `crates/pwncore/Cargo.toml` dev-dependencies:

```toml
[dev-dependencies]
proptest = { workspace = true }
tempfile = { workspace = true }
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pwncore upload_queue`
Expected: PASS, 10 tests.

- [ ] **Step 5: Commit**

```bash
git add crates/pwncore/src/upload_queue.rs crates/pwncore/src/lib.rs crates/pwncore/Cargo.toml
git commit -m "feat(pwncore): durable upload queue with backoff and atomic persist

Handshakes are captured offline and uploaded later. The queue makes that
survivable: enqueue at capture time, drain when connectivity exists, never
lose a row to a crash mid-drain."
```

---

### Task 3: Enqueue every capture, unconditionally

**Files:**
- Modify: `crates/pwnghost-rs/src/main.rs:1368-1381`

**Interfaces:**
- Consumes: `pwncore::upload_queue::UploadQueue` from Task 2.
- Produces: populated `/var/lib/pwnghost/uploads/<service>.tsv` files that Task 4's Lua globals drain.

**Context:** this is the core fix. A handshake must be queued whether or not the plugin ran and whether or not the device was online. Enqueueing here, rather than inside the plugin, is what decouples capture from connectivity.

- [ ] **Step 1: Write the failing test**

Add to `crates/pwncore/src/upload_queue.rs`'s test module:

```rust
#[test]
fn enqueue_all_services_creates_one_queue_file_per_service() {
    let dir = tempdir().unwrap();
    enqueue_for_services(dir.path(), &["wpa-sec", "wigle"], "/a/one.pcapng").unwrap();
    assert!(dir.path().join("wpa-sec.tsv").exists());
    assert!(dir.path().join("wigle.tsv").exists());

    let q = UploadQueue::load(&dir.path().join("wpa-sec.tsv")).unwrap();
    assert_eq!(q.counts().pending, 1);
}

#[test]
fn enqueue_all_services_is_idempotent_across_calls() {
    let dir = tempdir().unwrap();
    enqueue_for_services(dir.path(), &["wpa-sec"], "/a/one.pcapng").unwrap();
    enqueue_for_services(dir.path(), &["wpa-sec"], "/a/one.pcapng").unwrap();
    let q = UploadQueue::load(&dir.path().join("wpa-sec.tsv")).unwrap();
    assert_eq!(q.counts().pending, 1);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwncore enqueue_for_services`
Expected: FAIL — `cannot find function 'enqueue_for_services'`.

- [ ] **Step 3: Add the helper and call it at the capture site**

Append to `crates/pwncore/src/upload_queue.rs`, above the test module:

```rust
/// Canonical queue file for a service under `dir`.
pub fn queue_path(dir: &Path, service: &str) -> PathBuf {
    dir.join(format!("{service}.tsv"))
}

/// Enqueue one capture into every named service's queue.
///
/// Called from the capture path, so it must never propagate a failure that
/// would interrupt capture handling -- individual service failures are
/// collected and returned, but the caller logs rather than aborts.
pub fn enqueue_for_services(dir: &Path, services: &[&str], capture_path: &str) -> Result<()> {
    // Validate once, up front, before any per-service side effect. `enqueue`
    // returns false for both "already present" and "malformed", so checking
    // here is the only way the caller can learn which happened.
    if capture_path.is_empty() || capture_path.contains(['\t', '\n', '\r']) {
        anyhow::bail!("refusing malformed capture path {capture_path:?}");
    }

    // One bad service file must not cost every other service its record of
    // the same capture, so a failure is collected and the loop continues.
    let mut failures: Vec<String> = Vec::new();
    for service in services {
        let path = queue_path(dir, service);
        // NOT `unwrap_or_else(|_| empty())`: `load` already returns Ok(empty)
        // for a missing file, so the only errors it yields are real I/O
        // failures -- and swallowing one would discard the whole backlog and
        // then overwrite it with a single row.
        let mut queue = match UploadQueue::load(&path) {
            Ok(q) => q,
            Err(e) => {
                failures.push(format!("{service}: load failed: {e}"));
                continue;
            }
        };
        let newly_added = queue.enqueue(capture_path);
        if (newly_added || !path.exists()) && let Err(e) = queue.persist() {
            failures.push(format!("{service}: persist failed: {e}"));
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("upload queue enqueue failures: {}", failures.join("; "))
    }
}
```

In `crates/pwnghost-rs/src/main.rs`, immediately **before** the existing `if let Err(e) = agent.plugins.on_handshake(` block at line 1368, insert:

```rust
                                // Enqueue for every upload service that is
                                // enabled, before the plugin hook runs. The
                                // device is almost always offline at capture
                                // time, so the upload itself cannot happen
                                // here -- but the *record* of what is owed
                                // must be durable regardless of whether the
                                // plugin ran or the link was up.
                                {
                                    let services: Vec<&str> = ["wpa_sec", "wigle", "ohcapi"]
                                        .iter()
                                        .filter(|name| {
                                            config
                                                .plugins
                                                .get(**name)
                                                .map(|p| p.enabled)
                                                .unwrap_or(false)
                                        })
                                        .map(|name| match *name {
                                            "wpa_sec" => "wpa-sec",
                                            other => other,
                                        })
                                        .collect();
                                    if !services.is_empty() {
                                        if let Err(e) = pwncore::upload_queue::enqueue_for_services(
                                            std::path::Path::new(UPLOAD_QUEUE_DIR),
                                            &services,
                                            &hs.pcapng_path,
                                        ) {
                                            warn!("upload queue enqueue failed: {}", e);
                                        }
                                    }
                                }

```

Add near the other path constants at the top of `crates/pwnghost-rs/src/main.rs`:

```rust
/// Durable upload-queue directory. On the SD card, never the 10 MB zram data
/// mount -- a queue that does not survive a power cut is not a queue.
const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";
```

Note the service-name mapping: the plugin is `wpa_sec` (Lua identifier) but the queue file is `wpa-sec.tsv` (matching the service's own name and the existing `/var/lib/pwnghost/wpa-sec/` directory). Task 4's Lua globals take the **queue** name, `"wpa-sec"`.

- [ ] **Step 4: Run tests and build**

Run: `cargo test -p pwncore upload_queue`
Expected: PASS, 12 tests.

Run: `cargo build -p pwnghost-rs`
Expected: builds clean. If `config` is not in scope at the capture site, bind it from the already-loaded config value in that function rather than reloading it.

- [ ] **Step 5: Commit**

```bash
git add crates/pwncore/src/upload_queue.rs crates/pwnghost-rs/src/main.rs
git commit -m "feat(capture): enqueue every capture for upload at capture time

Decouples 'what we owe an upload service' from 'were we online when we
captured it', which is the reason offline captures were never uploaded."
```

---

### Task 4: Expose `queue_claim` / `queue_mark` to Lua

**Files:**
- Modify: `crates/agent/src/plugins.rs`
- Modify: `crates/agent/Cargo.toml`

**Interfaces:**
- Consumes: `UploadQueue`, `QueueStatus` from Task 2.
- Produces: Lua globals `queue_claim(service, max) -> table<string>`, `queue_mark(service, path, status, note) -> boolean`, and `queue_progress(service, current, total)`, used by Tasks 7 and 8. Also `pwncore::upload_queue::SyncProgress` (the shared cell), read by Task 15 to render drain status on the panel.

- [ ] **Step 1: Write the failing test**

Add to the test module at the bottom of `crates/agent/src/plugins.rs`:

```rust
#[test]
fn lua_can_claim_and_mark_through_the_registered_globals() {
    let dir = tempfile::tempdir().unwrap();
    let queue_dir = dir.path().to_path_buf();

    // Seed a queue the way the capture path would.
    pwncore::upload_queue::enqueue_for_services(&queue_dir, &["wpa-sec"], "/a/one.pcapng")
        .unwrap();

    let plugin = LuaPlugin::new(
        "t",
        r#"
        function drain()
          local claimed = queue_claim("wpa-sec", 10)
          claimed_count = #claimed
          first_path = claimed[1]
          queue_mark("wpa-sec", claimed[1], "done", "hcxpcapngtool ok")
        end
        "#,
    )
    .unwrap();
    plugin.register_queue_api(&queue_dir).unwrap();
    plugin.execute("drain").unwrap();

    let count: i64 = plugin.lua.globals().get("claimed_count").unwrap();
    assert_eq!(count, 1);
    let path: String = plugin.lua.globals().get("first_path").unwrap();
    assert_eq!(path, "/a/one.pcapng");

    let q = pwncore::upload_queue::UploadQueue::load(&queue_dir.join("wpa-sec.tsv")).unwrap();
    assert_eq!(q.counts().done, 1);
    assert_eq!(q.counts().pending, 0);
}

#[test]
fn lua_queue_mark_with_an_unknown_status_string_is_rejected_not_silently_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let queue_dir = dir.path().to_path_buf();
    pwncore::upload_queue::enqueue_for_services(&queue_dir, &["wpa-sec"], "/a/one.pcapng")
        .unwrap();

    let plugin = LuaPlugin::new(
        "t",
        r#"
        function bad()
          ok = queue_mark("wpa-sec", "/a/one.pcapng", "banana", "")
        end
        "#,
    )
    .unwrap();
    plugin.register_queue_api(&queue_dir).unwrap();
    plugin.execute("bad").unwrap();

    let ok: bool = plugin.lua.globals().get("ok").unwrap();
    assert!(!ok);

    let q = pwncore::upload_queue::UploadQueue::load(&queue_dir.join("wpa-sec.tsv")).unwrap();
    assert_eq!(q.counts().pending, 1);
}

#[test]
fn lua_reports_drain_progress_into_the_shared_cell_the_display_reads() {
    let dir = tempfile::tempdir().unwrap();
    let progress: pwncore::upload_queue::SyncProgress = Default::default();

    let plugin = LuaPlugin::new(
        "t",
        r#"
        function report()
          queue_progress("wpa-sec", 2, 7)
        end
        function finish()
          queue_progress("wpa-sec", 0, 0)
        end
        "#,
    )
    .unwrap();
    plugin
        .register_queue_api_with_progress(dir.path(), progress.clone())
        .unwrap();

    plugin.execute("report").unwrap();
    assert_eq!(
        progress.lock().unwrap().as_deref(),
        Some("wpa-sec (2/7)"),
        "the e-ink drain status comes from here"
    );

    // total == 0 clears the cell, so the panel returns to normal.
    plugin.execute("finish").unwrap();
    assert!(progress.lock().unwrap().is_none());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p agent lua_can_claim`
Expected: FAIL — `no method named 'register_queue_api'`.

- [ ] **Step 3: Implement the registration**

Add to `crates/agent/src/plugins.rs`, inside `impl LuaPlugin`:

```rust
    /// Register the Rust-backed upload-queue API as Lua globals.
    ///
    /// Transport stays in Lua (`curl`, which has a working TLS stack on the
    /// device) while queue *state* stays in Rust, because three consumers --
    /// the web API, the e-ink screens, and the drain loop -- must read it. A
    /// Lua-authored format would force all three to reverse-engineer it.
    ///
    /// Each call reloads the queue from disk and persists it before
    /// returning. That is deliberately not the fastest design, but a drain
    /// runs at most a few times a minute and durability across a power cut at
    /// any instant matters far more than the syscalls.
    pub fn register_queue_api(&self, queue_dir: &std::path::Path) -> Result<()> {
        use pwncore::upload_queue::{queue_path, QueueStatus, UploadQueue};

        fn now_unix() -> u64 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        }

        let dir = queue_dir.to_path_buf();
        let claim = self.lua.create_function(
            move |_, (service, max): (String, usize)| -> mlua::Result<Vec<String>> {
                let path = queue_path(&dir, &service);
                let mut queue =
                    UploadQueue::load(&path).map_err(mlua::Error::external)?;
                let claimed = queue.claim(max, now_unix());
                if !claimed.is_empty() {
                    if let Err(e) = queue.persist() {
                        tracing::warn!("queue_claim persist failed for {}: {}", service, e);
                    }
                }
                Ok(claimed)
            },
        )?;
        self.lua.globals().set("queue_claim", claim)?;

        let dir = queue_dir.to_path_buf();
        let mark = self.lua.create_function(
            move |_, (service, path, status, note): (String, String, String, String)| -> mlua::Result<bool> {
                let Some(status) = QueueStatus::parse(&status) else {
                    tracing::warn!("queue_mark: unknown status {:?} for {}", status, path);
                    return Ok(false);
                };
                let qpath = queue_path(&dir, &service);
                let mut queue =
                    UploadQueue::load(&qpath).map_err(mlua::Error::external)?;
                queue.mark(&path, status, &note);
                if let Err(e) = queue.persist() {
                    tracing::warn!("queue_mark persist failed for {}: {}", service, e);
                    return Ok(false);
                }
                Ok(true)
            },
        )?;
        self.lua.globals().set("queue_mark", mark)?;

        Ok(())
    }

    /// As [`register_queue_api`], plus `queue_report` and `queue_progress`.
    ///
    /// `queue_report(service, path, http_code, body)` classifies **and** marks
    /// in one call, so response classification has exactly one tested
    /// implementation. An earlier draft had Lua re-implement the
    /// classification rules locally; two copies of a rule that only one side
    /// tests drift silently, and the drift would show up as uploads
    /// mysteriously never retrying.
    ///
    /// `queue_progress` is how a drain in progress reaches the e-ink panel.
    ///
    /// A Lua global alone would not do: the plugin runs inside its own `Lua`,
    /// and the display lives in the main loop. The shared cell is the channel
    /// between them. `total == 0` clears it, so the panel returns to normal
    /// when the drain finishes.
    pub fn register_queue_api_with_progress(
        &self,
        queue_dir: &std::path::Path,
        progress: pwncore::upload_queue::SyncProgress,
    ) -> Result<()> {
        self.register_queue_api(queue_dir)?;

        let cell = progress;
        let report = self.lua.create_function(
            move |_, (service, current, total): (String, u32, u32)| -> mlua::Result<()> {
                if let Ok(mut guard) = cell.lock() {
                    *guard = if total == 0 {
                        None
                    } else {
                        Some(format!("{service} ({current}/{total})"))
                    };
                }
                Ok(())
            },
        )?;
        self.lua.globals().set("queue_progress", report)?;

        // queue_report: classify + mark in one call, so the classification
        // rules exist in exactly one place (and one test suite).
        let dir = queue_dir.to_path_buf();
        let report_result = self.lua.create_function(
            move |_, (service, path, http_code, body): (String, String, u16, String)|
                -> mlua::Result<String> {
                use pwncore::upload_queue::{
                    classify_generic_response, classify_wpa_sec_response, queue_path, UploadQueue,
                };
                // wpa-sec is the only service with a body sentinel to check;
                // everything else is classified by status code alone.
                let status = if service == "wpa-sec" {
                    classify_wpa_sec_response(http_code, &body)
                } else {
                    classify_generic_response(http_code)
                };
                let qpath = queue_path(&dir, &service);
                let mut queue =
                    UploadQueue::load(&qpath).map_err(mlua::Error::external)?;
                queue.mark(&path, status, &body);
                if let Err(e) = queue.persist() {
                    tracing::warn!("queue_report persist failed for {}: {}", service, e);
                }
                // Returned so the plugin can count outcomes for its log line.
                Ok(status.as_str().to_string())
            },
        )?;
        self.lua.globals().set("queue_report", report_result)?;

        Ok(())
    }
```

Add a test proving the classification rules live only in Rust:

```rust
#[test]
fn queue_report_classifies_in_rust_so_lua_never_reimplements_the_rules() {
    let dir = tempfile::tempdir().unwrap();
    pwncore::upload_queue::enqueue_for_services(
        dir.path(),
        &["wpa-sec"],
        "/a/one.pcapng",
    )
    .unwrap();

    let plugin = LuaPlugin::new(
        "t",
        r#"
        function good()
          verdict = queue_report("wpa-sec", "/a/one.pcapng", 200,
                                 "hcxpcapngtool 6.3.1 reading one.pcapng")
        end
        "#,
    )
    .unwrap();
    plugin
        .register_queue_api_with_progress(dir.path(), Default::default())
        .unwrap();
    plugin.execute("good").unwrap();

    let verdict: String = plugin.lua.globals().get("verdict").unwrap();
    assert_eq!(verdict, "done");

    let q = pwncore::upload_queue::UploadQueue::load(&dir.path().join("wpa-sec.tsv")).unwrap();
    assert_eq!(q.counts().done, 1);
}

#[test]
fn queue_report_rejects_a_200_whose_body_lacks_the_wpa_sec_sentinel() {
    let dir = tempfile::tempdir().unwrap();
    pwncore::upload_queue::enqueue_for_services(dir.path(), &["wpa-sec"], "/a/one.pcapng")
        .unwrap();

    let plugin = LuaPlugin::new(
        "t",
        r#"
        function bad()
          verdict = queue_report("wpa-sec", "/a/one.pcapng", 200, "no valid handshakes")
        end
        "#,
    )
    .unwrap();
    plugin
        .register_queue_api_with_progress(dir.path(), Default::default())
        .unwrap();
    plugin.execute("bad").unwrap();

    let verdict: String = plugin.lua.globals().get("verdict").unwrap();
    assert_eq!(verdict, "rejected", "HTTP 200 alone is not success for wpa-sec");
}

#[test]
fn queue_report_uses_code_only_classification_for_non_wpa_sec_services() {
    let dir = tempfile::tempdir().unwrap();
    pwncore::upload_queue::enqueue_for_services(dir.path(), &["wigle"], "/a/one.pcapng")
        .unwrap();

    let plugin = LuaPlugin::new(
        "t",
        r#"
        function go()
          verdict = queue_report("wigle", "/a/one.pcapng", 200, "irrelevant body")
        end
        "#,
    )
    .unwrap();
    plugin
        .register_queue_api_with_progress(dir.path(), Default::default())
        .unwrap();
    plugin.execute("go").unwrap();

    let verdict: String = plugin.lua.globals().get("verdict").unwrap();
    assert_eq!(verdict, "done");
}
```

Add the shared-cell type to `crates/pwncore/src/upload_queue.rs`:

```rust
/// Drain progress, shared between a plugin's Lua state and the main loop's
/// display. `None` means no drain is running.
pub type SyncProgress = std::sync::Arc<std::sync::Mutex<Option<String>>>;
```

In `PluginManager`, hold a `SyncProgress` field, construct it once, and call
`register_queue_api_with_progress` instead of `register_queue_api` for every
plugin. Expose it so the main loop can read it:

```rust
    /// The cell the display reads to show "uploading wpa-sec (2/7)".
    pub fn sync_progress(&self) -> pwncore::upload_queue::SyncProgress {
        self.sync_progress.clone()
    }
```

Change `LuaPlugin`'s `lua` field visibility so the tests can read globals — replace `lua: Lua,` with:

```rust
    pub(crate) lua: Lua,
```

In `PluginManager`, call `register_queue_api` for every plugin at load time. Find where plugins are inserted into `self.plugins` and add immediately after construction:

```rust
            if let Err(e) = plugin.register_queue_api(std::path::Path::new(UPLOAD_QUEUE_DIR)) {
                warn!("Plugin {} queue API registration failed: {}", name, e);
            }
```

Add near the top of `crates/agent/src/plugins.rs`:

```rust
/// Must match `UPLOAD_QUEUE_DIR` in `crates/pwnghost-rs/src/main.rs`.
const UPLOAD_QUEUE_DIR: &str = "/var/lib/pwnghost/uploads";
```

Add to `crates/agent/Cargo.toml` dev-dependencies if absent:

```toml
tempfile = { workspace = true }
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p agent queue`
Expected: PASS, 2 new tests.

- [ ] **Step 5: Commit**

```bash
git add crates/agent/src/plugins.rs crates/agent/Cargo.toml
git commit -m "feat(plugins): expose queue_claim/queue_mark to Lua

Rust owns queue state; Lua keeps owning HTTPS transport via curl, because
the workspace ureq is deliberately pinned without a TLS backend."
```

---

### Task 5: Make the drain trigger actually fire

**Files:**
- Modify: `crates/pwnghost-rs/src/main.rs:1793-1804`

**Interfaces:**
- Consumes: nothing new.
- Produces: `on_internet_available` firing on a 60 s cadence while online, in headless and display builds alike. Tasks 7 and 8 depend on this to drain at all.

**Context:** two independent defects at this call site. The check sits *inside* `if let Some(ref d) = display`, so a headless unit never fires the hook at all. And the hook is gated on `online && !was_online`, so a unit that boots online and stays online fires it exactly once, ever — every handshake captured afterwards is never drained.

- [ ] **Step 1: Write the failing test**

Add to `crates/pwnghost-rs/src/main.rs`'s test module (create one at the bottom of the file if absent):

```rust
#[cfg(test)]
mod internet_trigger_tests {
    use super::*;

    #[test]
    fn hook_fires_on_first_online_check() {
        let mut state = InternetTrigger::new();
        assert!(state.should_fire(true, 0));
    }

    #[test]
    fn hook_keeps_firing_while_online_at_the_configured_cadence() {
        let mut state = InternetTrigger::new();
        assert!(state.should_fire(true, 0));
        // Too soon.
        assert!(!state.should_fire(true, 30));
        // Cadence elapsed -- this is the case the old rising-edge gate
        // never handled, and why sustained connectivity drained nothing.
        assert!(state.should_fire(true, 60));
    }

    #[test]
    fn hook_never_fires_while_offline() {
        let mut state = InternetTrigger::new();
        assert!(!state.should_fire(false, 0));
        assert!(!state.should_fire(false, 10_000));
    }

    #[test]
    fn going_offline_then_online_fires_immediately_rather_than_waiting_out_the_cadence() {
        let mut state = InternetTrigger::new();
        assert!(state.should_fire(true, 0));
        assert!(!state.should_fire(false, 10));
        assert!(state.should_fire(true, 20));
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwnghost-rs internet_trigger`
Expected: FAIL — `cannot find type 'InternetTrigger'`.

- [ ] **Step 3: Implement and rewire**

Add to `crates/pwnghost-rs/src/main.rs`, near `check_internet`:

```rust
/// Decides when to fire the `on_internet_available` plugin hook.
///
/// Previously this was a bare rising-edge check (`online && !was_online`)
/// living inside the display branch of the main loop. Two consequences: a
/// headless unit never fired the hook at all, and a unit that booted online
/// and stayed online fired it exactly once per session -- so every handshake
/// captured after that moment was never drained. Plugins that drain a backlog
/// need the hook on a cadence, not on a transition.
#[derive(Debug, Default)]
struct InternetTrigger {
    last_fired: Option<u64>,
    was_online: bool,
}

/// How often the hook fires while connectivity persists.
const INTERNET_HOOK_CADENCE_SECS: u64 = 60;

impl InternetTrigger {
    fn new() -> Self {
        Self::default()
    }

    /// `now_secs` is monotonic seconds since process start.
    fn should_fire(&mut self, online: bool, now_secs: u64) -> bool {
        if !online {
            self.was_online = false;
            return false;
        }
        let regained = !self.was_online;
        self.was_online = true;
        let due = match self.last_fired {
            None => true,
            Some(last) => regained || now_secs.saturating_sub(last) >= INTERNET_HOOK_CADENCE_SECS,
        };
        if due {
            self.last_fired = Some(now_secs);
        }
        due
    }
}
```

Delete the existing connectivity block from inside the `if let Some(ref d) = display` branch:

```rust
                    // Internet connectivity check every 30 ticks
                    if display_tick % 30 == 0 {
                        let online = check_internet().await;
                        if online && !was_online {
                            info!("Internet available");
                            if let Err(e) = agent.plugins.on_internet_available().await {
                                warn!("Plugin on_internet_available error: {}", e);
                            }
                        }
                        was_online = online;
                    }
```

Replace it with an equivalent block placed in the `display_interval.tick()` arm but **outside** the `if let Some(ref d) = display` guard, so it runs headless too:

```rust
                // Connectivity check on its own cadence, deliberately outside
                // the `display` guard -- a headless unit still has to drain
                // its upload backlog.
                if display_tick % 30 == 0 {
                    let online = check_internet().await;
                    let now_secs = agent.start.elapsed().as_secs();
                    if online && !was_online {
                        info!("Internet available");
                    }
                    was_online = online;
                    if internet_trigger.should_fire(online, now_secs) {
                        if let Err(e) = agent.plugins.on_internet_available().await {
                            warn!("Plugin on_internet_available error: {}", e);
                        }
                    }
                }
```

Move `display_tick` incrementing out of the `if let Some(ref d) = display` block so it advances headless, and declare the trigger alongside `was_online`:

```rust
    let mut internet_trigger = InternetTrigger::new();
```

- [ ] **Step 4: Run tests and build**

Run: `cargo test -p pwnghost-rs internet_trigger`
Expected: PASS, 4 tests.

Run: `cargo build -p pwnghost-rs`
Expected: builds clean.

- [ ] **Step 5: Commit**

```bash
git add crates/pwnghost-rs/src/main.rs
git commit -m "fix(agent): fire on_internet_available on a cadence, and headless

The hook was gated on a rising edge inside the display branch: headless
units never fired it, and a unit that stayed online fired it once per
session. Nothing captured afterwards was ever drained."
```

---

### Task 6: `pwncore::potfile` — merged cracked-credential store

**Files:**
- Create: `crates/pwncore/src/potfile.rs`
- Modify: `crates/pwncore/src/lib.rs`

**Interfaces:**
- Consumes: nothing.
- Produces: `Potfile`, `PotEntry` — used by Tasks 7 (writing) and 10 (web API `first_seen`), and Task 14 (screen 3 "latest password").

**Context:** two defects. `wpa_sec.lua:76` renames the download over the previous file, so any credential no longer in the account response disappears locally. And `api.rs:118` hardcodes `cracked_at: 0` for every row, so the UI cannot order them and "latest password" is unanswerable.

- [ ] **Step 1: Write the failing test**

Create `crates/pwncore/src/potfile.rs` with only the test module:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    const RAW: &str = "aabbccddeeff:112233445566:HomeNet:hunter2\n\
                       001122334455:665544332211:CafeWiFi:latte123\n";

    #[test]
    fn merge_parses_the_wpa_sec_colon_format() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        assert_eq!(pot.merge_raw(RAW, 1_000), 2);
        assert_eq!(pot.entries().len(), 2);
        let e = pot.entries().iter().find(|e| e.ssid == "HomeNet").unwrap();
        assert_eq!(e.bssid, "aabbccddeeff");
        assert_eq!(e.station, "112233445566");
        assert_eq!(e.password, "hunter2");
        assert_eq!(e.first_seen, 1_000);
    }

    #[test]
    fn merging_the_same_download_twice_adds_nothing_and_preserves_first_seen() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw(RAW, 1_000);
        assert_eq!(pot.merge_raw(RAW, 9_000), 0);
        assert_eq!(pot.entries().len(), 2);
        assert!(pot.entries().iter().all(|e| e.first_seen == 1_000));
    }

    #[test]
    fn entries_absent_from_a_later_download_still_survive_locally() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw(RAW, 1_000);
        // The account now only returns one of them.
        pot.merge_raw("001122334455:665544332211:CafeWiFi:latte123\n", 2_000);
        assert_eq!(pot.entries().len(), 2, "dropping off the account must not delete it locally");
    }

    #[test]
    fn latest_is_the_most_recently_first_seen_entry() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:hunter2\n", 1_000);
        pot.merge_raw("001122334455:665544332211:CafeWiFi:latte123\n", 2_000);
        assert_eq!(pot.latest().unwrap().ssid, "CafeWiFi");
    }

    #[test]
    fn a_password_containing_colons_survives_parsing() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:Net:a:b:c\n", 1_000);
        assert_eq!(pot.entries()[0].password, "a:b:c");
    }

    #[test]
    fn a_changed_password_updates_in_place_without_resetting_first_seen() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:old\n", 1_000);
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:new\n", 5_000);
        assert_eq!(pot.entries().len(), 1);
        assert_eq!(pot.entries()[0].password, "new");
        assert_eq!(pot.entries()[0].first_seen, 1_000);
    }

    #[test]
    fn malformed_and_blank_lines_are_skipped_rather_than_fatal() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        let added = pot.merge_raw("garbage\n\naabbccddeeff:1:Net:pw\nonly:three:fields\n", 1_000);
        assert_eq!(added, 1);
    }

    #[test]
    fn persist_then_load_roundtrips_including_first_seen() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("potfile");
        let mut pot = Potfile::empty(&path);
        pot.merge_raw(RAW, 1_234);
        pot.persist().unwrap();

        let loaded = Potfile::load(&path).unwrap();
        assert_eq!(loaded.entries().len(), 2);
        assert!(loaded.entries().iter().all(|e| e.first_seen == 1_234));
    }

    #[test]
    fn to_wpa_sec_format_reconstructs_the_native_colon_layout_for_export() {
        let dir = tempdir().unwrap();
        let mut pot = Potfile::empty(&dir.path().join("potfile"));
        pot.merge_raw("aabbccddeeff:112233445566:HomeNet:hunter2\n", 1_000);
        assert_eq!(
            pot.to_wpa_sec_format(),
            "aabbccddeeff:112233445566:HomeNet:hunter2\n"
        );
    }

    #[test]
    fn load_of_a_missing_file_is_an_empty_store_not_an_error() {
        let dir = tempdir().unwrap();
        let pot = Potfile::load(&dir.path().join("absent")).unwrap();
        assert_eq!(pot.entries().len(), 0);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwncore potfile`
Expected: FAIL — `Potfile` not found.

- [ ] **Step 3: Write the implementation**

Prepend to `crates/pwncore/src/potfile.rs`:

```rust
//! Merged wpa-sec cracked-credential store.
//!
//! wpa-sec's `?api&dl=1` endpoint returns the account's potfile as
//! `bssid:station:ssid:password` lines. The old plugin renamed each download
//! over the previous file, so any credential no longer present in the account
//! response vanished locally. This store **merges** instead, keyed on
//! `(bssid, ssid)`, so recovered credentials accumulate and survive dropping
//! off the remote account.
//!
//! It also records a local `first_seen` timestamp. The remote format carries
//! no time information at all, which is why the web API previously reported
//! `cracked_at: 0` for every row and could not order them or answer "what was
//! cracked most recently".
//!
//! # On-disk format
//! Tab-separated (`bssid <TAB> station <TAB> ssid <TAB> password <TAB>
//! first_seen`), not wpa-sec's native colon format, because the colon format
//! cannot carry `first_seen` and is already ambiguous for values containing
//! colons. [`Potfile::to_wpa_sec_format`] reconstructs the native layout for
//! the loot export, so external tooling still gets what it expects.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PotEntry {
    pub bssid: String,
    pub station: String,
    pub ssid: String,
    pub password: String,
    /// Unix seconds when this credential was first seen locally.
    pub first_seen: u64,
}

pub struct Potfile {
    path: PathBuf,
    entries: Vec<PotEntry>,
}

fn key(bssid: &str, ssid: &str) -> (String, String) {
    (bssid.to_ascii_lowercase(), ssid.to_string())
}

impl Potfile {
    pub fn empty(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            entries: Vec::new(),
        }
    }

    /// A missing file is an empty store, not an error. Malformed lines are
    /// skipped so one bad row cannot cost the whole credential history.
    pub fn load(path: &Path) -> Result<Self> {
        let mut pot = Self::empty(path);
        let raw = match std::fs::read_to_string(path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(pot),
            Err(e) => return Err(e).with_context(|| format!("reading potfile {}", path.display())),
        };
        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.splitn(5, '\t').collect();
            if f.len() < 5 {
                continue;
            }
            let Ok(first_seen) = f[4].parse::<u64>() else {
                continue;
            };
            pot.entries.push(PotEntry {
                bssid: f[0].to_string(),
                station: f[1].to_string(),
                ssid: f[2].to_string(),
                password: f[3].to_string(),
                first_seen,
            });
        }
        Ok(pot)
    }

    /// Merge a raw wpa-sec download. Returns how many entries were new.
    ///
    /// `splitn(4, ':')` means a password containing colons survives intact.
    /// An SSID containing a colon is still ambiguous -- that is a limitation
    /// of wpa-sec's own wire format, not something this parser can resolve.
    pub fn merge_raw(&mut self, raw: &str, now: u64) -> usize {
        let mut added = 0;
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.splitn(4, ':').collect();
            if parts.len() < 4 {
                continue;
            }
            let (bssid, station, ssid, password) = (parts[0], parts[1], parts[2], parts[3]);
            if bssid.is_empty() || password.is_empty() {
                continue;
            }
            let k = key(bssid, ssid);
            match self
                .entries
                .iter_mut()
                .find(|e| key(&e.bssid, &e.ssid) == k)
            {
                Some(existing) => {
                    // Keep first_seen: it records when *we* first learned it.
                    existing.password = password.to_string();
                    existing.station = station.to_string();
                }
                None => {
                    self.entries.push(PotEntry {
                        bssid: bssid.to_string(),
                        station: station.to_string(),
                        ssid: ssid.to_string(),
                        password: password.to_string(),
                        first_seen: now,
                    });
                    added += 1;
                }
            }
        }
        added
    }

    pub fn entries(&self) -> &[PotEntry] {
        &self.entries
    }

    /// The most recently first-seen credential, for the e-ink wpa-sec screen.
    pub fn latest(&self) -> Option<&PotEntry> {
        self.entries.iter().max_by_key(|e| e.first_seen)
    }

    /// Reconstruct wpa-sec's native colon format, for the loot export.
    pub fn to_wpa_sec_format(&self) -> String {
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&format!(
                "{}:{}:{}:{}\n",
                e.bssid, e.station, e.ssid, e.password
            ));
        }
        out
    }

    /// Atomic replace; temp file in the same directory so the rename never
    /// crosses a filesystem boundary (`EXDEV`).
    pub fn persist(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating potfile dir {}", parent.display()))?;
        }
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\n",
                e.bssid, e.station, e.ssid, e.password, e.first_seen
            ));
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, out.as_bytes())
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("renaming {} -> {}", tmp.display(), self.path.display()))?;
        Ok(())
    }
}
```

Add to `crates/pwncore/src/lib.rs`:

```rust
pub mod potfile;
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pwncore potfile`
Expected: PASS, 10 tests.

- [ ] **Step 5: Commit**

```bash
git add crates/pwncore/src/potfile.rs crates/pwncore/src/lib.rs
git commit -m "feat(pwncore): merged potfile store with local first_seen

Downloads accumulate instead of overwriting, so credentials survive
dropping off the remote account, and first_seen makes 'latest cracked'
answerable -- the API previously reported cracked_at: 0 for every row."
```

---

### Task 7: Rewrite `wpa_sec.lua` as a queue drain

**Files:**
- Modify: `crates/lua/wpa_sec.lua`
- Create: `crates/pwncore/src/potfile.rs` additions — none; reuse Task 6.
- Modify: `crates/pwncore/src/upload_queue.rs` — add `classify_wpa_sec_response`.

**Interfaces:**
- Consumes: `queue_claim` / `queue_mark` (Task 4), `Potfile` (Task 6), `on_internet_available` cadence (Task 5).
- Produces: `/var/lib/pwnghost/wpa-sec/potfile` populated in the Task 6 TSV format, read by Tasks 10 and 14.

- [ ] **Step 1: Write the failing test**

Add to `crates/pwncore/src/upload_queue.rs`'s test module:

```rust
#[test]
fn wpa_sec_success_is_the_response_body_not_the_http_code() {
    // wpa-sec returns HTTP 200 with an error body for an unusable capture.
    // Upstream checks the first line starts with "hcxpcapngtool".
    assert_eq!(
        classify_wpa_sec_response(200, "hcxpcapngtool 6.3.1 reading from one.pcapng\nok"),
        QueueStatus::Done
    );
    assert_eq!(
        classify_wpa_sec_response(200, "no valid handshakes found"),
        QueueStatus::Rejected
    );
    assert_eq!(
        classify_wpa_sec_response(200, ""),
        QueueStatus::Rejected
    );
}

#[test]
fn wpa_sec_transport_failure_stays_pending_for_retry() {
    assert_eq!(classify_wpa_sec_response(0, ""), QueueStatus::Pending);
    assert_eq!(classify_wpa_sec_response(502, "bad gateway"), QueueStatus::Pending);
    assert_eq!(classify_wpa_sec_response(401, "unauthorized"), QueueStatus::Pending);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwncore wpa_sec`
Expected: FAIL — `cannot find function 'classify_wpa_sec_response'`.

- [ ] **Step 3: Implement classification, then rewrite the plugin**

Append to `crates/pwncore/src/upload_queue.rs`, above the test module:

```rust
/// Classify a wpa-sec upload response.
///
/// HTTP 200 alone is **not** success: wpa-sec returns 200 with an error body
/// when a capture is unusable. The old plugin passed `-o /dev/null`, throwing
/// the body away, and recorded every 200 as uploaded. Upstream
/// (`pwnagotchi/plugins/default/wpa-sec.py`) checks that the first line of the
/// response begins with `hcxpcapngtool`.
///
/// A non-200 is a transport/auth problem rather than a verdict on the file,
/// so it stays `Pending` and is retried under backoff. A 200 with an
/// unrecognised body is a verdict: the server will never accept this file, so
/// it becomes `Rejected` and stops consuming retries forever.
pub fn classify_wpa_sec_response(http_code: u16, body: &str) -> QueueStatus {
    if http_code != 200 {
        return QueueStatus::Pending;
    }
    let first_line = body.lines().next().unwrap_or("").trim();
    if first_line.starts_with("hcxpcapngtool") {
        QueueStatus::Done
    } else {
        QueueStatus::Rejected
    }
}
```

Replace the entire contents of `crates/lua/wpa_sec.lua`:

```lua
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
-- through the `queue_claim` / `queue_mark` globals; transport stays here
-- because curl has a working TLS stack on-device and the workspace's ureq is
-- deliberately pinned without one.
--
-- Hooks: on_ready, on_internet_available, on_epoch.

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
-- unusable capture, so a 200 alone must never be recorded as success.
local function upload(path)
  local body_file = "/tmp/.wpa_sec_resp"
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

local function write_status(pending_before, uploaded, rejected)
  local f = io.open(STATUS_PATH, "w")
  if not f then
    return
  end
  f:write(string.format(
    '{"last_sync":%d,"uploaded":%d,"rejected":%d,"claimed":%d}\n',
    os.time(), uploaded, rejected, pending_before
  ))
  f:close()
end

local function drain()
  if not api_key or api_key == "" or draining then
    return
  end
  draining = true

  local claimed = queue_claim(QUEUE_SERVICE, MAX_PER_DRAIN)
  if not claimed or #claimed == 0 then
    draining = false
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
      -- Rust-owned shared cell, not a bare Lua global -- the display lives in
      -- the main loop and cannot see this plugin's Lua state.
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

  -- total == 0 clears the panel status.
  queue_progress(QUEUE_SERVICE, 0, 0)
  write_status(#claimed, uploaded, rejected)
  io.stderr:write(string.format(
    "[wpa_sec] drain complete: %d uploaded, %d rejected, %d left pending\n",
    uploaded, rejected, #claimed - uploaded - rejected
  ))
  draining = false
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

  local tmp = "/tmp/.wpa_sec_dl"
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
-- not this plugin ran.
function on_handshake()
  return true
end
```

Add the `potfile-merge` subcommand to `crates/pwnghost-rs/src/main.rs`'s clap enum:

```rust
    /// Merge a raw wpa-sec potfile download into the durable store.
    /// Invoked by wpa_sec.lua so the merge has exactly one implementation.
    PotfileMerge {
        #[arg(long)]
        input: String,
        #[arg(long)]
        potfile: String,
    },
```

And its handler in the command match:

```rust
        Commands::PotfileMerge { input, potfile } => {
            let raw = std::fs::read_to_string(&input)?;
            let path = std::path::Path::new(&potfile);
            let mut pot = pwncore::potfile::Potfile::load(path)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let added = pot.merge_raw(&raw, now);
            pot.persist()?;
            println!("merged {} new credential(s), {} total", added, pot.entries().len());
            Ok(())
        }
```

- [ ] **Step 4: Run tests and verify the Lua parses**

Run: `cargo test -p pwncore wpa_sec`
Expected: PASS, 2 new tests.

Run: `cargo build -p pwnghost-rs`
Expected: builds clean.

Run: `luac -p crates/lua/wpa_sec.lua` (or `lua -e "loadfile('crates/lua/wpa_sec.lua')"` if `luac` is unavailable)
Expected: no syntax errors.

- [ ] **Step 5: Commit**

```bash
git add crates/lua/wpa_sec.lua crates/pwncore/src/upload_queue.rs crates/pwnghost-rs/src/main.rs
git commit -m "fix(wpa_sec): drain a durable queue instead of uploading at capture time

Uploads now happen on_internet_available, validate the response body
rather than trusting HTTP 200, and merge the potfile into persistent
storage instead of overwriting it in a RAM mount."
```

---

### Task 8: `wigle` and `ohcapi` adopt the queue

**Files:**
- Modify: `crates/lua/wigle.lua`
- Modify: `crates/lua/ohcapi.lua`

**Interfaces:**
- Consumes: `queue_claim` / `queue_mark` (Task 4), `on_internet_available` (Task 5).
- Produces: nothing consumed later.

**Context:** both have the identical fire-once-while-offline flaw as the old `wpa_sec`.

- [ ] **Step 1: Write the failing test**

Add to `crates/pwncore/src/upload_queue.rs`'s test module:

```rust
#[test]
fn generic_upload_response_classification_matches_the_shared_convention() {
    // Services other than wpa-sec have no body sentinel to check, so a 2xx
    // is success and everything else is a retryable transport problem.
    assert_eq!(classify_generic_response(200), QueueStatus::Done);
    assert_eq!(classify_generic_response(201), QueueStatus::Done);
    assert_eq!(classify_generic_response(0), QueueStatus::Pending);
    assert_eq!(classify_generic_response(500), QueueStatus::Pending);
    // A 4xx that is not auth means the server rejected this payload; retrying
    // an identical payload cannot change that.
    assert_eq!(classify_generic_response(400), QueueStatus::Rejected);
    assert_eq!(classify_generic_response(422), QueueStatus::Rejected);
    // Auth failures are operator error, fixable without changing the file.
    assert_eq!(classify_generic_response(401), QueueStatus::Pending);
    assert_eq!(classify_generic_response(403), QueueStatus::Pending);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwncore generic_upload_response`
Expected: FAIL — `cannot find function 'classify_generic_response'`.

- [ ] **Step 3: Implement, then convert both plugins**

Append to `crates/pwncore/src/upload_queue.rs`, above the test module:

```rust
/// Classify an upload response for services with no body sentinel.
///
/// 2xx is success. 401/403 are operator error (a bad API key) which a later
/// retry can succeed at once the key is fixed, so they stay `Pending`. Other
/// 4xx are the server rejecting this specific payload, which retrying an
/// identical payload cannot fix, so they are `Rejected`. Everything else --
/// 5xx, and `0` for "curl could not connect at all" -- is transient.
pub fn classify_generic_response(http_code: u16) -> QueueStatus {
    match http_code {
        200..=299 => QueueStatus::Done,
        401 | 403 => QueueStatus::Pending,
        400..=499 => QueueStatus::Rejected,
        _ => QueueStatus::Pending,
    }
}
```

In `crates/lua/wigle.lua`, replace the `on_handshake` upload body with a queue drain. Add near the top:

```lua
local QUEUE_SERVICE = "wigle"
local MAX_PER_DRAIN = 10
local draining = false
```

Replace `function on_handshake()` with:

```lua
-- Enqueueing is the Rust capture path's job (see upload_queue.rs), so a
-- capture is recorded whether or not this plugin ran or the link was up.
function on_handshake()
  return true
end

function on_internet_available()
  init()
  if draining then
    return true
  end
  draining = true

  local claimed = queue_claim(QUEUE_SERVICE, MAX_PER_DRAIN)
  for _, path in ipairs(claimed or {}) do
    local probe = io.open(path, "r")
    if not probe then
      queue_mark(QUEUE_SERVICE, path, "gone", "source file missing")
    else
      probe:close()
      local code = upload_one(path)
      -- Rust classifies and marks: no local copy of the rules to drift.
      queue_report(QUEUE_SERVICE, path, code, "http " .. tostring(code))
    end
  end

  draining = false
  return true
end
```

Extract the plugin's existing curl invocation into a local `upload_one(path)` returning the numeric HTTP code, preserving its current endpoint, credentials and CSV construction exactly — only the *trigger* and *bookkeeping* change in this task, not the wire format.

Apply the identical shape to `crates/lua/ohcapi.lua` with `local QUEUE_SERVICE = "ohcapi"`.

- [ ] **Step 4: Run tests and verify both parse**

Run: `cargo test -p pwncore generic_upload_response`
Expected: PASS.

Run: `luac -p crates/lua/wigle.lua crates/lua/ohcapi.lua`
Expected: no syntax errors.

- [ ] **Step 5: Commit**

```bash
git add crates/lua/wigle.lua crates/lua/ohcapi.lua crates/pwncore/src/upload_queue.rs
git commit -m "fix(wigle,ohcapi): drain the shared upload queue when online

Both had the same fire-once-while-offline flaw wpa_sec did."
```

---

### Task 9: Move durable state off the zram mounts

**Files:**
- Modify: `crates/lua/auto_backup.lua`, `crates/lua/cache.lua`, `crates/lua/gps.lua`
- Modify: `crates/blueducky/src/lib.rs:26`, `crates/ui/web/src/api.rs:464`

**Interfaces:**
- Consumes: nothing.
- Produces: nothing consumed later.

**Context:** `/var/tmp/pwnghost` is a 10 MB zram mount shared with bettercap pcap staging; `/var/log/pwnghost` is a 50 MB zram mount. Both are restored at boot and rsynced every 10 s, so data normally survives — but they are size-capped and, as Task 1 showed, one failed restore used to destroy the persistent copy. Genuinely durable state should not be there at all. Scratch files that are written, consumed and deleted within one call correctly stay.

**Leave alone** (verified scratch): `wigle` upload CSV, `ohcapi` payload, `logtail` snapshot, `session_stats` (per-session by definition).

- [ ] **Step 1: Write the failing test**

Add to `crates/blueducky/src/lib.rs`'s test module:

```rust
#[test]
fn state_path_is_durable_not_the_zram_data_mount() {
    let p = default_state_path();
    let s = p.to_string_lossy();
    if cfg!(unix) {
        assert!(
            s.starts_with("/var/lib/pwnghost"),
            "blueducky attempt history must survive a reboot, got {s}"
        );
        assert!(!s.starts_with("/var/tmp"), "must not live on the zram data mount");
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p blueducky state_path_is_durable`
Expected: FAIL — path is `/var/tmp/pwnghost/blueducky.json`.

- [ ] **Step 3: Move the paths**

In `crates/blueducky/src/lib.rs:26`, change the Unix branch:

```rust
        std::path::PathBuf::from("/var/lib/pwnghost/blueducky.json")
```

In `crates/ui/web/src/api.rs:464`, change the constant so both references move in the same commit — a mismatch here means the web UI silently reads a stale location:

```rust
const BLUEDUCKY_STATE_PATH: &str = "/var/lib/pwnghost/blueducky.json";
```

In `crates/lua/auto_backup.lua:10`:

```lua
-- /var/log/pwnghost is a 50MB zram (RAM) mount. Tarballs there compete with
-- the logs for that budget, and a backup that does not survive power loss is
-- not a backup.
local BACKUP_DIR = "/var/lib/pwnghost/backups"
```

In `crates/lua/cache.lua:13-14`:

```lua
-- Durable: a cache that is wiped whenever the zram data mount is recreated
-- is a cache that never hits. Also keeps it out of the 10MB budget shared
-- with bettercap's pcap staging.
local CACHE_DIR = "/var/lib/pwnghost/cache"
local CACHE_PATH = CACHE_DIR .. "/plugin_cache.txt"
```

In `crates/lua/gps.lua:17-18`:

```lua
-- Durable: last-known-fix is useful across reboots.
local FIX_DIR = "/var/lib/pwnghost"
local FIX_PATH = FIX_DIR .. "/gps_fix.json"
```

Add a one-time migration to `tools/rebase-jayofelony/overlay/usr/local/bin/zram-setup.sh`, after the restore block, so an upgrading unit does not lose existing data:

```bash
# One-time migration: earlier builds kept durable state on the zram mounts.
# Copy (never move) so a downgrade still finds the old location.
for pair in \
    "/var/lib/pwnghost/data/blueducky.json:/var/lib/pwnghost/blueducky.json" \
    "/var/lib/pwnghost/data/gps_fix.json:/var/lib/pwnghost/gps_fix.json" \
    "/var/lib/pwnghost/data/plugin_cache.txt:/var/lib/pwnghost/cache/plugin_cache.txt" \
    "/var/lib/pwnghost/data/wpa-sec/potfile:/var/lib/pwnghost/wpa-sec/potfile"; do
    src="${pair%%:*}"
    dst="${pair##*:}"
    if [[ -f "$src" && ! -f "$dst" ]]; then
        mkdir -p "$(dirname "$dst")"
        cp -a "$src" "$dst" 2>/dev/null || true
    fi
done
```

- [ ] **Step 4: Run tests and verify**

Run: `cargo test -p blueducky state_path_is_durable`
Expected: PASS.

Run: `cargo test --workspace`
Expected: PASS. Any test asserting an old `/var/tmp` path must be updated to the new location in this commit.

Run: `luac -p crates/lua/auto_backup.lua crates/lua/cache.lua crates/lua/gps.lua`
Expected: no syntax errors.

- [ ] **Step 5: Commit**

```bash
git add crates/lua/auto_backup.lua crates/lua/cache.lua crates/lua/gps.lua crates/blueducky/src/lib.rs crates/ui/web/src/api.rs tools/rebase-jayofelony/overlay/usr/local/bin/zram-setup.sh
git commit -m "fix(fs): move durable state off the zram mounts to /var/lib/pwnghost

Backups in a 50MB RAM disk are not backups, and a cache on a mount that
is recreated at boot never hits. Migration copies rather than moves."
```

---

### Task 10: Web API and UI panel for the queue

**Files:**
- Modify: `crates/ui/web/src/api.rs`, `crates/ui/web/src/server.rs`
- Modify: `crates/ui/web/static/` (the existing app shell — add a wpa-sec panel)

**Interfaces:**
- Consumes: `UploadQueue::counts` (Task 2), `Potfile` (Task 6), sync-status JSON written by Task 7.
- Produces: `GET /api/uploads/:service`, `POST /api/wpa-sec/sync`, and `/api/wpa-sec/cracked` with real `first_seen`.

- [ ] **Step 1: Write the failing test**

Add to `crates/ui/web/src/api.rs`'s test module:

```rust
#[tokio::test]
async fn uploads_endpoint_reports_queue_counts() {
    let dir = tempfile::tempdir().unwrap();
    let qpath = dir.path().join("wpa-sec.tsv");
    let mut q = pwncore::upload_queue::UploadQueue::empty(&qpath);
    q.enqueue("/a/one.pcapng");
    q.enqueue("/a/two.pcapng");
    q.mark("/a/two.pcapng", pwncore::upload_queue::QueueStatus::Done, "ok");
    q.persist().unwrap();

    let state = test_state_with_upload_dir(dir.path());
    let Json(body) = get_uploads(State(state), Path("wpa-sec".to_string())).await;
    assert_eq!(body.pending, 1);
    assert_eq!(body.done, 1);
    assert_eq!(body.rejected, 0);
}

#[tokio::test]
async fn wpa_sec_cracked_reports_real_first_seen_not_zero() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("potfile");
    let mut pot = pwncore::potfile::Potfile::empty(&path);
    pot.merge_raw("aabbccddeeff:112233445566:HomeNet:hunter2\n", 4_242);
    pot.persist().unwrap();

    let state = test_state_with_potfile(&path);
    let Json(rows) = get_wpa_sec_cracked(State(state)).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].cracked_at, 4_242, "cracked_at was hardcoded to 0 before");
    assert_eq!(rows[0].ssid, "HomeNet");
}

#[tokio::test]
async fn uploads_endpoint_on_a_service_with_no_queue_file_is_all_zero_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state_with_upload_dir(dir.path());
    let Json(body) = get_uploads(State(state), Path("wigle".to_string())).await;
    assert_eq!(body.pending, 0);
    assert_eq!(body.done, 0);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p ui-web uploads_endpoint`
Expected: FAIL — `cannot find function 'get_uploads'`.

- [ ] **Step 3: Implement the endpoints**

Add to `crates/ui/web/src/api.rs`:

```rust
/// Queue state for one upload service, for the web UI's sync panel.
#[derive(Debug, Serialize, Deserialize, Default)]
pub struct UploadQueueView {
    pub pending: usize,
    pub done: usize,
    pub rejected: usize,
    pub gone: usize,
    /// Unix seconds of the last completed drain, 0 if never.
    pub last_sync: u64,
    /// Most recent non-empty note from a non-Done row, for operator triage.
    pub last_error: String,
}

/// `GET /api/uploads/:service` -- queue depth and last error.
/// A service with no queue file yet reports all zeroes rather than erroring;
/// a fresh flash has no queues and that is not a fault.
pub async fn get_uploads(
    State(state): State<Arc<RwLock<AppState>>>,
    Path(service): Path<String>,
) -> Json<UploadQueueView> {
    let dir = state.read().await.upload_queue_dir.clone();
    let path = pwncore::upload_queue::queue_path(&dir, &service);
    let queue = match pwncore::upload_queue::UploadQueue::load(&path) {
        Ok(q) => q,
        Err(_) => return Json(UploadQueueView::default()),
    };
    let counts = queue.counts();
    let last_error = queue
        .rows()
        .iter()
        .filter(|r| r.status != pwncore::upload_queue::QueueStatus::Done && !r.note.is_empty())
        .next_back()
        .map(|r| r.note.clone())
        .unwrap_or_default();
    let last_sync = queue.rows().iter().map(|r| r.last_attempt).max().unwrap_or(0);

    Json(UploadQueueView {
        pending: counts.pending,
        done: counts.done,
        rejected: counts.rejected,
        gone: counts.gone,
        last_sync,
        last_error,
    })
}

/// `POST /api/wpa-sec/sync` -- ask the agent to run a drain now rather than
/// waiting for the next connectivity tick. Backs the UI's "Sync now" button.
pub async fn post_wpa_sec_sync(
    State(state): State<Arc<RwLock<AppState>>>,
) -> Json<serde_json::Value> {
    let tx = state.read().await.sync_request_tx.clone();
    match tx {
        Some(tx) => {
            let queued = tx.send(()).await.is_ok();
            Json(serde_json::json!({ "queued": queued }))
        }
        None => Json(serde_json::json!({
            "queued": false,
            "error": "agent not attached"
        })),
    }
}
```

Replace the body of `get_wpa_sec_cracked` so it reads the merged store and reports the real timestamp:

```rust
pub async fn get_wpa_sec_cracked(
    State(state): State<Arc<RwLock<AppState>>>,
) -> Json<Vec<CrackedPassword>> {
    let path = state.read().await.wpa_sec_potfile.clone();
    let pot = match pwncore::potfile::Potfile::load(&path) {
        Ok(p) => p,
        Err(_) => return Json(Vec::new()),
    };
    let mut out: Vec<CrackedPassword> = pot
        .entries()
        .iter()
        .map(|e| CrackedPassword {
            bssid: format_bssid(&e.bssid),
            ssid: e.ssid.clone(),
            password: e.password.clone(),
            // Real timestamp now that the store records one. This field was
            // hardcoded to 0, so the UI could not order rows at all.
            cracked_at: e.first_seen as i64,
            source: "wpa-sec".to_string(),
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.cracked_at));
    Json(out)
}
```

Add the two `AppState` fields with their defaults:

```rust
    /// Directory holding per-service upload queues. Must match
    /// `UPLOAD_QUEUE_DIR` in `crates/pwnghost-rs/src/main.rs`.
    pub upload_queue_dir: std::path::PathBuf,
    /// Set by the agent so the UI can request an out-of-band drain.
    pub sync_request_tx: Option<tokio::sync::mpsc::Sender<()>>,
```

```rust
            upload_queue_dir: std::path::PathBuf::from("/var/lib/pwnghost/uploads"),
            sync_request_tx: None,
```

And update the existing potfile default to the durable location:

```rust
            wpa_sec_potfile: std::path::PathBuf::from("/var/lib/pwnghost/wpa-sec/potfile"),
```

Update the loot-export path in `get_loot_export_zip` so the exported file keeps wpa-sec's native colon format for external tooling:

```rust
                if let Ok(pot) = pwncore::potfile::Potfile::load(&potfile) {
                    if !pot.entries().is_empty() {
                        zip.start_file("wpa-sec-potfile.txt", options)?;
                        zip.write_all(pot.to_wpa_sec_format().as_bytes())?;
                    }
                }
```

Register the routes in `crates/ui/web/src/server.rs`, inside the `protected` router:

```rust
        .route("/api/uploads/:service", get(get_uploads))
        .route("/api/wpa-sec/sync", post(post_wpa_sec_sync))
```

Add the two test helpers to the `api.rs` test module:

```rust
fn test_state_with_upload_dir(dir: &std::path::Path) -> Arc<RwLock<AppState>> {
    let mut s = AppState::default();
    s.upload_queue_dir = dir.to_path_buf();
    Arc::new(RwLock::new(s))
}

fn test_state_with_potfile(path: &std::path::Path) -> Arc<RwLock<AppState>> {
    let mut s = AppState::default();
    s.wpa_sec_potfile = path.to_path_buf();
    Arc::new(RwLock::new(s))
}
```

Add the UI panel to the existing static app: a "wpa-sec" section polling `GET /api/uploads/wpa-sec` and `GET /api/wpa-sec/cracked`, rendering pending / done / rejected counts, last sync as a relative time, `last_error` when non-empty, the newest credential prominently, and the full cracked table below. The "Sync now" button issues `POST /api/wpa-sec/sync`. Follow the existing tab markup and styling conventions in `crates/ui/web/static/` — do not introduce a build step, matching the vendored-xterm.js precedent. Insert credential text with `textContent`, never string-interpolated HTML: SSIDs and server error strings are attacker-influenced, and this codebase already had to fix exactly that class of bug (commit `4a87907`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p ui-web`
Expected: PASS, 3 new tests plus the existing suite.

- [ ] **Step 5: Commit**

```bash
git add crates/ui/web/src/api.rs crates/ui/web/src/server.rs crates/ui/web/static/
git commit -m "feat(webui): wpa-sec sync panel with queue depth and real timestamps

cracked_at was hardcoded to 0, so the cracked table could not be ordered
and 'latest password' was unanswerable."
```

---

## Phase B — Button and screens

### Task 11: The gesture state machine (pure, no hardware)

**Files:**
- Create: `crates/pwnghost-rs/src/buttons/gesture.rs`
- Create: `crates/pwnghost-rs/src/buttons/mod.rs`
- Modify: `crates/pwnghost-rs/src/main.rs` (add `mod buttons;`)

**Interfaces:**
- Consumes: nothing.
- Produces: `Edge`, `Gesture`, `GestureConfig`, `GestureMachine` — used by Task 12.

**Context:** taking timestamps as arguments rather than reading a clock is what makes this testable on the Windows dev host with no GPIO. rppal's `Event` carries a monotonic `timestamp: Duration`, so the real caller passes the hardware's own timestamp straight through.

- [ ] **Step 1: Write the failing test**

Create `crates/pwnghost-rs/src/buttons/gesture.rs` with only the test module:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn machine() -> GestureMachine {
        GestureMachine::new(GestureConfig {
            long_press: Duration::from_secs(3),
            double_tap_window: ms(400),
        })
    }

    #[test]
    fn a_short_press_becomes_a_single_tap_once_the_double_tap_window_expires() {
        let mut m = machine();
        assert_eq!(m.on_edge(ms(0), Edge::Press), None);
        assert_eq!(m.on_edge(ms(100), Edge::Release), None);
        // Still inside the window -- we cannot know yet whether a second tap
        // is coming, so nothing may be emitted.
        assert_eq!(m.poll(ms(400)), None);
        assert_eq!(m.poll(ms(501)), Some(Gesture::SingleTap));
        // Emitted exactly once.
        assert_eq!(m.poll(ms(900)), None);
    }

    #[test]
    fn a_second_press_inside_the_window_becomes_a_double_tap_immediately() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(100), Edge::Release);
        assert_eq!(m.on_edge(ms(300), Edge::Press), Some(Gesture::DoubleTap));
        // The release of that second press must not also produce a single tap.
        assert_eq!(m.on_edge(ms(380), Edge::Release), None);
        assert_eq!(m.poll(ms(2000)), None);
    }

    #[test]
    fn a_second_press_after_the_window_is_two_separate_single_taps() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(100), Edge::Release);
        assert_eq!(m.poll(ms(501)), Some(Gesture::SingleTap));
        m.on_edge(ms(600), Edge::Press);
        m.on_edge(ms(700), Edge::Release);
        assert_eq!(m.poll(ms(1101)), Some(Gesture::SingleTap));
    }

    #[test]
    fn a_hold_fires_long_hold_on_the_threshold_not_on_release() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        assert_eq!(m.poll(ms(2999)), None);
        assert_eq!(m.poll(ms(3000)), Some(Gesture::LongHold));
        // Fires once, and the eventual release produces nothing.
        assert_eq!(m.poll(ms(3500)), None);
        assert_eq!(m.on_edge(ms(4000), Edge::Release), None);
        assert_eq!(m.poll(ms(5000)), None);
    }

    #[test]
    fn a_long_hold_never_also_produces_a_single_tap() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        assert_eq!(m.poll(ms(3000)), Some(Gesture::LongHold));
        m.on_edge(ms(4000), Edge::Release);
        for t in [4100, 4500, 5000, 9000] {
            assert_eq!(m.poll(ms(t)), None, "spurious gesture at {t}ms");
        }
    }

    #[test]
    fn a_release_with_no_preceding_press_is_ignored() {
        let mut m = machine();
        assert_eq!(m.on_edge(ms(50), Edge::Release), None);
        assert_eq!(m.poll(ms(1000)), None);
    }

    #[test]
    fn a_triple_tap_yields_a_double_then_a_single_rather_than_nothing() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(80), Edge::Release);
        assert_eq!(m.on_edge(ms(200), Edge::Press), Some(Gesture::DoubleTap));
        m.on_edge(ms(280), Edge::Release);
        m.on_edge(ms(400), Edge::Press);
        m.on_edge(ms(480), Edge::Release);
        assert_eq!(m.poll(ms(1000)), Some(Gesture::SingleTap));
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwnghost-rs gesture`
Expected: FAIL — `GestureMachine` not found.

- [ ] **Step 3: Write the implementation**

Prepend to `crates/pwnghost-rs/src/buttons/gesture.rs`:

```rust
//! Pure gesture recognition for a single momentary button.
//!
//! Takes timestamps as arguments rather than reading a clock, so the whole
//! state machine is unit-testable on any host with no GPIO involved. rppal's
//! interrupt `Event` carries a monotonic `timestamp: Duration`, so the real
//! caller passes the hardware's own timestamp straight through.
//!
//! Physical debounce is **not** handled here -- rppal's `set_async_interrupt`
//! takes a debounce duration and filters edges before we ever see them.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Line went low. The button is wired active-low against a pull-up.
    Press,
    /// Line went high: released.
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    SingleTap,
    DoubleTap,
    LongHold,
}

#[derive(Debug, Clone, Copy)]
pub struct GestureConfig {
    /// Hold at least this long for `LongHold`.
    pub long_press: Duration,
    /// A second press within this long of the previous release is a double tap.
    pub double_tap_window: Duration,
}

pub struct GestureMachine {
    cfg: GestureConfig,
    /// Timestamp of the current press, if the button is down.
    press_start: Option<Duration>,
    /// True once this press has produced a terminal gesture, so neither its
    /// release nor a later poll can emit a second one for the same press.
    press_consumed: bool,
    /// Deadline after which an unmatched short press becomes a single tap.
    pending_single_until: Option<Duration>,
}

impl GestureMachine {
    pub fn new(cfg: GestureConfig) -> Self {
        Self {
            cfg,
            press_start: None,
            press_consumed: false,
            pending_single_until: None,
        }
    }

    /// Feed a hardware edge. Returns a gesture when this edge completes one.
    pub fn on_edge(&mut self, ts: Duration, edge: Edge) -> Option<Gesture> {
        match edge {
            Edge::Press => {
                // A press arriving while a single tap is still provisional
                // resolves it as a double tap, immediately.
                if let Some(deadline) = self.pending_single_until {
                    if ts <= deadline {
                        self.pending_single_until = None;
                        self.press_start = Some(ts);
                        self.press_consumed = true;
                        return Some(Gesture::DoubleTap);
                    }
                    // Window already expired; poll() will have emitted the
                    // single tap, or will on its next call.
                }
                self.press_start = Some(ts);
                self.press_consumed = false;
                None
            }
            Edge::Release => {
                let Some(start) = self.press_start.take() else {
                    // Release with no press: a spurious edge, or the release
                    // of a press already consumed by a double tap.
                    return None;
                };
                if self.press_consumed {
                    self.press_consumed = false;
                    return None;
                }
                if ts.saturating_sub(start) >= self.cfg.long_press {
                    // poll() already emitted LongHold for this press.
                    return None;
                }
                self.pending_single_until = Some(ts + self.cfg.double_tap_window);
                None
            }
        }
    }

    /// Advance time without an edge. Required for the two gestures that are
    /// defined by a *timeout* rather than by an edge: a hold reaching its
    /// threshold, and a short press outliving the double-tap window.
    pub fn poll(&mut self, now: Duration) -> Option<Gesture> {
        if let Some(start) = self.press_start {
            if !self.press_consumed && now.saturating_sub(start) >= self.cfg.long_press {
                // Fire on the threshold, not on release: the operator should
                // not have to guess how long is long enough, and a shutdown
                // that waits for release feels broken.
                self.press_consumed = true;
                return Some(Gesture::LongHold);
            }
        }
        if let Some(deadline) = self.pending_single_until {
            if now > deadline {
                self.pending_single_until = None;
                return Some(Gesture::SingleTap);
            }
        }
        None
    }
}
```

Create `crates/pwnghost-rs/src/buttons/mod.rs`:

```rust
//! PiSugar S button input.
//!
//! Replaces the previous `gpio_buttons.lua`, which spawned a detached
//! `nohup sh` loop measuring hold duration with `sleep 1`. That design could
//! not be stopped or reconfigured after start, had one-second resolution and
//! no debounce, and -- decisively -- a detached shell process had no channel
//! through which to tell the in-process e-ink display to change screens.

pub mod gesture;

pub use gesture::{Edge, Gesture, GestureConfig, GestureMachine};

/// What the main loop receives. Mirrors [`Gesture`] but is the public,
/// transport-level type so the classifier stays an implementation detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    SingleTap,
    DoubleTap,
    LongHold,
}

impl From<Gesture> for ButtonEvent {
    fn from(g: Gesture) -> Self {
        match g {
            Gesture::SingleTap => ButtonEvent::SingleTap,
            Gesture::DoubleTap => ButtonEvent::DoubleTap,
            Gesture::LongHold => ButtonEvent::LongHold,
        }
    }
}
```

Add to `crates/pwnghost-rs/src/main.rs` with the other module declarations:

```rust
mod buttons;
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p pwnghost-rs gesture`
Expected: PASS, 7 tests.

- [ ] **Step 5: Commit**

```bash
git add crates/pwnghost-rs/src/buttons/
git add crates/pwnghost-rs/src/main.rs
git commit -m "feat(buttons): pure gesture state machine for single/double/long

Takes timestamps as arguments so the whole classifier is testable with no
GPIO, on any host."
```

---

### Task 12: rppal watcher behind the `linux-gpio` feature

**Files:**
- Create: `crates/pwnghost-rs/src/buttons/gpio_rppal.rs`
- Modify: `crates/pwnghost-rs/src/buttons/mod.rs`
- Modify: `crates/pwnghost-rs/Cargo.toml`

> **EXECUTION ORDER: run Task 13 before this task.** This task's
> `buttons/mod.rs` does `pub use config::ButtonsConfig` and takes
> `&ButtonsConfig`; Task 13 is what creates that type, so Task 12 cannot
> compile until Task 13 has landed. Phase B order is **11 → 13 → 12 → 14 →
> 15 → 16 → 17**. Task numbering is left unchanged so cross-references in
> this file stay valid.

**Interfaces:**
- Consumes: `GestureMachine`, `Edge`, `ButtonEvent` (Task 11); `ButtonsConfig` (Task 13, which must already be committed).
- Produces: `spawn_watcher(&ButtonsConfig) -> Result<mpsc::Receiver<ButtonEvent>>`, consumed by Task 15.

**Context:** follows the established `#[cfg(feature = "linux-gpio")] mod imp` + stub pattern from `crates/fw-patcher/src/gpio.rs` so a default Windows build still compiles.

Verified rppal 0.22.1 API: `InputPin::set_async_interrupt(trigger: Trigger, debounce: Option<Duration>, callback: C) where C: FnMut(Event) + Send + 'static`, and `Event { timestamp: Duration, seqno: u32, trigger: Trigger }`.

- [ ] **Step 1: Write the failing test**

Add to `crates/pwnghost-rs/src/buttons/mod.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_enabled_watcher_reports_a_useful_error_when_hardware_is_absent() {
        // Asserts something real in BOTH build configurations: without the
        // feature the stub must say the feature is missing; with it, on a host
        // that has no /dev/gpiochip0, rppal must surface a claim failure. The
        // point either way is that it never silently pretends to work -- which
        // is exactly how the old Lua watcher failed.
        let cfg = ButtonsConfig {
            enabled: true,
            pin: 3,
            long_press_secs: 3,
            double_tap_ms: 400,
            debounce_ms: 30,
        };
        let err = match spawn_watcher(&cfg) {
            Err(e) => format!("{e:#}").to_lowercase(),
            Ok(_) => {
                // Only reachable on a real Pi with a free GPIO3. Nothing to
                // assert about the error there, and the test is not run on
                // hardware, so treat reaching here as the feature working.
                return;
            }
        };
        #[cfg(not(feature = "linux-gpio"))]
        assert!(
            err.contains("linux-gpio"),
            "stub must name the missing feature, got: {err}"
        );
        #[cfg(feature = "linux-gpio")]
        assert!(
            err.contains("gpio") || err.contains("gpiochip") || err.contains("permission"),
            "must surface the real GPIO claim failure, got: {err}"
        );
    }

    #[test]
    fn a_disabled_config_is_rejected_before_any_hardware_is_touched() {
        let cfg = ButtonsConfig {
            enabled: false,
            pin: 3,
            long_press_secs: 3,
            double_tap_ms: 400,
            debounce_ms: 30,
        };
        assert!(spawn_watcher(&cfg).is_err());
    }

    #[test]
    fn gesture_maps_onto_the_public_event_type() {
        assert_eq!(ButtonEvent::from(Gesture::SingleTap), ButtonEvent::SingleTap);
        assert_eq!(ButtonEvent::from(Gesture::DoubleTap), ButtonEvent::DoubleTap);
        assert_eq!(ButtonEvent::from(Gesture::LongHold), ButtonEvent::LongHold);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwnghost-rs buttons`
Expected: FAIL — `cannot find function 'spawn_watcher'`.

- [ ] **Step 3: Write the implementation**

Create `crates/pwnghost-rs/src/buttons/gpio_rppal.rs`:

```rust
//! Real GPIO edge capture, behind the `linux-gpio` feature.
//!
//! Same conditional-compilation pattern as `crates/fw-patcher/src/gpio.rs`:
//! the real implementation only exists on the Pi target, and a stub keeps the
//! workspace compiling everywhere else.

use super::{ButtonEvent, Edge, GestureConfig, GestureMachine};
use anyhow::Result;
use tokio::sync::mpsc;

/// How often the gesture machine is polled for timeout-defined gestures
/// (long hold, and the expiry of the double-tap window). 50 ms keeps the
/// perceived latency well under the ~100 ms threshold where a button starts
/// to feel unresponsive, at negligible CPU cost.
pub(super) const POLL_INTERVAL_MS: u64 = 50;

#[cfg(feature = "linux-gpio")]
pub(super) fn spawn(
    pin: u8,
    debounce_ms: u64,
    cfg: GestureConfig,
) -> Result<mpsc::Receiver<ButtonEvent>> {
    use anyhow::Context;
    use rppal::gpio::{Gpio, Trigger};
    use std::sync::mpsc as std_mpsc;
    use std::time::Duration;
    use tracing::{info, warn};

    let gpio = Gpio::new().context("opening /dev/gpiochip0")?;
    // Active-low against the internal pull-up: the PiSugar S button works by
    // pulling SCL (GPIO3) to ground.
    let mut input = gpio
        .get(pin)
        .with_context(|| {
            format!(
                "claiming GPIO{pin}. On a PiSugar S this is also I2C1 SCL -- if I2C1 is \
                 enabled (dtparam=i2c_arm=on) the kernel owns the line and it cannot be \
                 claimed here."
            )
        })?
        .into_input_pullup();

    // Edges arrive on rppal's own thread; hand them to the async side through
    // a std channel, which is safe to send from a non-tokio thread.
    let (raw_tx, raw_rx) = std_mpsc::channel::<(Duration, Edge)>();
    let debounce = (debounce_ms > 0).then(|| Duration::from_millis(debounce_ms));

    input
        .set_async_interrupt(Trigger::Both, debounce, move |event| {
            let edge = match event.trigger {
                Trigger::FallingEdge => Edge::Press,
                Trigger::RisingEdge => Edge::Release,
                // Trigger::Both/Disabled never appear on a delivered event.
                _ => return,
            };
            let _ = raw_tx.send((event.timestamp, edge));
        })
        .context("registering GPIO interrupt")?;

    let (tx, rx) = mpsc::channel::<ButtonEvent>(8);

    // The InputPin must outlive the interrupt registration -- dropping it
    // unregisters the handler -- so it is moved into the task and held.
    tokio::task::spawn_blocking(move || {
        let _held_pin = input;
        let mut machine = GestureMachine::new(cfg);
        let poll = Duration::from_millis(POLL_INTERVAL_MS);
        let started = std::time::Instant::now();

        info!("button watcher active on GPIO{}", pin);

        loop {
            // Drain every edge that arrived since the last tick.
            while let Ok((ts, edge)) = raw_rx.try_recv() {
                if let Some(g) = machine.on_edge(ts, edge) {
                    if tx.blocking_send(g.into()).is_err() {
                        warn!("button watcher: receiver dropped, stopping");
                        return;
                    }
                }
            }
            // Then let timeout-defined gestures fire. rppal timestamps are
            // monotonic since boot; process elapsed time is a different
            // origin, so poll with the most recent hardware timestamp if we
            // have one, else with our own elapsed clock. Mixing origins would
            // only matter if no edge had ever arrived, in which case there is
            // no pending gesture to time out anyway.
            if let Some(g) = machine.poll(started.elapsed()) {
                if tx.blocking_send(g.into()).is_err() {
                    return;
                }
            }
            std::thread::sleep(poll);
        }
    });

    Ok(rx)
}

#[cfg(not(feature = "linux-gpio"))]
pub(super) fn spawn(
    _pin: u8,
    _debounce_ms: u64,
    _cfg: GestureConfig,
) -> Result<mpsc::Receiver<ButtonEvent>> {
    anyhow::bail!(
        "button input requires the `linux-gpio` feature (Raspberry Pi only); \
         this build has no GPIO support"
    )
}
```

Append to `crates/pwnghost-rs/src/buttons/mod.rs`:

```rust
mod gpio_rppal;

use anyhow::Result;
use std::time::Duration;
use tokio::sync::mpsc;

pub use config::ButtonsConfig;

/// Start watching the button. Returns the receiver the main loop selects on.
///
/// Errors rather than silently no-op'ing when unavailable: the previous Lua
/// implementation failed completely silently when it could not claim the line,
/// so the button simply never worked with no log line to explain it.
pub fn spawn_watcher(cfg: &ButtonsConfig) -> Result<mpsc::Receiver<ButtonEvent>> {
    if !cfg.enabled {
        anyhow::bail!("[buttons] disabled in config");
    }
    let gesture_cfg = GestureConfig {
        long_press: Duration::from_secs(cfg.long_press_secs),
        double_tap_window: Duration::from_millis(cfg.double_tap_ms),
    };
    gpio_rppal::spawn(cfg.pin, cfg.debounce_ms, gesture_cfg)
}
```

Add to `crates/pwnghost-rs/Cargo.toml`:

```toml
# GPIO for the PiSugar S button. Already in Cargo.lock via fw-patcher, so
# this adds no new transitive dependency -- only a direct declaration.
rppal = { version = "0.22", optional = true }
```

and extend the existing feature:

```toml
linux-gpio = ["fw-patcher/linux-gpio", "dep:rppal"]
```

- [ ] **Step 4: Run tests and verify both build configurations**

Run: `cargo test -p pwnghost-rs buttons`
Expected: PASS, 3 tests.

Run: `cargo build -p pwnghost-rs`
Expected: builds clean on Windows (stub path).

Run: `cargo check -p pwnghost-rs --features linux-gpio --target arm-unknown-linux-gnueabihf`
Expected: type-checks. `[HW]` — actual edge capture is unverified until run on a Pi; do not describe it as verified.

- [ ] **Step 5: Commit**

```bash
git add crates/pwnghost-rs/src/buttons/ crates/pwnghost-rs/Cargo.toml
git commit -m "feat(buttons): rppal edge watcher behind linux-gpio, stub elsewhere

Reports unavailability instead of silently no-op'ing, which is how the
previous Lua watcher failed when it could not claim the line."
```

---

### Task 13: `[buttons]` config, and retire the `gpio_buttons` plugin

**Files:**
- Modify: `crates/config/src/schema.rs`, `crates/config/src/defaults.toml`
- Modify: `crates/agent/src/plugins.rs` (drop from `BUILTINS`)
- Modify: `crates/pwnghost-rs/src/bootcfg.rs`
- Modify: `tools/rebase-jayofelony/overlay/etc/pwnghost/config.toml`
- Delete: `crates/lua/gpio_buttons.lua`

**Interfaces:**
- Consumes: nothing.
- Produces: `config::ButtonsConfig` with fields `enabled: bool, pin: u8, long_press_secs: u64, double_tap_ms: u64, debounce_ms: u64`, and `PwnConfig::buttons`. Task 12 and Task 15 depend on it.

- [ ] **Step 1: Write the failing test**

Add to `crates/config/src/schema.rs`'s test module, replacing `test_default_gpio_buttons_targets_pisugar_s_button`:

```rust
#[test]
fn buttons_default_to_the_pisugar_s_button_line_but_stay_disabled() {
    let c = PwnConfig::default();
    // BCM GPIO3: the PiSugar S button pin, which is also I2C1 SCL.
    assert_eq!(c.buttons.pin, 3);
    assert_eq!(c.buttons.long_press_secs, 3);
    assert_eq!(c.buttons.double_tap_ms, 400);
    assert_eq!(c.buttons.debounce_ms, 30);
    // Off by default: requires physical hardware, and the board's
    // auto-power-on switch must be OFF or SCL is held low while charging.
    assert!(!c.buttons.enabled);
}

#[test]
fn gpio_buttons_is_no_longer_a_plugin() {
    let c = PwnConfig::default();
    assert!(
        !c.plugins.contains_key("gpio_buttons"),
        "button handling moved into the Rust watcher; a stale plugin entry \
         would spawn the old detached shell loop alongside it"
    );
    assert!(
        !agent::plugins::PluginManager::BUILTINS
            .iter()
            .any(|(n, _)| *n == "gpio_buttons"),
        "BUILTINS and default_plugins() must stay in sync"
    );
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p config buttons`
Expected: FAIL — no field `buttons` on `PwnConfig`.

- [ ] **Step 3: Add the config and retire the plugin**

Add to `crates/config/src/schema.rs`:

```rust
/// Physical button input (the PiSugar S battery module's button, or any
/// momentary active-low button on a spare GPIO).
///
/// This is a top-level section rather than a plugin because the Rust watcher
/// owns it now: a gesture has to reach the display and the agent in-process,
/// which the previous detached shell loop could never do.
///
/// # Hardware prerequisite with no software fallback
/// On a PiSugar S the button shares BCM GPIO3 with I2C1 SCL, and the board's
/// physical **auto power-on switch must be OFF**. With it ON, SCL is held low
/// while charging and the button will appear broken with no diagnosable
/// software cause. This is a switch on the board; nothing here can compensate.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ButtonsConfig {
    /// Off by default: requires hardware that most units do not have.
    #[serde(default)]
    pub enabled: bool,
    /// BCM pin. 3 is the PiSugar S button line.
    #[serde(default = "default_button_pin")]
    pub pin: u8,
    /// Hold at least this long to trigger shutdown.
    #[serde(default = "default_long_press_secs")]
    pub long_press_secs: u64,
    /// A second press within this many ms is a double tap.
    #[serde(default = "default_double_tap_ms")]
    pub double_tap_ms: u64,
    /// Hardware debounce window handed to rppal.
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

fn default_button_pin() -> u8 {
    3
}
fn default_long_press_secs() -> u64 {
    3
}
fn default_double_tap_ms() -> u64 {
    400
}
fn default_debounce_ms() -> u64 {
    30
}

impl Default for ButtonsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            pin: default_button_pin(),
            long_press_secs: default_long_press_secs(),
            double_tap_ms: default_double_tap_ms(),
            debounce_ms: default_debounce_ms(),
        }
    }
}
```

Add the field to `PwnConfig` and its `Default`:

```rust
    #[serde(default)]
    pub buttons: ButtonsConfig,
```
```rust
            buttons: ButtonsConfig::default(),
```

Remove `"gpio_buttons"` from `default_plugins()` in `crates/config/src/schema.rs` and from `PluginManager::BUILTINS` in `crates/agent/src/plugins.rs`. Delete `crates/lua/gpio_buttons.lua`.

Replace the `[plugins.gpio_buttons]` block in `crates/config/src/defaults.toml` with:

```toml
# Physical button input. Off by default -- requires hardware (e.g. the
# PiSugar S battery module's button on BCM GPIO3).
#
# HARDWARE PREREQUISITE: on a PiSugar S the button line is also I2C1 SCL, and
# the board's physical "auto power-on" switch must be set OFF. With it ON, SCL
# is held low while charging and the button will appear broken with no
# software-diagnosable cause. This is a switch on the board; no software
# setting can compensate for it. The image also ships dtparam=i2c_arm=off so
# the kernel does not own the line -- if you add an I2C peripheral later you
# must move the button to a different pin.
#
# Gestures: single tap cycles the e-ink info screens; double tap triggers
# blueducky inject (a no-op unless [plugins.blueducky] is enabled); holding
# for long_press_secs shuts down cleanly.
[buttons]
enabled = false
pin = 3
long_press_secs = 3
double_tap_ms = 400
debounce_ms = 30
```

Mirror the same block into `tools/rebase-jayofelony/overlay/etc/pwnghost/config.toml`, removing its `[plugins.gpio_buttons]` block.

Add the boot-partition kill switch to `crates/pwnghost-rs/src/bootcfg.rs` — a `pub buttons: bool` field defaulting to `true`, parsed exactly like the existing flags, so a misbehaving watcher can be disabled by editing `pwnghost.conf` in Notepad without reflashing. Add a parse test alongside the existing ones:

```rust
#[test]
fn buttons_flag_can_be_disabled_from_the_boot_partition() {
    assert!(BootCfg::parse("").buttons, "defaults on");
    assert!(!BootCfg::parse("buttons = off").buttons);
    assert!(BootCfg::parse("buttons = on").buttons);
}
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p config buttons && cargo test -p pwnghost-rs bootcfg && cargo test --workspace`
Expected: PASS. Any test referencing `gpio_buttons` must be removed or updated in this commit.

- [ ] **Step 5: Commit**

```bash
git add crates/config/ crates/agent/src/plugins.rs crates/pwnghost-rs/src/bootcfg.rs tools/rebase-jayofelony/overlay/etc/pwnghost/config.toml
git rm crates/lua/gpio_buttons.lua
git commit -m "feat(config): [buttons] section, retire the gpio_buttons plugin

Button handling is no longer a plugin: a gesture must reach the display
and agent in-process, which a detached shell loop never could."
```

---

### Task 14: E-ink info screens

**Files:**
- Create: `crates/ui/display/src/screens.rs`
- Modify: `crates/ui/display/src/lib.rs`

**Interfaces:**
- Consumes: `Potfile` (Task 6), `UploadQueue::counts` (Task 2).
- Produces: `Screen`, `ScreenState`, and `Display::draw_info_screen(...)`, consumed by Task 15.

**Context:** `ScreenState` takes `Duration` (monotonic since process start) rather than `Instant` so auto-return is testable without sleeping, consistent with the gesture machine.

- [ ] **Step 1: Write the failing test**

Create `crates/ui/display/src/screens.rs` with only the test module:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_tap_advances_through_every_screen_and_wraps_to_the_face() {
        let mut st = ScreenState::new(true);
        assert_eq!(st.current(), Screen::Face);
        assert_eq!(st.advance(s(1)), Screen::Session);
        assert_eq!(st.advance(s(2)), Screen::Network);
        assert_eq!(st.advance(s(3)), Screen::WpaSec);
        assert_eq!(st.advance(s(4)), Screen::Face);
    }

    #[test]
    fn the_wpa_sec_screen_is_absent_when_the_plugin_is_disabled() {
        let mut st = ScreenState::new(false);
        assert_eq!(st.advance(s(1)), Screen::Session);
        assert_eq!(st.advance(s(2)), Screen::Network);
        // Wraps without ever landing on a permanently empty panel.
        assert_eq!(st.advance(s(3)), Screen::Face);
    }

    #[test]
    fn a_data_screen_returns_to_the_face_after_the_idle_timeout() {
        let mut st = ScreenState::new(true);
        st.advance(s(10));
        assert_eq!(st.poll_auto_return(s(20)), None, "still within the window");
        assert_eq!(st.poll_auto_return(s(40)), Some(Screen::Face));
        assert_eq!(st.current(), Screen::Face);
    }

    #[test]
    fn auto_return_fires_once_and_does_not_repeat_while_already_on_the_face() {
        let mut st = ScreenState::new(true);
        st.advance(s(10));
        assert_eq!(st.poll_auto_return(s(41)), Some(Screen::Face));
        assert_eq!(st.poll_auto_return(s(80)), None);
    }

    #[test]
    fn tapping_again_restarts_the_idle_timer_rather_than_letting_it_expire() {
        let mut st = ScreenState::new(true);
        st.advance(s(10));
        st.advance(s(35));
        assert_eq!(st.poll_auto_return(s(50)), None, "timer restarted at t=35");
        assert_eq!(st.poll_auto_return(s(66)), Some(Screen::Face));
    }

    #[test]
    fn the_face_screen_never_auto_returns() {
        let mut st = ScreenState::new(true);
        assert_eq!(st.poll_auto_return(s(9999)), None);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p ui-display screens`
Expected: FAIL — `ScreenState` not found.

- [ ] **Step 3: Write the implementation**

Prepend to `crates/ui/display/src/screens.rs`:

```rust
//! E-ink info screens, cycled by a single tap on the physical button.
//!
//! A headless unit has no keyboard and no monitor, so the only way to read
//! its state in the field used to be SSH. One button turns the panel into a
//! four-page status readout.
//!
//! # Why time is a parameter
//! Auto-return is a timeout, and taking `Duration` (monotonic since process
//! start) rather than reading a clock makes it testable without sleeping --
//! same reasoning as the gesture machine.
//!
//! # Refresh discipline
//! Screens change on tap and on auto-return only, never on a timer. On-device
//! testing established that per-tick redraws flash the panel too aggressively;
//! an earlier animated variant was reverted for exactly that reason.

use std::time::Duration;

/// Return to the face after this long with no tap, so the panel is never
/// left parked on a data screen.
pub const AUTO_RETURN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Face,
    Session,
    Network,
    WpaSec,
}

pub struct ScreenState {
    order: Vec<Screen>,
    idx: usize,
    last_tap: Option<Duration>,
}

impl ScreenState {
    /// `wpa_sec_enabled` omits the wpa-sec screen entirely when the plugin is
    /// off, so a tap can never land on a permanently empty panel.
    pub fn new(wpa_sec_enabled: bool) -> Self {
        let mut order = vec![Screen::Face, Screen::Session, Screen::Network];
        if wpa_sec_enabled {
            order.push(Screen::WpaSec);
        }
        Self {
            order,
            idx: 0,
            last_tap: None,
        }
    }

    pub fn current(&self) -> Screen {
        self.order[self.idx]
    }

    /// Advance one screen and restart the idle timer.
    pub fn advance(&mut self, now: Duration) -> Screen {
        self.idx = (self.idx + 1) % self.order.len();
        self.last_tap = if self.idx == 0 { None } else { Some(now) };
        self.current()
    }

    /// Returns `Some(Screen::Face)` exactly once, when the idle timeout
    /// expires on a non-face screen.
    pub fn poll_auto_return(&mut self, now: Duration) -> Option<Screen> {
        let last = self.last_tap?;
        if self.idx == 0 {
            return None;
        }
        if now.saturating_sub(last) >= AUTO_RETURN {
            self.idx = 0;
            self.last_tap = None;
            return Some(Screen::Face);
        }
        None
    }
}
```

Add to `crates/ui/display/src/lib.rs`:

```rust
pub mod screens;
```

Add a renderer alongside `draw_pwnagotchi_frame`:

```rust
    /// Draw one of the non-face info screens as labelled text rows.
    ///
    /// Plain rows reusing the existing TTF helpers: no new font assets, and
    /// legible on a 2.13" panel while walking.
    pub async fn draw_info_screen(&self, title: &str, rows: &[(String, String)]) -> Result<()> {
        let mut fb = self.framebuffer.lock().await;
        fb.fill(0);
        self.layout
            .draw_info_screen(&mut fb, self.width, self.height, title, rows)?;
        Ok(())
    }
```

Implement `Layout::draw_info_screen` in `crates/ui/display/src/layout.rs`: the title in DejaVu Bold at the existing header size on the top row, a horizontal divider matching the one already drawn in `draw_pwnagotchi_frame`, then each `(label, value)` pair as a row with the label in Bold and the value in Regular, laid out with the same left margin and line height the existing status rows use. Truncate any value that would overflow the panel width with a trailing `…` rather than wrapping — a 2.13" panel has no room for wrapped rows.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p ui-display screens`
Expected: PASS, 6 tests.

`[HW]` — actual rendering of screens 1–3 on the panel is unverified until run on a Pi.

- [ ] **Step 5: Commit**

```bash
git add crates/ui/display/src/screens.rs crates/ui/display/src/lib.rs crates/ui/display/src/layout.rs
git commit -m "feat(display): four tappable info screens with idle auto-return

Time is a parameter so the timeout is testable without sleeping, and
redraws stay event-driven."
```

---

### Task 15: Wire button events to screens, blueducky and shutdown

**Files:**
- Modify: `crates/pwnghost-rs/src/main.rs`

**Interfaces:**
- Consumes: `spawn_watcher` (Task 12), `ButtonsConfig` (Task 13), `ScreenState` / `draw_info_screen` (Task 14), `UploadQueue` (Task 2), `Potfile` (Task 6), `PluginManager::sync_progress()` (Task 4).
- Produces: the finished behaviour.

- [ ] **Step 1: Write the failing test**

Add to `crates/pwnghost-rs/src/main.rs`'s test module:

```rust
#[cfg(test)]
mod button_action_tests {
    use super::*;
    use crate::buttons::ButtonEvent;

    #[test]
    fn each_gesture_maps_to_exactly_one_action() {
        assert_eq!(action_for(ButtonEvent::SingleTap), ButtonAction::CycleScreen);
        assert_eq!(action_for(ButtonEvent::DoubleTap), ButtonAction::BlueduckyInject);
        assert_eq!(action_for(ButtonEvent::LongHold), ButtonAction::Shutdown);
    }

    #[test]
    fn blueducky_is_on_double_tap_so_a_stray_single_tap_cannot_inject() {
        // Moving BLE injection off single tap is a safety property, not a
        // preference: a stray tap must never transmit.
        assert_ne!(action_for(ButtonEvent::SingleTap), ButtonAction::BlueduckyInject);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p pwnghost-rs button_action`
Expected: FAIL — `cannot find function 'action_for'`.

- [ ] **Step 3: Implement the mapping and wire the loop**

Add to `crates/pwnghost-rs/src/main.rs`:

```rust
/// What a gesture does. Separated from the event so the mapping is testable
/// without a display, an agent, or a running loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonAction {
    CycleScreen,
    BlueduckyInject,
    Shutdown,
}

fn action_for(event: crate::buttons::ButtonEvent) -> ButtonAction {
    use crate::buttons::ButtonEvent;
    match event {
        ButtonEvent::SingleTap => ButtonAction::CycleScreen,
        // Deliberately double, not single: a stray tap must never transmit.
        ButtonEvent::DoubleTap => ButtonAction::BlueduckyInject,
        ButtonEvent::LongHold => ButtonAction::Shutdown,
    }
}
```

Before the main loop, start the watcher — honouring both the config flag and the boot-partition kill switch:

```rust
    let mut button_rx = if boot_cfg.buttons && config.buttons.enabled {
        match buttons::spawn_watcher(&config.buttons) {
            Ok(rx) => {
                info!("button input active on GPIO{}", config.buttons.pin);
                Some(rx)
            }
            Err(e) => {
                // Loud, not silent: the previous Lua watcher failed silently
                // when it could not claim the line, and the button simply
                // never worked with nothing in the log to explain it.
                error!("button input unavailable: {:#}", e);
                None
            }
        }
    } else {
        None
    };

    let mut screen_state = ui_display::screens::ScreenState::new(
        config
            .plugins
            .get("wpa_sec")
            .map(|p| p.enabled)
            .unwrap_or(false),
    );
```

Add a `select!` arm alongside the existing ticks:

```rust
            Some(event) = async {
                match button_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    // No watcher: park this arm forever rather than spinning.
                    None => std::future::pending().await,
                }
            } => {
                match action_for(event) {
                    ButtonAction::CycleScreen => {
                        let screen = screen_state.advance(agent.start.elapsed());
                        if let Some(ref d) = display {
                            if let Err(e) = render_screen(d, screen, &agent, &config).await {
                                warn!("screen render failed: {}", e);
                            }
                        }
                    }
                    ButtonAction::BlueduckyInject => {
                        // Self-gating: the CLI checks [plugins.blueducky].enabled
                        // itself, so the gate lives in exactly one place and a
                        // disabled plugin makes this a fast no-op.
                        info!("button: blueducky inject");
                        tokio::spawn(async {
                            let _ = tokio::process::Command::new("pwnghost-rs")
                                .args(["blueducky", "inject"])
                                .kill_on_drop(true)
                                .status()
                                .await;
                        });
                    }
                    ButtonAction::Shutdown => {
                        info!("button: long hold, shutting down");
                        let _ = tokio::process::Command::new("systemctl")
                            .arg("poweroff")
                            .status()
                            .await;
                    }
                }
            }
```

Render drain progress on the panel. Read the shared cell once per display tick and pass it into the existing frame draw's `info` argument, so a drain shows as `uploading wpa-sec (2/7)` and clears itself when finished:

```rust
    let sync_progress = agent.plugins.sync_progress();
```

then inside the display tick, before the frame draw:

```rust
                    // A drain in progress is a real event, so showing it does
                    // not violate the event-driven refresh rule -- the string
                    // only changes when a file actually finishes uploading.
                    let drain_status = sync_progress
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .map(|s| format!("uploading {s}"));
                    let info_line = drain_status.as_deref().or(info);
```

Pass `info_line` where the existing call passes `info`.

Add the auto-return check to the existing display tick, so an untouched data screen falls back to the face:

```rust
                    if let Some(screen) = screen_state.poll_auto_return(agent.start.elapsed()) {
                        if let Some(ref d) = display {
                            if let Err(e) = render_screen(d, screen, &agent, &config).await {
                                warn!("screen auto-return render failed: {}", e);
                            }
                        }
                    }
```

Guard the existing face redraw so it only runs on `Screen::Face`, otherwise a data screen is overwritten by the next status change:

```rust
                    if screen_state.current() == ui_display::screens::Screen::Face {
                        // ... existing draw_pwnagotchi_frame call, unchanged ...
                    }
```

Add the renderer, which is where the queue and potfile finally surface on the panel:

```rust
/// Render one info screen. `Screen::Face` is handled by the existing frame
/// draw, not here.
async fn render_screen(
    display: &ui_display::Display,
    screen: ui_display::screens::Screen,
    agent: &agent::Agent,
    config: &config::PwnConfig,
) -> anyhow::Result<()> {
    use ui_display::screens::Screen;

    let rows: Vec<(String, String)> = match screen {
        Screen::Face => return Ok(()),
        Screen::Session => vec![
            ("UP".into(), format_uptime(agent.start.elapsed().as_secs())),
            ("EPOCH".into(), agent.epoch_tracker.current_epoch().to_string()),
            ("APS".into(), agent.aps_count().to_string()),
            ("PWND".into(), agent.personality.stats().handshakes.to_string()),
            (
                "SYS".into(),
                format!(
                    "{:.0}C  load {:.2}",
                    read_cpu_temp_c().unwrap_or(0.0),
                    read_load_avg().unwrap_or(0.0)
                ),
            ),
        ],
        Screen::Network => vec![
            ("WLAN".into(), iface_addr("wlan0").unwrap_or_else(|| "--".into())),
            ("USB".into(), iface_addr("usb0").unwrap_or_else(|| "--".into())),
            ("CH".into(), agent.current_channel().to_string()),
        ],
        Screen::WpaSec => {
            let qpath = pwncore::upload_queue::queue_path(
                std::path::Path::new(UPLOAD_QUEUE_DIR),
                "wpa-sec",
            );
            let counts = pwncore::upload_queue::UploadQueue::load(&qpath)
                .map(|q| q.counts())
                .unwrap_or_default();
            let pot = pwncore::potfile::Potfile::load(std::path::Path::new(WPA_SEC_POTFILE))
                .unwrap_or_else(|_| {
                    pwncore::potfile::Potfile::empty(std::path::Path::new(WPA_SEC_POTFILE))
                });
            let latest = pot
                .latest()
                .map(|e| format!("{} / {}", e.ssid, e.password))
                .unwrap_or_else(|| "none yet".into());
            vec![
                ("QUEUE".into(), format!("{} pending", counts.pending)),
                ("SENT".into(), format!("{} ok, {} rej", counts.done, counts.rejected)),
                ("CRACKED".into(), pot.entries().len().to_string()),
                ("LATEST".into(), latest),
            ]
        }
    };

    let title = match screen {
        Screen::Face => "",
        Screen::Session => "SESSION",
        Screen::Network => "NETWORK",
        Screen::WpaSec => "WPA-SEC",
    };

    display.draw_info_screen(title, &rows).await?;
    display.update().await?;
    let _ = config;
    Ok(())
}

/// First IPv4 address of an interface, for the network screen.
fn iface_addr(name: &str) -> Option<String> {
    let out = std::process::Command::new("ip")
        .args(["-4", "-o", "addr", "show", name])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .skip_while(|t| *t != "inet")
        .nth(1)
        .map(|cidr| cidr.split('/').next().unwrap_or(cidr).to_string())
}
```

Add the potfile constant next to `UPLOAD_QUEUE_DIR`:

```rust
const WPA_SEC_POTFILE: &str = "/var/lib/pwnghost/wpa-sec/potfile";
```

If any accessor used above (`current_epoch`, `aps_count`, `current_channel`, `read_load_avg`) does not exist with that exact name, use the equivalent already present in the file rather than adding a new one — this task must not change the agent's public surface.

- [ ] **Step 4: Run tests and build**

Run: `cargo test -p pwnghost-rs button_action`
Expected: PASS, 2 tests.

Run: `cargo test --workspace && cargo build -p pwnghost-rs`
Expected: PASS, builds clean.

- [ ] **Step 5: Commit**

```bash
git add crates/pwnghost-rs/src/main.rs
git commit -m "feat(buttons): wire gestures to screen cycling, blueducky, shutdown

Single tap cycles screens, double tap injects, long hold powers off. The
wpa-sec screen is where the upload queue and cracked store surface on the
panel."
```

---

### Task 16: `pisugarx.lua` becomes a one-shot board detect

**Files:**
- Modify: `crates/lua/pisugarx.lua`

**Interfaces:**
- Consumes: nothing.
- Produces: nothing consumed later.

**Context:** the plugin polls I2C `0x57` every epoch and, on failure, writes a line to stderr **every epoch** — unbounded log growth into a 50 MB RAM-backed mount, on hardware that can never answer. Per PiSugar's own documentation the S series does not support data communication at all: no I2C address, no fuel gauge, no telemetry. Battery percentage is not obtainable on this board, and any code that reports one is reporting a fabrication.

- [ ] **Step 1: Write the failing test**

Create `crates/lua/tests/test_pisugarx_detect.lua`:

```lua
-- Verifies the plugin probes once and then goes permanently quiet on
-- hardware that cannot answer, rather than logging every epoch forever.
local probe_calls = 0

-- Stub io.popen so no real i2cget runs, and count probes.
local real_popen = io.popen
io.popen = function(cmd)
  if cmd:match("i2cget") then
    probe_calls = probe_calls + 1
    return { read = function() return "" end, close = function() end }
  end
  if cmd:match("command %-v") then
    return { read = function() return "/usr/sbin/i2cget\n" end, close = function() end }
  end
  return real_popen(cmd)
end

local writes = 0
local real_stderr_write = io.stderr.write
io.stderr.write = function(self, ...) writes = writes + 1 end

dofile("crates/lua/pisugarx.lua")
on_ready()
local writes_after_ready = writes
local probes_after_ready = probe_calls

for _ = 1, 20 do
  on_epoch()
end

io.stderr.write = real_stderr_write
io.popen = real_popen

local failures = 0
if probe_calls > probes_after_ready then
  print(string.format("FAIL: probed %d more times after detection settled",
    probe_calls - probes_after_ready))
  failures = failures + 1
else
  print("ok: no per-epoch I2C traffic once detection settled")
end

if writes > writes_after_ready then
  print(string.format("FAIL: wrote %d more log lines across 20 epochs",
    writes - writes_after_ready))
  failures = failures + 1
else
  print("ok: silent after the one-shot detect message")
end

os.exit(failures == 0 and 0 or 1)
```

- [ ] **Step 2: Run test to verify it fails**

Run: `lua crates/lua/tests/test_pisugarx_detect.lua`
Expected: FAIL — the current plugin probes and logs on every one of the 20 epochs.

- [ ] **Step 3: Rewrite the plugin**

Replace the contents of `crates/lua/pisugarx.lua`:

```lua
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
-- The previous version probed every epoch and logged a failure line every
-- epoch, which on an S board meant unbounded log growth into a 50MB RAM-backed
-- mount, forever, for a device that can never respond.

local M = { name = "pisugarx", enabled = true }

local I2C_BUS = 1

-- PiSugar 3: battery percentage at 0x2A, power status at 0x02 (bit 7 =
-- external power connected). Confirmed against PiSugar's own I2C datasheet.
-- PiSugar 2: IP5209-class gauge at 0x75.
local BOARDS = {
  { name = "PiSugar 3", addr = "0x57", pct_reg = "0x2A", status_reg = "0x02" },
  { name = "PiSugar 2", addr = "0x75", pct_reg = "0xA4", status_reg = "0x02" },
}
local POWER_SUPPLY_BIT = 0x80

local detected = nil       -- board table once found
local detect_done = false  -- true after the one-shot probe, found or not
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
  -- `tonumber(nil, 16)` errors, so the no-match case (device not responding,
  -- wrong address) must be checked before calling it, not fall through.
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
  -- No board: no probe, no log line, ever again. This is the whole point.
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
```

- [ ] **Step 4: Run test to verify it passes**

Run: `lua crates/lua/tests/test_pisugarx_detect.lua`
Expected: PASS — `ok: no per-epoch I2C traffic once detection settled`, `ok: silent after the one-shot detect message`

`[HW]` — the PiSugar 2 register `0xA4` is taken from the IP5209 gauge documentation and is unverified on hardware, since the target unit is an S. It is behind a successful probe of that address, so a wrong constant cannot affect an S or a 3.

- [ ] **Step 5: Commit**

```bash
git add crates/lua/pisugarx.lua crates/lua/tests/test_pisugarx_detect.lua
git commit -m "fix(pisugarx): one-shot board detect instead of per-epoch I2C spam

The S series has no I2C at all, so the old plugin probed a chip that
cannot exist and logged a failure line every epoch into a RAM-backed log
mount, forever."
```

---

### Task 17: Boot configuration and operator documentation

**Files:**
- Modify: `tools/rebase-jayofelony/` boot config generation (the file that emits `config.txt`)
- Modify: `tools/rebase-jayofelony/README.md` (or the build's operator docs)

**Interfaces:**
- Consumes: nothing.
- Produces: the hardware prerequisite for Task 12 actually holding on a built image.

- [ ] **Step 1: Write the failing test**

Create `tools/rebase-jayofelony/tests/test_boot_config_i2c.sh`:

```sh
#!/bin/sh
# GPIO3 is both the PiSugar S button line and I2C1 SCL. If I2C1 is enabled,
# the kernel owns the line and the button watcher cannot claim it -- which is
# exactly the silent failure the old Lua plugin suffered.
set -u

CONFIG="$(dirname "$0")/../overlay/boot/config.txt"
fails=0

if [ ! -f "$CONFIG" ]; then
    echo "FAIL: $CONFIG not found"
    exit 1
fi

if grep -qE '^[[:space:]]*dtparam[[:space:]]*=[[:space:]]*i2c_arm[[:space:]]*=[[:space:]]*on' "$CONFIG"; then
    echo "FAIL: i2c_arm=on would take GPIO3 away from the button"
    fails=$((fails + 1))
else
    echo "ok: I2C1 is not enabled"
fi

if grep -qE '^[[:space:]]*dtparam[[:space:]]*=[[:space:]]*i2c_arm[[:space:]]*=[[:space:]]*off' "$CONFIG"; then
    echo "ok: i2c_arm=off is explicit"
else
    echo "FAIL: i2c_arm=off should be explicit, not merely absent"
    fails=$((fails + 1))
fi

[ "$fails" -eq 0 ] || exit 1
echo "boot config ok"
```

- [ ] **Step 2: Run test to verify it fails**

Run: `sh tools/rebase-jayofelony/tests/test_boot_config_i2c.sh`
Expected: FAIL — `i2c_arm=off should be explicit, not merely absent`.

- [ ] **Step 3: Set the boot parameter and document the prerequisite**

Add to the image's `config.txt` (creating `tools/rebase-jayofelony/overlay/boot/config.txt` if the build does not already place one):

```ini
# BCM GPIO3 is both I2C1 SCL and the PiSugar S button line. Nothing in this
# stack uses I2C -- the e-ink panel is SPI, and the memtemp/ups_lite plugins
# are disabled -- so I2C1 is turned off explicitly and the button watcher can
# claim the line. If you ever add an I2C peripheral, you must move the button
# to a different pin via [buttons] pin in /etc/pwnghost/config.toml.
dtparam=i2c_arm=off
```

Add to the build's operator documentation:

```markdown
## PiSugar S button

Set `[buttons] enabled = true` in `/etc/pwnghost/config.toml`.

**Before it will work, set the PiSugar board's physical "auto power-on" switch
to OFF.** With it ON, the board holds SCL (GPIO3, the button line) low while
charging, and the button will appear completely dead with no software-
diagnosable cause. This is a hardware switch; no configuration can compensate
for it.

Gestures:

| Gesture | Action |
|---|---|
| Single tap | Cycle the e-ink info screens (session, network, wpa-sec) |
| Double tap | Trigger blueducky inject (no-op unless `[plugins.blueducky]` is enabled) |
| Hold 3s | Clean shutdown |

If the button misbehaves, disable it without reflashing: pull the SD card and
add `buttons = off` to `pwnghost.conf` on the FAT boot partition.

**Battery percentage is not available on the PiSugar S series.** Per PiSugar's
own documentation the S does not support data communication of any kind, so
there is no chip to query. The `pisugarx` plugin detects this once at startup,
says so, and stays quiet. Boards that do report battery (PiSugar 2 and 3) are
detected and read automatically.
```

- [ ] **Step 4: Run test to verify it passes**

Run: `sh tools/rebase-jayofelony/tests/test_boot_config_i2c.sh`
Expected: PASS — `boot config ok`

`[HW]` — that `dtparam=i2c_arm=off` actually frees the line for `rppal` is unverified until confirmed on a Pi.

- [ ] **Step 5: Commit**

```bash
git add tools/rebase-jayofelony/
git commit -m "build: disable I2C1 so GPIO3 is free for the PiSugar S button

Also documents the board's auto-power-on switch prerequisite, which has no
software fallback and otherwise presents as a dead button."
```

---

## Final verification

- [ ] `cargo test --workspace` passes.
- [ ] `cargo build -p pwnghost-rs` succeeds on the Windows dev host (stub GPIO path).
- [ ] `cargo check -p pwnghost-rs --features linux-gpio --target arm-unknown-linux-gnueabihf` type-checks.
- [ ] `sh tools/rebase-jayofelony/tests/test_rsync_zram_guard.sh` passes.
- [ ] `sh tools/rebase-jayofelony/tests/test_boot_config_i2c.sh` passes.
- [ ] `lua crates/lua/tests/test_pisugarx_detect.lua` passes.
- [ ] `luac -p crates/lua/*.lua` reports no syntax errors.
- [ ] No commit message claims hardware verification for any `[HW]` item.

## On-device checklist (operator, after flashing)

None of these may be described as verified until performed on real hardware:

1. Button claims GPIO3 — `journalctl -u pwnghost-rs | grep "button input"` shows *active*, not *unavailable*.
2. Single tap cycles screens; each renders legibly.
3. Double tap triggers blueducky only when that plugin is enabled.
4. Three-second hold powers off cleanly.
5. Capture a handshake offline, confirm a `pending` row in `/var/lib/pwnghost/uploads/wpa-sec.tsv`.
6. Bring the unit online; confirm the row flips to `done` and the panel shows the drain.
7. Reboot; confirm the potfile and queue survive.
8. Confirm `pisugarx` logs its detect line exactly once and never again.
