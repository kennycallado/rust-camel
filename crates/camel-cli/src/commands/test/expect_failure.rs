//! Failure-expectation evaluation for `expectFailure` documents: the
//! harness-fault denylist and the `<failure>` row builder.

use camel_api::{Body, CamelError};

use super::EndpointResult;
use crate::commands::test::document::ExpectFailureDoc;

/// True when `err` is a harness or authoring fault: endpoint creation
/// failure (including a missing `direct:` consumer), producer creation
/// failure, unregistered component, invalid URI, configuration error, or
/// shutdown/stop signaling. Such faults stay document errors even under
/// `expectFailure`; eligibility is `!is_harness_fault(err)`.
///
/// Eligibility is decided by error class via `primary()`, per the
/// error-taxonomy canon — `primary()` skips every `WithCleanup` carry. The
/// failure-expectation `message` matcher applies to the full rendered
/// `Display` of the surfaced error.
///
/// This predicate is a denylist: new infrastructure-class `CamelError`
/// variants MUST be added to this predicate, or they will be treated as
/// eligible route failures under `expectFailure`.
pub(super) fn is_harness_fault(err: &CamelError) -> bool {
    matches!(
        err.primary(),
        CamelError::EndpointCreationFailed(_)
            | CamelError::EndpointCreationFailedWithSource(..)
            | CamelError::ComponentNotFound(_)
            | CamelError::InvalidUri(_)
            | CamelError::Config(_)
            | CamelError::ConfigValidation(_)
            | CamelError::ConsumerStopping
            | CamelError::ChannelClosed
    )
}

/// Evaluate a completed failure expectation against the rendered route
/// failure text: one `<failure>` row, PASS carrying the matched error as
/// its detail (keeping the typed diagnostic visible) or FAIL naming the
/// expected matcher (via its `Display`) and the actual rendered error.
pub(super) fn evaluate_failure_expectation(
    expect: &ExpectFailureDoc,
    error_text: &str,
) -> EndpointResult {
    let matched = expect
        .message
        .as_ref()
        .is_none_or(|matcher| matcher.matches(&Body::Text(error_text.to_string())));
    if matched {
        EndpointResult {
            endpoint: "<failure>".to_string(),
            outcome: Ok(()),
            detail: Some(format!("matched expected failure: {error_text}")),
        }
    } else {
        let expected = expect
            .message
            .as_ref()
            .map_or_else(String::new, |matcher| matcher.to_string());
        EndpointResult {
            endpoint: "<failure>".to_string(),
            outcome: Err(format!(
                "expected failure mismatch: expected {expected}, actual {error_text}"
            )),
            detail: None,
        }
    }
}
