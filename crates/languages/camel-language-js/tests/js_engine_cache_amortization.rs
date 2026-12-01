//! Amortization timing test for the js-engine-cache worker.
//!
//! The CI assertion is machine-independent: the **median per-eval time across
//! 6 steady-state batches** (after a 100-eval untimed warm-up) must stay under
//! [`STEADY_TO_MISS_CEILING`] of the **warm cache-miss baseline** — the median
//! per-eval cost of 6 first-time evals on fresh source text, executed on the
//! same already-warm engine and **interleaved with the steady batches** (one
//! miss eval immediately before each batch). There is no absolute-ms assertion
//! (CI-stable principle).
//!
//! # Methodology (2026-12-01 amendment)
//!
//! All phases run on one `BoaEngine`:
//!
//! 1. **eval 1** — the first job into a freshly constructed engine, wall
//!    clock (cold worker: thread spawn + realm build + baseline capture +
//!    wrapper compile). Timed and reported, but **not gated**: see "Why the
//!    enforced floor moved off eval 1" below.
//! 2. **Warm-up window** — the next 100 evals, untimed.
//! 3. **Steady window, interleaved** — 6 rounds; each round times one
//!    cache-miss eval on source text the engine has never seen (fresh header
//!    name, same transform shape as [`SRC`]), then one batch of 150 timed
//!    cache-hit evals on the original source.
//!
//! The gate is [`assert_steady_below_warm_miss`]: the median of the 6 steady
//! batches must stay strictly below the ceiling times the median of the 6
//! miss evals. Both sides of the ratio measure real evals of the same
//! transform shape on the same engine, and interleaving puts every miss
//! inside the steady window so it samples the same machine-load state as its
//! neighbouring batches — runner contention inflates both sides together, so
//! the ratio drifts only a few percent across load conditions (measured
//! 0.862–0.894 unloaded vs 0.911–0.928 loaded), including mid-test load
//! ramps (the recorded CI incident was a
//! load ramp: eval 1 measured calm, the whole window measured ~1.47x slow).
//!
//! The assertion fails when **every** steady batch is slowed toward miss cost
//! — a cache that stopped amortizing — while tolerating a single outlier
//! batch (the median discards it) and any load shape that hits misses and
//! hits equally.
//!
//! ## Why the enforced floor moved off eval 1
//!
//! The previous judgement — median steady-state under 25% of eval 1 (the 4x
//! amortization floor) — was unstable against exactly the shape this mission
//! targets: a *whole-window* slowdown. Two measured facts break it:
//!
//! - **eval 1 is dominated by cold-start work** (thread spawn + realm build),
//!   which does not inflate in proportion to steady evals under load. In the
//!   2026-11-12 loaded runs 12/13/16/17/20 eval1 inflated ~1.45x while the
//!   window inflated ~1.8x (ratios 4.3–4.7x, 8–17% above the floor); in CI
//!   run 43033768484 eval1 stayed normal while the window inflated ~1.47x —
//!   ratio 3.9x, a false-positive failure caused by runner contention, not by
//!   any cache regression (rc-86u4n).
//! - **A warm cache-miss is not comparable to eval 1.** The ticket behind
//!   this amendment (rc-0a3cn) proposed the warm cache-miss baseline assuming
//!   it approximates the cold cost. Measured, it does not: on this box a warm
//!   cache-miss costs only ~1.2x a steady hit (quiet runs in the evidence
//!   table below: steady median 340.9–350.0 µs vs warm-miss median
//!   383.4–400.6 µs, a 1.12–1.16x wrapper-compile premium), while eval 1
//!   costs ~5.6x a steady hit. A 4x
//!   floor against the warm-miss baseline is unsatisfiable on any host.
//!
//! The eval1-based amortization ratio is therefore **reported, not gated**.
//! The enforced contract — steady hits strictly cheaper than a fresh compile
//! of the same transform, with margin, under identical load — keeps the
//! regression-catching power (it trips on a fault that inflates per-hit cost
//! by ~5–9%, more sensitive than the old floor's 1.25–1.43x under quiet
//! conditions; under load the old floor tripped at +7.5–17.5% but
//! false-positived first) while
//! being load-immune by calibration (drift ≤ ~5% across the recorded
//! conditions, ceiling above the loaded envelope).
//!
//! ## What this judgement still cannot see
//!
//! - A fault that slows **both** the steady hits and the fresh-source miss
//!   evals equally (e.g. a regression in the shared integrity-check or
//!   conversion path, outside the wrapper cache). Both sides of the ratio
//!   inflate together and the gate stays green — by design that shape is
//!   indistinguishable from machine load from inside the process, and
//!   absolute-time gating to catch it is forbidden by the CI-stability
//!   principle. It belongs to CI's harsh-runner monitoring, not here.
//! - Absolute throughput regressions (a uniformly slower CPU, a
//!   debug-profile misconfiguration). Ratios only, per the CI-stable
//!   principle.
//!
//! # Historical calibration
//!
//! Measured on the dev box (2026-09-12, `cargo test -p camel-language-js
//! --test js_engine_cache_amortization`, stable across repeated runs):
//!
//! | Profile | eval 1 (cold worker) | steady-state per eval | ratio |
//! |---|---|---|---|
//! | dev | ~2.1 ms | ~350 µs | 5.5–6.2x |
//! | release | ~1.3 ms | ~93–100 µs | 13.3–14.5x |
//!
//! The original ≥ 20x / ≤ 25 µs estimate predated the per-eval integrity
//! verification work (~65 µs mandated by the protected-invariants and
//! integrity-set requirements) and was recalibrated by spec amendment
//! 2026-09-12 rather than by weakening the test.
//!
//! ## Median amendment evidence (2026-11-12)
//!
//! The single mean over one long window was replaced by the median of 6
//! batches because CI run 43033768484 measured 514.6 µs/eval against ~350 µs
//! on the dev box — ratio 3.9x versus the 4x floor — while the cache itself
//! was healthy. 20 consecutive `--exact --nocapture` runs per condition
//! (unloaded; loaded: one spinner per CPU) of `amortization_ratio_at_least_4x`
//! in the feature worktree (`target/flakytests-evidence/*.log`, not
//! committed). The two conditions are separate sequences, with spinner setup
//! and settle between them. `b1`–`b6` are the six timed batch values in
//! µs/eval.
//!
//! **Unloaded (no synthetic load)**
//!
//! | Run | eval1 µs | b1 | b2 | b3 | b4 | b5 | b6 | median µs | ratio |
//! |---|---|---|---|---|---|---|---|---|---|
//! | 1 | 2018.2 | 365.9 | 362.0 | 338.5 | 349.0 | 346.6 | 351.0 | 350.0 | 5.8x |
//! | 2 | 2032.1 | 364.8 | 356.7 | 337.6 | 346.6 | 352.5 | 354.0 | 353.3 | 5.8x |
//! | 3 | 1894.1 | 362.6 | 352.0 | 336.2 | 344.4 | 344.4 | 348.5 | 346.4 | 5.5x |
//! | 4 | 1940.3 | 359.6 | 350.1 | 340.3 | 345.7 | 344.1 | 347.8 | 346.7 | 5.6x |
//! | 5 | 1957.6 | 359.6 | 351.3 | 337.2 | 346.6 | 353.3 | 346.9 | 349.1 | 5.6x |
//! | 6 | 2030.4 | 366.0 | 355.7 | 336.9 | 349.3 | 345.9 | 346.9 | 348.1 | 5.8x |
//! | 7 | 1990.2 | 364.4 | 352.7 | 338.7 | 353.4 | 357.1 | 355.2 | 354.3 | 5.6x |
//! | 8 | 1857.6 | 391.5 | 378.9 | 352.1 | 367.3 | 366.9 | 363.4 | 367.1 | 5.1x |
//! | 9 | 2062.4 | 366.4 | 359.1 | 335.5 | 347.7 | 348.6 | 356.9 | 352.8 | 5.8x |
//! | 10 | 1982.4 | 360.3 | 357.7 | 336.2 | 347.2 | 348.5 | 348.1 | 348.3 | 5.7x |
//! | 11 | 2041.2 | 366.4 | 357.7 | 338.5 | 346.8 | 346.0 | 350.7 | 348.7 | 5.9x |
//! | 12 | 2062.2 | 359.2 | 349.9 | 334.9 | 350.0 | 351.0 | 348.1 | 349.9 | 5.9x |
//! | 13 | 2005.3 | 361.7 | 352.7 | 335.6 | 354.2 | 355.4 | 348.3 | 353.5 | 5.7x |
//! | 14 | 1968.5 | 371.8 | 351.2 | 334.4 | 350.4 | 360.4 | 359.3 | 355.3 | 5.5x |
//! | 15 | 1791.5 | 360.8 | 352.4 | 334.6 | 350.0 | 351.6 | 350.5 | 351.0 | 5.1x |
//! | 16 | 2056.3 | 363.0 | 356.3 | 335.6 | 353.1 | 351.4 | 351.4 | 352.2 | 5.8x |
//! | 17 | 1993.5 | 369.0 | 356.9 | 344.8 | 350.6 | 351.2 | 350.9 | 351.0 | 5.7x |
//! | 18 | 2049.7 | 362.6 | 355.6 | 336.1 | 358.0 | 352.9 | 356.5 | 356.1 | 5.8x |
//! | 19 | 2033.2 | 366.0 | 367.4 | 348.5 | 362.7 | 363.4 | 363.0 | 363.2 | 5.6x |
//! | 20 | 2022.1 | 368.8 | 353.6 | 336.5 | 353.3 | 352.7 | 352.1 | 353.0 | 5.7x |
//!
//! Summary: 20/20 passed; ratio min 5.1x / median 5.7x / max 5.9x;
//! per-batch µs/eval range 334.4–391.5; median µs/eval 346.4–367.1; eval1 1791.5–2062.4 µs.
//!
//! **Loaded (one busy-loop spinner per CPU, `nproc=12`)**
//!
//! | Run | eval1 µs | b1 | b2 | b3 | b4 | b5 | b6 | median µs | ratio |
//! |---|---|---|---|---|---|---|---|---|---|
//! | 1 | 5909.9 | 638.6 | 858.5 | 1716.1 | 836.1 | 626.7 | 770.0 | 803.0 | 7.4x |
//! | 2 | 5907.6 | 1361.9 | 625.1 | 628.3 | 806.8 | 624.0 | 623.0 | 626.7 | 9.4x |
//! | 3 | 5910.7 | 637.2 | 1148.2 | 599.2 | 618.5 | 619.6 | 617.7 | 619.0 | 9.5x |
//! | 4 | 7906.5 | 2020.0 | 959.7 | 603.2 | 619.6 | 653.8 | 623.4 | 638.6 | 12.4x |
//! | 5 | 6901.9 | 1426.0 | 623.8 | 601.0 | 622.3 | 623.7 | 620.2 | 623.0 | 11.1x |
//! | 6 | 6501.8 | 1304.0 | 1111.7 | 619.8 | 671.3 | 627.6 | 635.2 | 653.3 | 10.0x |
//! | 7 | 6905.3 | 1248.5 | 629.5 | 845.3 | 1313.3 | 868.9 | 626.0 | 857.1 | 8.1x |
//! | 8 | 6893.4 | 650.6 | 629.0 | 602.9 | 633.9 | 639.2 | 625.9 | 631.5 | 10.9x |
//! | 9 | 6900.8 | 1477.3 | 1488.0 | 1254.7 | 1470.6 | 760.3 | 670.4 | 1362.6 | 5.1x |
//! | 10 | 5436.4 | 639.7 | 623.7 | 601.3 | 617.8 | 632.9 | 623.3 | 623.5 | 8.7x |
//! | 11 | 5835.7 | 719.6 | 707.1 | 1026.4 | 620.3 | 1095.6 | 620.0 | 713.3 | 8.2x |
//! | 12 | 2903.1 | 640.7 | 949.8 | 603.2 | 1040.6 | 621.6 | 618.9 | 631.2 | 4.6x |
//! | 13 | 2914.3 | 637.1 | 623.7 | 602.9 | 651.4 | 673.5 | 618.8 | 630.4 | 4.6x |
//! | 14 | 6903.2 | 1464.0 | 663.6 | 601.1 | 619.2 | 618.3 | 621.7 | 620.4 | 11.1x |
//! | 15 | 5900.7 | 1216.5 | 628.4 | 603.8 | 621.7 | 624.6 | 620.9 | 623.1 | 9.5x |
//! | 16 | 2914.1 | 719.6 | 631.4 | 605.5 | 621.5 | 633.8 | 624.6 | 628.0 | 4.6x |
//! | 17 | 2909.9 | 639.1 | 634.9 | 602.8 | 606.5 | 623.3 | 623.0 | 623.2 | 4.7x |
//! | 18 | 6869.2 | 698.9 | 650.0 | 811.7 | 625.8 | 658.3 | 630.3 | 654.2 | 10.5x |
//! | 19 | 5909.6 | 1923.1 | 627.5 | 602.1 | 619.0 | 645.8 | 651.4 | 636.7 | 9.3x |
//! | 20 | 2902.7 | 639.7 | 942.7 | 702.9 | 832.8 | 617.5 | 621.5 | 671.3 | 4.3x |
//!
//! Summary: 20/20 passed; ratio min 4.3x / median 9.0x / max 12.4x;
//! per-batch µs/eval range 599.2–2020.0; median µs/eval 619.0–1362.6; eval1 2902.7–7906.5 µs.
//!
//! Those runs also show why a ceiling on the **worst** batch is not part of
//! the gate: under load the worst batch spikes far above the window median
//! (run 1: 1716 µs vs 803 µs median; run 4: 2020 µs vs 638 µs median — up to
//! 3.2x), and even unloaded the worst batch sits at ≥ 89% of the miss
//! median (the worst batch is never below the steady median, and the
//! recorded unloaded hit-to-miss ratios reach 0.894). Any worst-batch
//! ceiling tight enough to discriminate a cache fault from healthy noise
//! false-positives on ordinary scheduler stalls. The median is the robust
//! statistic on both sides of the ratio.
//!
//! ## Warm-miss amendment evidence (2026-12-01)
//!
//! Calibration box: this dev box (12 CPUs). Load conditions follow the
//! 2026-11-12 methodology: unloaded (no synthetic load, 1-min loadavg < 1)
//! and loaded (one busy-loop spinner per CPU, `nproc=12`). All runs are
//! `cargo test -p camel-language-js --test js_engine_cache_amortization
//! steady_state_stays_under_warm_cache_miss -- --nocapture` against the
//! interleaved gate; quiet and loaded are separate sequences with spinner
//! setup and settle between them. Unloaded runs: 10 (5 against an earlier
//! 0.90 draft ceiling, 5 final). Loaded runs: 6 (1 draft, 5 final).
//!
//! | Condition | runs | eval1 µs | steady median µs/eval | warm-miss median µs/eval | hit-to-miss |
//! |---|---|---|---|---|---|
//! | unloaded | 10 | 1884–2040 | 340.9–350.0 | 383.4–400.6 | 0.862–0.894 |
//! | loaded (12 spinners) | 6 | 2905–5912 | 615.6–618.9 | 664.2–679.6 | 0.911–0.928 |
//! | fault-injected (+60 µs/eval) | 1 | ~1940 | 453.5 | 383.7 | 1.182 — RED |
//!
//! Findings that set the ceiling:
//!
//! - **Uniform spinner load raises the healthy ratio** (0.862–0.894 unloaded →
//!   0.911–0.928 loaded): hit evals are 150-eval loops and inflate slightly
//!   more than the single miss evals. A ceiling calibrated on quiet numbers
//!   alone is wrong on CI — the first draft ceiling 0.90 failed 5/5 loaded
//!   runs (observed 0.920) and was recalibrated from this table, not
//!   relaxed by inspection.
//! - **The ceiling is 0.97**: ≥ 4.4% above the worst healthy loaded run
//!   (0.928) and 3.1% below the fault level. The fault floor is
//!   machine-independent: a cache hit performs strictly less work than a
//!   fresh compile (no parse/compile; integrity and conversion costs are
//!   common to both sides), so a degenerated cache pins the ratio at ≥ 1.0
//!   by construction. If a future cost rebalance (e.g. a bigger mandated
//!   integrity budget, which sits on both sides of the ratio) pushes the
//!   healthy envelope toward 0.95, recalibrate by this same method —
//!   measured tables, not inspection.
//! - **Fault injection (requirement proof)**: a temporary, local,
//!   uncommitted `std::thread::sleep(60 µs)` per steady eval — slowing every
//!   batch equally — turned the gate red: steady median 453.45 µs/eval vs
//!   warm-miss baseline 383.71 µs/eval, ratio 1.182 ≥ 0.97. On that same
//!   injected run the old eval1-based floor would read ~4.3x — green —
//!   which is exactly the whole-window blind spot this amendment closes.
//!   Reverting the injection returned the gate to green (0.878).
//! - The loaded runs also reproduce the pattern that motivated the ticket:
//!   L2/L3/L5 show eval1 at ~2.9 ms (low) against a fully loaded window —
//!   old-floor ratios 4.7x, 17% above the 4x floor, one contention bump away
//!   from the CI incident. The new gate read 0.911–0.922 on the same runs,
//!   5–6% under its ceiling. Harsh-runner replay beyond the 12-spinner
//!   condition is deferred to CI.

