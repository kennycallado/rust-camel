# Proposal: api-clock-seam

## Why

Production code reads platform clocks directly (`Instant::now`, `SystemTime::now`,
`tokio::time::{sleep,timeout,interval}`) at ~12 route-path sites (delayer, throttler,
circuit breaker, dynamic router, error-handler sleep, multicast timeout, Simple `date:`).
On `wasm32-unknown-unknown` those calls are runtime failures, not compile failures: the
standard `Instant::now`/`SystemTime::now` panic at runtime, and Tokio timers panic without
a configured time driver — so route code that compiles fine for the target cannot run
there. A single audited seam (`camel_api::clock`, bd rc-41p3f.1, epic C1 rc-41p3f) gives
portable paths one place to read time and makes time-dependent EIPs testable without
wall-clock sleeps. The Cloudflare Workers spike (branch `spike/cf-workers-p3`, commits
`c336087aa`, `7107038ff`, `05ad40439`, `06b7c0532`) observed the failure modes in a real
JS host — a `wasmtimer`-based sleep whose 300 ms timeout never fired while a subrequest
was pending (a runtime failure caused by the frozen monotonic clock), fixed by sleeping on
plain `setTimeout`. Those are spike observations, not verification of this port; this
change verifies the port natively and marks JS-host behaviour UNVERIFIED.

## What Changes

- **In scope:** new `crates/camel-api/src/clock.rs` (free functions `now`, `wall_now`,
  `sleep`, `timeout`; one cfg-selected backend); `pub mod clock` + root re-exports in
  `lib.rs`; target-gated manifest deps for the JS backend only (`web-time`, `gloo-timers`,
  `wasm-bindgen-futures` in the existing `cfg(all(target_arch = "wasm32",
  target_os = "unknown"))` block); `Cargo.lock` edges; rustdoc contract; a camel-api bullet
  in `docs/src/api-reference.md`; `crates/camel-api/CONTEXT.md` entry; one ADD-only
  requirement in the `host-capability-contracts` spec.
- **Explicitly excluded:** rewiring the ~12 production call sites (follow-up mission,
  adopters land after the port); a `Clock` trait; mocking frameworks; wall-clock guarantees;
  any Worker/workerd code; the optional xtask lint; changes to any crate other than
  `camel-api` (+ workspace manifests/lock).

## Acceptance criteria

- Native behaviour unchanged: the module re-exports std/Tokio on native and WASI, so
  existing callers are untouched and all existing tests stay green.
- Unit tests (native runs): zero-duration sleep returns immediately (Tokio passthrough
  contract); sub-millisecond remainders round up; extreme durations split into `i32::MAX`
  ms chunks without loss, including the rounded-up-sum boundary `i32::MAX ms + 400 µs ->
  [i32::MAX ms, 1 ms]`; timeout precedence via the probe-P2 decisive poll (first poll with
  the input pending, input made ready, clock advanced past the deadline, decisive poll
  returns `Ok` — a deadline-first regression would return `Err`), with a plain
  zero-deadline await kept as a separate passthrough test, not an order proof;
  cancellation on drop via probe P3 (undropped positive control delivers its value;
  `Box::pin`-held negative control dropped before the deadline yields no expiry signal);
  a native round trip of each free function.
- Behaviours that need a real JS host are marked UNVERIFIED in rustdoc and design
  (REPORT-PHASE-3 §6/§13): actual `setTimeout` firing, drop-to-`clearTimeout` cancellation,
  JS-host zero-duration/timeout parity, `performance.now` monotonicity.
- `camel_api::clock` documents the frozen-clock caveat (monotonic clock may not advance
  during CPU-only execution on every host) and resolution limits.
- Gates (exit codes recorded): `cargo test -p camel-api`, `cargo clippy -p camel-api
  --all-targets -- -D warnings`, `cargo fmt --check --all`, `RUSTDOCFLAGS="-D warnings"
  cargo doc -p camel-api --no-deps`, `cargo xtask lint-unwrap`, `cargo xtask
  lint-test-sleep`, `cargo xtask lint-context-citations`, `openspec validate
  api-clock-seam --type change`; `lint-duplicate-deps` if it exists (it does not in
  `scripts/xtask/src` — recorded as N/A).
- Wasm proof: the **dependency-graph check is runnable locally** — `cargo tree --locked
  --offline --target` resolves the graph without the target installed (verified exit 0 on
  the pre-port worktree for both wasm targets). Required post-port: `cargo tree --locked
  --offline -p camel-api --target wasm32-wasip2` shows none of the three JS crates,
  `--target wasm32-unknown-unknown` shows all three (graph-level evidence of correct cfg
  gating), and the native host graph shows none. The **compile check**
  (`cargo check -p camel-api --target wasm32-unknown-unknown`) stays **deferred — no
  configured lane**: no wasm target is installed here and no CI job builds that target
  (ADR-0054's CI job builds `wasm32-wasip2` guest fixtures only, which do not resolve
  camel-api's graph). JS runtime verification also stays deferred/UNVERIFIED. The
  kernel-check lane (A4, rc-kbu4x.4) is the future home of the compile check; a
  `cargo tree --target wasm32-wasip2` CI leg is the natural home for the graph check.

## Risk budget

- Acceptable: JS-backend runtime behaviour stays unverified locally (no wasm target, no JS
  host); the spike evidence (`evidence/phase2/exec-primitives.md`, REPORT-PHASE-3) is the
  probe log of record.
- Acceptable: new external deps (`web-time` 1, `gloo-timers` 0.3, `wasm-bindgen-futures`
  0.4) compile only behind the JS-target cfg, so native builds never see them.
- Out of bounds: any behaviour change to existing native code; introducing a `Clock` trait;
  merging the spike branch.
