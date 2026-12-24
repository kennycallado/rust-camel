//! Shared reconnection/backoff policy for networked components.
//!
//! Provides [`NetworkRetryPolicy`] (config struct), [`retry_async`] (execution helper),
//! and [`retry_async_cancelable`] (cancellation-aware variant). Components that
//! supervise external processes (JMS, xj, xslt) should use only
//! [`NetworkRetryPolicy::delay_for`] inside their own supervision loops.
//!
//! Both [`retry_async`] and [`retry_async_cancelable`] identify the retrying
//! component by `scheme`/`operation` in retry logs and metrics:
//!
//! ```rust,ignore
//! use camel_component_api::retry_async;
//!
//! retry_async(&config.reconnect, "ws", "connect", op, is_retryable, metrics).await?;
//! ```
//!
//! Retry log messages include `"ws/connect: transient error — retrying"` with
//! `scheme` and `operation` structured fields that operators can filter with
//! `scheme=ws operation=connect`. When `metrics` is `Some`, every attempt is
//! recorded via `increment_retry_attempt(scheme, operation)` and an exhausted
//! (or non-retryable) sequence records exactly one error via
//! `increment_errors(operation, "e:{scheme}:{operation}")` — call sites must
//! NOT double-count the same exhaustion in their Err arms. Cancellation is a
//! clean shutdown and records no error.
//!
//! For location-specific context (URLs, endpoints), wrap the retry call in a
//! [`tracing::span`](https://docs.rs/tracing/latest/tracing/macro.span.html)
//! whose fields are inherited by all log events inside the retry loop:
//!
//! ```rust,ignore
//! let span = tracing::info_span!("ws_connect", url = %url);
//! let _guard = span.enter();
//! retry_async(&config.reconnect, "ws", "connect", op, is_retryable, metrics).await?;
//! ```

use std::{future::Future, time::Duration};

use rand::RngExt;
use rand::distr::Uniform;
use serde::{Deserialize, Serialize};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use camel_api::MetricsCollector;

use crate::CamelError;

// Default-value helpers — must return the field type (Duration), not u64,
// because serde calls these when the key is absent and deserialize_with is
// NOT invoked in that case; the value must already be the target type.
fn default_enabled() -> bool {
    true
}
fn default_max_attempts() -> u32 {
    10
}
fn default_initial_delay() -> Duration {
    Duration::from_millis(100)
}
fn default_multiplier() -> f64 {
    2.0
}
fn default_max_delay() -> Duration {
    Duration::from_millis(30_000)
}
fn default_jitter_factor() -> f64 {
    0.2
}

fn deserialize_duration_ms<'de, D>(d: D) -> Result<Duration, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let ms = u64::deserialize(d)?;
    Ok(Duration::from_millis(ms))
}

fn duration_from_millis_u128(millis: u128) -> Duration {
    let secs = millis / 1_000;
    let rem_ms = (millis % 1_000) as u32;
    match u64::try_from(secs) {
        Ok(s) => Duration::new(s, rem_ms * 1_000_000),
        Err(_) => Duration::MAX,
    }
}

fn sanitize_multiplier(multiplier: f64) -> f64 {
    if multiplier.is_nan() || multiplier < 0.0 {
        1.0
    } else {
        multiplier
    }
}

/// Reconnection and backoff policy for networked components.
///
/// Used in component config structs as a `reconnect` field:
/// ```toml
/// [default.components.redis.reconnect]
/// max_attempts = 10
/// initial_delay_ms = 100
/// max_delay_ms = 30000
/// ```
// Derive Serialize as well: several component configs (e.g. Kafka) derive
// Serialize, and a Deserialize-only nested struct breaks the derive on the
// host struct.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[must_use]
pub struct NetworkRetryPolicy {
    /// Whether reconnection is enabled at all.
    #[serde(default = "default_enabled")]
    pub enabled: bool,