use std::time::Instant;

use camel_language_js::{BoaEngine, JsEngine, JsExchange};
use serde_json::json;

/// A steady-state cache-hit eval must stay strictly under this fraction of
/// the warm cache-miss baseline (median of 6 first-time evals on fresh source
/// text, interleaved with the steady window). 0.97 sits above the measured
/// healthy envelope on the calibration box — 0.862–0.894 unloaded, 0.911–0.928
/// under a 12-spinner load (header tables below) — with ≥ 4.4% margin, and
/// below the fault level: a cache hit does strictly less work than a fresh
/// compile (no parse/compile; integrity and conversion costs are common to
/// both sides), so hits at miss cost pin the ratio at ≥ 1.0 by construction.
const STEADY_TO_MISS_CEILING: f64 = 0.97;

/// Representative transform: increments header `n` (parseInt with `||0` guard)
/// and returns the body. Exercises the `camel` global, header get/set, and body
/// access — the shape of a real route step.
const SRC: &str = "camel.headers.set('n', (parseInt(camel.headers.get('n'))||0)+1); camel.body";

/// Fresh source text the engine has never seen: same transform shape as
/// [`SRC`], distinct header name (the wrapper cache keys on full source
/// bytes), so every call is a guaranteed cache miss. `i` selects the header
/// name; the values themselves carry no meaning.
fn miss_source(i: usize) -> String {
    format!("camel.headers.set('m{i}', (parseInt(camel.headers.get('m{i}'))||0)+1); camel.body")
}

