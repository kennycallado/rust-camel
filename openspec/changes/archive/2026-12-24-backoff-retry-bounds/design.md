# Design: backoff-retry-bounds

## Approach

Both `BackoffConfig::delay_for_attempt` (`camel-api`) and `NetworkRetryPolicy::delay_for` (`camel-component-api`) perform millisecond-granularity exponential backoff in `f64`. Preserving millisecond-integer arithmetic keeps all existing valid configurations exact (avoiding nanosecond float drift from `as_secs_f64()`). Both modules apply the same defensive arithmetic pipeline:

### 1. Zero short-circuit and multiplier sanitization

- If `self.max_delay.is_zero()` or `self.initial_delay.as_millis() == 0`, return `Duration::ZERO` immediately. Checking `as_millis() == 0` (rather than only `is_zero()`) ensures `base_ms as f64 >= 1.0` whenever multiplication runs, making `0.0 * f64::INFINITY = NaN` impossible.
- Sanitize `multiplier`:
  ```rust
  let multiplier = if self.multiplier.is_nan() || self.multiplier < 0.0 {
      1.0
  } else {
      self.multiplier
  };
  ```
  - `NaN`, negative finite values, and `-inf` fall back to `1.0` (constant `initial_delay.min(max_delay)` throttling — no sign oscillation, no zero-delay spin loop).
  - Finite values in `[0.0, 1.0)` retain existing decay semantics without panicking.
  - `+inf` yields `1.0` at `attempt == 0` (`(+inf).powi(0) == 1.0`) and `+inf` at `attempt >= 1`, saturating cleanly to `max_delay`.

### 2. Non-negative unsigned exponent clamp

Replace `(attempt as i32).min(63)` and `attempt as i32` with:
```rust
let exp = i32::try_from(attempt).unwrap_or(i32::MAX);
```
Because `0 <= exp <= i32::MAX`, `exp` never wraps negative. Using `i32::MAX` instead of `63` also fixes slow multipliers (for example `1.01`) that previously froze below `max_delay` after attempt 63, while `f64::powi` remains O(log n) (~31 multiplications). With `base_ms >= 1.0`, `multiplier >= 0.0` (non-`NaN`), and `exp >= 0`, `raw_ms = (base_ms as f64) * multiplier.powi(exp)` is guaranteed non-negative and non-`NaN` (either finite `>= 0.0` or `+inf`).

### 3. `u128`-safe `Duration` conversion and cap

A small private helper in each module converts `u128` milliseconds without `as u64` truncation:
```rust
fn duration_from_millis_u128(millis: u128) -> Duration {
    let secs = millis / 1_000;
    let rem_ms = (millis % 1_000) as u32;
    match u64::try_from(secs) {
        Ok(s) => Duration::new(s, rem_ms * 1_000_000),
        Err(_) => Duration::MAX,
    }
}
```
Since `rem_ms <= 999`, `rem_ms * 1_000_000 < 1_000_000_000`, so `Duration::new` never carries or panics even at `s == u64::MAX`.

- **`BackoffConfig::delay_for_attempt`**: if `!raw_ms.is_finite() || raw_ms >= max_ms as f64`, return `self.max_delay` directly; otherwise convert `(raw_ms as u128).min(max_ms)` via `duration_from_millis_u128(...).min(self.max_delay)`.
- **`BackoffState`**: clamp `current_delay` to `config.initial_delay.min(config.max_delay)` in `new()` and `reset()`. In `next_delay()`, apply the same zero check, multiplier sanitization, overflow/cap check, and `duration_from_millis_u128` conversion when advancing `current_delay`.

### 4. Panic-free jitter in `NetworkRetryPolicy::delay_for`

In `NetworkRetryPolicy::delay_for`, compute `computed_ms`:
```rust
let max_ms = self.max_delay.as_millis();
let max_ms_f64 = max_ms as f64;
let computed_ms = if !raw_ms.is_finite() || raw_ms >= max_ms_f64 {
    max_ms_f64
} else {
    raw_ms
};
```
Capping `computed_ms` (rather than early-returning) preserves thundering-herd jitter once backoff saturates at `max_delay`. Then compute jitter without any `.unwrap()`, `// allow-unwrap`, or `debug_assert!`:
```rust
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
```
Finally, convert `final_f64 = computed_ms + jitter`:
- If `final_f64.is_nan() || final_f64 <= 0.0` -> `Duration::ZERO`.
- If `!final_f64.is_finite() || final_f64 >= max_ms_f64` -> `self.max_delay` (exact, including `Duration::MAX`).
- Otherwise -> `duration_from_millis_u128((final_f64 as u128).min(max_ms)).min(self.max_delay)`.

## Affected crates

- `camel-api`: harden `BackoffConfig::delay_for_attempt`, `BackoffState::{new, next_delay, reset}`, rustdoc, and unit tests in `crates/camel-api/src/backoff.rs`.
- `camel-component-api`: harden `NetworkRetryPolicy::delay_for`, remove `// allow-unwrap`, and add unit tests in `crates/components/camel-component-api/src/network_retry.rs` and `network_retry_tests.rs`.

## Architecture boundaries

- **API Contracts (`camel-api`)**: pure contract types with zero runtime dependencies; `SupervisionConfig::next_delay` (ADR-0007) delegates to `BackoffConfig::delay_for_attempt` and automatically inherits the fix without changing supervision semantics.
- **Components SPI (`camel-component-api`)**: shared adapter reconnect policy (ADR-0013). `NetworkRetryPolicy::delay_for` stays pure computation on policy parameters; `retry_async` / `retry_async_cancelable` control flow, metrics (ADR-0066), and logging (ADR-0012) are untouched.
- **Data/control plane**: backoff helpers operate purely on operator configuration and attempt counters; no exchange data crosses into these calculations (ADR-0032). No public API types or traits change (ADR-0049).

## Alternatives considered

- **Using `as_secs_f64()` + `Duration::try_from_secs_f64`**: rejected because binary floating-point representation of decimal milliseconds (e.g., `0.2 * 1.5`) introduces nanosecond drift that breaks exact millisecond equality expectations in existing tests and callers.
- **Clamping `attempt` to `63` instead of `i32::MAX`**: rejected because small multipliers (e.g., `1.01`) would freeze permanently below `max_delay` instead of saturating at high attempts; `i32::MAX` handles all multipliers > 1.0 with negligible cost.
- **Returning `Duration::ZERO` on `NaN`/negative multipliers**: rejected because silent zero-delay backoff turns misconfigured retry loops into hot spin loops; falling back to `1.0` keeps constant `initial_delay.min(max_delay)` throttling.
- **Sharing `duration_from_millis_u128` as a public `camel-api` function**: rejected to avoid adding unnecessary public contract surface for a 6-line internal helper.
- **Including `RedeliveryPolicy::delay_for` (`camel-api/src/error_handler.rs`)**: out of scope for `rc-jeatw`; kept separate to preserve tight mission scope.