    /// Maximum number of attempts before giving up. 0 means unlimited.
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,

    /// Base delay for the first retry.
    #[serde(
        default = "default_initial_delay",
        rename = "initial_delay_ms",
        deserialize_with = "deserialize_duration_ms"
    )]
    pub initial_delay: Duration,

    /// Exponential backoff multiplier applied to each successive attempt.
    #[serde(default = "default_multiplier")]
    pub multiplier: f64,

    /// Maximum delay cap regardless of computed backoff.
    #[serde(
        default = "default_max_delay",
        rename = "max_delay_ms",
        deserialize_with = "deserialize_duration_ms"
    )]
    pub max_delay: Duration,

    /// Jitter factor in [0.0, 1.0]. Actual delay is `base ± (base * jitter_factor / 2)`.
    #[serde(default = "default_jitter_factor")]
    pub jitter_factor: f64,

    /// Hard cap on total retry attempts regardless of `max_attempts`.
    ///
    /// When `Some(n)`, the policy stops retrying after `n` total attempts
    /// (including the initial call) even if `max_attempts` is 0 (unlimited).
    /// `None` (the default) preserves the `max_attempts` semantics unchanged.
    #[serde(default)]
    pub max_attempts_absolute: Option<u32>,
}

impl Default for NetworkRetryPolicy {
    fn default() -> Self {
        Self {
            enabled: default_enabled(),
            max_attempts: default_max_attempts(),
            initial_delay: default_initial_delay(),
            multiplier: default_multiplier(),
            max_delay: default_max_delay(),
            jitter_factor: default_jitter_factor(),
            max_attempts_absolute: None,
        }
    }
}

impl NetworkRetryPolicy {
    /// Returns a disabled policy — no retries will be attempted.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Computes the sleep duration for a given zero-based attempt number.
    ///
    /// Formula: `clamp(initial * multiplier^attempt, 0, max_delay)` with random jitter.
    #[must_use]
    pub fn delay_for(&self, attempt: u32) -> Duration {
        if self.max_delay.is_zero() || self.initial_delay.as_millis() == 0 {
            return Duration::ZERO;
        }
        let exp = i32::try_from(attempt).unwrap_or(i32::MAX);
        let raw_ms =
            self.initial_delay.as_millis() as f64 * sanitize_multiplier(self.multiplier).powi(exp);
        if raw_ms <= 0.0 {
            return Duration::ZERO;
        }
        let max_ms = self.max_delay.as_millis();
        if max_ms == 0 {
            return self.max_delay;
        }
        let max_ms_f64 = max_ms as f64;
        let computed_ms = if !raw_ms.is_finite() || raw_ms >= max_ms_f64 {
            max_ms_f64
        } else {
            raw_ms
        };

        // Apply random jitter: uniform in [-jitter_range/2, +jitter_range/2].
        // Uses rand to avoid thundering herd when multiple consumers reconnect.
        let jitter = if computed_ms.is_finite()
            && computed_ms > 0.0
            && self.jitter_factor.is_finite()
            && self.jitter_factor > 0.0
        {
            let jitter_range = computed_ms * self.jitter_factor;
            if jitter_range.is_finite() && jitter_range > 0.0 {
                let lo = -jitter_range / 2.0;
                let hi = jitter_range / 2.0;
                if lo.is_finite() && hi.is_finite() && lo < hi {
                    Uniform::new(lo, hi)
                        .ok()
                        .map_or(0.0, |dist| rand::rng().sample(dist))
                } else {
                    0.0
                }
            } else {
                0.0
            }
        } else {
            0.0
        };

        let final_f64 = computed_ms + jitter;
        if final_f64.is_nan() || final_f64 <= 0.0 {
            return Duration::ZERO;
        }
        if !final_f64.is_finite() || final_f64 >= max_ms_f64 {
            return self.max_delay;
        }
        duration_from_millis_u128((final_f64 as u128).min(max_ms)).min(self.max_delay)
    }