/// Small exchange: one header `n` = `"0"`, body a JSON string.
fn make_exchange() -> JsExchange {
    JsExchange::from_headers_body_properties(
        [("n".to_string(), json!("0"))].into_iter().collect(),
        json!("hello"),
        Default::default(),
    )
}

/// Median of a batch of per-eval times (µs). Sorts a copy; an even count takes
/// the mean of the two middle elements — the steady-state batches and the
/// miss baselines are 6, so `sorted[n / 2 - 1]` and `sorted[n / 2]`.
fn batch_median(batches: &[f64]) -> f64 {
    let mut sorted = batches.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    if n.is_multiple_of(2) {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    } else {
        sorted[n / 2]
    }
}

/// The gate: the median steady-state per-eval time must stay strictly under
/// [`STEADY_TO_MISS_CEILING`] times the median warm cache-miss per-eval time.
///
/// `batches` are the 6 steady-state cache-hit batch values (µs/eval);
/// `misses` are the 6 warm cache-miss values (µs/eval) interleaved with the
/// steady window on the same engine. Returns the measured
/// `median / miss-median` ratio (healthy: 0.86–0.93 measured; faulted: ≥ 1.0).
///
/// Both medians tolerate a single outlier batch. Machine load inflates
/// misses and hits together, so the ratio drifts only a few percent across
/// conditions (0.862–0.894 unloaded, 0.911–0.928 under a 12-spinner load —
/// header tables); the ceiling sits above that loaded envelope, which is
/// what keeps contention from tripping the gate.
fn assert_steady_below_warm_miss(batches: &[f64], misses: &[f64]) -> f64 {
    let miss_median = batch_median(misses);
    let median = batch_median(batches);
    let hit_to_miss = median / miss_median;
    assert!(
        median < STEADY_TO_MISS_CEILING * miss_median,
        "steady-state median {median:.2} µs/eval must stay under {:.0}% of the warm \
         cache-miss baseline {miss_median:.2} µs/eval (median of 6 first-time evals on \
         fresh sources, same engine and load window); measured hit-to-miss ratio \
         {hit_to_miss:.3} ≥ ceiling {STEADY_TO_MISS_CEILING} — the wrapper cache is not \
         amortizing (every steady batch slowed). batches (µs/eval): {batches:?}; \
         misses (µs/eval): {misses:?}",
        STEADY_TO_MISS_CEILING * 100.0,
    );
    hit_to_miss
}

