# Cloudflare Workers feasibility study for rust-camel

Issue: https://github.com/kennycallado/rust-camel/issues/77 ("Cloudflare worker-rs support", one-line request, no use case given).
Baseline: `main` @ `6c201ce71dc1045fd2d9291b12166eb7ad71189b`. Spike branch: `spike/cf-workers` (worktree `cf-workers-spike`). Date: 2026-12-03.
Toolchain: rustc/cargo 1.99.1 + `wasm32-unknown-unknown` std (via Nix rust-overlay from the repo's own `flake.lock`), `worker`/`worker-build` 0.9.0, wrangler 4.170.0 (workerd 1.20261201.1), Node 22.23.

Evidence legend: **[V]** verified fact (source or command output), **[E]** experimental result (I ran it), **[P]** architectural proposal, **[U]** unverified assumption.

---

## 1. Executive summary

- **[E]** The *existing* Camel pipeline (YAML parsed by `camel-dsl`, compiled by `camel-core`'s `DefaultRouteController::compile_route_definition`, executed with `tower::ServiceExt::oneshot`, using real `camel-processor` EIPs and the Simple language) **runs inside a real `workerd` isolate** (`wrangler dev --local`, no account, no credentials). HTTP request -> `Exchange` -> choice/filter/split/multicast(sequential)/set_header/set_body/marshal/unmarshal -> HTTP response, including error propagation (`CamelError::TypeConversionFailed` -> HTTP 500). 400 concurrent mixed requests: 0 cross-request mismatches.
- **[E]** The engine kernel type-checks for `wasm32-unknown-unknown` with a **13-file patch (+78/−11 lines, 19 of them `Cargo.lock`)**, all of it confined to dependency/feature hygiene (`Cargo.toml` features, `cfg(target_arch)` gates). No `unsafe`, no new crates in the engine, no duplicated engine.
- **[E]** But **compilation is not correctness**. Four EIPs (`delay`, `throttle`, `multicast parallel`, `split parallel`) compile, then **panic at runtime** inside workerd (`Instant::now()` -> "time not implemented on this platform"; `tokio::spawn` -> "there is no reactor running"). That violates the constraint "unsupported capabilities must fail explicitly". A Worker target is only acceptable behind a **load-time capability profile** that rejects such steps.
- **[V]** `wasm32-unknown-unknown` is a different *execution backend* from the native runtime: single thread, no Tokio runtime/timers/net/fs/process, `!Send` JS futures, no DNS pinning, no TCP listeners. Everything that is a consumer (HTTP server, timer, SEDA, file, JMS, Kafka, ...), plus supervision, admission control (ADR-0044), hot reload and the lifecycle control plane, has **no Worker meaning today**.
- **Recommendation: CONDITIONAL GO**, narrowly scoped: a *stateless request/response pipeline runner* ("restricted embedded library", alternative D, growing into a thin platform adapter, alternative B). **NO-GO** for a full declarative runtime parity (alternatives A and C as framed). It is not a flavor. Conditions are in section 11.

## 2. Recommendation (GO / CONDITIONAL GO / NO-GO)

**CONDITIONAL GO** for "Worker pipeline runner", **NO-GO** for "rust-camel runtime on Workers".

Conditions (all must hold before any public claim):
1. Prerequisites are accepted on their own merit for native (tokio feature hygiene; `camel-component-api`/`camel-auth` closure cleanup). They are cheap and also help `camel-lint`/`camel-lsp`/tooling builds.
2. A capability profile makes unsupported steps/components fail at load time with a typed error (no panics reachable from a route).
3. A CI lane keeps the kernel crates compiling for `wasm32-unknown-unknown` and runs a workerd smoke test. Without a lane the port rots within a release.
4. Maintainers explicitly decide the policy on `worker::send::SendFuture`/`SendWrapper` (contains `unsafe impl Send`) before any JS-backed component (fetch egress, KV, R2) is written. This study did not need it.

Why not a straight GO: the value proposition in the issue is unknown (one sentence). Everything above the kernel (ingress, egress, state, observability, auth) is a *new adapter set*, which is the part that would become a second runtime architecture if it grew past a thin shim.

## 3. Repository architecture findings

Sources read: `CONTEXT-MAP.md`, ADR-0001/0003/0010/0024/0025/0032/0033/0042/0043/0044/0045/0050/0061/0064/0075/0090, `openspec/specs/distribution-flavors/spec.md`, `crates/camel-cli/Cargo.toml`, `crates/camel-bundles/src/lib.rs`, plus a source-level coupling pass over each crate.

**[V] Flavors are native feature closures, not platforms.**
- `crates/camel-cli/Cargo.toml` features `flavor-slim ⊆ flavor-regular ⊆ flavor-full` (chained; spec `distribution-flavors`: "exactly three flavors", exclusion only by named principle: musl-unportable C dep, license, host exec, infra daemon). `camel-bundles` forwards gates; every flavor links the same always-on component set (`camel-bundles/Cargo.toml`: http, file, timer, seda, ...).
- `camel compile` (ADR-0075, `crates/camel-cli/src/commands/compile.rs`) copies `current_exe()` and appends a `CAMELTR1` trailer holding a virtual document store (`camel-dsl/src/embedded_store.rs`). It documents "native Linux only ... no cross-compilation path"; cross-target compile is the deferred "R7" item in the compile roadmap.
- Consequence: a `cf` flavor would (a) amend a spec that says "exactly three", (b) select a *feature closure of camel-cli*, but a Worker is not a `camel-cli` build at all (different crate type `cdylib`, different target, different entrypoint, different artifact). Capability selection (flavor), compilation target (`wasm32-unknown-unknown`), artifact kind (wasm module + shim, not exe+trailer) and execution backend (Workers isolate) are four independent axes. Keep them separate.

**[V] Crate graph facts that decide feasibility** (from `Cargo.toml` + `cargo tree --target wasm32-unknown-unknown`):
- `camel-core -> camel-processor -> camel-component-api -> camel-auth`. Processor needs only four items from `camel-component-api` (`RuntimeObservability`, `PollingConsumer`, `HealthCheckRegistry`, `InFlightClaim`) but inherits the **whole TLS/HTTP/JWT stack**: `rustls` (ring), `rustls-pemfile`, `tls_source.rs` (`std::fs`), `camel-auth` (reqwest, `jsonwebtoken` with `aws_lc_rs`, `tokio` with `net`, `tokio::net::lookup_host`).
- Workspace `Cargo.toml:152` declares `tokio = { features = ["full"] }`, and every member inherits it. `full` includes `net` -> `mio` -> `compile_error!("This wasm target is unsupported by mio")`. This single line makes *every* crate (even `camel-api`) fail on wasm32.
- `camel-core` links `redb`, `notify`, `moka`, `parking_lot` unconditionally (usage in 5 files: `cache/redb.rs`, `cache/disk_offload.rs`, `idempotent/redb_repository.rs`, `lifecycle/adapters/redb_journal.rs`, `hot_reload/adapters/reload_watcher.rs`). They **type-check** for wasm32; they are simply unusable at runtime.
- Every public async trait is `Send`-bounded and every `async fn` is `#[async_trait]` (Send futures): `Processor`/`BoxProcessor = BoxCloneSyncService` (`camel-api/src/processor.rs:15,51`), `Language`/`Expression`/`Predicate` (`camel-language-api/src/lib.rs:30,73,86`), `Component`/`Endpoint`/`Consumer`/`PollingConsumer`, `StepLifecycle`. A JS-backed future (`JsFuture`, `Rc<RefCell<..>>`) cannot implement these without a wrapper. Experiment evidence: `camel-auth` + `reqwest` (wasm backend) failed with `E0277: Rc<RefCell<js_sys::futures::Inner>> cannot be sent between threads safely` at `jwks.rs:144`, `introspection.rs:210`, `oauth2.rs:206`.
- Time/spawn: `camel-processor` has ~60 spawn/time/Instant sites (wire_tap, aggregator, recipient_list, multicast_segment, circuit_breaker, throttler, delayer, splitters); `camel-core` spawns in `consumer_management.rs`, `controller_actor.rs`, `context_builder.rs` (uptime refresh task, controller actor, RuntimeBus); `Exchange::new` uses `Uuid::new_v4` (needs a getrandom backend on wasm).
- ADR-0043 cancellation uses `task_local!` (`route_compiler.rs:52,57`) with `try_with(..).unwrap_or(false)` in `run_steps` (:610) -> works without a runtime (**[E]** exercised by the PoC).

**[V] A lean single-exchange entry already exists**, which is why the PoC needed no engine changes:
`DefaultRouteController::with_languages(registry, languages, platform_service)` -> `compile_route_definition(RouteDefinition) -> Result<BoxProcessor>` (`camel-core/src/lifecycle/adapters/route_controller.rs:204,824`; never creates a consumer; rejects aggregate-split routes) -> `pipe.oneshot(Exchange)`. `camel-core/tests/route_interception/skip.rs:263-312` already uses it. `PipelineOutcome` (ADR-0024/0025) is internal to `run_steps` and collapses to `Result` via `into_tower_result`; the Worker adapter does not need to see it.
Bypassed by this path (must be re-supplied by any real adapter): startup validation (`ConfigCheck`, ADR-0033), consumer-side `kernel_authenticate`/`enforce_dispatch` (ADR-0061, ADR-0010 SecurityPolicy), `StepLifecycle::start` for stateful steps, `InFlightClaim` accounting.

**[V] WASM infrastructure is the opposite direction.** `camel-component-wasm` is a wasmtime *host* (`component::bindgen!`, guests built for `wasm32-wasip2`, ADR-0014/0031/0050). `camel-wit` is WIT files only. Nothing there helps run Camel itself as a guest; wasmtime cannot compile for `wasm32-unknown-unknown` (**[E]** `camel-component-wasm` fails at `mio`/net).

**[V] ADR-0045** keeps `camel-core` a single crate through 1.0 ("module-discipline ceiling"); a crate split is a post-1.0 option. This rules out "extract a portable kernel crate" (alternative C) as a first move; feature/cfg gating inside existing crates is the in-policy tool. ADR-0090 (pre-1.0 compat) lets us delete/rename without shims.

## 4. Compilation and runtime experiment results

All commands run in the worktree with `PATH=/tmp/nix-shell.NjevDk/opencode/rust-wasm/bin:$PATH RUSTFLAGS='--cfg getrandom_backend="wasm_js"'`. Logs: `/tmp/nix-shell.NjevDk/opencode/cf/logs/*.log`. Patch: `/tmp/nix-shell.NjevDk/opencode/cf/spike-wasm32-patches.diff` and branch `spike/cf-workers`.

### 4.1 Baseline (unpatched HEAD) [E]
`cargo check -p camel-api --target wasm32-unknown-unknown` -> **fails**: `error: This wasm target is unsupported by mio. If using Tokio, disable the net feature.` Same for `camel-language-api` (36 mio errors). Root cause: `Cargo.toml:152` `tokio` `features = ["full"]` inherited workspace-wide (`cargo tree -e features -i tokio`).

### 4.2 Blocker ladder and results [E]
| Step | Change | Result |
|---|---|---|
| 1 | workspace tokio `full` -> `default-features=false, [rt, sync, macros, time, io-util]` | mio error gone; tokio's own `compile_error!("Only features sync,macros,io-util,rt,time are supported on wasm.")` confirmed `fs` is not allowed |
| 2 | `getrandom 0.4` needs `wasm_js` feature + `--cfg getrandom_backend="wasm_js"` (via `rand 0.10`) | fixed in `camel-api` (target-gated dep) |
| 3 | `uuid` needs a randomness source on wasm (`rng-getrandom`) | fixed (target-gated feature) |
| 4 | `camel-api`, `camel-language-api`, `camel-language-simple` | **`cargo check` OK** |
| 5 | `camel-processor` via `camel-component-api -> camel-auth`: `tokio net`, `aws-lc-sys` build script failure, `getrandom 0.2 js` | see 4.3 |
| 6 | `camel-core` `tokio::fs` in `cache/disk_offload.rs`, `tls_source` reference in `runtime_bus.rs:260` | `cfg(not(wasm32))` gates |
| 7 | `camel-processor`, `camel-core` (default features, including redb/notify/moka), `camel-dsl` | **`cargo check` OK** |
| 8 | `camel-cf-spike` (cdylib, `worker 0.9`) + `worker-build --release` | **builds**, 8.84 MB wasm |

### 4.3 What the `camel-auth`/`camel-component-api` closure needed (patch contents) [E]
- `camel-component-api`: `rustls`, `rustls-pemfile` moved to `cfg(not(wasm32))`; `pub mod tls_source` gated.
- `camel-auth`: `reqwest` and `jsonwebtoken` split per target (wasm: no TLS features; `jsonwebtoken` `rust_crypto` instead of `aws_lc_rs`; `getrandom 0.2 js`); `build_ssrf_pinned_client` has a wasm32 twin that returns `AuthError::ConfigError("unsupported on wasm32")`; `RemoteJwksProvider`, `ClientCredentialsProvider`, `CachingTokenIntrospector` (struct + impls) gated out; re-exports gated.
- `camel-core`: `cache::disk_offload` and `DiskPayloadStore` gated; one `ReloadTlsCerts` intercept block gated.
Net: 13 files, +78/-11 lines including 19 `Cargo.lock` lines. **Native regression check [E]:** with the same patch, `cargo check -p camel-cli --no-default-features --features flavor-regular,exec` and `cargo check --workspace --all-targets --exclude camel-component-kafka --exclude camel-bench` both **pass** (log `native-regular-with-spike.log`, `native-workspace-with-spike.log`). Tests were *not* run, MUSL was *not* built; those are open verification items for any real change.

### 4.4 Other crates, `cargo check --target wasm32-unknown-unknown` (same patch) [E]
Compile OK: `camel-endpoint`, `camel-builder`, `camel-lint`, `camel-json-schema`, `camel-bean`, `camel-language-{jsonpath,xpath,minijinja,js}`, `camel-component-{direct,log,seda,timer,cron,controlbus}`.
Fail:
- `camel-component-{http,redis,sql,mcp,validator,jms,cxf,wasm,exec,ws,mqtt}`, `camel-redis-repo`, `camel-otel`, `camel-prometheus`, `camel-health`, `camel-function`, `camel-bridge`, `camel-config`: `mio` (tokio `net` requested by the crate itself or via axum/hyper/tonic/rustls).
- `camel-component-file`: `tokio::fs`. `camel-component-stream`: `tokio::io::Stdout`. `camel-component-mock`: `tokio::task::block_in_place`. `camel-component-llm`: `reqwest::redirect` (not in wasm reqwest). `camel-component-kafka`: `libc::{c_char,sockaddr,FILE}` (librdkafka).
- `camel-language-rhai`: `getrandom 0.3` needs its `wasm_js` feature (trivial). Compiles do not imply runtime: `camel-language-js` (Boa) uses a dedicated OS thread + `sync_channel` (`worker.rs:130`); rhai/minijinja run under `spawn_blocking` + `tokio::time::timeout`. All three would fail at runtime (**[U]**, from source, not run).

### 4.5 Runtime in workerd [E]
Setup: `worker-build --release` (needs `OPENSSL_*` env on Nix to `cargo install` it; wasm-opt must be disabled, see 4.7), `wrangler dev --local --config wrangler.run.toml --port 8787` (no login, no token, `WRANGLER_SEND_METRICS=false`). Probes in `crates/camel-cf-spike/probes/*.mjs`.

| Route / behavior | Result |
|---|---|
| `choice` (header predicate, body `contains`, otherwise), `set_header`, `set_body`, Simple language | 200, correct branch each time; `x-seen-by` header propagated to the HTTP response |
| `filter` pass / drop | correct (`passed-filter` / original body) |
| `split` (sequential, `body_lines`, `last_wins`) | 200 `item` |
| `multicast` sequential | 200 `m2` |
| `unmarshal json` + `marshal json` | 200 round-trip |
| invalid JSON | 500 `camel error: Type conversion failed: cannot unmarshal Body::Text as JSON ...` (existing error text, propagated unchanged) |
| unknown route | 404 (adapter) |
| `delay` | **panic** `time not implemented on this platform` (`std/src/sys/time/unsupported.rs:13`) -> `RuntimeError: unreachable` -> request killed ("code had hung") |
| `throttle` | same `Instant::now` panic (11 occurrences in the log) |
| `multicast parallel: true` | **panic** `there is no reactor running, must be called from the context of a Tokio 1.x runtime` (`multicast_segment.rs:153`) |
| `split parallel: true` | same, `split_segment.rs:255` |

Isolate recovery: after each panic the `worker-build` shim re-instantiated the wasm and the next `classify` request succeeded.
Compiling *all* routes eagerly at first request broke every route as soon as the throttle/parallel routes were added to the file (the panic fires during compile or first call; I did not separate the two). Lazy per-route compile (what the PoC ships) isolates the failure to that route; a production design must reject at load, not rely on laziness.
Isolation/concurrency: 400 concurrent requests (200 echo-body with unique payloads, 200 header-routed `vip`/default): **0 mismatches**, 648 ms total. Request state does not leak through the cached pipelines (they are stateless here; stateful steps are exactly where this would need re-verification).
Cancellation: ADR-0043 task-local check works with no runtime. Client-disconnect cancellation was **not** tested (all PoC requests complete in microseconds); the platform side (`request.signal`, default from compat date 2026-11-17 per facts sheet) has no mapping in Camel today.

### 4.6 Size and latency [E]
- wasm: 8,840,200 B raw (`strip = true` profile from the workspace, `opt-level` default release, thin LTO) / **2.65 MB gzip**. `wasm-opt -Os --all-features`: 8.04 MB / 2.65 MB gzip. Well inside the documented **64 MiB uncompressed** limit [V, facts sheet]. No size breakdown was done (blake3, chrono-tz, opentelemetry, schemars, redb, moka are linked but unused; trimmable).
- Cold: first request (instantiate + YAML parse + compile + run) 28 ms; first `__ping` 65 ms in local workerd. Startup limit is 1 s [V]; this is a local, single measurement, not a production number.
- Warm: `__ping` p50 8.4 ms vs `classify` p50 8.4 ms vs `filtered` p50 8.7 ms (n=400 each). Wrangler/loopback noise dominates; the pipeline's own cost is below the measurement floor. **No CPU-time (isolate billing) measurement was possible locally.**

### 4.7 Tooling friction found [E]
- `worker-build 0.9.0` default `wasm-opt` run fails validation on this output (`SIMD operations require SIMD`), cause not identified (rustc 1.99 default wasm32 features contain no simd; some dependency emits it). Workaround: `[package.metadata.wasm-pack.profile.release] wasm-opt = false`.
- Repo Nix toolchain ships only `wasm32-wasip2`; I built a toolchain with `wasm32-unknown-unknown` from the repo's own `rust-overlay` lock (needs a flake change to be reproducible for others).
- The Rust guide says not to set `strip = true`; the workspace profile does and the build/run still worked with wasm-bindgen 0.2.130 (**[U]** whether it matters for other versions).

## 5. Dependency blocker inventory

Class: T trivial, M moderate, S structural, X currently unsupported.

| # | Blocker (dep + feature) | Platform assumption | Essential to semantics? | Gate-able? | Adapter? | Upstream? | Class |
|---|---|---|---|---|---|---|---|
| 1 | workspace `tokio` `full` (`Cargo.toml:152`) -> `net` -> `mio` | native sockets | No | per-crate features | no | no | **M** (74 `tokio` lines to audit; spike check passed natively) |
| 2 | `rand 0.10 -> getrandom 0.4`, `uuid` | OS entropy | Yes (exchange ids, jitter) | target-gated dep + `--cfg getrandom_backend="wasm_js"` rustflag | no | no | T |
| 3 | `camel-component-api -> rustls/ring/rustls-pemfile`, `tls_source.rs` | TLS server config from files | No (server TLS) | `cfg`/feature | no | no | M |
| 4 | `camel-auth -> reqwest(rustls), jsonwebtoken(aws_lc_rs), tokio net` | native crypto + DNS | Partially (JWT local validation yes; remote JWKS/introspection no) | split remote providers from traits | yes (fetch-based JWKS) | no | S (traits and HTTP impls share modules) |
| 5 | `camel-auth/http_client.rs` SSRF DNS pinning (`tokio::net::lookup_host`, `resolve_to_addrs`) | resolve-then-pin | **Yes** (ADR-0032 control) | no, cannot be emulated | no | CF platform | X |
| 6 | async futures `Send` bound vs `JsFuture` `!Send` (`E0277` in `camel-auth`) | threaded runtime | Yes (public trait contract) | no | `worker::send` unsafe wrapper or relax bounds | workers-rs PR #861 pending | S |
| 7 | `std::time::Instant::now` / `SystemTime::now` (delay, throttle, breaker, health, `Utc::now` w/ chrono default) | OS clock | Yes | needs `web-time`/clock abstraction | yes | no | M-S (~30 sites in processor/core) |
| 8 | `tokio::spawn`, `spawn_blocking`, `block_in_place` (wire_tap, aggregator, parallel split/multicast, controller actor, RuntimeBus, uptime task) | Tokio runtime with threads | Yes for those EIPs | `Spawner` seam or reject | yes | experimental tokio-on-emscripten only | S |
| 9 | `camel-core -> redb/notify/moka/parking_lot` | fs, inotify | No (hot reload, disk caches) | features | no | no | M (type-checks today, unusable at runtime) |
| 10 | `tokio::fs` (`disk_offload`, file component) | filesystem | No | gate | no | no | T |
| 11 | `rhai`, `boa` (js) | `getrandom 0.3`, OS thread, `spawn_blocking`+timeout | Yes if scripting wanted | rhai: feature flip; js: no | n/a | no | rhai T/M, js X |
| 12 | Components with network I/O (http, redis, sql, jms, kafka, mqtt, ws, grpc, mcp, mail) | raw TCP/hyper | Yes | no | per-component Worker adapters | no | X for native impls |
| 13 | `camel-otel`, `camel-prometheus`, `camel-health` (axum/tonic/hyper) | listeners, exporters | No | feature | metrics sink via adapter | no | X native, adapter M |
| 14 | `ring`/`aws-lc-sys` C build scripts for wasm32 | clang for wasm32 | No (tied to #3/#4) | via #3/#4 | no | no | M |
| 15 | `wasm-opt` SIMD validation in `worker-build` | tooling | No | config | no | worker-build | T |

## 6. Capability matrix

Columns: Native `slim` / `regular` / `full` (from `distribution-flavors` spec) vs hypothetical Cloudflare (CF). Status: **S** supported unchanged, **A** supported with platform adapter, **R** supported with explicit restrictions, **X** unsupported, **?** unknown pending verification. CF cells marked *(E)* were executed in workerd; *(C)* only type-checks; *(S)* source reasoning.

| Capability | Native (slim / regular / full) | CF | Exact semantic difference on CF |
|---|---|---|---|
| Exchange, `Message`, `Body` text/bytes/json | yes / yes / yes | **S** (E) for text/json; stream bodies ? | `Body::Stream` from a Request would need a `ReadableStream` adapter; materialized only in PoC |
| Simple language | yes | **S** (E) | `date` functions use `SystemTime::now` -> panics (`date.rs:222`) until clock abstraction |
| Rhai | slim+ | **?** | compile fix trivial; evaluation runs in `spawn_blocking` + timeout -> needs adapter; limits (wall clock timeout) differ |
| JavaScript (Boa) | regular+ | **X** | dedicated OS thread; Workers forbid `eval`, JS runtime is the host's; Boa-in-Wasm size/CPU impractical |
| JSONPath, XPath, MiniJinja | regular+ | **R** (C) | MiniJinja timeout wrapper uses `spawn_blocking`+`tokio::time`; needs a runtime-agnostic timeout |
| choice, filter, set_header/body, marshal/unmarshal | yes | **S** (E) | none observed |
| split / multicast (sequential) | yes | **S** (E) | none observed |
| split / multicast `parallel` | yes | **X** (E panics today) | must fail at load; a bounded concurrent-polling variant (`join_all` on one thread) would be a semantic *change* (no parallelism) |
| aggregate, resequencer, wire_tap, load_balancer, recipient_list, enrich/pollEnrich, circuit_breaker, throttle, delay | yes | **?** / throttle, delay **X** (E) | need `StepLifecycle::start`, spawn and clock; stateful steps are per-isolate, not shared, evicted at will: aggregate/resequence **semantics are not preservable** across isolate restarts without Durable Objects |
| Error handlers, on_exception, dead letter | yes | **R** (E for propagation; handlers not run) | retry backoff uses `tokio::time`; DLC target needs a component (log/queue) |
| Business/`CamelError` mapping to HTTP | yes | **A** (E) | adapter owns the status mapping (ADR-0096 fault-blame rules would need a re-implementation) |
| Idempotent / cache (memory) | yes | **R** (C) | in-memory repos are per-isolate, not global: duplicate suppression is **best-effort only**. Needs KV/DO backed repo (new `IdempotentRepository`) to be meaningful |
| Idempotent/cache redb, disk offload, redis repo | yes | **X** | no fs; redis needs TCP |
| `direct:` | yes | **?** | producer needs a started consumer (spawn + channel); inline dispatch needs the consumer registered via controller |
| `seda:` | yes | **X** | queue + background consumer; background work is cancelled when the request ends unless `waitUntil` (30 s cap) |
| HTTP ingress | http consumer (axum) | **A** | fetch handler replaces the consumer; ADR-0009/0061 auth kernel + ADR-0052 diagnostic posture need a Worker-side policy |
| HTTP egress | reqwest/hyper | **A** (S) | `fetch` has no DNS pinning, no private-IP classification, redirects are configured differently -> ADR-0032/SSRF posture **cannot be equal**; `!Send` futures |
| SQL / transacted blocks | sqlx | **X** (native) / **?** via Hyperdrive or D1 | transacted blocks (ADR-0101) need session affinity; D1 has different transaction semantics |
| Redis | redis-rs | **X** (native) | `connect()` TCP possible but not via mio; `camel-component-redis` would need a new transport |
| JMS / CXF bridges | sidecar over mTLS | **X** | requires local sidecar processes |
| Kafka, MQTT, RabbitMQ, mail | native libs | **X** | C dep / raw TCP |
| MCP, LLM components | rmcp/reqwest | **?** | LLM via `fetch` plausible with an adapter; MCP server needs a listener (fetch handler could host Streamable HTTP, stateless baseline ADR-0060 matches) |
| Filesystem components, exec, containers | slim/regular+/full | **X** | no fs/process |
| Timer / cron consumers | yes | **A** | replaced by Workers Cron Triggers event ingress (UTC, <=15 min propagation, `scheduled` event); `timer:` period semantics unavailable |
| Hot reload | yes | **X** | deploy replaces the isolate; no watcher |
| Authentication / authorization | `camel-auth` kernel | **R** (C, partly) | local JWT validation could work (`rust_crypto`); remote JWKS/introspection/OAuth2 client + SSRF client absent; **kernel auth is not exercised by the PoC path** |
| Metrics / tracing | otel, prometheus | **A / X** | exporters/listeners do not build; `MetricsCollector` trait exists in `camel-api` so a console/Workers-observability sink is an adapter |
| YAML routes | yes | **S** (E) | embedded with `include_str!` or the document store; no `std::fs` discovery |
| Compiled artifacts (ADR-0075) | exe + trailer | **A** | analogue is a wasm module + embedded store; the trailer format is exe-specific |
| `camel test` unit tier | yes | **?** | `boot_context()` spawns the controller actor (needs runtime); a Worker-compat check could run natively on the same route via the profile validator |
| Cloudflare-specific components (KV, R2, D1, Queues, DO) | n/a | **new** | the only genuinely new value; each is a new component with `!Send` JS futures |

## 7. Comparison of architectural alternatives

| | A. `cf` flavor | B. Platform runtime adapter | C. Portable kernel crate | D. Restricted embedded library | E. No implementation |
|---|---|---|---|---|---|
| What | feature closure in `camel-cli` | Worker crate (cdylib) over existing `camel-dsl`+`camel-core` compile path + ingress/egress/state adapters | extract kernel crate(s) | `camel-dsl`+`compile_route_definition`+processors callable from any Worker (what the PoC is) | stay native |
| Effort | not viable as framed (CLI is native) | M-L (months, driven by adapters) | L + ADR-0045 conflict | **S** after prerequisites (~weeks) | 0 |
| Architectural impact | breaks "exactly three flavors", conflates axes | one new crate; kernel gains cfg gates + clock/spawn seams | crate churn pre-1.0, contradicts ADR-0045 | none beyond prerequisites | none |
| Dependency closure | impossible: camel-cli depends on tokio full, signals, fs | kernel + `worker`, `js-sys` | smallest | same as B minus adapters | n/a |
| Compatibility | would promise parity it cannot keep | explicit profile | explicit profile | explicit subset, user owns handler | n/a |
| Security | would inherit native claims (SSRF, auth) that do not hold | own policy needed, unverified | same as B | user responsibility, documented | n/a |
| Testing | native CI can't test | needs wrangler/workerd lane | same | workerd smoke | none |
| Maintenance | high (false parity) | medium-high | medium | **low** | none |
| Verdict | **Reject** | **Accept later, thin** | **Reject now** (no evidence; features first) | **Accept first** | **Valid fallback** |

Reasoning: the experiment shows the existing compile path is already a usable seam, so C's extraction is premature. The *dependency* problem is a feature-hygiene problem in `camel-component-api`/`camel-auth`/`tokio`, not a missing crate. Introduce a new crate only when adapters exist.

## 8. Proposed minimal architecture [P]

- **Axes kept separate:**
  - *capability selection* = a "capability profile" (set of allowed steps/components/languages), data, not a Cargo flavor;
  - *compile target* = `wasm32-unknown-unknown`;
  - *artifact* = wasm module + shim (built by `worker-build`/wrangler);
  - *execution backend* = a small `camel-worker` (name illustrative, only created when adapters exist) that owns the `#[event(fetch)]` handler and nothing else.
- **Kernel changes (all native-neutral, all independently justifiable):**
  1. Remove `full` from the workspace tokio dependency; declare features per crate.
  2. Make `camel-component-api` not depend on TLS/auth transitively for processor use. Smallest move: feature-gate `tls_source` and the `camel-auth` fields of `ConsumerContext` behind a default-on feature (default-on keeps native bit-identical), or move the four items processor needs. Prefer the feature gate (no new crate, ADR-0045).
  3. Split `camel-auth` remote providers (`jwks`, `introspection`, `oauth2`, `http_client`) from the pure traits/validators behind a default-on `remote` feature.
  4. Introduce a *clock* and *spawn* seam only where evidence demands (the six sites that panicked/hung). No global abstraction up front.
  5. Capability profile validation at load: a `ConfigCheck` (ADR-0033 startup-validation framework) / `camel lint` rule that rejects steps and URIs outside the Worker profile with a typed error. This is the "fail explicitly" mechanism and is also useful natively (`camel lint --profile worker`).
- **Worker side:** `fetch` handler -> `Exchange` (headers: apply ADR-0032 untrusted-data posture) -> compiled `BoxProcessor` (compiled once per isolate, lazy per route) -> response. Auth via the same `kernel_authenticate` (not the PoC shortcut). Assets embedded at build time; secrets and bindings through `Env`, never embedded (ADR-0075 r2embed `--embed-secrets` is a native-artifact decision).
- **Not proposed:** a Worker consumer/producer abstraction, supervision, bus, aggregate/resequencer, hot reload.

## 9. Security and semantic risks

1. **SSRF controls cannot be matched** (ADR-0032/0033/0081): DNS pinning and private-IP filtering are impossible over `fetch`. Any `http` producer on Workers is a *weaker* security posture and must say so; default should be allow-list of hostnames from operator config.
2. **Auth bypass by construction**: the PoC path skips consumer-side `kernel_authenticate`/`enforce_dispatch` (ADR-0010, ADR-0061 "Public default only for undeclared routes"). A Worker ingress must call the kernel or refuse to start routes with `security_policy`.
3. **Panics are DoS amplifiers**: a panic traps the instance; in-flight requests on the isolate die and state is lost (README "Panic Recovery"; observed recovery by the shim). Reachable panics (`Instant::now`, `tokio::spawn`) violate "no silent degradation / fail explicitly".
4. **Per-isolate state**: idempotent/cache/aggregate/resequencer state is isolate-local, evictable, not shared across isolates. EIP semantics that promise cross-request guarantees (dedup, ordering) are **not preservable** without Durable Objects (new components).
5. **Clock semantics**: `Date.now()`/`performance.now()` advance only on I/O in Workers, so timeouts/elapsed measurement based on `web-time` differ from native.
6. **`!Send` bridge**: `worker::send::SendFuture`/`SendWrapper` contain `unsafe impl Send`. Sound only because Workers is single threaded; unsound if ever built with threads/atomics. Conflicts with the stated constraint unless maintainers allow it in a dependency.
7. **Trust boundary**: HTTP headers/body become Exchange data exactly as natively (ADR-0032). Cloudflare also adds `cf-*` headers; they are untrusted as well.
8. **Code loading**: Workers forbid `eval`/`new Function`/runtime `WebAssembly.compile`; the existing `camel-component-wasm` runtime plugin model cannot be ported; interpreted scripts (Boa, Rhai) run inside the module but at CPU/size cost.
9. **Cancellation**: no mapping from Workers `request.signal`/client disconnect to ADR-0043 `CANCEL_TOKEN`; background `spawn_local` work is cancelled at response end unless passed to `waitUntil` (30 s cap).
10. **Unknown**: CPU-time (billing) cost of a compiled pipeline; the 10 ms free-plan CPU limit [V, facts sheet] is likely too small for non-trivial pipelines. Free plan viability is **[U]**.

## 10. Effort and maintenance estimate (order of magnitude, [U])

| Phase | Content | Effort |
|---|---|---|
| 0 | tokio feature hygiene; `camel-component-api`/`camel-auth` feature gates; rhai getrandom; musl + test run to prove no native regression | 1-2 weeks |
| 1 | capability profile + load-time rejection + `camel lint --profile`; spec + ADR | 1-2 weeks |
| 2 | clock + spawn seams at the six panicking sites; unit tests on native | 2-3 weeks |
| 3 | `camel-worker` crate, ingress with auth, error->status mapping, embedded document store, workerd smoke in CI | 3-4 weeks |
| 4 | first adapters (fetch egress with `Send` policy, KV/R2 idempotent repository) | 3-6 weeks each, only on demand |
Ongoing: a wasm32 `cargo check` lane (+ workerd smoke) per PR for kernel crates; tracking `worker`, `wasm-bindgen`, `getrandom`, `tokio` wasm support (all moving: `worker` 0.x breaking minors, tokio-on-emscripten experimental).

## 11. Incremental plan with acceptance gates

1. **Gate 0 (hygiene)**: native `cargo check --workspace --all-targets`, all lanes in `AGENTS.md ## COMPONENT LANES` for touched crates, MUSL build of `camel-cli`, flavor closure tests (`full_covers_universe`) green; `cargo check -p camel-api -p camel-language-api -p camel-language-simple -p camel-processor -p camel-core -p camel-dsl --target wasm32-unknown-unknown` green with `--cfg getrandom_backend="wasm_js"` in CI only.
2. **Gate 1 (fail explicit)**: for every step/language/component in the capability matrix marked X, a test proves load-time typed rejection; no `Instant::now()`/`tokio::spawn` reachable from an accepted route (a lint or test enumerates them).
3. **Gate 2 (behavior)**: workerd smoke suite (the `probes/*.mjs` scenarios become tests) including a panic-free negative suite, concurrency isolation, error mapping.
4. **Gate 3 (security)**: ingress authentication parity test (ADR-0061 matrix); documented SSRF posture; secrets via `Env` only.
5. **Gate 4 (go/no-go review)** with the requester's real use case before any adapter beyond HTTP-in/HTTP-out.
Do not publish crates, add a flavor, or document Workers as supported before Gate 3.

## 12. Open questions for the requester of issue #77

1. What do you want to run: HTTP request/response routes only, or consumers (timer/cron, queue, WebSocket)?
2. Which components do you need on Workers (HTTP egress, KV, R2, D1, Queues, Durable Objects, Hyperdrive/Postgres)?
3. Are YAML routes enough, or do you need the Rust builder / scripts (JS, Rhai)? (JS/Boa is not realistic.)
4. Do you need EIPs with state (aggregate, resequence, idempotent) or only stateless transformation/routing?
5. Is the paid plan (30 s default CPU) acceptable? A 10 ms free-plan CPU budget is likely too tight for a ~9 MB wasm module with non-trivial routes.
6. Authentication: JWT validation at the edge? Remote JWKS via `fetch`?
7. Is a 2.6 MB gzip / ~9 MB wasm module acceptable for your cold-start budget?
8. Would calling Camel from an existing Worker (embedded library, alternative D) satisfy you, instead of a full declarative runtime?

## Reproduction

```
# toolchain with wasm32-unknown-unknown (Nix, uses the repo lock)
nix build --impure --extra-experimental-features 'nix-command flakes' --expr '
  let flake = builtins.getFlake "<repo>"; pkgs = import flake.inputs.nixpkgs {system="x86_64-linux"; overlays=[(import flake.inputs.rust-overlay)];};
  in pkgs.rust-bin.stable.latest.default.override {targets=["wasm32-unknown-unknown" "wasm32-wasip2"];}' --out-link rust-wasm
export PATH=$PWD/rust-wasm/bin:$PATH RUSTFLAGS='--cfg getrandom_backend="wasm_js"'
# baseline (fails at mio) on 6c201ce71:   cargo check -p camel-api --target wasm32-unknown-unknown
# patched (spike/cf-workers):             cargo check -p camel-processor -p camel-core -p camel-dsl --target wasm32-unknown-unknown
cargo install worker-build --root tools         # needs OPENSSL_DIR/OPENSSL_LIB_DIR/OPENSSL_INCLUDE_DIR on Nix
cd crates/camel-cf-spike && worker-build --release        # wasm-opt disabled in Cargo.toml
npm i wrangler@4.170.0 && npx wrangler dev --local --config wrangler.run.toml --port 8787
node probes/probe.mjs; node probes/probe2.mjs; node probes/probe3.mjs; node probes/probe4.mjs
```
Artifacts: `crates/camel-cf-spike/{src,routes.yaml,probes,evidence}`, patch `spike-wasm32-patches.diff`, facts sheet `evidence/cloudflare-facts.md` (all upstream claims with URLs and stability tags).

## Limits of this study

- Type-check (`cargo check`) evidence for all crates except the PoC; no `cargo test` on wasm (no `wasm-bindgen-test-runner`); native tests not re-run after the spike patch.
- Workers limits (CPU, memory, startup, size) are from documentation, not measured on Cloudflare's network; no deployment was made (by design).
- The matrix cells marked `?` need individual spikes; `camel-component-direct`/`seda` runtime behavior in a Worker was not executed.
- No production-scale performance data; local latency is dominated by wrangler/loopback.