    /// Returns `true` if another retry should be attempted.
    ///
    /// `attempt` is zero-based: 0 = first attempt, 1 = first retry, etc.
    ///
    /// When `max_attempts_absolute` is `Some(n)`, the policy stops after `n`
    /// total attempts regardless of `max_attempts`. When `None` (the default),
    /// only `max_attempts` governs the limit (where 0 means unlimited).
    #[must_use]
    pub fn should_retry(&self, attempt: u32) -> bool {
        if !self.enabled {
            return false;
        }
        if let Some(abs_cap) = self.max_attempts_absolute
            && attempt >= abs_cap
        {
            return false;
        }
        self.max_attempts == 0 || attempt < self.max_attempts
    }
}

/// Executes `op` with reconnect/backoff according to `policy`.
///
/// `scheme` and `operation` identify the retrying component in retry log
/// messages (structured `scheme`/`operation` fields, e.g. `ws/connect:
/// transient error — retrying`) and in metrics.
///
/// When `metrics` is `Some`, every attempt (the first included) is recorded
/// via [`MetricsCollector::increment_retry_attempt`], and a final failure —
/// attempts exhausted or a non-retryable first error — records exactly ONE
/// error via `increment_errors(operation, "e:{scheme}:{operation}")` before
/// returning it. Call sites must not also count the same exhaustion in their
/// Err arms (one error per exhausted retry sequence).
///
/// `is_retryable` classifies errors: retryable errors are retried, permanent
/// errors are not.
///
/// # Security note: error Display is logged at WARN level
///
/// On every retry, the error's [`Display`](std::fmt::Display) representation
/// is emitted via `tracing::warn!` for operator visibility during connection
/// retries. Callers MUST sanitize errors before returning them from `op` if
/// they may contain sensitive content such as connection strings, embedded
/// credentials, or host‑port pairs. Sanitization belongs at the source — in
/// the IO call whose error is wrapped — not here.
///
/// This log call is intentional and should not be removed: it provides the
/// only diagnostic signal that a networked component is retrying and why.
///
/// # Example
/// ```rust,ignore
/// let result = retry_async(
///     &config.reconnect,
///     "ws",
///     "connect",
///     || async move { connect_to_server().await },
///     |err: &CamelError| matches!(err, CamelError::Io(_)),
///     metrics,
/// ).await?;
/// ```
pub async fn retry_async<T, Op, Fut, IsRetryable, E>(
    policy: &NetworkRetryPolicy,
    scheme: &'static str,
    operation: &'static str,
    op: Op,
    is_retryable: IsRetryable,
    metrics: Option<&dyn MetricsCollector>,
) -> Result<T, E>
where
    Op: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
    IsRetryable: Fn(&E) -> bool,
    E: std::fmt::Display,
{
    retry_async_inner(policy, scheme, operation, op, is_retryable, None, metrics).await
}