#[test]
fn steady_state_stays_under_warm_cache_miss() {
    // One cold BoaEngine: the first eval pays thread spawn + realm build +
    // baseline capture + wrapper compile.
    let engine = BoaEngine::default();

    // Eval 1 wall-clock (cold worker). Reported for continuity with the
    // header calibration tables; the gate below does not use it — see
    // "Why the enforced floor moved off eval 1".
    let t0 = Instant::now();
    let r1 = engine.eval(SRC, make_exchange()).unwrap();
    let eval1 = t0.elapsed();
    // Sanity: the representative transform actually ran (a silently-broken
    // eval path must not produce a misleading ratio). The completion value is
    // `camel.body` — asserting it proves the JS evaluated (the body getter
    // ran), not just that the exchange passed through untouched.
    assert_eq!(r1.return_value.as_str().unwrap(), "hello");
    assert_eq!(r1.body.as_str().unwrap(), "hello");

    // Explicit untimed warm-up window: 100 evals absorb any residual one-off
    // costs (source-site registration, allocator growth) before timing.
    for _ in 0..100 {
        engine.eval(SRC, make_exchange()).unwrap();
    }

    // Steady window, interleaved: 6 rounds, each timing one warm cache-miss
    // eval on a never-before-seen source (the fair "fresh compile" reference:
    // it compiles the wrapper but skips the cold-start costs, and being
    // adjacent in time to its batch it samples the same machine-load state),
    // then 6 independent timed batches of 150 cache-hit evals on the same
    // source. A fresh JsExchange per eval keeps results comparable (each eval
    // sees `n` = "0", as in real per-message usage); the asserts are on time
    // only.
    const ROUNDS: usize = 6;
    const EVALS_PER_BATCH: u32 = 150;
    let mut batches = Vec::with_capacity(ROUNDS);
    let mut misses = Vec::with_capacity(ROUNDS);
    for i in 0..ROUNDS {
        let src = miss_source(i);
        let t = Instant::now();
        engine.eval(&src, make_exchange()).unwrap();
        misses.push(t.elapsed().as_secs_f64() * 1e6);

        let t = Instant::now();
        for _ in 0..EVALS_PER_BATCH {
            engine.eval(SRC, make_exchange()).unwrap();
        }
        batches.push(t.elapsed().as_secs_f64() * 1e6 / f64::from(EVALS_PER_BATCH));
    }

    let hit_to_miss = assert_steady_below_warm_miss(&batches, &misses);

    let eval1_us = eval1.as_secs_f64() * 1e6;
    let median = batch_median(&batches);
    let miss_median = batch_median(&misses);
    for (i, batch_us) in batches.iter().enumerate() {
        println!("batch {} = {batch_us:.1} µs/eval", i + 1);
    }
    for (i, miss_us) in misses.iter().enumerate() {
        println!("miss {} = {miss_us:.1} µs/eval", i + 1);
    }
    println!(
        "eval1 = {eval1_us:.1} µs (report only), steady median = {median:.1} µs/eval, \
         warm-miss median = {miss_median:.1} µs/eval, hit-to-miss = {hit_to_miss:.3}, \
         eval1 amortization = {:.1}x (report only)",
        eval1_us / median
    );
}

