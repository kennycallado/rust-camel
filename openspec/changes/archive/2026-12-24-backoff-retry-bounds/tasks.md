# Tasks: backoff-retry-bounds

## camel-api

### Task 1.1: Harden BackoffConfig::delay_for_attempt and BackoffState bounds

Covers spec requirements `BackoffConfig::delay_for_attempt bounds and non-negative exponent clamping` (all 5 scenarios) and `BackoffState bounds and cap invariants` (all 2 scenarios), plus non-blocking coverage notes for `u128` mid-range conversion, `[0.0, 1.0)` multiplier boundaries, `max_delay = Duration::ZERO`, and ms-granular `BackoffState` assertions.

**Files:**
- `crates/camel-api/src/backoff.rs` (modified)

**Steps:**
1. Add private helper `fn duration_from_millis_u128(millis: u128) -> Duration` in `crates/camel-api/src/backoff.rs` that splits `secs = millis / 1_000` and `rem_ms = (millis % 1_000) as u32`, returning `Duration::new(s, rem_ms * 1_000_000)` when `u64::try_from(secs)` succeeds and `Duration::MAX` otherwise.
2. Add private helper `fn sanitize_multiplier(multiplier: f64) -> f64` in `crates/camel-api/src/backoff.rs` returning `1.0` when `multiplier.is_nan() || multiplier < 0.0` and `multiplier` otherwise (preserving `0.0`, `-0.0`, finite values in `(0.0, 1.0)`, `>= 1.0`, and `f64::INFINITY`).
3. Update `BackoffConfig::delay_for_attempt(&self, attempt: u32) -> Duration` in `crates/camel-api/src/backoff.rs` to:
   - Return `Duration::ZERO` immediately when `self.max_delay.is_zero() || self.initial_delay.as_millis() == 0`.
   - Clamp `attempt` as unsigned via `let exp = i32::try_from(attempt).unwrap_or(i32::MAX);`.
   - Compute `let raw_ms = self.initial_delay.as_millis() as f64 * sanitize_multiplier(self.multiplier).powi(exp);`.
   - Let `max_ms = self.max_delay.as_millis();`. If `!raw_ms.is_finite() || raw_ms >= max_ms as f64`, return `self.max_delay`.
   - Otherwise return `duration_from_millis_u128((raw_ms as u128).min(max_ms)).min(self.max_delay)`.
4. Update `BackoffState` in `crates/camel-api/src/backoff.rs`:
   - In `BackoffState::new(config: BackoffConfig)`, initialize `current_delay = config.initial_delay.min(config.max_delay)`.
   - In `BackoffState::reset(&mut self)`, set `self.current_delay = self.config.initial_delay.min(self.config.max_delay)`.
   - In `BackoffState::next_delay(&mut self) -> Duration`, capture `let delay = self.current_delay.min(self.config.max_delay);`, compute `base_ms = delay.as_millis()` and `max_ms = self.config.max_delay.as_millis()`, set `self.current_delay` to `Duration::ZERO` when `base_ms == 0 || self.config.max_delay.is_zero()`, otherwise compute `raw_ms = base_ms as f64 * sanitize_multiplier(self.config.multiplier)`, setting `self.current_delay = self.config.max_delay` when `!raw_ms.is_finite() || raw_ms >= max_ms as f64` and `duration_from_millis_u128((raw_ms as u128).min(max_ms)).min(self.config.max_delay)` otherwise, then return `delay`.
5. Update the rustdoc on `BackoffConfig` in `crates/camel-api/src/backoff.rs` so it accurately documents the bounds contract: `multiplier` values that are `NaN` or negative (`< 0.0`, including `-inf`) normalize to `1.0` (constant `initial_delay.min(max_delay)`), finite values in `[0.0, 1.0)` decay toward zero, `+inf` saturates to `max_delay` for `attempt >= 1` when `initial_delay.as_millis() > 0`, and `attempt` saturates at `i32::MAX` without negative wrap.
6. Add the 7 unit tests specified below inside `mod tests` in `crates/camel-api/src/backoff.rs`, verifying pre-fix red phase before applying Steps 1–5 and green phase after.

