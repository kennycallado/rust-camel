# Tasks: cache-eip-scrape-evidence

## camel-test (integration test binary)

### Task 1.1: Add the live-scrape cache-EIP metrics test

**Files:**
- `crates/camel-test/tests/metrics_wiring_test.rs` (modified)

**Steps:**
1. In the camel_api use list (`metrics_wiring_test.rs:45`), add `Value` so the
   cache-key header can be set: `use camel_api::{..., Exchange, Lifecycle,
   Message, MetricsCollector, RuntimeCommand, Value};` (keep the existing
   alphabetical order of the list).
2. Extend the module doc header (the numbered list of modes, currently 1-4
   ending at `metrics_wiring_test.rs:24`) with one 5th bullet: **cache-EIP
   dynamic families** — prom-only mode, a YAML route with a `cache:` step on
   the default `memory` repository, hit and miss driven by header value, and
   the scrape asserting the collector's single-prefix exposition families
   `camel_cache_hits` / `camel_cache_misses` (rc-kah44 evidence).
3. Add a local helper right above the new test, inside a short
   `// --- cache-EIP scrape evidence (rc-kah44) ---` section comment:
   `async fn drive_cache_exchange(ctx: &CamelContext, key: &str) ->
   Result<Exchange, CamelError>` — a SINGLE-SHOT variant of the file's
   `drive_exchange_to` idiom (fresh direct producer from the registry's
   `direct` component, `endpoint.create_producer(test_rt(), &producer_ctx)`,
   `oneshot(Exchange::new_in_out(Message::new("cache-scrape-probe")))` with
   `ex.input.set_header("cacheKey", Value::String(key.into()))`) that returns
   the first `oneshot` result WITHOUT any retry loop (zero-window semantics:
   one attempt per call). Do NOT modify `drive_exchange_to` itself.
4. Below the helper add `fn scrape_sample_value<'a>(body: &'a str, family:
   &str, repo: &str) -> Option<&'a str>` returning the sample VALUE substring
   of the first body line that starts with the exact prefix
   `format!("{family}{{repository=\"{repo}\"}}")` — i.e. `line.starts_with`
   on that prefix (never a substring `contains` of the whole body, which
   could match a doubled-prefix name like `camel_camel_cache_hits{...}`), the
   sample value being the text after the last space of that line. Return
   `None` when no line matches; the test does the unwrapping with a message.
5. Add the test at the end of the file (after
   `otel_metrics_omit_step_duration_for_processor_route`), with the exact
   name and shape given in the Tests block below. Body order: stage prometheus
   listener → `context_from_toml` with the prometheus TOML block → register
   the YAML route via `camel_dsl::parse_yaml` + `ctx.add_route_definition`
   → `ctx.start()` → `wait_for_started(&ctx, &["cache-scrape"])` → three
   SINGLE-SHOT drives, each wrapped in
   `tokio::time::timeout(Duration::from_secs(5), …)` with a failure message
   (the file's established drive idiom, `run_one_working_exchange`
   :201-206) and each result asserted `Ok` (warm-up `k` = MISS + write-back;
   `k` again = HIT; `absent` = MISS; deterministic counts: hits exactly 1,
   misses exactly 2 on the happy path — no retry loop exists, so equality is
   deterministic) → `poll_cache_scrape_body(port)` (local helper, step 6) →
   assertions →
   `ctx.stop().await.expect("context stops")`.
   Assertions, in this order:
   a. hits: `scrape_sample_value(&body, "camel_cache_hits", "memory")` is
      `Some(v)` and `v.parse::<f64>()` succeeds with value EXACTLY 1.0;
   b. misses: `scrape_sample_value(&body, "camel_cache_misses", "memory")`
      is `Some(v)` and `v.parse::<f64>()` succeeds with value EXACTLY 2.0
      (warm-up miss + absent-key miss; a double-emission defect — the class
      this evidence exists to exclude — fails this assert);
   c. `assert!(!body.contains("camel.cache."), ...)`: the dotted instrument
      form must not leak into the exposition (normalization evidence at the
      scrape boundary).
   The test must NOT call `record_counter` or `normalize_prom_name` anywhere
   — the emission path is route run → CacheSegment → collector → HTTP scrape.
6. Add the second local helper in the same section (below the test is fine,
   or between the helpers and the test):
   `async fn poll_cache_scrape_body(port: u16) -> String` — `poll_metrics_body`'s
   exact loop shape (reqwest `GET http://127.0.0.1:{port}/metrics`, 10s
   deadline via `tokio::time::Instant`, 100ms interval, assert with a panic
   message naming the missing families) but waiting until BOTH cache-family
   sample LINES are present: `body.lines().any(|l|
   l.starts_with("camel_cache_hits{repository=\"memory\"}"))` AND the
   `camel_cache_misses{repository="memory"}` counterpart. Do NOT reuse
   `poll_metrics_body` and do NOT modify it — its `camel_exchanges_total{`
   sentinel is never rendered for a route whose sole step is
   Segment-compiled (implementation-time probe: route_compiler.rs:231-291
   wraps only `CompiledStep::Process` in the tracer; the canon cache route's
   scrape carries the cache families and `camel_route_state` but no
   exchange family — recorded in design.md Probe 3).
