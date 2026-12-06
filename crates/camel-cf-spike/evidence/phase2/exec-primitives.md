# Exec-primitive audit: compile path + per-exchange path on wasm32-unknown-unknown (Workers)

Worktree: `cf-workers-spike` (HEAD `7bc0afe5c`, spike patch `8c6312ba4` applied). READ-ONLY; no cargo run.
Scope crates: camel-api, camel-language-api, camel-language-simple, camel-processor, camel-core (compile path via
`DefaultRouteController::compile_route_definition` → `route_compiler_ext.rs:837/717` + `pipe.oneshot`), camel-dsl,
camel-component-api, camel-endpoint, camel-json-schema.
Paths below are relative to `crates/` unless stated. Raw grep output: `grep2.txt` (same dir; inline `#[cfg(test)] mod` cut).
Legend: **[V]** read in source/registry, **[E]** from the spike's workerd run (`camel-cf-spike/REPORT.md` §4.5), **[S]** std/tokio behaviour known from std/tokio source, not run here.
Reach: **C** = compile path (`compile_route_definition`), **X** = exec path (`oneshot`/`run_steps`), **K** = only consumers/controller/supervisor/CamelContext/hot-reload (not reachable from C or X).

---------------------------------------------------------------------------------------------------

## 0. Key findings (read this first)

1. **Which things panic at COMPILE time (kills the route load / lazy compile), not just at call time** [V]
   - `throttle`: `ThrottleSegment::try_new` → `RateLimiter::new` → `Instant::now()` (`camel-processor/src/throttler.rs:22`, called from `:79-87`, from `step_compilers/routing.rs:214-217`). This is why eager compile-all broke every route in the spike.
   - `resequence`: `ResequencerService::with_config` does `tokio::spawn` ×2 in the constructor (`camel-processor/src/resequencer/mod.rs:209,236`), called at `camel-core/.../route_compiler_ext.rs:676`.
   - Everything else on the four failing EIPs is call-time: delay (`delayer.rs:51`), split/multicast parallel (`split_segment.rs:255`, `multicast_segment.rs:153`).
2. **Panics at first `ready()`/`poll_ready` (before any exchange):** every `aggregate` step. `step_compilers/splitting.rs:571-572` always calls `with_queue_metrics` when a route id exists → `poll_ready` takes the spawn branch (`aggregator.rs:529-553`, `tokio::spawn`).
3. **Panics at first `call` although the feature looks stateless:** `dynamic_router` calls `Instant::now()` unconditionally (`dynamic_router.rs:48`), even when `timeout` is unset. `aggregate` `Bucket::new()` → `Instant::now()` (`aggregator.rs:110,117`). `date:now` in Simple (`date.rs:222`, `evaluator.rs:176`) — the doc comment says "never panics"; on wasm32-unknown-unknown `SystemTime::now()` panics.
4. **Panics only on the failure path (worst place):** error_handler redelivery `tokio::time::sleep(delay)` is called even when `delay == 0` (`error_handler.rs:446`, legacy path `:890`) → any route with an `on_exception` retry panics on its FIRST failure. Circuit breaker `Instant::now()` only on trip (`circuit_breaker.rs:353,380,612,638`) and `elapsed()` only while open (`:72`) → healthy traffic works, the first trip panics.
5. **YAML `scatter_gather` is a fifth parallel EIP**: it lowers to `MulticastStepDef{parallel:true, parallel_limit:None, stop_on_exception:false}` (`camel-dsl/src/yaml.rs:1530-1562`) → panics at `multicast_segment.rs:153`. Any load-time capability profile must reject it, not only `multicast parallel:true`.
6. **`tokio::time` cannot be repaired by features/patch** [V tokio-1.54.1 source]: `Sleep::new_timeout` → `scheduler::Handle::current()` + `handle.driver().time()` (`src/time/sleep.rs:250-252`) — needs a runtime with a time driver; `tokio::time::Instant` wraps `std::time::Instant` (`src/time/instant.rs:34,204`, `clock.rs:16`); tokio's own docs state timers "will panic on Wasm targets that do not support blocking the thread" and that a JS-timer implementation is only a hypothetical future change (`src/lib.rs:440-452`); `park_timeout` on no-atomics wasm calls `std::thread::sleep` (`src/runtime/park.rs:233-238`). Compile-time guard `lib.rs:505-516` only permits features sync,macros,io-util,rt,time. There is no `[patch.crates-io]` in the workspace `Cargo.toml` and no tokio cfg that routes to JS timers.
7. **Task-locals are NOT inherited by `tokio::spawn`.** Today parallel branches (split/multicast/recipient_list/wire_tap) run with NO `CANCEL_TOKEN`, NO `DISPATCH_CANCEL`, NO `BLOCK_SESSION`/`JOIN_SCOPE` (`route_compiler.rs:52-61`, `camel-api/src/transaction/join.rs:33-45`). A cooperative same-task replacement WOULD inherit them (observable change, §3.1-3.4).
8. On wasm32-unknown-unknown with default panic=abort, every `catch_unwind` / `JoinError::is_panic` contract (multicast `:217`, recipient_list `:110`) is dead code: a panic traps the isolate.

---------------------------------------------------------------------------------------------------

## 1. Primitive inventory (NON-TEST code)

Format: `file:line | primitive | feature | reach | contract`

### 1.1 camel-processor (all reached from X unless noted; C noted explicitly)

