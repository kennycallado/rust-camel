//! Shared backoff configuration for transient retry loops.
//!
//! Used by networked components (kafka, redis, ws, jms, xj, xslt) to
//! throttle reconnect/polling attempts with capped exponential backoff.
//!
//! **This is NOT route supervision.** Component backoff throttles transient
//! polling/reconnect loops. [`SupervisionConfig`](super::supervision::SupervisionConfig)
//! governs route restart policy. They share math but are separate concepts.

use std::time::Duration;

/// Configuration for capped exponential backoff.
///
/// Defaults: 100ms initial, 2x multiplier, 30s cap.
///
/// # Bounds contract
///
/// - `multiplier` values that are `NaN` or negative (`< 0.0`, including `-inf`)
///   normalize to `1.0`, yielding constant `initial_delay.min(max_delay)` throttling.
/// - Finite `multiplier` values in `[0.0, 1.0)` decay toward zero.
/// - `+inf` saturates to `max_delay` for `attempt >= 1` when `initial_delay.as_millis() > 0`.
/// - `attempt` saturates at `i32::MAX` without wrapping negative, and every computed
///   delay is clamped to `[Duration::ZERO, max_delay]`.
#[derive(Debug, Clone, PartialEq)]
pub struct BackoffConfig {
    pub initial_delay: Duration,
    pub multiplier: f64,
    pub max_delay: Duration,
}

impl Default for BackoffConfig {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: Duration::from_secs(30),
        }
    }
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

impl BackoffConfig {
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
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
        if !raw_ms.is_finite() || raw_ms >= max_ms as f64 {
            return self.max_delay;
        }
        duration_from_millis_u128((raw_ms as u128).min(max_ms)).min(self.max_delay)
    }
}

/// Stateful backoff tracker. Call [`next_delay()`](Self::next_delay) after each
/// failed attempt and [`reset()`](Self::reset) after success.
#[derive(Debug, Clone)]
pub struct BackoffState {
    config: BackoffConfig,
    current_delay: Duration,
}

impl BackoffState {
    pub fn new(config: BackoffConfig) -> Self {
        let current_delay = config.initial_delay.min(config.max_delay);
        Self {
            config,
            current_delay,
        }
    }

    pub fn next_delay(&mut self) -> Duration {
        let delay = self.current_delay.min(self.config.max_delay);
        let base_ms = delay.as_millis();
        let max_ms = self.config.max_delay.as_millis();
        self.current_delay = if self.config.max_delay.is_zero() {
            Duration::ZERO
        } else if max_ms == 0 {
            if !delay.is_zero() && sanitize_multiplier(self.config.multiplier) >= 1.0 {
                self.config.max_delay
            } else {
                Duration::ZERO
            }
        } else if base_ms == 0 {
            Duration::ZERO
        } else {
            let raw_ms = base_ms as f64 * sanitize_multiplier(self.config.multiplier);
            if raw_ms <= 0.0 {
                Duration::ZERO
            } else if !raw_ms.is_finite() || raw_ms >= max_ms as f64 {
                self.config.max_delay
            } else {
                duration_from_millis_u128((raw_ms as u128).min(max_ms)).min(self.config.max_delay)
            }
        };
        delay
    }

    pub fn reset(&mut self) {
        self.current_delay = self.config.initial_delay.min(self.config.max_delay);
    }

    pub fn current_delay(&self) -> Duration {
        self.current_delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_default_config_values() {
        let cfg = BackoffConfig::default();
        assert_eq!(cfg.initial_delay, Duration::from_millis(100));
        assert_eq!(cfg.multiplier, 2.0);
        assert_eq!(cfg.max_delay, Duration::from_secs(30));
    }

    #[test]
    fn backoff_state_exponential_growth() {
        let mut state = BackoffState::new(BackoffConfig::default());
        assert_eq!(state.next_delay(), Duration::from_millis(100));
        assert_eq!(state.next_delay(), Duration::from_millis(200));
        assert_eq!(state.next_delay(), Duration::from_millis(400));
        assert_eq!(state.next_delay(), Duration::from_millis(800));
    }

    #[test]
    fn backoff_state_caps_at_max() {
        let cfg = BackoffConfig {
            max_delay: Duration::from_millis(500),
            ..Default::default()
        };
        let mut state = BackoffState::new(cfg);
        assert_eq!(state.next_delay(), Duration::from_millis(100));
        assert_eq!(state.next_delay(), Duration::from_millis(200));
        assert_eq!(state.next_delay(), Duration::from_millis(400));
        assert_eq!(state.next_delay(), Duration::from_millis(500));
        assert_eq!(state.next_delay(), Duration::from_millis(500));
    }

    #[test]
    fn backoff_state_reset() {
        let mut state = BackoffState::new(BackoffConfig::default());
        state.next_delay();
        state.next_delay();
        assert_eq!(state.current_delay(), Duration::from_millis(400));
        state.reset();
        assert_eq!(state.current_delay(), Duration::from_millis(100));
        assert_eq!(state.next_delay(), Duration::from_millis(100));
    }

    #[test]
    fn backoff_delay_for_attempt_stateless() {
        let cfg = BackoffConfig::default();
        assert_eq!(cfg.delay_for_attempt(0), Duration::from_millis(100));
        assert_eq!(cfg.delay_for_attempt(1), Duration::from_millis(200));
        assert_eq!(cfg.delay_for_attempt(2), Duration::from_millis(400));
    }

    #[test]
    fn backoff_delay_for_attempt_caps() {
        let cfg = BackoffConfig {
            max_delay: Duration::from_secs(30),
            ..Default::default()
        };
        let d = cfg.delay_for_attempt(100);
        assert_eq!(d, Duration::from_secs(30));
    }

    #[test]
    fn backoff_custom_multiplier() {
        let cfg = BackoffConfig {
            multiplier: 1.5,
            initial_delay: Duration::from_millis(200),
            max_delay: Duration::from_secs(60),
        };
        let mut state = BackoffState::new(cfg);
        assert_eq!(state.next_delay(), Duration::from_millis(200));
        assert_eq!(state.next_delay(), Duration::from_millis(300));
        assert_eq!(state.next_delay(), Duration::from_millis(450));
    }

    #[test]
    fn backoff_delay_for_attempt_high_attempt_does_not_wrap_negative() {
        let cfg = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: Duration::from_secs(30),
        };
        assert_eq!(
            cfg.delay_for_attempt((i32::MAX as u32) + 1),
            Duration::from_secs(30)
        );
        assert_eq!(cfg.delay_for_attempt(u32::MAX), Duration::from_secs(30));
    }