**Tests:**
- `name`: `backoff_delay_for_attempt_high_attempt_does_not_wrap_negative`
  - `setup`: `BackoffConfig { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::from_secs(30) }`.
  - `action`: call `cfg.delay_for_attempt((i32::MAX as u32) + 1)` and `cfg.delay_for_attempt(u32::MAX)`.
  - `assert`: both calls equal `Duration::from_secs(30)`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_delay_for_attempt_high_attempt_does_not_wrap_negative`
  - `expected`: FAIL before fix (returns `0ms` for `2^31` and `50ms` for `u32::MAX`); PASS after fix.
- `name`: `backoff_delay_for_attempt_small_multiplier_reaches_max_delay`
  - `setup`: `BackoffConfig { initial_delay: Duration::from_millis(100), multiplier: 1.01, max_delay: Duration::from_secs(30) }`.
  - `action`: call `cfg.delay_for_attempt(u32::MAX)`.
  - `assert`: equals `Duration::from_secs(30)`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_delay_for_attempt_small_multiplier_reaches_max_delay`
  - `expected`: FAIL before fix (returns `99ms` due to `-1` exponent wrap); PASS after fix.
- `name`: `backoff_delay_for_attempt_zero_initial_or_zero_max_returns_zero`
  - `setup`: `cfg_zero_init = BackoffConfig { initial_delay: Duration::ZERO, multiplier: 2.0, max_delay: Duration::from_secs(30) }` and `cfg_zero_max = BackoffConfig { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::ZERO }`.
  - `action`: call `cfg_zero_init.delay_for_attempt(a)` for `a` in `[0, 2000, u32::MAX]` and `cfg_zero_max.delay_for_attempt(a)` for `a` in `[0, 1, u32::MAX]`.
  - `assert`: every call equals `Duration::ZERO`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_delay_for_attempt_zero_initial_or_zero_max_returns_zero`
  - `expected`: PASS before and after fix (regression guard against `0.0 * +inf = NaN` and `max_delay = Duration::ZERO`).
- `name`: `backoff_delay_for_attempt_non_finite_and_negative_multiplier_bounds`
  - `setup`: configs with `initial_delay = Duration::from_millis(100)` and `max_delay = Duration::from_secs(30)` across multipliers `f64::NAN`, `-2.0`, `f64::NEG_INFINITY`, `f64::INFINITY`, `-0.0`, `0.0`, and `0.5`.
  - `action`: evaluate `delay_for_attempt(a)` for `a` in `[0, 1, 2, u32::MAX]` on `NaN`/`-2.0`/`-inf`; `[0, 1, u32::MAX]` on `+inf`; `[0, 1]` on `-0.0` and `0.0`; `[0, 1, 2]` on `0.5`.
  - `assert`: `NaN`, `-2.0`, and `-inf` always return `Duration::from_millis(100)`; `+inf` returns `100ms` at `0` and `30s` at `1` and `u32::MAX`; `-0.0` and `0.0` return `100ms` at `0` and `Duration::ZERO` at `1`; `0.5` returns `100ms`, `50ms`, and `25ms` at `0`, `1`, and `2`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_delay_for_attempt_non_finite_and_negative_multiplier_bounds`
  - `expected`: FAIL before fix (`NaN` and `-2.0` at `attempt = 1` yield `0ms`, and `-2.0` at `attempt = 2` oscillates to `400ms`); PASS after fix.
- `name`: `backoff_delay_for_attempt_large_max_delay_no_u64_truncation`
  - `setup`: `cfg_max = BackoffConfig { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::MAX }` and `cfg_over_u64_ms = BackoffConfig { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::from_secs(u64::MAX / 1_000 + 1) }`.
  - `action`: call `cfg_max.delay_for_attempt(60)` (exact finite `100 * 2^60 = 115_292_150_460_684_697_600` ms `> u64::MAX`), `cfg_max.delay_for_attempt(u32::MAX)`, `cfg_over_u64_ms.delay_for_attempt(100)`, and `cfg_over_u64_ms.delay_for_attempt(u32::MAX)`.
  - `assert`: `cfg_max.delay_for_attempt(60) == Duration::new(115_292_150_460_684_697, 600_000_000)`, `cfg_max.delay_for_attempt(u32::MAX) == Duration::MAX`, and both `cfg_over_u64_ms` calls equal `Duration::from_secs(u64::MAX / 1_000 + 1)`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_delay_for_attempt_large_max_delay_no_u64_truncation`
  - `expected`: FAIL before fix (`as u64` truncates both `attempt = 60` and `cfg_over_u64_ms`); PASS after fix.
- `name`: `backoff_state_caps_initial_delay_on_new_next_and_reset`
  - `setup`: `BackoffState::new(BackoffConfig { initial_delay: Duration::from_secs(60), multiplier: 2.0, max_delay: Duration::from_secs(30) })`.
  - `action`: read `current_delay()`, call `next_delay()` twice, call `reset()`, read `current_delay()`, and call `next_delay()` once more.
  - `assert`: every observed `Duration` equals `Duration::from_secs(30)`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_state_caps_initial_delay_on_new_next_and_reset`
  - `expected`: FAIL before fix (`new()` and `reset()` leave `current_delay` at `60s`); PASS after fix.
