//! Test-only log-capture serialization and per-test window scoping.
//!
//! tracing-test 0.2.6 installs ONE process-wide subscriber that writes into an
//! append-only shared buffer. With the workspace `no-env-filter` feature the
//! env filter is the literal `trace` (all targets, all levels), so every
//! record emitted anywhere in the test binary lands in that buffer. There is
//! no reset.
//!
//! A [`LogCaptureGuard`] serializes the traced tests in this crate and records
//! the buffer length at acquisition. The window is a TIME SLICE from guard
//! acquisition to the last read — NOT an exclusive log stream: non-participant
//! tests can still append to the buffer concurrently, but they never emit
//! these sentinels or route-unique markers, so they cannot satisfy or violate
//! these assertions. Every traced test in the crate must hold a
//! `LogCaptureGuard` from its first body statement through its last assertion;
//! window readers assert only on records appended during this test's slice —
//! non-participant records can still appear in the slice, but they never carry
//! these sentinels or route-unique markers.
//!
//! The whole module is included under `#[cfg(test)]` at its declaration in
//! `lib.rs`; do not add `#[cfg(test)]` inside this file.

use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

/// Serializes traced tests so one test's window cannot overlap another's.
static CAPTURE_LOCK: Mutex<()> = Mutex::new(());

/// Held for the duration of a traced test; records the buffer length at
/// acquisition as the start of this test's capture window.
pub(crate) struct LogCaptureGuard {
    _lock: MutexGuard<'static, ()>,
    start_len: usize,
}

/// Lock `CAPTURE_LOCK` poison-tolerantly.
fn lock_capture() -> MutexGuard<'static, ()> {
    CAPTURE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

impl LogCaptureGuard {
    /// Acquire the serialization lock and record the current buffer length.
    pub(crate) fn acquire() -> LogCaptureGuard {
        let lock = lock_capture();
        let start_len = tracing_test::internal::global_buf()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        LogCaptureGuard {
            _lock: lock,
            start_len,
        }
    }

    /// Records appended to the shared buffer since this guard was acquired.
    ///
    /// This is the only `global_buf` accessor exported to other test modules;
    /// every buffer read stays in this file.
    pub(crate) fn window(&self) -> String {
        let buf = tracing_test::internal::global_buf()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&buf[self.start_len..]).into_owned()
    }
}

/// Whether any record in this test's window contains `needle`.
pub(crate) fn captured_logs_contain(needle: &str, guard: &LogCaptureGuard) -> bool {
    guard.window().contains(needle)
}

/// Whether some SINGLE line of this test's window contains every needle.
pub(crate) fn captured_logs_contain_all(needles: &[&str], guard: &LogCaptureGuard) -> bool {
    let window = guard.window();
    window
        .lines()
        .any(|line| needles.iter().all(|needle| line.contains(needle)))
}

/// Append raw bytes to the shared test log buffer, poison-tolerantly.
fn append_to_global_buf(bytes: &[u8]) {
    tracing_test::internal::global_buf()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend_from_slice(bytes);
}

#[test]
fn window_reader_excludes_prior_records_and_includes_new_ones() {
    // Setup: write a stale probe, then close the guard so the next guard's
    // start_len sits past it.
    let g1 = LogCaptureGuard::acquire();
    append_to_global_buf(b"STALE_PROBE_LINE\n");
    drop(g1);

    // Action: open a fresh window and append the probe records.
    let g2 = LogCaptureGuard::acquire();
    append_to_global_buf(b"WINDOW_PROBE_LINE Authentication failed path=/secure-probe\n");
    append_to_global_buf(b"UNRELATED_LINE path=/other-probe\n");

    // Assert: prior records are outside the window, new ones are inside,
    // and all-needles-on-one-line matching does not span separate records.
    assert!(
        !captured_logs_contain("STALE_PROBE_LINE", &g2),
        "records appended before guard acquisition must be outside the window"
    );
    assert!(
        captured_logs_contain("WINDOW_PROBE_LINE", &g2),
        "records appended during the guard window must be visible"
    );
    assert!(
        captured_logs_contain_all(&["Authentication failed", "path=/secure-probe"], &g2),
        "needles on the same line must match"
    );
    assert!(
        !captured_logs_contain_all(&["Authentication failed", "path=/other-probe"], &g2),
        "needles present on separate lines must not match"
    );
    assert!(
        !captured_logs_contain("SENTINEL_QRY_42", &g2),
        "an absent sentinel must not match"
    );
}