    #[test]
    fn backoff_delay_for_attempt_small_multiplier_reaches_max_delay() {
        let cfg = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 1.01,
            max_delay: Duration::from_secs(30),
        };
        assert_eq!(cfg.delay_for_attempt(u32::MAX), Duration::from_secs(30));
    }

    #[test]
    fn backoff_delay_for_attempt_zero_initial_or_zero_max_returns_zero() {
        let cfg_zero_init = BackoffConfig {
            initial_delay: Duration::ZERO,
            multiplier: 2.0,
            max_delay: Duration::from_secs(30),
        };
        let cfg_zero_max = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: Duration::ZERO,
        };
        for a in [0, 2000, u32::MAX] {
            assert_eq!(cfg_zero_init.delay_for_attempt(a), Duration::ZERO);
        }
        for a in [0, 1, u32::MAX] {
            assert_eq!(cfg_zero_max.delay_for_attempt(a), Duration::ZERO);
        }
    }

    #[test]
    fn backoff_delay_for_attempt_non_finite_and_negative_multiplier_bounds() {
        for mult in [f64::NAN, -2.0, f64::NEG_INFINITY] {
            let cfg = BackoffConfig {
                initial_delay: Duration::from_millis(100),
                multiplier: mult,
                max_delay: Duration::from_secs(30),
            };
            for a in [0, 1, 2, u32::MAX] {
                assert_eq!(cfg.delay_for_attempt(a), Duration::from_millis(100));
            }
        }

        let cfg_pos_inf = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: f64::INFINITY,
            max_delay: Duration::from_secs(30),
        };
        assert_eq!(cfg_pos_inf.delay_for_attempt(0), Duration::from_millis(100));
        assert_eq!(cfg_pos_inf.delay_for_attempt(1), Duration::from_secs(30));
        assert_eq!(
            cfg_pos_inf.delay_for_attempt(u32::MAX),
            Duration::from_secs(30)
        );

        for mult in [-0.0, 0.0] {
            let cfg = BackoffConfig {
                initial_delay: Duration::from_millis(100),
                multiplier: mult,
                max_delay: Duration::from_secs(30),
            };
            assert_eq!(cfg.delay_for_attempt(0), Duration::from_millis(100));
            assert_eq!(cfg.delay_for_attempt(1), Duration::ZERO);
        }

        let cfg_half = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 0.5,
            max_delay: Duration::from_secs(30),
        };
        assert_eq!(cfg_half.delay_for_attempt(0), Duration::from_millis(100));
        assert_eq!(cfg_half.delay_for_attempt(1), Duration::from_millis(50));
        assert_eq!(cfg_half.delay_for_attempt(2), Duration::from_millis(25));
    }

    #[test]
    fn backoff_delay_for_attempt_large_max_delay_no_u64_truncation() {
        let cfg_max = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: Duration::MAX,
        };
        let over_u64_ms = Duration::from_secs(u64::MAX / 1_000 + 1);
        let cfg_over_u64_ms = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: over_u64_ms,
        };
        assert_eq!(
            cfg_max.delay_for_attempt(60),
            Duration::new(115_292_150_460_684_697, 600_000_000)
        );
        assert_eq!(cfg_max.delay_for_attempt(u32::MAX), Duration::MAX);
        assert_eq!(cfg_over_u64_ms.delay_for_attempt(100), over_u64_ms);
        assert_eq!(cfg_over_u64_ms.delay_for_attempt(u32::MAX), over_u64_ms);
    }

    #[test]
    fn backoff_state_caps_initial_delay_on_new_next_and_reset() {
        let mut state = BackoffState::new(BackoffConfig {
            initial_delay: Duration::from_secs(60),
            multiplier: 2.0,
            max_delay: Duration::from_secs(30),
        });
        assert_eq!(state.current_delay(), Duration::from_secs(30));
        assert_eq!(state.next_delay(), Duration::from_secs(30));
        assert_eq!(state.next_delay(), Duration::from_secs(30));
        state.reset();
        assert_eq!(state.current_delay(), Duration::from_secs(30));
        assert_eq!(state.next_delay(), Duration::from_secs(30));
    }

    #[test]
    fn backoff_state_non_finite_multipliers_and_duration_max_bounds() {
        let mut state_nan = BackoffState::new(BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: f64::NAN,
            max_delay: Duration::from_secs(30),
        });
        let nan_delays = [
            state_nan.next_delay(),
            state_nan.next_delay(),
            state_nan.next_delay(),
        ];
        assert_eq!(nan_delays, [Duration::from_millis(100); 3]);

        let mut state_neg = BackoffState::new(BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: -2.0,
            max_delay: Duration::from_secs(30),
        });
        let neg_delays = [
            state_neg.next_delay(),
            state_neg.next_delay(),
            state_neg.next_delay(),
        ];
        assert_eq!(neg_delays, [Duration::from_millis(100); 3]);

        let mut state_inf = BackoffState::new(BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: f64::INFINITY,
            max_delay: Duration::from_secs(30),
        });
        let inf_delays = [
            state_inf.next_delay(),
            state_inf.next_delay(),
            state_inf.next_delay(),
        ];
        assert_eq!(
            inf_delays,
            [
                Duration::from_millis(100),
                Duration::from_secs(30),
                Duration::from_secs(30),
            ]
        );

        let mut state_zero_inf = BackoffState::new(BackoffConfig {
            initial_delay: Duration::ZERO,
            multiplier: f64::INFINITY,
            max_delay: Duration::from_secs(30),
        });
        let zero_inf_delays = [
            state_zero_inf.next_delay(),
            state_zero_inf.next_delay(),
            state_zero_inf.next_delay(),
        ];
        assert_eq!(zero_inf_delays, [Duration::ZERO; 3]);

        let mut state_max = BackoffState::new(BackoffConfig {
            initial_delay: Duration::from_millis(1u64 << 63),
            multiplier: 2.0,
            max_delay: Duration::MAX,
        });
        let max_delays = [
            state_max.next_delay(),
            state_max.next_delay(),
            state_max.next_delay(),
        ];
        assert_eq!(
            max_delays,
            [
                Duration::from_millis(1u64 << 63),
                Duration::new(18_446_744_073_709_551, 616_000_000),
                Duration::new(36_893_488_147_419_103, 232_000_000),
            ]
        );
        for d in max_delays {
            assert!((Duration::ZERO..=Duration::MAX).contains(&d));
        }

        let mut state_zero_max = BackoffState::new(BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: Duration::ZERO,
        });
        let zero_max_delays = [
            state_zero_max.next_delay(),
            state_zero_max.next_delay(),
            state_zero_max.next_delay(),
        ];
        assert_eq!(zero_max_delays, [Duration::ZERO; 3]);
    }

    #[test]
    fn backoff_sub_millisecond_max_delay_stays_consistent() {
        let sub_ms = Duration::from_micros(500);
        let cfg = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 2.0,
            max_delay: sub_ms,
        };
        assert_eq!(cfg.delay_for_attempt(0), sub_ms);
        assert_eq!(cfg.delay_for_attempt(1), sub_ms);
        assert_eq!(cfg.delay_for_attempt(u32::MAX), sub_ms);

        let mut state = BackoffState::new(cfg);
        assert_eq!(state.next_delay(), sub_ms);
        assert_eq!(state.next_delay(), sub_ms);
        state.reset();
        assert_eq!(state.current_delay(), sub_ms);
        assert_eq!(state.next_delay(), sub_ms);

        let cfg_inf = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: f64::INFINITY,
            max_delay: sub_ms,
        };
        assert_eq!(cfg_inf.delay_for_attempt(1), sub_ms);
        let mut state_inf = BackoffState::new(cfg_inf);
        assert_eq!(state_inf.next_delay(), sub_ms);
        assert_eq!(state_inf.next_delay(), sub_ms);

        let cfg_zero_mult = BackoffConfig {
            initial_delay: Duration::from_millis(100),
            multiplier: 0.0,
            max_delay: sub_ms,
        };
        assert_eq!(cfg_zero_mult.delay_for_attempt(0), sub_ms);
        assert_eq!(cfg_zero_mult.delay_for_attempt(1), Duration::ZERO);

        for mult in [0.0, 0.5] {
            let mut state_decay = BackoffState::new(BackoffConfig {
                initial_delay: Duration::from_millis(100),
                multiplier: mult,
                max_delay: sub_ms,
            });
            assert_eq!(state_decay.next_delay(), sub_ms);
            assert_eq!(state_decay.next_delay(), Duration::ZERO);
        }
    }
}