- `name`: `backoff_state_non_finite_multipliers_and_duration_max_bounds`
  - `setup`: ms-granular `BackoffState` instances: (a) `initial = 100ms, mult = f64::NAN, max = 30s`; (b) `initial = 100ms, mult = -2.0, max = 30s`; (c) `initial = 100ms, mult = f64::INFINITY, max = 30s`; (d) `initial = Duration::ZERO, mult = f64::INFINITY, max = 30s`; (e) `initial = Duration::from_millis(1u64 << 63), mult = 2.0, max = Duration::MAX`; (f) `initial = 100ms, mult = 2.0, max = Duration::ZERO`.
  - `action`: call `next_delay()` 3 times on each state.
  - `assert`: (a) and (b) return `[100ms, 100ms, 100ms]`; (c) returns `[100ms, 30s, 30s]`; (d) and (f) return `[0ms, 0ms, 0ms]`; (e) returns `[Duration::from_millis(1u64 << 63), Duration::new(18_446_744_073_709_551, 616_000_000), Duration::new(36_893_488_147_419_103, 232_000_000)]`, all within `Duration::ZERO..=Duration::MAX`.
  - `command`: `cargo test -p camel-api --lib backoff::tests::backoff_state_non_finite_multipliers_and_duration_max_bounds`
  - `expected`: FAIL before fix (`NaN`/`-2.0` drop to `0ms`, and `1u64 << 63` doubled truncates `1u128 << 64 as u64` to `0ms`); PASS after fix.

**Acceptance:**
- `cargo test -p camel-api` passes (all existing `backoff` and `supervision` tests plus all 7 new tests).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-api --all-features --all-targets -- -D warnings` exits 0.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-api --no-deps` exits 0.
- `cargo xtask lint-unwrap` exits 0.

- [x] 1.1

## camel-component-api

### Task 1.2: Harden NetworkRetryPolicy::delay_for bounds and remove panicking Uniform::new unwrap

Covers spec requirements `NetworkRetryPolicy::delay_for non-negative exponent clamping and multiplier bounds` (all 3 scenarios) and `NetworkRetryPolicy::delay_for panic-free jitter sampling and Duration::MAX bounds` (all 4 scenarios), plus non-blocking coverage notes for `multiplier` in `{0.0, 0.5, -0.0}`, `max_delay = Duration::ZERO`, and finite `u128` conversion above `u64::MAX` milliseconds.

**Files:**
- `crates/components/camel-component-api/src/network_retry.rs` (modified)
- `crates/components/camel-component-api/src/network_retry_tests.rs` (modified)

**Steps:**
1. Add private helpers `fn duration_from_millis_u128(millis: u128) -> Duration` and `fn sanitize_multiplier(multiplier: f64) -> f64` in `crates/components/camel-component-api/src/network_retry.rs` with the exact same behavior as in `design.md §1, §3`: `secs = millis / 1_000`, `rem_ms = (millis % 1_000) as u32`, `Duration::new(s, rem_ms * 1_000_000)` or `Duration::MAX`; `1.0` when `multiplier.is_nan() || multiplier < 0.0` else `multiplier`.
2. Update `NetworkRetryPolicy::delay_for(&self, attempt: u32) -> Duration` in `crates/components/camel-component-api/src/network_retry.rs` to:
   - Return `Duration::ZERO` immediately when `self.max_delay.is_zero() || self.initial_delay.as_millis() == 0`.
   - Clamp `attempt` as unsigned via `let exp = i32::try_from(attempt).unwrap_or(i32::MAX);`.
   - Compute `let raw_ms = self.initial_delay.as_millis() as f64 * sanitize_multiplier(self.multiplier).powi(exp);`.
   - Let `max_ms = self.max_delay.as_millis();` and `max_ms_f64 = max_ms as f64;`.
   - Set `let computed_ms = if !raw_ms.is_finite() || raw_ms >= max_ms_f64 { max_ms_f64 } else { raw_ms };` (preserving jitter around `max_delay` once backoff saturates).
   - Remove `debug_assert!(lo < hi, "jitter bounds are valid when jitter_range > 0");` and `Uniform::new(lo, hi).unwrap(); // allow-unwrap`.
   - Compute `jitter`: only when `computed_ms.is_finite() && computed_ms > 0.0 && self.jitter_factor.is_finite() && self.jitter_factor > 0.0`, compute `jitter_range = computed_ms * self.jitter_factor`; when `jitter_range.is_finite() && jitter_range > 0.0`, compute `lo = -jitter_range / 2.0` and `hi = jitter_range / 2.0`; when `lo.is_finite() && hi.is_finite() && lo < hi`, evaluate `Uniform::new(lo, hi).ok().map_or(0.0, |dist| rand::rng().sample(dist))`; in every other branch yield `0.0`.
   - Compute `let final_f64 = computed_ms + jitter;`: return `Duration::ZERO` if `final_f64.is_nan() || final_f64 <= 0.0`, return `self.max_delay` if `!final_f64.is_finite() || final_f64 >= max_ms_f64`, otherwise return `duration_from_millis_u128((final_f64 as u128).min(max_ms)).min(self.max_delay)`.
