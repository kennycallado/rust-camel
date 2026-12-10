//! Recovery of panic detail from a dropped reader task.
//!
//! Archive readers run on a blocking thread and report their outcome through
//! the channel and their `JoinHandle`. A reader that dies without sending a
//! terminal error leaves the channel silently closed; the join check turns
//! that `JoinError` into an error that names the archive. These helpers keep
//! payload extraction in one place so a panicking payload is never dropped
//! outside `catch_unwind` (see `split_segment.rs` for the same discipline).

use std::any::Any;

/// Extract a human-readable message from a panic payload.
///
/// Accepts the two payload shapes `panic!` produces (`&'static str` and
/// `String`); anything else reports `"<non-string panic payload>"`. The
/// payload is forgotten after extraction: its `Drop` must not run outside
/// `catch_unwind`, where it would abort the process.
pub(crate) fn take_panic_message(payload: Box<dyn Any + Send>) -> String {
    let message = if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    std::mem::forget(payload);
    message
}

/// Split a `JoinError` into `(is_panic, detail)`.
///
/// `is_panic` guards the payload extraction: `try_into_panic` is only
/// reached when the task panicked. A cancelled task yields the literal
/// detail `"reader task was cancelled"`.
pub(crate) fn join_error_parts(join_err: tokio::task::JoinError) -> (bool, String) {
    let is_panic = join_err.is_panic();
    let detail = if is_panic {
        let payload = join_err
            .try_into_panic()
            .expect("is_panic() guarded try_into_panic"); // allow-unwrap
        take_panic_message(payload)
    } else {
        "reader task was cancelled".to_string()
    };
    (is_panic, detail)
}
