# Proposal: backoff-retry-bounds

**Tracking:** bd `rc-jeatw`

## Why

Two arithmetic and floating-point defects affect shared backoff calculations in `camel-api` and `camel-component-api`:

1. **Signed exponent wrap on large attempt counts.** `BackoffConfig::delay_for_attempt` (`crates/camel-api/src/backoff.rs:35`) computes `(attempt as i32).min(63)` and `NetworkRetryPolicy::delay_for` (`crates/components/camel-component-api/src/network_retry.rs:163`) computes `self.multiplier.powi(attempt as i32)`. For `attempt >= 2^31` (including `u32::MAX`), `attempt as i32` wraps negative, collapsing `multiplier.powi(...)` toward zero instead of capping at `max_delay`. Long-running unlimited-retry loops (for example `max_attempts = 0` reconnect loops) silently lose throttling.
2. **Panicking jitter distribution and non-finite/overflow hazards.** `NetworkRetryPolicy::delay_for` (`network_retry.rs:168-175`) computes `jitter_range = computed_ms * self.jitter_factor`, asserts `debug_assert!(lo < hi)`, and calls `Uniform::new(lo, hi).unwrap() // allow-unwrap`. If `computed_ms * jitter_factor` overflows `f64` to `+inf`, `Uniform::new(-inf, +inf)` returns `Err(NonFinite)` and panics; if subnormal underflow makes `-jitter_range / 2.0 == jitter_range / 2.0`, both `debug_assert!` and `Uniform::new` panic. Additionally, `0.0 * +inf = NaN` interacts with `f64::min(NaN, max_delay)` to return `max_delay` for a zero `initial_delay`, negative/`NaN` multipliers oscillate or produce inconsistent delays, and `capped as u64` in `backoff.rs` truncates millisecond counts above `u64::MAX` (such as `Duration::MAX`).

## What Changes

**Affected crates:** `camel-api`, `camel-component-api`.

**Included:**
- `camel-api` (`crates/camel-api/src/backoff.rs`): clamp `attempt` as `u32` to `i32::MAX` before casting in `BackoffConfig::delay_for_attempt`; guard zero `initial_delay`/`max_delay`, `NaN`/negative/`+inf` multipliers, and `u128`-to-`Duration` conversion across `BackoffConfig::delay_for_attempt` and `BackoffState` (`new`, `next_delay`, `reset`); update rustdoc comments on `BackoffConfig`.
- `camel-component-api` (`crates/components/camel-component-api/src/network_retry.rs`, `network_retry_tests.rs`): clamp `attempt` as `u32` to `i32::MAX` before casting in `NetworkRetryPolicy::delay_for`; apply the same zero/multiplier/`Duration::MAX` bounds; remove `debug_assert!(lo < hi)` and `Uniform::new(lo, hi).unwrap() // allow-unwrap`, falling back to `0.0` jitter on non-finite, collapsed, or `Err` distribution bounds.
- Unit tests in both crates covering `attempt = i32::MAX as u32 + 1`, `attempt = u32::MAX`, non-finite/negative multipliers, `Duration::MAX`, and extreme/subnormal/non-finite `jitter_factor` values.

**Explicitly excluded:**
- Public struct fields, method signatures, serde formats, and `NetworkRetryPolicy` defaults (unchanged).
- `RedeliveryPolicy::delay_for` in `crates/camel-api/src/error_handler.rs` (EIP redelivery path, outside `rc-jeatw`; track separately if needed).
- `retry_async` / `retry_async_cancelable` control flow, logging, and metrics (ADR-0013, ADR-0066).

## Acceptance criteria

- `BackoffConfig::delay_for_attempt` and `NetworkRetryPolicy::delay_for` clamp `attempt` as `u32` before casting to `i32`, so `attempt >= 2^31` (including `u32::MAX`) never wraps negative and saturates to `max_delay` (with jitter applied around `max_delay` and capped at `max_delay` for `NetworkRetryPolicy`).
- `NetworkRetryPolicy::delay_for` contains no `.unwrap()`, no `// allow-unwrap`, and no panicking `debug_assert!` on jitter bounds; non-finite, subnormal-collapsed, or rejected `Uniform` bounds fall back to `0.0` jitter.
- All outputs of `BackoffConfig::delay_for_attempt`, `BackoffState::next_delay`, and `NetworkRetryPolicy::delay_for` lie in `[Duration::ZERO, max_delay]` with zero panics across extreme, non-finite, negative, and `Duration::MAX` inputs.
- `cargo test -p camel-api` and `cargo test -p camel-component-api` pass.

## Risk budget

- **Acceptable:** Changing behavior only on previously buggy or undefined inputs (`attempt >= 2^31`, `NaN`/negative multipliers, `0.0 * +inf`, `max_delay` > `u64::MAX` ms, overflowing/subnormal/non-finite jitter bounds).
- **Out of bounds:** Changing delay values for valid finite configurations (`multiplier >= 1.0`, `attempt <= 63`, standard `max_delay`, finite `jitter_factor` in `[0.0, 1.0]`), altering public API signatures, or introducing sub-millisecond floating-point drift on existing millisecond inputs.