#[test]
fn ceiling_passes_on_healthy_and_loaded_windows() {
    // Healthy quiet dev-box shape (2026-12-01 runs 1–3): steady median
    // ~0.82–0.84x the miss baseline.
    let ratio = assert_steady_below_warm_miss(
        &[345.0, 340.0, 348.0, 342.0, 346.0, 344.0],
        &[410.0, 405.0, 415.0, 408.0, 412.0, 407.0],
    );
    assert!(
        ratio < 0.86,
        "healthy window must sit clearly under the ceiling; got {ratio:.3}"
    );

    // Machine-load shape: contention inflates BOTH sides together (here ~1.8x,
    // the 2026-11-12 loaded-run level). The ratio is unchanged and the gate
    // stays green — this is the property the old eval1-based floor lacked.
    let loaded = assert_steady_below_warm_miss(
        &[621.0, 612.0, 626.0, 616.0, 623.0, 619.0],
        &[738.0, 729.0, 747.0, 734.0, 742.0, 733.0],
    );
    assert!(
        (loaded - ratio).abs() < 0.02,
        "uniform load must leave the hit-to-miss ratio unchanged: {ratio:.3} vs {loaded:.3}"
    );
}

#[test]
fn ceiling_tolerates_a_single_outlier_batch() {
    // One inflated batch among six must not fail — the median discards it
    // (the reason the median was introduced; spike magnitude from the
    // 2026-11-12 loaded run 4: worst batch 3.2x the window median).
    let ratio = assert_steady_below_warm_miss(
        &[345.0, 340.0, 348.0, 342.0, 346.0, 1104.0],
        &[410.0, 405.0, 415.0, 408.0, 412.0, 407.0],
    );
    assert!(
        ratio < STEADY_TO_MISS_CEILING,
        "a single outlier batch must not trip the ceiling; got {ratio:.3}"
    );
}

