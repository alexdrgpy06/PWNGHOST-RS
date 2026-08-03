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
//! <TAB> path <TAB> note`. Both `path` and `note` fields are validated to
//! reject codec separators: the `note` field carries server responses, so its
//! separators are stripped on write; the `path` field is rejected on enqueue
//! since rewriting a filesystem path would just produce a row pointing at a
//! file that does not exist.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// Retry ceiling. A persistently unreachable service must not hammer the link
/// on every trigger.
const MAX_BACKOFF_SECS: u64 = 3600;
const BASE_BACKOFF_SECS: u64 = 60;

/// Drain progress, shared between a plugin's Lua state and the main loop's
/// display. `None` means no drain is running.
pub type SyncProgress = std::sync::Arc<std::sync::Mutex<Option<String>>>;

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
    /// Also returns false if the path is empty or contains codec separators
    /// (tab, newline, carriage return) -- such paths cannot be safely
    /// persisted. Rejecting rather than sanitising: rewriting a filesystem
    /// path would just produce a row pointing at a file that does not exist.
    pub fn enqueue(&mut self, path: &str) -> bool {
        // A path carrying a codec separator would split into a malformed row
        // that `load` silently drops -- losing the very capture this queue
        // exists to preserve. Reject rather than sanitise: rewriting a
        // filesystem path would just produce a row pointing at a file that
        // does not exist.
        if path.is_empty() || path.contains(['\t', '\n', '\r']) {
            return false;
        }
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

/// Canonical queue file for a service under `dir`.
pub fn queue_path(dir: &Path, service: &str) -> PathBuf {
    dir.join(format!("{service}.tsv"))
}

/// Enqueue one capture into every named service's queue.
///
/// Called from the capture path, so once `capture_path` has been validated
/// it must never propagate a failure that would interrupt capture handling
/// -- the caller is expected to log a returned `Err`, not treat it as fatal.
///
/// `capture_path` is validated once, up front, rather than per-service:
/// [`UploadQueue::enqueue`] silently returns `false` for both "already
/// queued" and "malformed path" (it has no logging dependency to report the
/// latter), so if we let each service call `enqueue` independently a bad
/// path would silently vanish into every queue with no signal at all. Here
/// it becomes a single `Err` the capture site can log once.
///
/// A failure on one service's queue (bad permissions, a stale root-owned
/// file left by an overlay flash, a real I/O error) must not cost every
/// *other* service its record of the same capture, so per-service failures
/// are collected and the loop continues; the aggregate is reported as a
/// single `Err` once every service has been tried.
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
        let must_persist = newly_added || !path.exists();
        if must_persist {
            if let Err(e) = queue.persist() {
                failures.push(format!("{service}: persist failed: {e}"));
            }
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("upload queue enqueue failures: {}", failures.join("; "))
    }
}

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

    #[test]
    fn enqueue_refuses_a_path_containing_a_codec_separator() {
        let dir = tempdir().unwrap();
        let mut q = UploadQueue::empty(&dir.path().join("q.tsv"));
        assert!(!q.enqueue("/a/we\tird.pcapng"), "tab would split the row");
        assert!(!q.enqueue("/a/we\nird.pcapng"), "newline would split the row");
        assert!(!q.enqueue(""), "empty path is dropped by load(), so never accept it");
        assert_eq!(q.counts().pending, 0);
    }

    #[test]
    fn a_rejected_path_does_not_survive_a_persist_load_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("q.tsv");
        let mut q = UploadQueue::empty(&path);
        q.enqueue("/a/good.pcapng");
        q.enqueue("/a/ba\td.pcapng");
        q.persist().unwrap();

        let loaded = UploadQueue::load(&path).unwrap();
        assert_eq!(loaded.counts().pending, 1);
        assert!(loaded.row("/a/good.pcapng").is_some());
    }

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

    #[test]
    fn enqueue_all_services_rejects_a_malformed_path_up_front() {
        let dir = tempdir().unwrap();
        // A path with an embedded tab would split into a malformed row that
        // `load` silently drops -- this must surface as an error at the call
        // site instead of a silent no-op, so the caller can log it.
        let err = enqueue_for_services(dir.path(), &["wpa-sec"], "/a/we\tird.pcapng")
            .expect_err("malformed capture path must be rejected, not silently ignored");
        assert!(err.to_string().contains("capture path"));
        // Nothing should have been written for any service.
        assert!(!dir.path().join("wpa-sec.tsv").exists());
    }

    #[test]
    fn a_load_error_does_not_silently_discard_a_queue_and_overwrite_it() {
        // A directory where the queue file should be makes load() fail with a
        // real I/O error (not NotFound). The backlog must NOT be silently
        // replaced by a fresh single-row file.
        let dir = tempdir().unwrap();
        let qpath = queue_path(dir.path(), "wpa-sec");
        std::fs::create_dir_all(&qpath).unwrap();

        let result = enqueue_for_services(dir.path(), &["wpa-sec"], "/a/one.pcapng");
        assert!(result.is_err(), "a real I/O error must surface, not be swallowed");
        // The path is still the directory we made -- nothing overwrote it.
        assert!(qpath.is_dir());
    }

    #[test]
    fn one_failing_service_does_not_prevent_the_others_from_recording_the_capture() {
        let dir = tempdir().unwrap();
        // Make only wigle's queue path unreadable-as-a-file.
        std::fs::create_dir_all(queue_path(dir.path(), "wigle")).unwrap();

        let result = enqueue_for_services(
            dir.path(),
            &["wpa-sec", "wigle", "ohcapi"],
            "/a/one.pcapng",
        );
        assert!(result.is_err(), "the failure must still be reported");

        // ...but the healthy services recorded the capture anyway.
        for service in ["wpa-sec", "ohcapi"] {
            let q = UploadQueue::load(&queue_path(dir.path(), service)).unwrap();
            assert_eq!(q.counts().pending, 1, "{service} should have recorded it");
        }
    }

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
        assert_eq!(classify_wpa_sec_response(200, ""), QueueStatus::Rejected);
    }

    #[test]
    fn wpa_sec_transport_failure_stays_pending_for_retry() {
        assert_eq!(classify_wpa_sec_response(0, ""), QueueStatus::Pending);
        assert_eq!(
            classify_wpa_sec_response(502, "bad gateway"),
            QueueStatus::Pending
        );
        assert_eq!(
            classify_wpa_sec_response(401, "unauthorized"),
            QueueStatus::Pending
        );
    }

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
}