/// Shared private implementation used by both [`retry_async`] and
/// [`retry_async_cancelable`].
async fn retry_async_inner<T, Op, Fut, IsRetryable, E>(
    policy: &NetworkRetryPolicy,
    scheme: &'static str,
    operation: &'static str,
    mut op: Op,
    is_retryable: IsRetryable,
    cancel: Option<&CancellationToken>,
    metrics: Option<&dyn MetricsCollector>,
) -> Result<T, E>
where
    Op: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
    IsRetryable: Fn(&E) -> bool,
    E: std::fmt::Display,
{
    let mut attempt = 0u32;
    loop {
        if let Some(metrics) = metrics {
            // allow-open-label rc-gm6s (scheme/operation: &'static str params, callers pass literals)
            metrics.increment_retry_attempt(scheme, operation);
        }
        match op().await {
            Ok(val) => return Ok(val),
            Err(err) => {
                if !is_retryable(&err) || !policy.should_retry(attempt + 1) {
                    // One error per exhausted retry sequence. Cancellation
                    // below is NOT an exhaustion: it is a clean shutdown and
                    // must not fire error alerts.
                    if let Some(metrics) = metrics {
                        // allow-open-label rc-otxh (scheme/operation: &'static str params, callers pass literals — same closure as rc-gm6s above)
                        metrics.increment_errors(operation, &format!("e:{scheme}:{operation}"));
                    }
                    return Err(err);
                }
                let delay = policy.delay_for(attempt);
                tracing::warn!(
                    scheme,
                    operation,
                    attempt,
                    delay_ms = delay.as_millis(),
                    error = %err,
                    "{scheme}/{operation}: transient error — retrying"
                );
                // Honour cancellation only during inter-retry sleep, not
                // during the operation itself (that is the caller's
                // responsibility).
                if let Some(token) = cancel {
                    tokio::select! {
                        biased;
                        _ = token.cancelled() => return Err(err),
                        _ = sleep(delay) => {}
                    }
                } else {
                    sleep(delay).await;
                }
                attempt += 1;
            }
        }
    }
}

/// Like [`retry_async`] but honours a [`CancellationToken`] during inter-retry sleep.
///
/// Same semantics as [`retry_async`] except that if `cancel` fires while waiting
/// between attempts, the function returns the last operation error immediately.
/// Cancellation is **not** checked during the operation itself — the caller is
/// responsible for making the operation itself cancellation-aware if needed.
/// A cancelled sequence is a clean shutdown: no error is recorded with
/// `metrics` even when the return value is `Err`.
///
/// `scheme`/`operation` are emitted as structured tracing fields
/// (see [`retry_async`] for details).
///
/// # Example
/// ```rust,ignore
/// let cancel = CancellationToken::new();
/// let result = retry_async_cancelable(
///     &config.reconnect,
///     "container",
///     "events-connect",
///     || async move { make_network_call().await },
///     |err| is_transient(err),
///     &cancel,
///     metrics,
/// ).await;
/// ```
pub async fn retry_async_cancelable<T, Op, Fut, IsRetryable, E>(
    policy: &NetworkRetryPolicy,
    scheme: &'static str,
    operation: &'static str,
    op: Op,
    is_retryable: IsRetryable,
    cancel: &CancellationToken,
    metrics: Option<&dyn MetricsCollector>,
) -> Result<T, E>
where
    Op: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
    IsRetryable: Fn(&E) -> bool,
    E: std::fmt::Display,
{
    retry_async_inner(
        policy,
        scheme,
        operation,
        op,
        is_retryable,
        Some(cancel),
        metrics,
    )
    .await
}

/// Classify a [`CamelError`] as retryable (transient network/IO errors).
///
/// Retryable variants:
/// - [`CamelError::Io`] — I/O errors (connection refused, DNS, etc.)
/// - [`CamelError::ProcessorError`] whose message contains the literal
///   `[TRANSIENT]` marker (used by gRPC and other components to flag
///   retryable-by-classification errors).
/// - [`CamelError::ProcessorErrorWithSource`] whose message contains the
///   `[TRANSIENT]` marker (same semantics, preserves source error chain).
///
/// Non-retryable variants:
/// - [`CamelError::Config`], [`CamelError::TypeConversionFailed`],
///   [`CamelError::ConsumerStopping`], [`CamelError::EndpointCreationFailed`],
///   [`CamelError::ChannelClosed`] — permanent failures
pub fn is_retryable_camel_error(err: &CamelError) -> bool {
    matches!(err, CamelError::Io(_))
        || matches!(err, CamelError::ProcessorError(s) if s.contains("[TRANSIENT]"))
        || matches!(err, CamelError::ProcessorErrorWithSource(s, _) if s.contains("[TRANSIENT]"))
}

#[cfg(test)]
#[path = "network_retry_tests.rs"]
mod tests;