#[test]
fn median_boundary_is_a_majority_of_batches() {
    // The gate's true detection boundary is a MAJORITY of the 6 batches (the
    // median is the mean of elements 3 and 4): 3 of 6 at miss cost still
    // passes (median = mean(healthy, miss) ≈ 0.92 < ceiling), 4 of 6 trips
    // (median = miss cost → ratio ≥ 1.0). Pinned so the statistic's real
    // contract is executable, not just "every batch" and "one outlier".
    let three_slowed = assert_steady_below_warm_miss(
        &[345.0, 345.0, 345.0, 410.0, 410.0, 410.0],
        &[410.0, 405.0, 415.0, 408.0, 412.0, 407.0],
    );
    assert!(
        three_slowed < STEADY_TO_MISS_CEILING,
        "3 of 6 batches at miss cost must still pass; got {three_slowed:.3}"
    );

    let message = panic_message(|| {
        assert_steady_below_warm_miss(
            &[345.0, 345.0, 410.0, 410.0, 410.0, 410.0],
            &[410.0, 405.0, 415.0, 408.0, 412.0, 407.0],
        );
    });
    assert!(
        message.contains("not amortizing"),
        "4 of 6 batches at miss cost must trip the ceiling; got: {message}"
    );
}

#[test]
fn ceiling_fails_when_every_batch_is_slowed() {
    // Fault shape 1 — a degenerated cache: every steady batch runs at miss
    // cost, so the median pins the ratio at ~1.0 and the gate must reject it,
    // naming the amortization contract.
    let message = panic_message(|| {
        assert_steady_below_warm_miss(
            &[410.0, 412.0, 408.0, 415.0, 409.0, 411.0],
            &[410.0, 405.0, 415.0, 408.0, 412.0, 407.0],
        );
    });
    assert!(
        message.contains("not amortizing"),
        "panic message must name the amortization contract; got: {message}"
    );

    // Fault shape 2 — the whole-window slowdown this mission targets: a fault
    // that inflates every steady batch equally (here +20% per hit eval) while
    // the miss baseline is measured on real evals. The median catches it even
    // though no single batch is an outlier. (Detection threshold: the ceiling
    // over the healthy ratio — roughly +5–9% per-hit inflation, well under
    // the old floor's 25–43%.)
    let message = panic_message(|| {
        assert_steady_below_warm_miss(
            &[414.0, 410.0, 418.0, 411.0, 415.0, 413.0],
            &[410.0, 405.0, 415.0, 408.0, 412.0, 407.0],
        );
    });
    assert!(
        message.contains("not amortizing"),
        "uniform whole-window fault must trip the ceiling; got: {message}"
    );
}