3. Verify zero `.unwrap()`, zero `// allow-unwrap`, and zero `debug_assert!` remain in `crates/components/camel-component-api/src/network_retry.rs`.
4. Add the 7 unit tests specified below to `crates/components/camel-component-api/src/network_retry_tests.rs`, verifying pre-fix red phase before applying Steps 1–2 and green phase after.

**Tests:**
- `name`: `delay_for_high_attempt_does_not_wrap_negative`
  - `setup`: `policy_exact = NetworkRetryPolicy { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::from_secs(30), jitter_factor: 0.0, ..NetworkRetryPolicy::default() }` and `policy_jitter = NetworkRetryPolicy { jitter_factor: 0.2, ..policy_exact.clone() }`.
  - `action`: call `delay_for((i32::MAX as u32) + 1)` and `delay_for(u32::MAX)` on both policies.
  - `assert`: both calls on `policy_exact` equal `Duration::from_secs(30)`; both calls on `policy_jitter` lie within `Duration::from_secs(27)..=Duration::from_secs(30)`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_high_attempt_does_not_wrap_negative`
  - `expected`: FAIL before fix (`attempt = 2^31` wraps to `i32::MIN` returning `0ms`; `attempt = u32::MAX` wraps to `-1` returning `45ms..=55ms`); PASS after fix.
- `name`: `delay_for_zero_initial_or_zero_max_returns_zero`
  - `setup`: `policy_zero_init = NetworkRetryPolicy { initial_delay: Duration::ZERO, multiplier: 2.0, max_delay: Duration::from_secs(30), jitter_factor: 0.2, ..NetworkRetryPolicy::default() }` and `policy_zero_max = NetworkRetryPolicy { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::ZERO, jitter_factor: 0.2, ..NetworkRetryPolicy::default() }`.
  - `action`: call `policy_zero_init.delay_for(a)` for `a` in `[0, 2000, u32::MAX]` and `policy_zero_max.delay_for(a)` for `a` in `[0, 1, u32::MAX]`.
  - `assert`: every call equals `Duration::ZERO`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_zero_initial_or_zero_max_returns_zero`
  - `expected`: FAIL before fix (`policy_zero_init.delay_for(2000)` produces `0.0 * +inf = NaN`, and `NaN.min(30_000.0)` returns `27s..=30s`); PASS after fix.
