# backoff-retry-bounds Specification

## Purpose
TBD - created by archiving change backoff-retry-bounds. Update Purpose after archive.
## Requirements
### Requirement: BackoffConfig::delay_for_attempt bounds and non-negative exponent clamping

`BackoffConfig::delay_for_attempt(attempt: u32)` SHALL clamp `attempt` as an unsigned integer to `i32::MAX` before casting to `i32` so no `attempt` value wraps negative. It SHALL return `Duration::ZERO` when `max_delay` is zero or `initial_delay.as_millis() == 0`, normalize `NaN` and negative `multiplier` values (including `-inf`) to `1.0`, saturate `+inf` multipliers to `max_delay` for `attempt >= 1` when `initial_delay.as_millis() > 0`, and convert intermediate millisecond values without `u64` truncation so every result lies in `[Duration::ZERO, max_delay]` without panicking.

#### Scenario: High attempt values saturate at max_delay without wrapping negative

- **GIVEN** a `BackoffConfig` with `initial_delay = 100ms`, `multiplier = 2.0`, and `max_delay = 30s`
- **WHEN** `delay_for_attempt` is called with `attempt = (i32::MAX as u32) + 1` and with `attempt = u32::MAX`
- **THEN** both calls return `Duration::from_secs(30)` (exact `max_delay`) and never return a smaller wrapped delay

#### Scenario: Small multiplier greater than one reaches max_delay at high attempt

- **GIVEN** a `BackoffConfig` with `initial_delay = 100ms`, `multiplier = 1.01`, and `max_delay = 30s`
- **WHEN** `delay_for_attempt` is called with `attempt = u32::MAX`
- **THEN** the call returns `Duration::from_secs(30)` rather than freezing at exponent 63

#### Scenario: Zero initial_delay with overflowing exponent returns zero

- **GIVEN** a `BackoffConfig` with `initial_delay = Duration::ZERO`, `multiplier = 2.0`, and `max_delay = 30s`
- **WHEN** `delay_for_attempt` is called with `attempt = 2000` and with `attempt = u32::MAX`
- **THEN** both calls return `Duration::ZERO`

#### Scenario: Non-finite and negative multipliers return bounded delays without panic

- **GIVEN** a `BackoffConfig` with `initial_delay = 100ms` and `max_delay = 30s`
- **WHEN** `delay_for_attempt` is called with `multiplier` set to `f64::NAN`, `-2.0`, or `f64::NEG_INFINITY` for `attempt = 0`, `1`, `2`, and `u32::MAX`
- **THEN** every call returns `Duration::from_millis(100)` (`initial_delay.min(max_delay)`) without oscillating or panicking
- **AND** when `multiplier` is `f64::INFINITY`, `attempt = 0` returns `Duration::from_millis(100)` and `attempt = 1` and `u32::MAX` return `Duration::from_secs(30)`

#### Scenario: Large max_delay exceeding u64::MAX milliseconds does not truncate

- **GIVEN** a `BackoffConfig` with `initial_delay = 100ms`, `multiplier = 2.0`, and `max_delay = Duration::MAX` (or `Duration::from_secs(u64::MAX / 1000 + 1)`)
- **WHEN** `delay_for_attempt` is called with `attempt = u32::MAX`
- **THEN** the call returns `max_delay` without `u128`-to-`u64` truncation and without panicking

### Requirement: BackoffState bounds and cap invariants

`BackoffState::new` and `BackoffState::reset` SHALL clamp `current_delay` to `initial_delay.min(max_delay)`. `BackoffState::next_delay` SHALL apply the same zero short-circuit, `NaN`/negative/`+inf` multiplier handling, and `u128`-safe `Duration` conversion capped at `max_delay` so every returned delay lies in `[Duration::ZERO, max_delay]` without panicking.

#### Scenario: initial_delay greater than max_delay is capped on construction and reset

- **GIVEN** a `BackoffConfig` with `initial_delay = 60s`, `multiplier = 2.0`, and `max_delay = 30s`
- **WHEN** `BackoffState::new` is constructed, `next_delay()` is called, and `reset()` is called
- **THEN** `current_delay()` and every value returned by `next_delay()` equal `Duration::from_secs(30)`

#### Scenario: Non-finite multipliers and Duration::MAX remain bounded in BackoffState

- **GIVEN** a `BackoffState` configured with `multiplier` set to `f64::NAN`, `-2.0`, or `f64::INFINITY`, or with `max_delay = Duration::MAX`
- **WHEN** `next_delay()` is called repeatedly
- **THEN** no call panics or truncates, `NaN` and negative multipliers hold at `initial_delay.min(max_delay)`, `+inf` advances to `max_delay` after the first delay (or stays `Duration::ZERO` when `initial_delay` is zero), and every result lies in `[Duration::ZERO, max_delay]`

### Requirement: NetworkRetryPolicy::delay_for non-negative exponent clamping and multiplier bounds