7. Run from the worktree: `cargo test -p camel-test --test
   metrics_wiring_test prometheus_scrape_exposes_cache_eip_hit_miss_families`
   with `CARGO_TARGET_DIR=/home/shared/tmp/cache-eip-scrape-evidence/target
   TMPDIR=/home/shared/tmp` (the mission order mandates this target dir; the
   worktree-local `target/` stays for other runs). If `$IN_NIX_SHELL` is
   unset in the worker's shell, wrap every cargo command in
   `nix develop -c ...` (AGENTS.md rule). Fix compile or assertion failures
   until green. Then run `cargo fmt --check --all` and
   `cargo clippy -p camel-test --all-features --all-targets -- -D warnings`
   (gate parity with the AGENTS.md clippy row); fix any issue.

**Tests:** (executable spec — name, arrange, act, assert)
- `prometheus_scrape_exposes_cache_eip_hit_miss_families`:
  - **setup**: `support::stage_prometheus_listener("127.0.0.1")` yields
    `port`; `context_from_toml` on TOML
    `[observability.prometheus]\nenabled = true\nhost = "127.0.0.1"\nport =
    {port}`; YAML route `id: "cache-scrape"`, `from: "direct:cache-entry"`,
    steps: `cache: { key: "${header.cacheKey}", on_miss: [ set_body: "fresh" ] }`
    (default `memory` repository — registered by the context builder, no
    `cache_repo` TOML needed); context started; `wait_for_started(&ctx,
    &["cache-scrape"])`.
  - **act**: three sequential single-shot drives through `direct:cache-entry`
    via `drive_cache_exchange`, each wrapped in
    `tokio::time::timeout(Duration::from_secs(5), …)`: key `"k"` (warm-up:
    MISS, on_miss sets `"fresh"`, entry written back), key `"k"` (HIT: body
    reconstructed from cache), key `"absent"` (MISS); then
    `poll_cache_scrape_body(port)` — the local poll waits for BOTH
    cache-family sample lines (the Segment-compiled route renders no
    `camel_exchanges_total`, so the file's `poll_metrics_body` sentinel is
    unusable here; families are emitted synchronously pre-reply, so their
    appearance is simultaneously route-ran evidence and the assertion
    target).
  - **assert**: a body LINE starts with the exact series
    `camel_cache_hits{repository="memory"}` and its trailing value parses to
    f64 EXACTLY 1.0; same for `camel_cache_misses{repository="memory"}` with
    value EXACTLY 2.0; `body` does NOT contain the substring `camel.cache.`.
    Every drive result is `Ok`.
  - **command**: `cargo test -p camel-test --test metrics_wiring_test
    prometheus_scrape_exposes_cache_eip_hit_miss_families`
  - **expected**: the test compiles and passes once written — it evidences
    EXISTING behavior (no production change); a failure indicates a real
    wiring or assertion bug to fix before reporting done.

**Acceptance:**
- `cargo test -p camel-test --test metrics_wiring_test` exits 0 with all
  tests passing (14 pre-existing + the new one).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-test
  --all-features --all-targets -- -D warnings` exits 0.
- Scoped no-direct-emission check (mechanical): from the worktree run
  `sed -n '/cache-EIP scrape evidence (rc-kah44)/,$p'
  crates/camel-test/tests/metrics_wiring_test.rs | grep -c
  "record_counter\|normalize_prom_name"` — output must be 0 (scoped to the
  new section only; the file-wide grep is NOT usable because
  `RecordingCollector` legitimately implements `record_counter`).
- `git diff --name-only` shows ONLY
  `crates/camel-test/tests/metrics_wiring_test.rs` (plus
  `openspec/changes/cache-eip-scrape-evidence/**`).

- [x] 1.1

### Task 1.2: Record the run counts and lane-compile evidence

**Files:**
- none (verification and evidence recording only)

**Steps:**
1. Run the full file suite from the worktree (nix shell active, env as in
   Task 1.1 step 7): `cargo test -p camel-test --test metrics_wiring_test`
   and record the exact `test result:` line (count must be 15 passed, 0
   failed — the 14 pre-existing tests plus the new one).
2. Confirm the target compiles under the crate's lane command:
   `cargo test -p camel-test --features integration-tests --no-run` — exit
   0 required (this is the AGENTS.md camel-test local lane row's compile
   surface; the new test must build under the integration feature set even
   though it does not require it to run).
3. Run `cargo test -p camel-test` (default features, full crate test surface)
   as far as feasible without infra; if any suite requires Docker/bridges,
   record which and leave them to CI (do not set GATES_REQUIRE_INFRA).
4. Record all three outcomes (exact counts / exit codes) in the task report
   for the park file.

**Tests:** (executable spec)
- command-level only: the three commands above with their expected exit
  codes / counts (15 passed · exit 0 · infra-needing suites enumerated).

**Acceptance:**
- `cargo test -p camel-test --test metrics_wiring_test`: exit 0, 15 passed,
  0 failed.
- `cargo test -p camel-test --features integration-tests --no-run`: exit 0.
- `cargo test -p camel-test`: exit 0 OR an explicit enumeration of the
  infra-dependent suites deferred to CI (no silent skip).
- No production crate touched (`git diff --name-only` unchanged from Task
  1.1's acceptance list).

- [x] 1.2