- `name`: `delay_for_non_finite_and_negative_multiplier_bounds`
  - `setup`: `NetworkRetryPolicy` with `initial_delay = Duration::from_millis(100)`, `max_delay = Duration::from_secs(30)`, `jitter_factor = 0.0`, across multipliers `f64::NAN`, `-2.0`, `f64::NEG_INFINITY`, `f64::INFINITY`, `-0.0`, `0.0`, and `0.5`.
  - `action`: call `delay_for(a)` for `a` in `[0, 1, 2, u32::MAX]` on `NaN`/`-2.0`/`-inf`; `[0, 1, u32::MAX]` on `+inf`; `[0, 1]` on `-0.0` and `0.0`; `[0, 1, 2]` on `0.5`.
  - `assert`: `NaN`, `-2.0`, and `-inf` always return `Duration::from_millis(100)`; `+inf` returns `100ms` at `0` and `30s` at `1` and `u32::MAX`; `-0.0` and `0.0` return `100ms` at `0` and `Duration::ZERO` at `1`; `0.5` returns `100ms`, `50ms`, and `25ms` at `0`, `1`, and `2`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_non_finite_and_negative_multiplier_bounds`
  - `expected`: FAIL before fix (`NaN` at `attempt = 1` returns `30s`, and `-2.0` oscillates between `0ms` and `400ms`); PASS after fix.
- `name`: `delay_for_overflowing_jitter_range_falls_back_to_zero_jitter_without_panic`
  - `setup`: `NetworkRetryPolicy { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::MAX, jitter_factor: jf, ..NetworkRetryPolicy::default() }` for `jf` in `[f64::MAX, f64::INFINITY]`.
  - `action`: call `policy.delay_for(0)` and `policy.delay_for(u32::MAX)` for each `jf`.
  - `assert`: no panic; `delay_for(0) == Duration::from_millis(100)` and `delay_for(u32::MAX) == Duration::MAX`, both within `Duration::ZERO..=Duration::MAX`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_overflowing_jitter_range_falls_back_to_zero_jitter_without_panic`
  - `expected`: FAIL before fix (panics at `Uniform::new(lo, hi).unwrap()` with `NonFinite`); PASS after fix.
- `name`: `delay_for_subnormal_jitter_collapse_falls_back_to_zero_jitter_without_panic`
  - `setup`: `NetworkRetryPolicy { initial_delay: Duration::from_millis(1), multiplier: 1.0, max_delay: Duration::from_secs(10), jitter_factor: f64::from_bits(1), ..NetworkRetryPolicy::default() }`.
  - `action`: call `policy.delay_for(0)`.
  - `assert`: no panic; equals `Duration::from_millis(1)`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_subnormal_jitter_collapse_falls_back_to_zero_jitter_without_panic`
  - `expected`: FAIL before fix (panics on `debug_assert!(lo < hi)` in debug/test builds and `Uniform::new(-0.0, 0.0).unwrap()` in release); PASS after fix.
- `name`: `delay_for_nan_and_negative_jitter_factor_falls_back_to_zero_jitter`
  - `setup`: `NetworkRetryPolicy { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::from_secs(30), jitter_factor: jf, ..NetworkRetryPolicy::default() }` for `jf` in `[f64::NAN, -0.5, f64::NEG_INFINITY]`.
  - `action`: call `policy.delay_for(1)` for each `jf`.
  - `assert`: no panic; every call equals `Duration::from_millis(200)`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_nan_and_negative_jitter_factor_falls_back_to_zero_jitter`
  - `expected`: PASS before and after fix (regression guard ensuring `NaN` and negative `jitter_factor` stay panic-free and fall back to zero jitter).
- `name`: `delay_for_duration_max_cap_with_valid_and_zero_jitter_remains_bounded`
  - `setup`: `policy_jitter = NetworkRetryPolicy { initial_delay: Duration::from_millis(100), multiplier: 2.0, max_delay: Duration::MAX, jitter_factor: 0.2, ..NetworkRetryPolicy::default() }` and `policy_exact = NetworkRetryPolicy { jitter_factor: 0.0, ..policy_jitter.clone() }`.
  - `action`: call `policy_jitter.delay_for(u32::MAX)` 16 times, and call `policy_exact.delay_for(60)` and `policy_exact.delay_for(u32::MAX)`.
  - `assert`: all 16 `policy_jitter` calls succeed without panic and satisfy `Duration::from_millis(u64::MAX) <= d && d <= Duration::MAX`; `policy_exact.delay_for(60) == Duration::new(115_292_150_460_684_697, 600_000_000)` and `policy_exact.delay_for(u32::MAX) == Duration::MAX`.
  - `command`: `cargo test -p camel-component-api --lib network_retry::tests::delay_for_duration_max_cap_with_valid_and_zero_jitter_remains_bounded`
  - `expected`: FAIL before fix (`u32::MAX` wraps negative to ~`50ms`, and `delay_for(60)` saturates at `Duration::from_millis(u64::MAX)`); PASS after fix.

**Acceptance:**
- `cargo test -p camel-component-api` passes (all existing tests plus all 7 new tests).
- `crates/components/camel-component-api/src/network_retry.rs` contains zero `.unwrap()`, zero `allow-unwrap`, and zero `debug_assert!`.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-api --all-features --all-targets -- -D warnings` exits 0.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-api --no-deps` exits 0.
- `cargo xtask lint-unwrap` exits 0.

- [x] 1.2