| file:line | primitive | feature | reach | contract implemented |
|---|---|---|---|---|
| `delayer.rs:51` | `tokio::time::sleep` | `delay` | X | wait `delay_ms` (or clamped header value) BEFORE passing exchange on; no jitter; no-op if 0 |
| `throttler.rs:22` | `Instant::now` | `throttle` | **C** (ctor) | token-bucket birth time |
| `throttler.rs:27` | `Instant::now` | `throttle` | X | refill = elapsed×rate, capped at `max_tokens` |
| `throttler.rs:142` | `tokio::time::sleep` | `throttle` strategy Delay | X | wait `time_until_next_token` |
| `throttler.rs:151` | `tokio::task::yield_now` | `throttle` Delay | X | spin-yield if lost the token race (runtime-free: wakes immediately [S]) |
| `split_segment.rs:9,248,255` | `JoinSet::spawn` | `split parallel:true` | X | one task per fragment |
| `multicast_segment.rs:13,143,153` | `JoinSet::spawn` | `multicast parallel:true`, **`scatter_gather`** | X | one task per branch |
| `multicast_segment.rs:219` | `tokio::time::timeout` | multicast parallel `timeout` | X | per-branch deadline → `Failed("multicast branch N timed out after D")` (sequential mode ignores `timeout`) |
| `recipient_list.rs:5,83,93,127` | `JoinSet::spawn`/`abort_all` | `recipient_list parallel` | X | rolling window of `limit` tasks |
| `wire_tap.rs:11,304,333` | `TaskTracker::spawn` (=`tokio::spawn`) | `wire_tap` | X (sync in `Service::call`, i.e. panic before the future is even returned) | detached fire-and-forget |
| `wire_tap.rs:239` | `tokio::time::timeout` | wire_tap `StepLifecycle::shutdown` | K | drain grace (5 s default) |
| `aggregator.rs:110,117,127` | `Instant::now` | `aggregate` bucket TTL | X (`call`) | `last_updated`, `is_expired(ttl)` |
| `aggregator.rs:553-557` | `tokio::spawn` + `tokio::time::sleep` | `aggregate` TTL/queue-depth sweep | X (`poll_ready`) | background sweep every `max(ttl/2,50 ms)` or queue-depth interval |
| `aggregator.rs:1041-1043` | `tokio::spawn` + `sleep` | `aggregate` completion-timeout | X (rejected at top level by compile, see 3.8) | emits via late channel on timeout |
| `aggregator.rs:453` | `tokio::time::timeout` | aggregator shutdown | K | 5 s join deadline |
| `resequencer/mod.rs:209,236` | `tokio::spawn` ×2 | `resequence` | **C** (ctor) | actor + post-driver tasks |
| `resequencer/mod.rs:325,426,460`, `batch.rs:298-302`, `stream.rs:204-206` | `Instant::now`, `sleep`, `spawn`, `timeout` | `resequence` | C/X | batch timeout / stream gap timeout tasks |
| `circuit_breaker.rs:72,353,380,612,638` | `Instant::now` / `.elapsed()` | route-level `circuit_breaker` | X (only on trip / while open) | `open_duration` expiry → half-open probe |
| `error_handler.rs:446` | `tokio::time::sleep(delay)` (even if zero) | `on_exception` retry/redelivery (outcome path) | X (failure path) | backoff before each redelivery |
| `error_handler.rs:890` | same | legacy `ErrorHandlerLayer` | X (failure path) | same |
| `dynamic_router.rs:48,63` | `Instant::now` / `elapsed` | `dynamic_router` | X (unconditional at call start) | `timeout` across whole routing loop; `max_iterations` |
| `cache_eip.rs:894` | `SystemTime::now` | `cache` peek-stale | X | `stale = expires_at <= now` |
| `load_balancer.rs:41,94` | `rand::random*` | `load_balance` random/weighted | X | needs getrandom `wasm_js` (spike patched in camel-api; processor relies on feature unification) |
| `tar_splitter.rs:298,364-513`, `zip_splitter.rs:130-293` | `spawn_blocking` + `mpsc::blocking_send` | `split` of tar/zip archives (streaming split sources) | X | CPU decode on blocking pool, bounded channel backpressure |
| `stream_codec`, `mime_splitter.rs`, `archive_splitter.rs`, `choice`, `filter`, `loop_eip`, `sort`, `routing_slip`, `claim_check`, `idempotent_consumer`, `content_enricher`, `do_try_segment`, `marshal`, `set_*`, `log`… | none | — | — | pure (grep: no clock/spawn/thread/fs) |
| `endpoint_pipeline.rs:59,68`, `sampling.rs:55`, `throttler.rs:117,138,145` | `std::sync::Mutex::lock().unwrap()` | misc | X | never held across `.await` (all returned futures are `+ Send`; a std/parking_lot guard is `!Send`, so the compiler already forbids it) |

### 1.2 camel-core

| file:line | primitive | feature | reach | note |
|---|---|---|---|---|
| `lifecycle/adapters/route_compiler.rs:52-61` | `tokio::task_local!` `CANCEL_TOKEN`, `DISPATCH_CANCEL` | ADR-0043 cancel-between-steps | X | works without a runtime [E]; `try_with(..).unwrap_or(false)` (`:610`); scoped ONLY by consumer dispatch (`DISPATCH_CANCEL` is `pub(crate)`), so a Worker adapter calling `oneshot` has neither |
| `route_compiler_ext.rs:676` | → `ResequencerService::with_config` | resequence | **C** | see above |
| `route_compiler_ext.rs:523,749`, `route_helpers.rs:185` | (rejection) | top-level `aggregate` with timeout/force_completion_on_stop | C | already returns `RouteError("…aggregate split … not supported via the compile-only path")` — a load-time reject exists for this sub-case |
| `step/function_step.rs:54,56` | `std::time::Instant::now`, `tokio::time::timeout(timeout_ms)` | `function` step | X | span duration + per-invoke deadline |
| `transacted_segment.rs:228,269,275,288,304,359,442` | `tokio::time::Instant::now`, `sleep_until`, `select!` | `transacted` block | X (needs sql component) | absolute block deadline, biased select deadline > cancel > body |
| `lifecycle/adapters/exchange_uow.rs:133` | `tokio::time::timeout(1 s)` | UoW on_complete/on_failure hook | X (only if hook present) | hook errors/timeouts swallowed |
| `shared/observability/adapters/tracer.rs:269,298` (+`:417`) | `std::time::Instant::now` | traced pipeline / metrics step latency | X **only if** `tracer_gating.pipeline_enabled` (default `off()`, `route_controller.rs:183,217,251`) | every `to` step panics when tracing/metrics wrapping is on |
| `cache/memory.rs:100,123` + moka `Clock` | `SystemTime::now`; moka-0.12.16 `common/time/clock.rs:49,75` `StdInstant::now()/elapsed()` | `cache` EIP memory backend | X | moka clock reads std `Instant` on every get/insert → panics; `expires_at` math only when TTL set |
| `idempotent/memory_repository.rs`, `claim_check/memory_repository.rs` | none (only `std::sync::Mutex` write_guard) | `idempotent`, `claim_check` memory repos | X | clock-free, per-isolate state |
| `cache/disk_offload.rs`, `cache/redb.rs`, `idempotent/redb_repository.rs`, `lifecycle/adapters/redb_journal.rs` | `tokio::fs`, `std::fs`, `spawn_blocking`, `thread::sleep`, `SystemTime`, `Utc::now` | disk/redb persistence | K / opt-in | unusable; `disk_offload` already gated out by spike patch |
| `context_builder.rs:63-74,277`, `context.rs:94,129,569` | `tokio::spawn`, `tokio::time::interval(60s)`, `Instant::now` | CamelContext uptime task | K (not `DefaultRouteController::with_languages`) | |
| `health_registry.rs:134,167,227,337,390`, `:179,283` | `Instant::now`, `tokio::time::timeout`, `Utc::now` | health checks | K | `Utc::now` OK via chrono `wasmbind` (default feature; js-sys in lock) |
| `lifecycle/adapters/route_controller.rs:1167,1462`, `consumer_management.rs`, `controller_actor.rs`, `route_helpers.rs:270,291`, `hot_reload/**`, `cohort_activation_regression.rs`, `inline_dispatcher.rs:201` | `tokio::spawn`, `sleep`, `timeout`, `yield_now`, `SystemTime`, `blocking_send`, `notify` | consumers, supervision, restart backoff, drain, hot reload, direct inline dispatch | K | not reachable from `compile_route_definition` / `oneshot` (`ready_with_backoff` is consumer-loop only) |