`NetworkRetryPolicy::delay_for(attempt: u32)` SHALL clamp `attempt` as an unsigned integer to `i32::MAX` before casting to `i32` so no `attempt` value wraps negative. It SHALL return `Duration::ZERO` when `max_delay` is zero or `initial_delay.as_millis() == 0`, normalize `NaN` and negative `multiplier` values (including `-inf`) to `1.0`, saturate `+inf` multipliers to `max_delay` for `attempt >= 1` when `initial_delay.as_millis() > 0`, and preserve jitter around `max_delay` once saturated while capping every output to `[Duration::ZERO, max_delay]`.

#### Scenario: High attempt values saturate at max_delay without wrapping negative

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = 100ms`, `multiplier = 2.0`, and `max_delay = 30s`
- **WHEN** `delay_for` is called with `attempt = (i32::MAX as u32) + 1` and `attempt = u32::MAX` with `jitter_factor = 0.0`
- **THEN** both calls return `Duration::from_secs(30)`
- **AND** when `jitter_factor = 0.2`, both calls return a `Duration` in `[27s, 30s]` rather than collapsing toward zero

#### Scenario: Zero initial_delay with overflowing exponent returns zero rather than max_delay

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = Duration::ZERO`, `multiplier = 2.0`, `max_delay = 30s`, and `jitter_factor = 0.2`
- **WHEN** `delay_for` is called with `attempt = 2000` and with `attempt = u32::MAX`
- **THEN** both calls return `Duration::ZERO` rather than `max_delay`

#### Scenario: Non-finite and negative multipliers return bounded delays

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = 100ms`, `max_delay = 30s`, and `jitter_factor = 0.0`
- **WHEN** `delay_for` is called with `multiplier` set to `f64::NAN`, `-2.0`, or `f64::NEG_INFINITY` for `attempt = 0`, `1`, `2`, and `u32::MAX`
- **THEN** every call returns `Duration::from_millis(100)` without panicking
- **AND** when `multiplier` is `f64::INFINITY`, `attempt = 0` returns `Duration::from_millis(100)` and `attempt = 1` and `u32::MAX` return `Duration::from_secs(30)`

### Requirement: NetworkRetryPolicy::delay_for panic-free jitter sampling and Duration::MAX bounds

`NetworkRetryPolicy::delay_for` SHALL NOT call `.unwrap()`, carry `// allow-unwrap`, or panic via `debug_assert!` when constructing a jitter distribution. It SHALL sample from `Uniform::new(lo, hi)` only when `computed_ms`, `jitter_factor`, `jitter_range = computed_ms * jitter_factor`, `lo = -jitter_range / 2.0`, and `hi = jitter_range / 2.0` are all finite, `computed_ms > 0.0`, `jitter_factor > 0.0`, `jitter_range > 0.0`, `lo < hi`, and `Uniform::new(lo, hi)` returns `Ok`. Otherwise it SHALL fall back to `0.0` jitter. The post-jitter duration SHALL be converted via `u128`-safe `Duration` construction and clamped to `[Duration::ZERO, max_delay]`.

#### Scenario: Overflowing jitter_range falls back to zero jitter without panic

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = 100ms`, `max_delay = Duration::MAX`, and `jitter_factor` set to `f64::MAX` or `f64::INFINITY`
- **WHEN** `delay_for` is called with `attempt = 0` and `attempt = u32::MAX`
- **THEN** no call panics and every returned `Duration` lies in `[Duration::ZERO, Duration::MAX]`

#### Scenario: Subnormal jitter collapse where lo equals hi falls back to zero jitter without panic

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = 1ms`, `multiplier = 1.0`, `max_delay = 10s`, and `jitter_factor = f64::from_bits(1)`
- **WHEN** `delay_for` is called with `attempt = 0`
- **THEN** no `debug_assert!` or `Uniform::new` panic occurs and the call returns `Duration::from_millis(1)`

#### Scenario: NaN and negative jitter_factor fall back to zero jitter without panic

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = 100ms`, `multiplier = 2.0`, `max_delay = 30s`, and `jitter_factor` set to `f64::NAN`, `-0.5`, or `f64::NEG_INFINITY`
- **WHEN** `delay_for` is called with `attempt = 1`
- **THEN** no call panics and every call returns `Duration::from_millis(200)`

#### Scenario: Duration::MAX cap with valid jitter remains within bounds without truncation

- **GIVEN** a `NetworkRetryPolicy` with `initial_delay = 100ms`, `multiplier = 2.0`, `max_delay = Duration::MAX`, and `jitter_factor = 0.2`
- **WHEN** `delay_for` is called with `attempt = u32::MAX`
- **THEN** no call panics and the returned `Duration` lies in `[Duration::ZERO, Duration::MAX]`
- **AND** with `jitter_factor = 0.0`, the call returns `Duration::MAX`