#[test]
fn ceiling_is_strict_at_the_boundary() {
    // Median == ceiling * miss median exactly (0.97 * 1000.0 µs) must fail —
    // the gate is strict `<`, matching the old floor's strictness. 1000 is
    // chosen so the product is exact in f64 (no float fuzz at the boundary).
    let message = panic_message(|| {
        assert_steady_below_warm_miss(
            &[970.0, 970.0, 970.0, 970.0, 970.0, 970.0],
            &[1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0],
        );
    });
    assert!(
        message.contains("not amortizing"),
        "boundary panic message must name the contract; got: {message}"
    );

    // Strictly below the boundary passes.
    assert_steady_below_warm_miss(
        &[968.0, 969.0, 967.0, 970.0, 968.0, 969.0],
        &[1000.0, 1000.0, 1000.0, 1000.0, 1000.0, 1000.0],
    );
}

/// Runs `f`, catching its panic and returning the message. Used by the pure
/// gate-behaviour tests above; a gate that does NOT panic yields `Ok(())` and
/// the `expect_err` below fails the test with a clear name.
fn panic_message(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
    let outcome = std::panic::catch_unwind(f);
    let payload = outcome.expect_err("gate must reject this window; it passed instead");
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .map(str::to_string)
        .expect("panic payload must be a string")
}