### 1.3 camel-api, camel-language-*, camel-dsl, camel-json-schema, camel-component-api, camel-endpoint

| file:line | primitive | feature | reach | note |
|---|---|---|---|---|
| `camel-api/src/error_handler.rs:70` | `rand::random::<f64>` | retry jitter `delay_for` | X | needs getrandom `wasm_js` + `--cfg getrandom_backend="wasm_js"`; no clock |
| `camel-api/src/exchange.rs:196,211` | `Uuid::new_v4` | every `Exchange::new` | C/X | getrandom `wasm_js` (spike target-gated dep) |
| `camel-api/src/health.rs:25,90` | `chrono::Utc::now` | health snapshots | K | works (`wasmbind` → `js_sys::Date`) |
| `camel-api/src/cache.rs:12,27` | `SystemTime` (type only) | `CacheEntry.expires_at` | — | no call |
| `camel-api/src/platform.rs:115,190` | `tokio::time::timeout`, `tokio::spawn` | `NoopLeadershipService::start` / `LeadershipHandle::step_down` | K (only if someone calls `LeadershipService::start`) | |
| `camel-api/src/script_source.rs:57` | `std::fs::read_to_string` | file-backed `script` step | C | returns `Err(Unsupported)` on wasm [S] → typed `RouteError`, no panic |
| `camel-api/src/transaction/join.rs:33-45` | `tokio::task_local!` `BLOCK_SESSION`, `JOIN_SCOPE` | transacted-block joins | X | deliberately task-local "so sibling branches of a split do not observe the same session" |
| `camel-language-simple/src/date.rs:222`, `evaluator.rs:176` | `SystemTime::now` | `${date:now[:fmt]}` | X (only when that function is used) | **panics** on wasm |
| `camel-language-api` | none (only config fields `execution_timeout_ms` in `language_limits.rs`) | — | — | enforced by consumer crates (rhai/js/minijinja use `spawn_blocking`+`tokio::time::timeout`, per REPORT §4.4; out of this audit's scope) |
| `camel-dsl/src/util.rs:15,29`, `discovery.rs:155,173`, `yaml.rs:2539,2549` | `std::fs`, `std::env::current_dir`, `canonicalize` | file discovery, `script: {file}` | C (only for file refs) | `Err(Unsupported)`, no panic; embedded-store path avoids them |
| `camel-dsl/src/script_watch.rs:61-125` | `std::sync::Mutex` | watch staging | K | |
| `camel-dsl/src/yaml.rs:1530-1562` | lowering `scatter_gather` → parallel multicast | `scatter_gather` | C→X | see §0.5 |
| `camel-json-schema/src/lib.rs:392`, `retriever.rs:109-174` | `std::fs::{canonicalize,File,metadata}` | `json_schema_validate` file/`$ref` | C | `Err(Unsupported)` → `SchemaError::Open`; inline schema works |
| `camel-component-api/src/network_retry.rs:41,314,317` | `tokio::time::sleep` (+ `rand`) | producer `NetworkRetryPolicy::retry_async` | called by component crates (http/redis/…), **not** by processor/core | needs a clock seam the moment a Worker HTTP producer exists |
| `camel-component-api/src/template_reload.rs:225` | `tokio::time::timeout` | template hot reload | K | already uses `futures::future::join_all` (precedent) |
| `camel-component-api/src/consumer.rs:5,684` | `tokio::task::JoinHandle` (type) | consumer API | K | |
| `camel-component-api/src/tls_source.rs:41-82` | `std::fs::read` | TLS server cert | K | already `cfg(not(wasm32))` by spike |
| `camel-component-api/src/test_support/**` | `tokio::net`, `spawn`, `fs`, `Instant` | test-only (`feature="test-support"`) | — | exclude from wasm builds |
| `camel-endpoint` | none | — | — | pure URI parsing |
| `std::thread`, `thread::sleep`, `std::process`, `Handle::current`, `tokio::runtime`, `block_in_place`, `tokio::net` | — | — | — | **zero hits** in the nine crates' non-test code (outside K rows above: `redb_journal.rs:140 thread::sleep`, `reload_watcher.rs:196 blocking_send`) |

### 1.4 tokio facilities that DO work with no runtime (relevant for the seam) [V/S]
`tokio::sync::{Mutex,Semaphore,Notify,mpsc,oneshot,watch,Barrier}`, `tokio::select!`, `tokio::pin!`, `task_local!`+`scope`/`try_with` [E], `tokio_util::sync::CancellationToken`, `tokio::task::yield_now` (outside a runtime it wakes immediately: `src/task/yield_now.rs:55`), `TaskTracker::{new,close,wait}` (only `spawn` needs a runtime). `JoinSet`/`JoinHandle` need a runtime to create.

---------------------------------------------------------------------------------------------------

## 2. Per-EIP observable contract

### 2.1 `delay` — `camel-processor/src/delayer.rs`
- Timing: sleeps **before** returning the exchange (i.e., before the next step), once per exchange, wall-clock `tokio::time::sleep`. No jitter, no random. `delay_ms == 0` → no sleep (`:50`).
- Dynamic: `config.dynamic_header` read only if the header value is a JSON **Number** ≥ 0; clamped to `max_delay_ms` (default 1 h) BEFORE cast (`:21-32`); string/negative/NaN → falls back to `delay_ms`.
- Never fails, never touches the exchange. Cancellation: none inside the sleep (CANCEL_TOKEN is only read between steps, `route_compiler.rs:609-613`); dropping the future (parent drop) cancels the sleep.
- Native tests (`delayer.rs` tests): fixed ≥90 ms of 100; header 50 ms in [40,200); zero <50 ms; header zero; clamp.
- Needs: monotonic clock + sleep. Nothing else.

### 2.2 `throttle` — `camel-processor/src/throttler.rs`, config `camel-api/src/throttler.rs`
- Algorithm: **token bucket**, NOT sliding window. Capacity = `max_requests`, starts FULL (burst of `max_requests` at t0), refills continuously at `max_requests/period` (`:18-33`). `try_acquire` takes 1 token.
- State is shared by all clones of the compiled segment (`Arc<Mutex<RateLimiter>>`, `:44-47,103-110`) → per-compiled-route, **per-isolate**; N isolates ⇒ N× effective rate.
- Strategies: `Delay` (default): loop { sleep(time_until_next_token); try_acquire; else `yield_now` } (`:140-157`) — concurrent waiters all sleep the same duration then race (thundering herd, no FIFO). `Reject` → `Failed(ProcessorError("Throttled: rate limit exceeded"))`. `Drop` → sets `CAMEL_STOP` property and returns `Stopped(ex)` (so downstream steps are skipped, success control flow).
- Body outcome (`Stopped`/`Failed`) propagates unchanged. `period == 0` or `max_requests == 0` rejected in `try_new` (typed `CamelError::Config`/`ConfigValidationError`).
- Native tests: allows-under-limit; delay queues ≥50 ms; reject; drop → Stopped; delay propagates `Stopped` body; zero-period/zero-max rejected.
- Needs: monotonic clock at **construction** and per call, plus sleep. `Reject` and `Drop` need only the clock (no sleep).

### 2.3 `split` (eager) — `split_segment.rs`
- Sequential (`:197-223`): fragments in order; `Stopped` returns immediately (exchange state preserved, aggregation skipped); `Failed`: `stop_on_exception=true` → return at once; `false` → remember last error, continue, return `Failed(last)` at end (aggregation skipped when any failure). Metadata `CamelSplitIndex/Size/Complete` stamped on each fragment before running (`:171-176`).
- Pre-checks: expression error → `Failed`; empty → `Completed(original)`; `len > max_fragments` (default 100 000, `camel-api/src/splitter.rs:337`) → `Failed` before any processing.
- Parallel (`:231-395`):
  - one `tokio::spawn` per fragment; `parallel_limit` (>0) = `tokio::sync::Semaphore` acquired INSIDE the task (so all N tasks exist, N−limit are parked on the semaphore; permits are FIFO). `limit==0` ⇒ unlimited.
  - **Pre-start gate** (`:260,280`): a branch that has not yet started its body when a lower-or-any branch has `Stopped` is skipped (`(idx, None)`). **No abort of running branches** (spec §5.6): all in-flight branches run to completion; `stop_on_exception` does NOT cancel anything in parallel mode (`camel-api/src/splitter.rs:349-355` documents this) — it only changes which error propagates.
  - Stop: lowest-index-wins via CAS (`:289-310`); result = that branch's exchange, aggregation skipped; fallback to pre-split exchange with a `warn!` if the winning result is missing.
  - Results **re-sorted by fragment index** (`:357`) ⇒ output order is deterministic, independent of completion order. `stop_on_exception=true` → `Failed` from the LOWEST failing index; `false` → `Failed` from the HIGHEST failing index (last-wins), and a single failure fails the whole split (no partial success for split, unlike multicast).
  - A panicked/cancelled task is silently dropped (`if let Ok((idx, Some(o)))`, `:321`) → missing fragment, no error (differs from multicast's panic→Failed mapping).
  - Parent drop: `JoinSet` drop aborts all branch tasks (multicast doc `multicast_segment.rs:31`). Spawned tasks have no CANCEL_TOKEN/DISPATCH_CANCEL/BLOCK_SESSION.
  - Aggregation: `LastWins` (last by index), `CollectAll` (JSON array of bodies; Stream→placeholder), `Custom(fn)` fold, `Original`.
- Native tests: `stop_inside_split_parallel_cancels_pending_and_waits_inflight` (`:550`, uses `Barrier(3)` → requires ALL 3 branches simultaneously in flight, one sleeps 100 ms), `…lowest_stopped_index_wins`, `split_parallel_limit_enforces_concurrency_cap`, `split_parallel_stop_on_exception_{true,false}`, `parallel_split_stamps_fragment_metadata`, `split_rejects_before_spawning_parallel`, cap tests. `multi_thread` flavor is not needed for correctness; the limit test only needs `yield_now` interleaving.

### 2.4 streaming split (`StreamSplit`, `streaming_split_segment.rs`) and archive splitters
- **Sequential only** (no `parallel` field, `:33-50`). One-entry lookahead so `CamelSplitComplete`/`CamelSplitSize` are known for the last fragment (`:88-105`). `Stopped` → return immediately, stream dropped (resource closed), no aggregation. `Failed` → `stop_on_exception` semantic as sequential split; mid-stream expression error hard-fails regardless. No clock/spawn in the segment itself.
- tar/zip sources spawn a blocking decode thread (`zip_splitter.rs:130`, `tar_splitter.rs:298,364`) over an in-memory `Cursor` with a bounded `mpsc` (`blocking_send` backpressure; dropping the stream makes `blocking_send` fail → thread exits). Pure CPU on bytes already in memory; GZIP pre-decode in `spawn_blocking` (`tar_splitter.rs:298`). On wasm: must become an inline iterator decode (lazy `Stream` over the `Cursor`) — contract (`max_entries`, `max_total_decoded_size`, duplicate-name policy, ordering) is preserved; only the bounded-queue backpressure disappears and a long decode blocks the (single) thread.

### 2.5 `multicast` — `multicast_segment.rs`
- Each branch gets its own `branch_clone()` with `CamelMulticastIndex/Complete` (`:89-91,149-152`). Aggregation via `seg.aggregator(Vec<Exchange>)` — Completed branches only, in branch-index order.
- Sequential: `Stopped` returns at once; `Failed` + `stop_on_exception` → return; else continue; all-failed → `Failed(last)`; **partial success aggregates the successful branches and discards failures with a `warn!`** (`:106-117`). `timeout` is ignored in sequential mode.
- Parallel: same spawn/semaphore/pre-start-gate/CAS/no-abort design as split (`:126-349`) plus: per-branch `tokio::time::timeout(dur)` wraps the (catch_unwind-guarded) branch (`:218-235`) → `Failed(ProcessorError("multicast branch N timed out after D"))`; **panics are mapped to `Failed("multicast branch N panicked")`** with `mem::forget(payload)` (`:217-247`, bd rc-f88o); `stop_on_exception=true` → first failure by lowest index; `false` → last failure by index, but only fatal if zero branches Completed. Stop beats Failed and Panicked.
- Native tests (all `multi_thread`): `parallel_limit_enforcement` (max concurrency ≤ 2 of 6, measured with `yield_now` between inc/dec), `timeout_exceeded` (200 ms branch vs 50 ms), `parallel_*partial_success*`, `parallel_stopped_branch_wins_over_failed/panicked`, `parallel_*panic*` (several), `multicast_segment_parallel_basic`.
- `scatter_gather` YAML = parallel multicast, unlimited, `stop_on_exception=false`, no timeout (`yaml.rs:1559-1562`).

### 2.6 `wire_tap` — `wire_tap.rs`
- Fire-and-forget: `call` returns `Ok(exchange)` immediately; the tap gets `branch_clone()`; the main flow never sees tap errors (logged `warn!`, suppressed) or tap readiness errors.
- Bounded admission: `Semaphore(max_concurrent=Some(20) default)`; `try_acquire_owned`; on saturation **CallerRuns** (tap executes inline on the caller's future → caller backpressured; momentary concurrency = bound+1, `:311-323`); `None` = unbounded detached.
- Detached tasks are tracked by `TaskTracker`; they **outlive the calling exchange/future** (`tracker.spawn` detaches; the caller's drop does NOT cancel them). Cancelled only by `StepLifecycle::shutdown` (close admission → drain `shutdown_grace` (5 s) → `cancel.cancel()` → await) or `WireTapShared::drop`. Tap `select!{biased; cancel, ready/call}` (`:348-381`).
- Native tests: `test_wire_tap_drop_aborts_spawned_tasks` (`:633`), `test_wiretap_shutdown_drains_fast_aborts_slow` (`:1080`).
- Needs: a detached-task spawner AND an executor that keeps running after the response is returned (on Workers: `ctx.wait_until`, ≤30 s per REPORT §9.9) + clock for shutdown grace.

### 2.7 `recipient_list` — `recipient_list.rs`
- Sequential: each recipient receives `exchange.branch_clone()` with `CamelSlipEndpoint`; result of each becomes the next input; `stop_on_exception=true` returns at first error; `false` continues; **ADR-0058 zero-success guard**: if ≥1 recipient called and none Ok → return `Err(last error)` (never launders to `Ok(original)`).
- Parallel (`:73-143`): rolling window — spawn `limit` tasks, spawn the next one as each `join_next` completes (NOT a semaphore; `limit = clamp(parallel_limit.unwrap_or(n), 1, n)`). Results are pushed in **completion order** (not input order!) (`:99`), aggregated via `aggregate_results` (LastWins = last completed; CollectAll = bodies in completion order; Custom fold). `stop_on_exception=true`: first error → **`join_set.abort_all()`** and return Err (in-flight recipients ARE cancelled — differs from split/multicast). `false`: remember the last error in `join_next` order (test `…last_error_is_join_next_order`, `:793`), continue. Panic → `last_parallel_error` (ADR-0058). Zero-success → Err.
- Native tests: `parallel_executes_concurrently` (two 100 ms recipients overlap), `parallel_limit_respects_limit` (4 recipients, limit 2 → 180-350 ms), `parallel_stop_on_exception_returns_error`, `parallel_all_failed_returns_err`, `parallel_all_panic_returns_err`.

### 2.8 `aggregate` — `aggregator.rs`
- In-memory buckets by correlation key; completion by size / predicate / timeout (any-of); `max_buckets`, `max_bucket_size`, `bucket_ttl` (sweep every `ttl/2`, min 50 ms); strategies as above. Pending exchanges return a marker; completed buckets return the aggregate on the completing call; **timeout completions are emitted through `late_tx` to the route loop** (consumer side). Per-bucket claims (`InFlightClaim`) carried (drainclaim).
- `compile_route_definition` already rejects top-level aggregates with timeout or `force_completion_on_stop` (`route_compiler_ext.rs:523,749`; `route_helpers.rs:185`). A nested aggregate with timeout would compile with a dropped `late_rx` (`step_compilers/splitting.rs:557`) → timeout emissions silently lost.
- State is per-isolate/evictable (REPORT §9.4). Size/predicate-only aggregation is clock-free except `Bucket` timestamps (`:110,117,127`) and the sweep spawn (`:553`).

### 2.9 `resequence` — `resequencer/{mod,batch,stream}.rs`
- Actor (`mpsc` 1024) + post-driver task; batch mode with size/timeout completion, stream mode with gap timeout/dedup/capacity policy; continuation runs AFTER the ack, errors best-effort (`mod.rs:236-262`). Requires top-level (`step_compilers/core.rs:80`), rejects lifecycle steps after it (`route_compiler_ext.rs:597-605`). Inherently cross-exchange, background-driven, ordered across requests.

### 2.10 `load_balance` — `load_balancer.rs`
- Picks exactly one destination: RoundRobin (shared `Arc<AtomicUsize>`, per compiled route), Random (`rand::random_range`), Weighted (`pick_weighted`), Failover (try in order on `Failed`; `Stopped` returns at once). Each destination gets `branch_clone()`. Pure, no clock, no spawn; only `rand`.

### 2.11 `circuit_breaker` — `circuit_breaker.rs`, gate in `route_compiler.rs:933-1060`
- States CLOSED/OPEN/HALF_OPEN(probe held/free) as atomics; `opened_at: Mutex<Option<Instant>>` serialises slow-path transitions. Opens when `consecutive_failures >= failure_threshold` (stamps `Instant::now()`); while open, `poll_ready`/gate rejects with `CircuitOpen` (counter `camel_circuit_breaker_rejections_total`) or runs fallback; after `open_duration` (`at.elapsed() >= open_duration`) first caller becomes the single probe; probe success closes, failure reopens (`Instant::now()` again). Only trip/expiry need a clock; the closed/success path is clock-free. State per-isolate.

### 2.12 error handler retry/redelivery — `error_handler.rs`, `camel-api/src/error_handler.rs`
- `retry_step` (`:380-…`): matched policy `retry` → for `attempt in 0..max_attempts`: `sleep(backoff.delay_for(attempt))` (exp backoff `initial*mult^n`, capped at `max_delay`, optional `jitter_factor` ±%, `rand`) → re-invoke the same step with `branch_clone()` of the ORIGINAL exchange + headers `CamelRedelivered`, `CamelRedeliveryCounter`, `CamelRedeliveryMaxCounter` (`:455-465`). Dispatch cancellation is checked before and after the backoff sleep (`:424,449`); an active attempt is never aborted. Then `handle_step` (DLC/onException disposition Propagate/Handled/Continued). Business errors are never retried (`:874`).
- Needs: sleep (even for 0 delay), `rand`.

### 2.13 timeouts that exist as features (there is no `timeout` EIP)
- multicast parallel per-branch `timeout` (2.5) — tokio timeout around the branch.
- `dynamic_router.timeout` (`dynamic_router.rs:62-69`): checked only BETWEEN iterations (`start.elapsed() > timeout`), not preemptive; needs only a clock, no sleep. The `Instant::now()` at `:48` is unconditional.
- `function` step `timeout_ms` (`function_step.rs:56`): preemptive `tokio::time::timeout` → `ProcessorError("function:timeout: …")`.
- `transacted` block deadline (`transacted_segment.rs:228-359`): absolute-instant, biased select.
- UoW hook 1 s (`exchange_uow.rs:133`), aggregate completion timeout, resequencer timeouts, `pollEnrich` timeout.
- `pollEnrich` (`content_enricher.rs:50-99`): `Arc<tokio::sync::Mutex<Box<dyn PollingConsumer>>>` serialises ALL concurrent exchanges through one poller; the timeout is passed to `PollingConsumer::receive(timeout)` — its enforcement lives in the component, not in the processor. `enrich` = `producer.oneshot(original.branch_clone())` then strategy (no clock).
- Script/language timeouts: Simple has none (pure CPU, bounded by `language_limits`); rhai/minijinja/js enforce via `spawn_blocking`+`tokio::time::timeout` or OS thread (REPORT §4.4) — outside the nine crates; cannot be preserved on wasm (no preemption of a CPU loop; Rhai `on_progress` could be a clock-based op-budget).

### 2.14 `loop`, `idempotent`, `cache`
- `loop_eip.rs`: no clock/sleep (grep). "Loop with delay" = loop containing a `delay` step; its only wasm need is `delay`'s.
- `idempotent_consumer.rs` + `core/idempotent/memory_repository.rs`: clock-free, per-isolate (duplicate suppression is best-effort per isolate).
- `cache_eip.rs` + `core/cache/memory.rs` (moka): TTL via `SystemTime::now()`; moka itself panics on std `Instant` (see 1.2). Single-flight uses tokio `Mutex`/waiters (runtime-free). A TTL-free cache would still need moka's clock.

---------------------------------------------------------------------------------------------------

## 3. Can the contract be preserved WITHOUT `tokio::spawn` (single thread, cooperative)?

Common facts: all branch futures are `Pin<Box<dyn Future + Send>>` (`OutcomeSegment::run`, `BoxProcessor`), which is fine to poll from one task with `FuturesUnordered`/`join_all`/`buffer_unordered` (`futures` is already a dep of camel-processor: `Cargo.toml:24`; precedents: `health_registry.rs:254`, `template_reload.rs:228`). Parallelism today is **I/O concurrency, never CPU parallelism**: branch bodies are producers/endpoints/sub-pipelines awaiting I/O. There is no CPU-bound EIP that relies on multiple cores (the only blocking-pool users are tar/zip decode and script engines). On a one-thread backend, CPU-bound branches serialize; I/O-bound branches overlap exactly as before.

### 3.1 split parallel (eager) — PRESERVABLE (bounded cooperative)
Replace the `JoinSet` with `FuturesUnordered` (or `futures::stream::iter(..).map(|(idx,frag)| async {…}).buffer_unordered(limit.unwrap_or(n))`) over the same per-branch async block; keep `Arc<AtomicBool>/AtomicUsize` gate + CAS logic verbatim (works on one thread), keep the post-hoc `sort_by_key(idx)`.
Preserved: result ordering (index-sorted), lowest-index Stop wins, pre-start gate, no-abort of in-flight branches (they stay in the `FuturesUnordered` until it is drained), `stop_on_exception` semantics (post-hoc selection only), aggregation, `max_fragments`, metadata stamping, `Barrier`-style "all in flight at once" tests when `parallel_limit=None`.
`parallel_limit`: `buffer_unordered(limit)` gives the same max-concurrency invariant; start order is index order (semaphore FIFO ≈ same). `limit==0` ⇒ treat as unlimited exactly as `filter(limit>0)` does today.
Observable changes: (a) task-locals are inherited ⇒ branches now see `CANCEL_TOKEN`/`DISPATCH_CANCEL` (cancellation between steps now reaches branch pipelines; arguably a fix, but it IS different) and `BLOCK_SESSION`/`JOIN_SCOPE` (violates join.rs "sibling branches must not observe the same session"; irrelevant on Workers where no sql component exists, but a reject/guard is needed if a transacted block ever wraps a parallel split); (b) a panicking branch now aborts the whole isolate (no `JoinError` isolation; today it is silently dropped for split / mapped to `Failed` for multicast — and on wasm panic=abort anyway); (c) CPU-heavy sub-pipelines monopolise the thread and starve siblings (no preemption); fairness is poll-order, not scheduler-driven; (d) parent-drop cancellation becomes native structured concurrency (drop of the `FuturesUnordered` drops branches) — same observable as `JoinSet` drop-abort; (e) the join happens on the caller's poll, so a branch that blocks the thread without awaiting delays everything (same single-core effect).

### 3.2 split streaming / archive — PRESERVABLE (it is sequential already); tar/zip need an inline decoder
No concurrency to change. `spawn_blocking`+`blocking_send` → inline lazy `Iterator`→`Stream` over the same `Cursor` (CPU only). Lost: bounded-channel backpressure and off-thread decode (a large archive blocks the isolate for its decode time; Workers CPU limit 10 ms free/30 s paid per REPORT §9.10).

### 3.3 multicast parallel / scatter_gather — PRESERVABLE if a clock+timeout seam exists (else only the no-`timeout` case)
Same transformation as 3.1. Additions: per-branch `timeout` ⇒ needs a runtime-free `timeout(dur, fut)` (wasmtimer/`web-time`+JS timer) — without it, reject `timeout:` at load while allowing `parallel:true` without timeout. `catch_unwind` → no-op on wasm (abort). Partial-success aggregation, Stop>Failed>Panicked priority, `CamelMulticast*` metadata, `parallel_limit`, index-order aggregation are preserved unchanged.
Observable change: same (a)-(e) as 3.1; the "panicked branch → Failed" test class (`multicast_parallel_*panic*`) cannot hold on wasm.

### 3.4 recipient_list parallel — PRESERVABLE (cooperative, rolling window)
`FuturesUnordered` + the same refill-on-completion loop; completion order is still completion order for I/O branches (but for branches that complete without ever yielding, order is poll/insertion order instead of scheduler order — deterministic, a refinement of the existing "unordered" contract). `stop_on_exception=true` → `drop(set)` gives the same abort-in-flight behaviour as `abort_all()` (cancellation at the next await point). Panic arm unreachable on wasm. Task-local inheritance caveat as 3.1.

### 3.5 wire_tap — NOT preservable by cooperative join; needs a detached spawner (or degrade to inline)
The contract is "fire-and-forget, outlives the exchange, bounded 20, CallerRuns on saturation". Cooperative variants: (i) always run inline (await the tap before returning) ⇒ latency and failure-isolation contract changes (tap errors still swallowed, but the caller now waits, and tap panics kill the request); (ii) `wasm_bindgen_futures::spawn_local` (lock has 0.4.80) + `ctx.wait_until` to keep it alive — contract preserved only up to the platform's post-response limit (≤30 s) and shutdown-grace/cancel semantic is lost (no `TaskTracker::wait` driver). Needs a `Spawner` seam in camel-processor and wiring from the Worker `Context`. Rank: reject at load unless that seam exists.

### 3.6 aggregate (size/predicate), resequence — not "parallelism" but statefulness
- Aggregate size/predicate-only: processor logic itself is single-threaded-safe; needs only a clock for `Bucket` stamps (a monotonic seam, or skipping timestamps when `bucket_ttl=None`) and NO sweep spawn (`with_queue_metrics` must not force the sweep on a backend with no scheduler). Semantic caveat unchanged: state is per-isolate, evictable → completion semantics across requests are not guaranteed ⇒ only valid for in-request aggregation (e.g. inside a split body).
- Aggregate with timeout, resequence (actor + driver tasks, gap/timeout emit through channels to a consumer loop): contract requires background tasks, timers and a long-lived consumer. **Cannot be preserved** on a request-scoped isolate. Reject.

### 3.7 `load_balance`, `choice/filter/loop/…`, idempotent (memory), claim_check (memory), `enrich`, `pollEnrich` (processor part)
No runtime primitives; preserved as-is (plus getrandom backend for random/weighted/jitter; per-isolate state caveat for round-robin counters, idempotent and claim-check stores).

### 3.8 Items that need only a clock/sleep seam (single thread is enough)
`delay`, `throttle`, `circuit_breaker`, error-handler redelivery, `dynamic_router`, `function` timeout, `date:now`, `cache` TTL, `aggregate` bucket timestamps, UoW hook 1 s timeout, tracer step latency, `NetworkRetryPolicy` backoff in future Worker producers.

---------------------------------------------------------------------------------------------------

## 4. Clock seam: what exists, what is needed

- **Clocks used (distinct types):** `std::time::Instant` (delayer path via tokio; throttler.rs:3,22,27; circuit_breaker.rs:6; aggregator.rs:6; dynamic_router.rs:4; resequencer/mod.rs:12; function_step.rs:54; tracer.rs:5; health_registry.rs:19; drain.rs), `tokio::time::Instant` (transacted_segment.rs, reload_watcher.rs, consumer_management.rs, cohort regression), `std::time::SystemTime` (cache_eip.rs:26, core cache memory/redb/offload, language-simple date.rs, route_helpers.rs:291), `chrono::Utc::now` (OK on wasm via `wasmbind` default feature + `js-sys`, both already in Cargo.lock; note Workers freeze `Date.now()`/`performance.now()` during pure CPU and advance them only after I/O — REPORT §9.5).
- **tokio internal clock:** `tokio::time::Instant` is a thin wrapper over `std::time::Instant` (tokio-1.54.1 `src/time/instant.rs:34`, `now()` at `:204`; `clock.rs:16`). `sleep`/`timeout`/`interval` require a runtime time driver (`sleep.rs:250-252`). No tokio cfg, no `test-util` `pause()` path, and no `[patch.crates-io]` exists that swaps in `web-time` or JS timers (workspace `Cargo.toml` has no patch table); `tokio::time::pause` is `test-util` only and would not run in production.
- **Already in `Cargo.lock` (no new download):** `web-time 1.1.0` (deps js-sys+wasm-bindgen; `Instant`/`SystemTime` via `performance.now()`/`Date`; re-exports std on native; panics only if `performance` is missing) — used today by rhai, tracing-opentelemetry, ulid, ferroid, object_store, quinn, surrealdb-*. `wasmtimer 0.4.3` (std-like `std::{Instant,SystemTime}` + `tokio::{sleep,sleep_until,timeout,interval}` + `tokio_util::DelayQueue`; `performance.now()` + global `setTimeout`; README: Worker/NodeJS support; no auto-advance/`pause`) — currently only via surrealdb*. `gloo-timers 0.3.0` (setTimeout futures; only via `backon`). `futures-timer`, `instant`, `send_wrapper`: absent. `wasm-bindgen-futures 0.4.80` present (`spawn_local`, needed for wire_tap-style detached work). `worker 0.9.0` present.
- **Minimal seam (smallest change touching only the sites that panic):** one small module (e.g. `camel_api::clock` or processor-local) exposing `now() -> Instant`, `system_now() -> SystemTime`, `sleep(Duration)`, `timeout(Duration, Fut)`, with `cfg(not(target_arch="wasm32"))` → `tokio::time::*`/`std::time::*` (native bit-identical) and `cfg(wasm32)` → `wasmtimer::tokio::*` + `web-time` (or wasmtimer::std). ~25 call sites in the nine crates (list in §1). Constructors that currently read the clock (`RateLimiter::new`) can instead capture time lazily on first `try_acquire` (removes the compile-time panic independent of any seam).
- **Spawn seam** (only wire_tap, aggregate timeout, resequence, controller): `Spawner { spawn(Send future) }` with native = `tokio::spawn`, wasm = `spawn_local`; NOT needed for split/multicast/recipient_list if they move to cooperative combinators (they then work on both backends identically, and arguably should be changed on native too only if the observable differences in §3.1 are accepted — otherwise gate by `cfg`/backend trait to keep native bit-identical).

---------------------------------------------------------------------------------------------------

## 5. Ranked conclusion

### Tier 1 — contract preserved with ONLY a time+sleep seam (no spawn, no concurrency change)
1. `delay` — clock+sleep (2.1).
2. `throttle` — clock at ctor/call + sleep; per-isolate bucket (global rate becomes N× per isolate; document). `Reject`/`Drop` strategies need the clock only.
3. error-handler redelivery (`sleep(0)` must be short-circuited or go through the seam) + jitter via getrandom.
4. `circuit_breaker` — clock only on trip/expiry; per-isolate state.
5. `dynamic_router` — clock only (`Instant::now` at `:48` unconditional).
6. `date:now` (Simple) — wall clock (`Date.now`).
7. `function` step timeout, UoW hook timeout, `cache` TTL (moka clock caveat → needs a non-moka memory cache or moka `Clock` injection), tracer latency, `NetworkRetryPolicy` — all clock/timeout only.
8. Already clean: `load_balance` (rand only), `choice/filter/loop/…`, `idempotent` (memory), `claim_check` (memory), `enrich`, sequential `split`/`multicast`/`recipient_list`, **streaming split** (except tar/zip, below).

### Tier 2 — contract preservable with bounded cooperative concurrency (FuturesUnordered/buffer_unordered on one thread)
1. `split parallel` (eager) — 3.1 (deterministic index order, CAS lowest-Stop, pre-start gate, no-abort, `parallel_limit` via `buffer_unordered`). Differences: task-local inheritance, no panic isolation, no CPU parallelism/preemption.
2. `multicast parallel` and `scatter_gather` — 3.3 (+ clock/timeout seam if per-branch `timeout` is allowed; else reject `timeout:` only).
3. `recipient_list parallel` — 3.4 (rolling window, completion order, `abort_all` ≡ drop).
4. tar/zip streaming splitters — inline decoder; sequential; loses bounded-queue backpressure (3.2).
Prerequisite for all of Tier 2 on native-neutral terms: keep the native `JoinSet` path under `cfg`/backend trait (otherwise native task-local/panic/parallelism behaviour changes).

### Tier 3 — cannot preserve their contract on a request-scoped single-thread isolate → reject at load with a typed error
- `wire_tap` — contract = detached task that outlives the exchange + CallerRuns bound + drain/cancel lifecycle; only approximable via `spawn_local`+`wait_until` (≤30 s, no lifecycle) or by degrading to inline (changes latency/failure isolation). Reject unless a Spawner/`waitUntil` seam is built (3.5).
- `aggregate` with timeout / `force_completion_on_stop` / `bucket_ttl` sweep / queue-depth sampling (background task + late channel to a consumer loop); already rejected at top level by compile, but nested aggregates compile with a dropped `late_rx` (silent loss) → must be rejected too. Size/predicate-only aggregate is Tier 1/semantic-caveat (in-request only).
- `resequence` (actor + driver tasks spawned in the constructor; cross-exchange ordering; gap/batch timers) — compile-time panic today.
- Anything with `transacted` (needs sql component + task-local session), `pollEnrich` against components without a Worker `PollingConsumer`, script engines with timeout (rhai/minijinja/js: `spawn_blocking`/OS thread — REPORT §4.4), memory `cache` with TTL until moka's clock is replaced.
- Consumer-side items (supervision, controller actor, hot reload, CamelContext uptime task, `LeadershipService`, direct/seda consumers) — not reachable from the compile+oneshot path, listed K above; they simply must not be linked/called.

### Load-time capability-profile rule list (derived)
Reject on wasm32 profile: `throttle` (until clock seam), `delay` (until clock seam), `split/multicast/recipient_list parallel:true` and YAML `scatter_gather` (until cooperative variant), `wire_tap`, `aggregate` (timeout/ttl/force/nested), `resequence`, `circuit_breaker` (until clock seam), any `on_exception` with `retry` (until clock seam), `dynamic_router` (until clock seam), `date:` Simple functions, `cache` with TTL, `function`, `transacted`, `unit_of_work` hooks, tracer/metrics wrapping on `to` steps, `to:` of components that call `NetworkRetryPolicy`.

---------------------------------------------------------------------------------------------------

## 6. Verification gaps (honest)
- No cargo, no workerd re-run in this audit; behaviours marked [S] (std `unsupported` PAL: `fs`/`process`/`env::current_dir` return `Err(Unsupported)`; `thread::sleep`/`Instant::now`/`SystemTime::now` panic; panic=abort) come from std source knowledge, not from this repo's run. The `Instant::now` panic location `unsupported.rs:13` and `tokio::spawn` panics at `multicast_segment.rs:153`/`split_segment.rs:255` are experimentally confirmed by `camel-cf-spike/evidence/runtime-panics.txt`.
- moka's clock panic is from reading `moka-0.12.16/src/common/time/clock.rs`, not run.
- Which native tests assume `multi_thread` was read from attributes; behaviour parity under cooperative polling was not executed.
- Cloudflare timing semantics (frozen `Date.now()` during CPU) taken from REPORT/evidence sheet, not re-measured.
