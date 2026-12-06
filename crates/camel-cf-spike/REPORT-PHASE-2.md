# Cloudflare Workers feasibility, Phase II: platform architecture and semantic compatibility

Continues [`REPORT.md`](REPORT.md) (Phase I, kept unchanged with its reproduction steps). Issue: https://github.com/kennycallado/rust-camel/issues/77.

- Phase I baseline: `6c201ce71` (`main` at the time of the spike). Phase II branch `spike/cf-workers-p2`, started from `7bc0afe5c` (Phase I tip) with the Phase I engine hack (`8c6312ba4`) reverted, then eleven reviewable commits and one spike commit (section 5.1). The original branch is kept as `spike/cf-workers-p2-orig`; `spike/cf-workers-p2` is the same final tree with the history regrouped by concern.
- `main` has since moved to `9e7aca6c1` (4 commits: a dependency refresh touching root `Cargo.toml`, `camel-core` redb files and openspec). Not rebased: all Phase II numbers are against `6c201ce71`. A rebase is expected to conflict only in `Cargo.toml`.
- Toolchain: rustc/cargo 1.99.1 with `wasm32-unknown-unknown` and `x86_64-unknown-linux-musl` std (Nix `rust-overlay` from the repo's own `flake.lock`), `worker`/`worker-build` 0.9.0, wrangler 4.170.0 / workerd 1.20261201.1, Node 22.23. Everything ran locally: no Cloudflare account, no credentials, no deployment.

Evidence tags used throughout:

| Tag | Meaning |
|---|---|
| **[RUN]** | Executed: native test, or request served by local `workerd`. |
| **[CHK]** | Compiles / type-checks only. Not evidence of correct behaviour. |
| **[DOC]** | Stated by official documentation or upstream source I read. |
| **[HYP]** | Architectural hypothesis. |
| **[UNV]** | Unverified assumption or gap. |

---

## 1. Executive summary and revised recommendation

**Revised recommendation: CONDITIONAL GO, narrower and stronger than Phase I.**

*GO, conditionally,* for a **Worker request/response gateway**: HTTP ingress, kernel authentication, an unmodified compiled Camel pipeline from YAML, and egress to **one kind of destination, an operator-configured Service Binding**. *NO-GO* for everything else Phase I already excluded (consumers, stateful EIPs, native components) and *NO-GO* for HTTP egress to arbitrary URLs with SSRF parity, which cannot be honest on Workers.

What changed since Phase I, all **[RUN]** unless stated:

1. **The dependency blockers are resolved by changes that are valuable for native builds too, with no auth bypass.** `camel-auth` and `camel-component-api` keep every contract; the reqwest/TLS/DNS-pinning implementations moved behind default-off features. Native `camel-processor` closure: 241 -> 212 crates; `camel-core` 270 -> 242. `cargo check --workspace --all-targets` and the repo gates pass (section 12).
2. **All four panicking EIPs now run in workerd** (`delay`, `throttle`, parallel `split`, parallel `multicast`; also YAML `scatter_gather`) through three small pieces, not a platform framework: a `camel_api::clock` re-export shim, a runtime-aware `BranchSet`, and a load-time capability profile.
3. **Unsupported routes are rejected before they run**, with typed, located errors, covering nested steps, error handlers, circuit-breaker fallbacks, templates, dynamic dispatch and opaque steps. The native default profile accepts everything and costs one tree walk.
4. **An end-to-end route runs in workerd**: HTTP -> bearer authentication (ADR-0061 kernel, `SecurityPolicyLayer` authorization) -> JSON handling -> `choice` -> Service Binding call -> response transformation. 20/20 scenarios pass (success, invalid request, business error, upstream 500/409/redirect/oversize/timeout, 401/403, client abort, 300 concurrent mixed-principal requests with 0 cross-talk).
5. **No project `unsafe` and no `worker::send` wrapper were needed.** The only `!Send` JavaScript futures (timers and `fetch`) are confined to local tasks bridged by `oneshot` channels (section 7).
6. **The PoC no longer bypasses authentication** (Phase I did).

What did *not* change, and the risks that stay:

- **HTTP egress has no SSRF parity and cannot get it** (no DNS pinning over `fetch`). The honest contract is v0 below: Service Binding only (a static `https://` URL form is designed but not built).
- **`OpaqueStep` is accepted by the Worker profile** because YAML lowering produces opaque processors (marshal, set_body literal...). Those are not individually classified (section 6.4). This is the main hole in "unknown capabilities must not bypass validation".
- Stateful EIPs: **no existing port expresses aggregate or resequencer state, and KV cannot express idempotent reservation** (section 10).
- Nothing was measured on Cloudflare's network. CPU time per request, the free-plan 10 ms limit and cold start in production are **[UNV]**.
- Native verification is real but partial: MUSL release build, static link check, workspace `check`/`clippy`/lints and the touched crates' tests pass; the full workspace test suite and the Docker lanes were not run (section 12).

Bottom line for the question the owner asked: **a second execution environment improves the architecture only to the extent of three small, native-neutral seams (feature hygiene, clock, load-time capability validation). It does not justify a `Platform` generalization, a new crate hierarchy, or a Cloudflare flavor.**

---

## 2. Existing platform architecture findings

Full map: `evidence/phase2/platform-map.md` (every claim there has file:line). Summary **[V]** from source:

- **Ports** (`crates/camel-api/src/platform.rs`): `PlatformService { identity(), readiness_gate(), leadership() }` (one un-named slot, **not** a `Lifecycle`), `LeadershipService::start(lock) -> LeadershipHandle`, `ReadinessGate` (push), `PlatformIdentity`. Selected by a single `[platform] type = noop|kubernetes` switch (`camel-config/src/config.rs:327-336`), injected through `CamelContextBuilder::platform_service(..)` (`context_builder.rs:126`).
- **Standalone is an implicit platform**: `NoopPlatformService` (always leader, epoch 1, readiness never blocks, identity `"noop"`). There is no `standalone` identifier anywhere.
- **Kubernetes adapter** (`crates/platforms/camel-platform-kubernetes`): only Lease `get/create/replace` (optimistic `resourceVersion`) and Pod `patch_status`. Leadership is a long-lived `tokio::spawn` loop (jittered 2 s retry, 15 s lease, 10 s renew deadline, self-fencing on a monotonic budget, epoch in the `camel.io/leader-term` annotation, ADR-0035). No ConfigMap/Secret use. Config-driven K8s gets real leadership but a **Noop readiness gate** (`try_default`).
- **Consumers of the port**: only `camel-master` (`platform_service().leadership().start(lock)`), which itself needs `tokio::spawn`, `select!` and a 200 ms tick. `camel-core` does not depend on the Kubernetes crate (only `camel-config` does, behind a feature).
- **Missing seams** (all `grep`-verified): no `Clock`, `Spawn` or `Executor` trait; ~124 non-test files call `tokio::spawn`/`spawn_blocking`/`JoinSet` directly. The only real scheduler seam is the `CronService` SPI; point seams exist for clocks (`ClockFn` in `camel-redis-repo`, `OffloadClock`, `TxTimer`).

**Dependency and ownership map** [V]:

| Crate | Owns port | Implements | Depends on (relevant) |
|---|---|---|---|
| `camel-api` | `PlatformService`, `LeadershipService`, `ReadinessGate`, repositories, `Lifecycle`, `HealthSource`, `OpaqueProcessor`, **`clock` (new)** | Noop platform | tokio (`sync`, `rt`, `time`, `io-util`, `macros`), tower |
| `camel-component-api` | `ComponentContext`, `Component`, `CronService`, `NetworkRetryPolicy` | - | `camel-api`, `camel-auth` (types only now), rustls (`tls` feature) |
| `camel-core` | `CamelContextBuilder` (composition root), `NamedRegistry`, **`route_capability` (new)** | passes the platform `Arc` through | `camel-api`, `camel-processor`, redb, notify, moka |
| `camel-config` | `[platform]` schema | builds the platform service (only place that names the K8s crate) | `camel-core`, optional `camel-platform-kubernetes` |
| `camel-master` | scheme `master:` | `Component`, `Consumer` | the **only** production consumer of `LeadershipService` |
| `camel-platform-kubernetes` | - | `PlatformService`, `LeadershipService`, `ReadinessGate` | `kube`, `k8s-openapi`, rustls |
| `camel-bundles`, `camel-cli` | - | register components, forward the `kubernetes` feature | |

**Classification.** The platform context is **(a) deployment infrastructure** (authoritative wording: "Abstraction over the deployment environment"), bundling one coordination capability (leadership) with K8s-shaped identity and readiness. It is **not** an execution environment (nothing in the contract governs tasks, time or I/O) and **not** a composition of independently registered capabilities (single slot, single selector), although `KubernetesPlatformService::from_parts(identity, gate, leadership)` shows the three ports are separable.

**What would not fit a Worker**: the leader loop (needs a persistent task and a monotonic clock that advances without I/O), `master:` and `NoopLeadershipService::start` (both `tokio::spawn`), K8s API access, readiness push. **What could**: identity as plain data. Kubernetes and Cloudflare share no natural interface beyond that; forcing one would be speculative.

---

## 3. Recommended relationship between flavors, targets, backends, platforms and components

The five dimensions already exist, implicitly. Making them explicit costs almost nothing; merging them is what would go wrong.

| Dimension | Exists today as | Evidence | Phase II finding |
|---|---|---|---|
| **Distribution flavor** (selected components/languages) | `flavor-slim/regular/full` marker features on `camel-cli` | spec `distribution-flavors`: "exactly three", exclusions justified by named principles | A flavor is a feature closure of the **native CLI**. A Worker is not a `camel-cli` build. Do not add `flavor-cf`. |
| **Compilation target** | implicit: native Linux/macOS/Windows; `wasm32-wasip2` only for guests | ADR-0075 "native Linux only" | `wasm32-unknown-unknown` for the Worker module. Gated by `cfg(target_arch)` target dependencies, never by a Cargo feature. |
| **Execution backend** (tasks, time, cancellation) | implicit: concrete Tokio everywhere | no `Clock`/`Spawn` trait | Not a trait. A **declared capability set** (`ExecutionProfile`) plus two cfg/runtime-selected shims (`clock`, `BranchSet`). |
| **Platform services** (coordination, identity, config) | `PlatformService` (K8s-shaped) | section 2 | Unchanged. Worker uses Noop-like identity; leadership/readiness are not meaningful. |
| **Integration components** | `Component` registry by scheme; the registry itself is the "configured for this deployment" answer | `Registry::register` | A Worker registers only `cfbinding:` (plus pure steps). Unregistered or unlisted schemes fail at load. |
| **Storage providers** | repository ports registered by name (`camel-redis-repo` model) | ADR-0023/0028/0056/0063 | Separate from execution environment: a KV/R2/DO repository would be a `crates/services/` provider (section 10). |

**Recommended relationship** [HYP, supported by the experiments]:

```
flavor   -> which components/languages are linked        (native CLI feature closure)
target   -> where the artifact runs                      (cfg(target_arch) target deps)
profile  -> what the host provides at run time           (ExecutionProfile: data, validated at load)
platform -> how the process learns identity/leadership   (PlatformService: unchanged)
provider -> where state lives                            (repository crates: unchanged shape)
```

A Worker artifact is therefore `target = wasm32-unknown-unknown` + `profile = worker` + a registry containing only supported components. A user-facing profile name may exist, but it must be a **profile** (it can reject routes), not a flavor (it cannot).

### 3.1 Distribution and tooling implications

What the spike establishes about fitting a Worker artifact into existing tooling, without proposing any CLI flag:

| Question | Finding |
|---|---|
| Explicit target | A Worker is a different **artifact kind** (cdylib wasm module + JS shim), not an executable plus trailer (ADR-0075). Keep native `camel compile` and Worker generation independent; if a front door is wanted later, an explicit `--target`-style selector that picks a **profile** is the honest shape, not `--flavor cf`. |
| Capability profile | Exists as data (`ExecutionProfile`) and runs natively, so **routes can be validated before deployment without a Worker or wasm** (the native tests do exactly this on the same YAML). This is the natural hook for `camel lint --profile <name>` **[HYP]**. |
| Flavor selection | Orthogonal. A profile restricts what compiles; a flavor decides what is linked. A Worker links only pure steps plus the registered `cfbinding` component. |
| Asset embedding | Routes were embedded with `include_str!` and parsed in wasm **[RUN]**. The existing virtual document store (`camel-dsl/src/embedded_store.rs`) is plain Rust and compiles for wasm32 as part of `camel-dsl` **[CHK]**; a generated wrapper could embed it instead of raw strings. Scripts, schemas and `Camel.toml` would travel the same way. |
| Configuration and secrets | `${env:}` resolves through `std::env`, which is empty on wasm32. The injectable seams already exist (`interpolate_env_with(src, lookup)`, `from_toml_value_with_env`), but are **not wired** here: the adapter read the `CREDENTIALS` secret and `UPSTREAM_BINDINGS` var from `Env` directly. Binding names (service, KV...) come from `wrangler.toml`, not from Camel config. Secrets must never be embedded (ADR-0075 `--embed-secrets` is a native decision). |
| Wrapper generation | A generated crate with `#[event(fetch)]`, `worker-build`, and a `wrangler.toml` carrying the service bindings and the compatibility flags the route set needs (`enable_request_signal`, `request_signal_passthrough` for abort propagation). Not built. |
| Compatibility metadata | The artifact manifest could record the profile name and the capability closure of the embedded routes, so a runtime refuses a mismatch **[HYP]** (ADR-0075 manifest schemas are versioned for this kind of addition). |
| Pre-deployment testing | `camel test` unit tier boots a `CamelContext` (needs a Tokio runtime) and does not apply. The workerd probes (`probes/*.mjs`) are the Worker-side tests; they need Node and `wrangler`, no account. |

Nothing here changes a public CLI or API during the spike.

---

## 4. Comparison of architectural alternatives

| | A. Restricted Worker adapter only | B. Extend the platform context with capability interfaces | C. Minimal execution-backend abstraction, separate from platform | D. B + C | E. Native-only, spike as research |
|---|---|---|---|---|---|
| What it means here | Phase I shape: adapter + kernel patches | Cloudflare `PlatformService` with identity/leadership/readiness and capability sub-ports | `clock` shim + runtime-aware `BranchSet` + `ExecutionProfile` (what Phase II built) | both | no Worker support |
| Source coupling touched | engine hacks scattered as `cfg` (Phase I: 13 files, auth stubs) | `PlatformService` is K8s-shaped; Worker has no leadership/readiness; `NoopLeadershipService` itself spawns | 3 narrow seams, ~12 call sites changed | C plus a platform rewrite with no consumer | none |
| Verified behaviour | works but leaves panics reachable | **not prototyped**: nothing in the Worker path needs it (the gateway never calls `leadership()`) | **[RUN]** 4 EIPs + 20 e2e scenarios | n/a | n/a |
| Maintenance | high: ad hoc `cfg`, no rejection story | medium-high: a second implementation of a port with no production consumer besides `master:` | **low**: seams are data (`ExecutionProfile`) and re-exports; native bit-identical | high | none |
| Risk | panics at run time | speculative generality | profile can drift from reality without a CI lane | as B | stays native-only |
| Verdict | **Rejected** (superseded) | **Rejected for now** | **Accepted** | **Rejected**: B adds nothing the evidence needs | **Valid fallback** |

Reasoning:

- The expensive part of Phase I was not "a platform"; it was that the kernel assumed a native process. The seams that fixed it (feature hygiene, a clock, cooperative branches) belong to the **execution environment** concern that the platform context explicitly does not cover.
- B is justified **only** if a coordination provider becomes a goal (for example a Durable Object lease behind `LeadershipService`, section 10). That would be a *new `crates/platforms/` provider* for a long-lived holder, unrelated to running routes inside a Worker.
- Avoided on purpose: a monolithic `Platform` trait, a service locator, generic parameters through the engine, a `Spawner` trait, a new crate. Each was considered and rejected on evidence: nothing needed them.

---

## 5. Exact dependency changes and their independent value

### 5.1 Reviewable commits on `spike/cf-workers-p2`

| # | Commit | Size | Class | Independent value |
|---|---|---|---|---|
| 1 | `build(tokio): declare features per crate, drop workspace "full"` | 113 manifests (+121/-112), 12 real changes, 110 examples/benches keep `full` | **Valuable regardless** | Removes a hidden whole-workspace feature union; tokio `net`/`fs`/`process`/`signal`/`rt-multi-thread` become explicit opt-ins |
| 2 | `build(api): select the JS entropy source on wasm32` | 1 file | **Required for Worker** | none natively (target-gated) |
| 3 | `refactor(auth,component-api): gate remote HTTP and TLS behind features` | 17 files (+122/-25) | **Valuable regardless** | `camel-processor`/`core`/`dsl` stop compiling reqwest, rustls, aws-lc-rs: native closure of `camel-processor` -12%; lean tooling builds |
| 4 | `feat(api): add clock module` | 11 files (+44/-10) | **Required for Worker** (native no-op re-export) | one canonical place for time on the exec path |
| 5 | `feat(processor): run parallel branches cooperatively without a runtime` | 7 files (+444/-8) | **Required for Worker**; also removes a native panic outside any runtime | executors other than Tokio |
| 6 | `feat(core): validate route execution capabilities at load` | 8 files (+1349/-4, mostly tests and docs) | **Required for Worker**, **valuable regardless** | typed rejection of routes for any restricted host; `camel lint --profile` candidate |
| 7 | `fix(api): sleep on wasm32 through setTimeout, not clock arithmetic` | clock only | **Required for Worker** | none natively |
| 8 | `feat(core): export compile_route_security_plan; document capability API` | 2 files | **Required for a non-built-in HTTP edge** | one-line public export |
| 9 | `docs(component-api): plain code span for rustls link` | 1 line | hygiene | rustdoc gate without the `tls` feature |
| 10 | `build(tokio): application and test features missed by per-crate checks` | 3 manifests | **Valuable regardless** | found by the gates (a doctest, `camel-component-http` tests); the binary opts into `full` |
| 11 | `test(cli): golden closure lists the remote and tls features` | 2 lines | gate update | the only closure drift, and exactly the two new features |
| 12 | `spike(cf): Worker gateway, cfbinding egress, probes, reports` | new crate | **Optional, Cloudflare-specific** | none: stays an experiment |

Commits 1-11 contain no Cloudflare reference. The only target-specific code is `cfg(target_arch = "wasm32")` in `camel-api` (entropy, clock) and in `camel-core`'s disk payload store.

### 5.2 Tokio feature selection

Method [RUN]: removed `features = ["full"]` from `[workspace.dependencies] tokio`, then for each of the 60 `crates/*` packages that depend on tokio ran `cargo check -p <crate> --lib --bins` and `--all-targets` in a loop, parsing rustc's "gated behind the `X` feature" notes and adding the feature to the owning crate with `cargo add` (script in `evidence/phase2/hyg.py`).

Result: **only 12 manifests relied on the workspace `full`** (`camel-api`, `camel-component-api`, `camel-bridge`, `camel-lsp`, `camel-mock`, `camel-otel`, `camel-platform-kubernetes`, `camel-processor`, `camel-stream` (`io-std`), `camel-template`, `camel-ws`, `camel-language-rhai`); 110 examples/benchmarks keep `full`. Features that remain native-only by construction: `net` (components, `camel-auth` `remote`), `fs` (`camel-core` disk payload store, now a `cfg(not(wasm32))` target dependency), `process` (`camel-bridge`), `io-std` (`camel-component-stream`), `rt-multi-thread` (test-only in nearly all crates).

Three findings the loop could **not** see, which matter for review:

- **Per-crate checks do not catch omissions**: within one package graph the features unify (`tokio-util`, `tower` enable `rt`/`time`), so a crate that forgot to declare `rt` still compiles. The kernel crates (`camel-api`, `camel-processor`, `camel-core`, `camel-component-api`) were therefore declared by a source `grep` of `tokio::spawn|time|sync|select|io|fs|net` and verified on `wasm32` (where tokio rejects anything outside `sync, macros, io-util, rt, time`).
- `camel-component-api`'s `test-support` module needed `tokio/net` (found only when `camel-processor`'s tests enabled it): now declared in the feature.
- **Doctests and some test targets are invisible to `cargo check --all-targets`**: the real test gates found a `camel-api` doctest (`#[tokio::main]`) and `camel-component-http`'s tests needing `rt-multi-thread` (commit 10). A third effect: dropping `full` also dropped tokio's `parking_lot` feature for the shipped binary, which the `camel-cli` dependency-closure golden test caught. The binary now opts into `full` explicitly, so **native flavors keep exactly their previous tokio features**; the golden changed only by the two new feature lines (`camel-auth` `remote`, `camel-component-api` `tls`).

Regression gates for this change: `cargo check --workspace --all-targets` (no kafka crate, no bench) passes; kernel crates compile for `wasm32-unknown-unknown`; no feature combination of slim/regular/full was needed beyond the MUSL regular build (section 12). **Independent native value: yes**, modest but real (explicit features, fewer accidental dependencies).

### 5.3 Authentication and transport coupling

The chain was `camel-processor -> camel-component-api -> camel-auth -> reqwest, jsonwebtoken(aws_lc_rs), rustls, tokio net`.

What the processor layer actually needs from auth [V]: `camel_auth::kernel::read_carrier` in `security_policy_layer.rs` (a pure function over the `Exchange`) and, through `camel-component-api`, the pure types `ProviderRegistry`, `CredentialSource`. **No HTTP, no TLS, no DNS.**

Change (commit 3), preserving every contract:

- `camel-auth` feature **`remote`** (default off): `RemoteJwksProvider`, `ClientCredentialsProvider`, `CachingTokenIntrospector`, `build_ssrf_pinned_client` and `reqwest`/`tokio/net`. The traits (`JwksProvider`, `TokenProvider`, `TokenIntrospector`), validators, the kernel (`kernel_authenticate`, `enforce_dispatch`, `install_carrier`), policies, caches and `SsrfClientOptions`/`validate_uri` stay unconditional. Consumers of remote providers (`camel-bundles`, `camel-test`, `camel-component-keycloak`, `camel-component-mcp`) enable it.
- `jsonwebtoken` keeps `aws_lc_rs` natively and uses `rust_crypto` on `wasm32`, via **target-specific dependencies** (so Cargo features stay additive and native is unchanged). `LocalJwtValidator` therefore compiles for wasm32 **[CHK]**; it was not exercised in workerd. The e2e uses `StaticTokenAuthenticator`.
- `camel-component-api` feature **`tls`** (`ServerTlsSource::build_server_config`, rustls); `TlsReloadRegistry` stays unconditional (the `ReloadTlsCerts` command in `camel-core` needs only the registry).

Phase I disabled auth to compile; Phase II keeps it. Measured **[RUN]** (`cargo tree -p camel-processor -e normal --target wasm32-unknown-unknown`): at `6c201ce71` the closure held `ring` (2 versions), `aws-lc-rs` (3), `aws-lc-sys`, `rustls`, `reqwest`, `mio`; now it holds **none** of them. `jsonwebtoken` remains, on its pure-Rust backend.

**Classification of the changes**: valuable regardless of Cloudflare = commits 1, 3, 5 (partly), 6; minimal for a restricted Worker executor = 2, 4; optional Cloudflare-specific = 7; **not justified** = `Spawner` trait, `PlatformService` generalization, new crates, a Cloudflare flavor.

---

## 6. Runtime compatibility and capability-validation results

### 6.1 The four failing EIPs and everything else the audit found

Audit (`evidence/phase2/exec-primitives.md`, source-level, per-EIP observable contracts with file:line) **[V]** found more than four. Compile-time panics: `throttle` (`Instant::now` in `RateLimiter::new`), `resequence` (`tokio::spawn` in its constructor). Everything else panics at first call: `delay`, parallel `split`/`multicast`/`recipient_list`, YAML `scatter_gather`, every `aggregate` (spawn in `poll_ready`), `dynamic_router` (unconditional `Instant::now`), `date:now`, **error-handler redelivery (`sleep(0)` even with zero delay, so any route with `on_exception` retry panics on its first failure)**, and the circuit breaker on its first trip.

### 6.2 Fixes, each chosen to avoid a new abstraction

| Primitive | Fix | Native behaviour | Evidence |
|---|---|---|---|
| `Instant::now`, `SystemTime::now`, `sleep`, `timeout` at ~12 sites (delay, throttle, circuit breaker, dynamic router, error-handler sleep, multicast timeout, Simple `date:`) | `camel_api::clock`: on native a `pub use` of std/tokio, on wasm32 `web-time` for clocks and `gloo-timers` for sleeping | bit-identical (re-export) | processor 978 tests + language-simple 277 tests pass **[RUN]** |
| `tokio::spawn`/`JoinSet` in parallel split, multicast, recipient list | `BranchSet`: `JoinSet` when a Tokio runtime is ambient, `FuturesUnordered` on the calling task otherwise | identical (always inside a runtime) | contract tests below **[RUN]** |

**A negative result worth recording**: the first clock shim used `wasmtimer` (already in `Cargo.lock`). In workerd the 300 ms upstream timeout **never fired** (the call returned after the upstream's 5 s sleep). A timer that re-checks `performance.now()` waits on a clock that Workers advance only on I/O. `gloo-timers` (plain `setTimeout`) fires correctly. The shim therefore does not build sleeping on clock arithmetic. A second finding: `gloo-timers`' future is `!Send`, so the Worker `sleep` is a **local task bridged by a `oneshot`** (also the pattern of section 7).

### 6.3 Cooperative parallel contracts [RUN]

`crates/camel-processor/tests/cooperative_branches.rs` runs every case in both modes (no ambient runtime and a Tokio runtime) and asserts the same contract: fragment-order aggregation when later fragments finish first; real overlap of branches (not sequential); `parallel_limit` bounds concurrency and still saturates it; failure propagation with all fragments having run (no abrupt abort); `stop_on_exception=false` reports the last failure; lowest-index Stop wins; multicast ordering, bound and failure; **cancel-on-drop** of in-flight branches. 10 tests, both modes, green.

Documented, not hidden, differences in cooperative mode: branches inherit the caller's task-locals (the cancel token) where spawned tasks do not; no preemption or CPU parallelism (the parallelism today is I/O concurrency only); a panicking branch unwinds through the caller instead of becoming a `JoinError` (moot on wasm, where panic aborts the instance). Nothing was silently replaced by sequential execution; `max concurrency`, ordering and early termination are asserted.

Parallel work in this code base is **concurrent async I/O, never CPU parallelism** [V from the audit: branch bodies are producers/endpoints/sub-pipelines].

### 6.4 Capability-aware validation (`camel_core::route_capability`)

Design: an `ExecutionProfile` is data (capability -> available or (`Unavailability`, reason)). `validate_route_capabilities(&RouteDefinition, &ExecutionProfile)` walks the route and returns every violation with a path. It runs inside `DefaultRouteController::compile_route_impl` (so every compile path, including staging and hot reload, enforces it) and is also callable on its own for a typed error. The default profile is `native()`, which accepts every route.

`Unavailability` carries whose limit it is, as asked: `AbsentFromTarget`, `AbsentFromBackend`, `NotConfigured` (deployment), `GuaranteeNotPreserved`. Capabilities: `MonotonicClock`, `WallClock`, `AsyncSleep`, `ParallelBranches`, `DetachedTasks`, `BackgroundTasks`, `BlockingExecution`, `SharedState`, `OutOfProcess`, `Transactions`, `DynamicDispatch`, `OpaqueStep`, plus `Requirement::Component(scheme)` against an optional scheme allowlist. The `BuilderStep` match has **no catch-all arm** (same discipline as `transacted_walk` and the unit-tier walk), so a new step variant is a compile error, not an unchecked step.

Reuse: it follows the existing `walk_steps` / `transacted_walk` shape and the ADR-0064 lean-set precedent ("closed set, dynamic dispatch forces the full tier"); it **does not** reuse `ComponentCapabilities` (that describes what a component *provides*, not what an environment *lacks*) and does not use bundle machinery (a bundle is a link-time closure; this is a run-time host question).

Coverage **[RUN]** (`camel-core/tests/route_capability.rs` 10 tests; `camel-dsl/tests/route_capability_yaml.rs` 6 tests; `camel-cf-spike/tests/gateway.rs`):
nested `split/loop/choice/filter/do_try`; error handlers (retry -> `AsyncSleep`, DLC and `handled_by` -> component); circuit breaker (clock + shared state + **fallback steps walked**); routes from **templates** (validated after expansion); `scatter_gather`; `wire_tap`, `aggregate`, `resequence`; `recipient_list`/`routing_slip`/`dynamic_router` as `DynamicDispatch`; script languages (`rhai`/`js`/`minijinja` -> `BlockingExecution`) and Simple `date:` (-> `WallClock`); cache/idempotent/claim-check (-> `SharedState`, `GuaranteeNotPreserved`); `to: http://169.254.169.254/...` rejected as `NotConfigured`; compile path rejects with the diagnostic naming profile and path; native controller compiles the same route unchanged.

**The four EIPs under a profile that lacks their capabilities are rejected at load** (`the_four_panicking_eips_are_rejected_when_their_capabilities_are_missing`), and run under the Worker profile (below).

**Known hole, measured [RUN]**: the first run of the shipped YAML against the strict profile was rejected, with a precise reason: the DSL lowers `marshal`, `unmarshal`, `set_body` literals, content negotiation and stream cache into `BuilderStep::Processor(OpaqueProcessor)`, which cannot be inspected. The Worker profile therefore calls `.with(OpaqueStep)`: **accepted because YAML is the only authoring path there and lowering is the only source of pre-built processors**, a Rust-built route with closures would be rejected by a host that left it unavailable. The cost: those lowered processors are not individually classified (e.g. a lowered step that needed a capability would escape). Proper fix **[HYP]**: let `OpaqueProcessor` carry declared requirements (tuple-struct change, ~30 construction sites) or classify at the DSL lowering seam. Listed as a blocker below.

### 6.5 What runs in workerd (runtime table) [RUN]

| Route / feature | Phase I | Phase II |
|---|---|---|
| choice, filter, set_header/body, marshal/unmarshal, sequential split/multicast | works | works (unchanged) |
| `delay` (150 ms) | panic | **works** (>= 140 ms) |
| `throttle` (2/s, delay strategy) | panic at compile | **works** when the host accepts per-instance state; 5 calls took 1.56 s (calls 3-5 delayed ~490 ms each) |
| parallel `split` | panic | **works**, ordered aggregate |
| parallel `multicast`, `scatter_gather` | panic | **works** |
| `wire_tap`, `aggregate`, `resequence`, `circuit_breaker` state | panic | **rejected at load** (`DetachedTasks` / `BackgroundTasks` / `SharedState`) |

---

## 7. Send-wrapper safety assessment

Full audit (source quotes, upstream issue tracking): `evidence/phase2/send-wrapper-audit.md`.

**Verified facts [V]** (`worker` 0.9.0, `wasm-bindgen` 0.2.130):

- `worker::send::{SendFuture<F>, SendWrapper<T>}` are `unsafe impl Send + Sync` with **no bounds, no thread-id check, no `atomics` guard, no `cfg(target_arch)`**. `#[worker::send]` expands to `SendFuture::new(async { .. }).await`: it contains no `unsafe` token, so `#![forbid(unsafe_code)]` still compiles (probe).
- `worker` has ~40 unconditional `unsafe impl Send/Sync` (`Env`, `Context`, `Request`, `KvStore`, ...). They compile on native; `SendWrapper<Rc<_>>: Send` there. `wasm-bindgen` makes `JsValue: Send + Sync` only `#[cfg(not(target_feature = "atomics"))]`; only `JsFuture` (an `Rc`) stays `!Send`.
- Soundness requires single-threaded Wasm without the `atomics` target feature (true on Workers today), and that the wrapped value is genuinely thread-confined (a project obligation). Nothing in the crate guards either. A wrapped JS object stored in a global and reused by a later request fails with a **runtime error** (`Cannot perform I/O on behalf of a different request`), not memory unsafety, as long as the first condition holds.
- Upstream is unsettled: workers-rs PR #861 (drop the wrappers, `JsValue` is `Send`) and #784 (make `SendFuture::new` `unsafe`) are both open.
- The repository has **no gate that would catch a dependency's `unsafe impl Send`** (`lint-unsafe-safety` is lexical, workspace-only) and already has 6 project-authored `unsafe impl Send/Sync` in `camel-language-xpath`. So "no project `unsafe impl`" is a goal for this change, not an existing invariant.

**What Phase II built instead [RUN/CHK]**: no wrapper at all.

- The `Send` side of every JavaScript call owns plain data and awaits a `futures::channel::oneshot::Receiver` (which is `Send`). The `!Send` JS future (`gloo` timer, `Fetcher::fetch_request`, response stream) lives in a `wasm_bindgen_futures::spawn_local` task that also `select!`s on `tx.cancellation()`, so dropping the call future cancels the local task, which aborts the JavaScript request (`AbortOnDrop`) or clears the timer.
- `Env`, the `AbortController` and the `Fetcher` are held only inside thread-local storage and local tasks, never in a `Send` struct. The `Upstream` impl stores binding names (`BTreeSet<String>`).
- Result: `async_trait` futures stay `Send`; **no change to any public `Send`/`Sync` contract**; the project adds zero `unsafe` (grep over every new/changed file: none); it does not rely on `JsValue: Send`.

**Static confinement** [RUN]: `worker` is a `[target.'cfg(target_arch = "wasm32")'.dependencies]` entry of the spike crate, and all use of it sits in `worker_adapter.rs` (`#[cfg(target_arch = "wasm32")] mod`). `cargo tree -p camel-cf-spike` on native shows 0 `worker` crates; on wasm32 it shows `worker`, `worker-sys`, `worker-macros` only. `camel_api::clock` is the other JS-touching code (target-gated, same bridge pattern).

**Verdict.** The dependency wrapper is **not needed** for outbound HTTP, timers or cancellation. It would be sound on Workers under the stated conditions, so it remains a *fallback*, to be used only in a single adapter crate with: wasm32-only dependency, `#[cfg(target_feature = "atomics")] compile_error!`, a pinned `worker =0.9.x`, and a lint that no other crate names `worker::send`. Not classified as blocking. Cost of the chosen design: one local task per JS call and explicit cancellation plumbing (both implemented and tested).

---

## 8. HTTP egress and authentication security assessment

Full analysis (native guarantees G1-G28 with file:line, Cloudflare `fetch` semantics, six options compared): `evidence/phase2/egress-security.md`.

### 8.1 What native guarantees and what depends on DNS pinning [V]

The native `http` producer resolves DNS itself, classifies every resolved IP (`is_ssrf_blocked_ip`), pins the socket to the validated addresses, re-validates each redirect hop, re-checks credentials, bounds sizes and times. The pinning and per-hop re-resolution (G6-G8, G11) **cannot be reproduced over `fetch()`**: DNS resolves inside Cloudflare, the Worker sees only the hostname string. Worth noting, native weaknesses surfaced by the review: exchange-supplied `CamelHttpUri` is unfenced unless `allowedUriHosts` is set and endpoint credentials ride along; native SSRF validation is run-time only (no load-time URL check).

### 8.2 Options and result

| Option | Attack surface | Residual / disclosure | Status |
|---|---|---|---|
| Static operator-authored `https://` URL | host fixed at load; DNS compromise or takeover of the configured name still redirects | **designed, not built** | next step |
| Exact origin allowlist + exchange path | path grammar, normalization | needs the path grammar re-checked per request | not built |
| **Service Binding** | no public network, no URL, no DNS; attacker influences only body/headers within the allowlist | none for DNS/SSRF; same-account Workers only | **built and tested** |
| Trusted egress gateway Worker | policy concentrated in one Worker | operational burden | design only |
| Platform egress restrictions | private-IP blocking for `fetch` is **not documented** [DOC], only for TCP `connect()` | cannot be relied on | rejected as a guarantee |
| Native parity | DNS pinning unavailable | impossible | **rejected** |

A hostname allowlist is **not** a substitute for DNS-level protection and the contract must say so (a DNS-rebinding scenario is described in the evidence file).

### 8.3 `cfbinding:` contract (worker-egress-v0) [RUN]

Implemented in `crates/camel-cf-spike/src/egress.rs`; load-time checks and run-time behaviour verified natively and in workerd:

- Destination = `cfbinding:NAME?path=/fixed` where `NAME` matches `^[A-Z][A-Z0-9_]*$` **and exists as a binding** (checked at endpoint creation, so a typo fails the route), and the path is `[A-Za-z0-9-._~/]` with no dot/empty segments, no `%`, no query/fragment. Unknown options (`followRedirects`, `proxy`, TLS...) are rejected; duplicates rejected; method and timeout bounded (`timeoutMs` 1..30000, mandatory deadline).
- **Exchange data cannot choose the destination**: `CamelHttpUri`/`CamelHttpPath`/`CamelHttpQuery` and `x-forwarded-*` request headers are ignored (tested), and `Camel*` request headers are dropped at ingress.
- Headers: allowlist `content-type, accept, accept-language`; **`Authorization` is never forwarded** (verified in workerd by the fixture: `lastHeaders` has no `authorization`).
- **Redirects refused** (`redirect: "manual"`, any 3xx -> error). **Response cap** (`Content-Length` pre-check plus a running cap on the stream; oversized -> 502). **Request cap**. **Mandatory deadline**; on expiry the JS request is aborted (the fixture observed the abort).
- Error projection: upstream 5xx/409/redirect/oversize all return a generic `502 upstream_failure`; **no upstream body or detail reaches the client** (fixture bodies contain the marker `SECRET`; tests assert absence). Timeout -> `504 upstream_timeout`.

Differences from native, to be disclosed in any documentation: no private-IP or DNS-rebinding protection (not applicable to bindings; **applicable and unsolved for a static URL**); no custom CA, `insecure`, proxy, or cleartext consent flow; TLS is the platform's.

### 8.4 Authentication and isolation (section 9 of the prompt) [RUN]

- Ingress runs the **real ADR-0061 kernel**: `compile_route_security_plan` (now re-exported from `camel-core`, one line), `extract_token_multi`, `kernel_authenticate`, `install_carrier`, `enforce_dispatch`, and the compiled pipeline's own `SecurityPolicyLayer` authorizes by role. Tests: no credential 401; bad token 401; reader role 403; writer 200; public route 200; the upstream is never contacted for denied requests.
- Principal comes from operator secrets (`CREDENTIALS` binding, `StaticTokenAuthenticator`), never from the request. The credential and `Cookie` do not become exchange headers; `Camel*` request headers are stripped (ADR-0032).
- Errors: generic code and message only; `Business.message` and causes stay server-side (the adapter logs the diagnostic with `console_error!`).
- **Platform identity is not application identity**: Cloudflare Access/zero-trust in front of the Worker authenticates *callers* of the Worker; it does not map to Camel principals or roles. Not tested, not assumed.
- Concurrency: **300 parallel requests** across 3 principals and unique bodies in workerd: 0 mismatches (each writer response carries its own marker, every reader is 403); native test: 200 tasks on 4 threads, 0 mixing. Global state = the compiled `BoxProcessor` cache, which holds only Rust data; no mutable interpreter state is shared (Simple/jsonpath are stateless).
- **ADR-0061 gap**: the five kernel transports are http/ws/grpc/mcp/wasm. A Worker fetch handler is an HTTP edge, so it reuses `TransportId::Http` with unchanged semantics, but the ADR enumerates transports; it needs an amendment before this is a supported path.

---

## 9. Cancellation and lifecycle findings [RUN]

Caller-driven cancellation in Camel today: ADR-0043 per-start `task_local!` cancel token checked between steps; consumers cancel on shutdown. A Worker has no start/stop: the lifecycle is the request.

| Question | Finding |
|---|---|
| Is client disconnect observable? | **Yes**: `Request::signal()` (workers-rs 0.9.0) fires `abort`; default on for compat date >= 2026-11-17 [DOC]. A one-shot listener turns it into a future. |
| Does it propagate through the pipeline? | **Yes**: the gateway `select`s the pipeline against it and **drops the pipeline future**, which cancels every await point beneath (this is the cooperative-cancellation primitive Rust already has; ADR-0043's token is not needed here). |
| Can an outbound `fetch` be aborted? | **Yes**: dropping the call future drops the oneshot receiver, the local task sees `cancellation()`, `AbortController.abort()` runs. Verified end to end: client abort -> pipeline dropped -> service-binding request aborted -> **the fixture's `request.signal` fired** (needs `request_signal_passthrough`). |
| Timeouts | The deadline aborts the in-flight request too (fixture observed 1 abort for 1 timeout). |
| After the caller disappears | Nothing of the exchange outlives the request in this design (no detached tasks: `wire_tap` and friends are rejected). |
| `waitUntil` | Not used. It would extend life to 30 s [DOC] but would turn a rejected capability (`DetachedTasks`) into a weaker one (cancellable at platform discretion, no drain). Recommended: keep `DetachedTasks` unavailable. |
| Forced isolate termination | **Not preservable.** A panic or limit hit aborts the instance; in-flight work is lost and the shim re-instantiates (Phase I observed recovery). No cleanup is promised, and none should be documented. |
| Platform limits and cleanup | CPU (30 s default, 10 ms free [DOC]), memory (128 MB), 6 connections per request: not measured here **[UNV]**. |

Caveat: the local task spawned with `spawn_local` is not tied to `waitUntil`; the runtime may cancel it when the invocation ends, which is exactly the desired behaviour for an abandoned call.

---

## 10. Stateful EIP compatibility analysis

Full table and Cloudflare doc citations: `evidence/phase2/storage-semantics.md`. Phase II implemented **no** stateful support, as instructed; this is the analysis.

**Existing contracts that matter [V]**: `IdempotentRepository` (ADR-0023/0099: atomic `add -> bool`, `Err` on unknown outcome, no re-issue after a transport error, rollback set `pending`/`in_flight` held **in process memory**); `CacheRepository` (in-band expiry, GC-only server TTL, default-`Err` `invalidate_prefix`); `ClaimCheckRepository` (atomic `get_and_remove`, LIFO `push/pop`, payload-bearing); aggregator and resequencer (**no port**: state lives inside the segments); leadership (`LeadershipService` + ADR-0035 epoch).

| Contract | KV | R2 | D1 | Durable Object | Queues |
|---|---|---|---|---|---|
| Idempotent reservation (atomic add, Err on ambiguity) | **cannot** (no CAS; stale reads up to 60 s; cached negatives) | restricted (`If-None-Match: *` atomic create-once [DOC]; ambiguous writes must be `Err`, ADR-0063 D7) | restricted (conditional statement atomic; one clock) | **exact**, but a network hop | cannot |
| Cache get/set/TTL | restricted: natural fit, stale-after-invalidate window | restricted | restricted | exact | cannot |
| Claim check | cannot (`get_and_remove`/`pop`) | restricted (`get_and_remove` needs a two-phase marker) | restricted (2 MB rows) | exact | cannot |
| Aggregate state | cannot | restricted (1 write/s/key) | restricted | **best fit** (actor + alarm), **but needs a new contract + `Exchange` serialization** | cannot |
| Resequencer buffer | cannot | cannot/restricted | restricted | restricted (alarm + push channel) | cannot (no ordering) |
| Leadership lease + epoch | cannot | CAS lease possible, needs a holder renewal loop | conditional UPDATE | legitimate **authority** | cannot |

Conclusions:

1. **Existing ports are enough for idempotent, cache and claim-check on R2/D1/DO**; KV is excluded *by contract*, not API shape (usable only for a cache with a documented relaxed-consistency mode). They belong in a `crates/services/` repository provider (ADR-0063 shape), registered by name.
2. **One gap no provider can close**: the ADR-0099 pending/in-flight rollback set is process memory, so on an evictable host a failed rollback is forgotten, reopening hazard 1. It needs a new contract (persist pending rollbacks or push reserve/rollback into the provider) and affects any restartable host, K8s pods included.
3. **Aggregate and resequencer have no port**: a new contract plus serialization, plus an execution environment that can wake (alarms). Not a drop-in.
4. **A Durable Object lease is a legitimate `LeadershipService` authority for a long-lived holder, not a K8s Lease equivalent**: the holder must still self-fence on its own deadline (a partitioned holder cannot hear the DO), the DO fences only its own storage, and a Worker isolate cannot be the holder (no renewal loop outside a request; `waitUntil` <= 30 s, cron at minute granularity).
5. **Provider vs environment**: storage providers (KV/R2/D1/DO) and the execution environment (Worker) are independent choices; a native process can use R2 over HTTP, a Worker can use a binding. Do not couple them.
6. Transacted blocks (ADR-0101) need interactive transactions; D1 offers only `batch()`. No Cloudflare store implements them (Hyperdrive/Postgres not researched, **[UNV]**).

The capability profile already says this honestly: stateful steps are `SharedState`/`BackgroundTasks` capabilities that the Worker profile does **not** provide (`GuaranteeNotPreserved`), and a deployment that accepts per-instance state must say so explicitly (`.with(SharedState)`), as the throttle demonstration does.

---

## 11. End-to-end demonstration results

Setup: `wrangler dev --local` (no account) runs two Workers: the Camel gateway (`camel-cf-spike`, 8.77 MB wasm, YAML routes embedded with `include_str!`) and a JavaScript upstream double (`fixture/`) bound as a **Service Binding**. Route `create-order` (YAML, `crates/camel-cf-spike/routes.yaml`):

`http://worker/orders` -> `security_policy: roles: [order-writer]` -> `unmarshal json` -> `filter ${body.amount} <= 0` -> `throw INVALID_AMOUNT (validation)` -> `choice ${body.tier} == 'gold'` -> `marshal json` -> `to cfbinding:UPSTREAM?path=/priority-orders|/orders&timeoutMs=1000` -> `set_body simple '{"accepted":true,"upstream":${body}}'` -> `set_header Content-Type`.

The pipeline is the **real compiled Camel pipeline** (`DefaultRouteController::compile_route_definition`); the Worker only converts request/response, runs the kernel, and implements the transport of `cfbinding`. Phase I's hand-built handler is gone.

`node probes/e2e.mjs` **[RUN]: 20/20 pass**, scenarios:

| Scenario | Result |
|---|---|
| success | 200, body transformed, upstream echo carried |
| credential / header hygiene | `Authorization` not forwarded; only allowlisted headers cross |
| conditional routing | gold tier hits `/priority-orders` |
| invalid request (amount 0) | **422 `INVALID_AMOUNT`**, upstream never contacted (business error) |
| malformed JSON | 400 |
| no credential / bad credential / wrong role | 401 / 401 / 403 |
| public route, method restriction, unknown route | 200 / 405 / 404 |
| upstream 500, 409, 302, oversized body | 502 `upstream_failure`, no upstream detail leaked |
| upstream timeout (300 ms deadline) | **504** within the deadline; upstream observed the abort |
| client abort mid-flight | pipeline dropped; **upstream observed the abort** |
| 300 concurrent requests, 3 principals | 0 cross-talk |
| unsupported route capability | rejected at load (typed `CapabilityError`), native test `unsupported_routes_are_rejected_at_load_with_typed_errors` |

`node probes/eips.mjs` **[RUN]: 4/4**: delay, parallel split, parallel multicast, throttle.

Native tests of the same `Gateway` (`crates/camel-cf-spike/tests/gateway.rs`, 11 tests): everything above except the workerd specifics, plus hostile `cfbinding:` URIs rejected at load.

Limits of the demonstration: the upstream is a local JavaScript Worker; no `fetch` to an internet host, no static-URL egress, no JWT validation (the JWT validator compiles for wasm32 but was not run), no `${env:}` interpolation (the std environment is empty on wasm32; the adapter reads Worker `Env` secrets directly).

---

## 12. Native and MUSL regression evidence

All commands ran on the Phase II tree (`spike/cf-workers-p2`) in the experimental worktree, with the repository's own definitions (`AGENTS.md` quality gates and component lanes). No gate was modified or weakened; the two golden/ratchet gates that moved are discussed below. Build outputs lived in `/home/shared/cf-spike` (an earlier attempt that used `/tmp` filled `/` and was cleaned up).

**Quality gates**

| Gate | Result |
|---|---|
| `cargo fmt --check --all` | pass (the new files were formatted first) |
| `cargo clippy` x4 (workspace all-features/all-targets `-D warnings` without cli/kafka/keycloak/wasm-policy; kafka; `camel-cli`; `camel-cli --no-default-features --features flavor-regular,exec --all-targets`) | pass x4 |
| `cargo xtask` lints: unwrap, glob-imports, unsafe-safety, missing-docs-ratchet, secrets, single-source, non-exhaustive, log-levels, log-redaction, cancel-tokens, test-sleep, no-free-port, no-raw-http-test-server, no-env-mutation-unguarded, unbounded-wait, ignore, publish-cycles, publish-registration, component-deps, gate-forwarding, gate-parity, no-deprecated, context-citations, metric-labels | pass; **two failed on first run and were fixed in code**: `lint-unwrap` (an `.expect` in the spike gateway) and the docs ratchet (`camel-core` +10 undocumented public items in `route_capability`; documented, now below baseline) |
| `cargo xtask schema --check` | pass |
| `bash scripts/gates-lanes-test.sh` | 50/50 |
| `RUSTDOCFLAGS=-D warnings cargo doc` for the CI crate list | pass after fixing one intra-doc link that pointed at a feature-gated type (commit 9); also pass with `--features tls` |
| `cargo check --workspace --all-targets` (no kafka crate, no bench) | pass at commits 1 and 3 and at the tip |
| `lint-commits`, `doc-guide-test`, `cargo-audit` | **not run** (network / no docs changed) |

**Tests** (`cargo test`, per crate, tip tree; passed / failed / ignored summed over all test binaries of the crate):

| Crate | Result |
|---|---|
| `camel-api` | 839 passed, 1 failed -> **a doctest** needing `rt-multi-thread`; fixed (commit 10), doctests 12 passed |
| `camel-auth` (with its `remote` dev self-dependency) | 228 / 0 |
| `camel-component-api` | 181 / 0 (5 ignored) |
| `camel-language-simple` | 330 / 0 |
| `camel-dsl` | 1264 / 0 (2 ignored) |
| `camel-core` (+ `hexagonal_architecture_boundaries_test` lane) | 1323 / 0 and 33 / 0 |
| `camel-config` | 557 / 0 |
| `camel-processor` | 1013 / 0 (includes the 10 cooperative-mode contract tests) |
| `camel-bundles` (+ `--features security`) | 32 / 0 and 58 / 0 |
| `camel-component-ws`, `-grpc`, `-cxf`, `-mcp`, `-keycloak` | 195, 258, 274, 308, 108 / 0 |
| `camel-component-http` | first run **failed to compile its tests** (`rt-multi-thread`); fixed (commit 10); rerun: all pass |
| `camel-builder` | pass |
| `cargo test --workspace --doc` (no kafka, no bench) | pass |
| `camel-cli` regular lane (`--no-default-features --features flavor-regular,exec --no-fail-fast`) | 1014 passed, **1 failed: `feature_profiles::default_closure_matches_golden`**. The drift was exactly the loss of tokio `full`/`parking_lot` plus the two new features; after the binary opted into `full` the only drift left was `camel-auth feature "remote"` and `camel-component-api feature "tls"`, added to the golden (commit 11). 20/20 pass. |
| `camel-test --features integration-tests --no-run` | compiles |
| `camel-cf-spike` | 14 / 0 (3 egress + 11 gateway) |

Three real regressions were found by the gates, not by compilation: the doctest, the http tests, and the closure golden. All three are explained by dropping `full`; none is a behavioural change of the engine.

**MUSL and linking** [RUN]: `cargo build -p camel-cli --release --target x86_64-unknown-linux-musl` (the CI invocation, regular flavor, Nix `x86_64-unknown-linux-musl-gcc`) succeeded in 7 m 27 s. `file`: *ELF 64-bit, x86-64, **static-pie linked**, stripped*; `ldd`: *statically linked*; `readelf -d`: no `NEEDED` entry. The binary runs (`camel 0.71.0 (regular)`). Size 113,421,008 bytes versus 113,289,936 bytes (+131,072 B, +0.12 % for Phase II) for the baseline `6c201ce71` built the same way (also static-pie, stripped). **No new dynamic-linking requirement.**

**Dependency closure** [RUN]: native crate counts (`cargo tree -p X -e normal`, deduplicated): `camel-processor` 241 -> 212, `camel-core` 270 -> 242, `camel-dsl` 272 -> 244, `camel-api` 81 -> 72.

**Not run / partial coverage (explicit)**: slim and full flavor builds and tests, aarch64 musl, macOS/Windows targets; the Docker/testcontainers lanes (`GATES_LANES=all`: sql, redis, kafka, jms, rabbitmq, mail, opensearch, kubernetes...); the per-crate tests of components that only had a manifest-level change (`camel-sql`, `camel-redis`, `camel-jms`, `camel-kafka`, `camel-otel`, ...), which were compile-checked with `--all-targets` and `clippy` but not executed; `camel compile` was not exercised beyond the `camel-cli` tests that cover it; the wasm lanes. The full `cargo test --workspace` was not run.

---

## 13. Performance measurements and limitations

All numbers are from **local workerd under `wrangler dev --local`** on a development machine, one process pair per measurement. They are not Cloudflare guarantees and must not be extrapolated; each item that needs a real deployment is marked **[needs deployment]**.

| Measure | Phase I (`REPORT.md`) | Phase II |
|---|---|---|
| wasm module, raw | 8,840,200 B | 8,773,147 B |
| wasm module, gzip -9 | 2,666,938 B | 2,809,088 B (more content: jsonpath, auth kernel, capability walk, gateway) |
| Official size limit [DOC] | 64 MiB uncompressed (both plans) | same |
| wasm32 dependency closure of the Worker crate | 290 crates | 298 crates (adds `futures`, `gloo-timers`, `wasm-bindgen-futures`, jsonpath...) |
| Native/ring/aws-lc/rustls/reqwest/hyper/mio in that closure | present in the engine closure at baseline | none |
| First request after process start (instantiate + parse YAML + compile 6 routes + build gateway + run) | 28 ms (first `classify`, lazy per-route compile, no auth) | **40-61 ms**, 5 fresh processes (61, 45, 42, 42, 40 ms) |
| Second `/health` | n/a | 7-25 ms (loopback + wrangler noise) |
| First authenticated `/orders` (with service-binding call) | n/a | 17-28 ms |
| Startup limit [DOC] | 1 s | 1 s: well within, **[needs deployment]** |

Warm throughput and CPU, `probes/perf.mjs`, 1000 sequential requests after 50 warm-up, workerd CPU taken from `/proc/<pid>/stat` of the workerd processes started by our `wrangler dev` instances (includes workerd's own networking and the wrangler proxy, so it is an **upper bound**):

| Request | p50 | p90 | p99 | workerd CPU / request |
|---|---|---|---|---|
| JS fixture echo (baseline: no wasm, no Camel) | 6.1 ms | 6.9 ms | 10.2 ms | 2.24 ms |
| gateway `GET /health` (public route, Camel pipeline) | 6.0 ms | 6.7 ms | 10.6 ms | 2.35 ms |
| gateway `POST /orders` (auth + unmarshal + filter + choice + marshal + service-binding call + set_body) | 23.3 ms | 39.2 ms | 65.0 ms | 5.11 ms |

Reading: a Camel pipeline request on a public route costs about **0.1 ms of CPU more than a trivial JS Worker** in this setup; the full authenticated request includes a second hop through the local service-binding proxy (the fixture), which accounts for most of the extra latency and about 2.2 ms of CPU. **Wall-clock latency is dominated by wrangler/loopback and by the binding hop, not by CPU.** The wasm CPU cost per request is therefore below what this method can resolve; the real isolate CPU time (the 30 s default / 10 ms free limit [DOC]) **[needs deployment]**.

Concurrency: 300 parallel mixed-principal requests complete in ~0.6 s with 0 cross-talk; the throttle demonstration (2 requests/s, delay strategy) delays calls 3-5 by ~0.5 s each as designed.

Memory: 6 workerd processes (3 gateway instances, 3 fixtures) read 991 MB RSS before load and 1165 MB after 3000 requests; this is shared V8/workerd baseline plus caches and **cannot be attributed to one isolate**. The 128 MB per-isolate limit [DOC] **[needs deployment]**.

Not measured: parse and compile time of the YAML in isolation, per-request memory, CPU of a CPU-bound route, cold start on Cloudflare's edge, behaviour at the 128 MB / CPU limits, and any comparison with a native run of the same route.

---

## 14. Proposed incremental implementation plan with acceptance gates

Order is by independent value; each step is mergeable alone.

1. **Tokio feature hygiene** (commit 1). Gate: `cargo check --workspace --all-targets`, `lint-gate-forwarding`, `lint-gate-parity`, kernel crates compile for `wasm32-unknown-unknown`. Open question for review: keep 100 examples on `full` or give them exact features.
2. **`remote` / `tls` feature separation** (commit 3) plus `camel_api` entropy deps (2). Gate: all component lanes in `AGENTS.md` for http/ws/grpc/cxf/mcp/keycloak/bundles/test, MUSL build, `cargo tree` shows no reqwest/rustls in `camel-processor`, `camel-auth` contract tests unchanged.
3. **`camel_api::clock`** (4). Gate: processor/language-simple tests; add a lint that `Instant::now`/`SystemTime::now`/`tokio::time::sleep` do not appear on the compile/exec path outside `clock` (the audit list is the seed).
4. **`BranchSet`** (5). Gate: the contract tests in both modes; decide whether native should offer an explicit knob (today the mode follows the ambient runtime).
5. **Capability validation** (6) with ADR and spec. Gates: typed rejection tests for every step variant; **resolve the `OpaqueStep` hole** (declared requirements on opaque processors) before the Worker profile stops calling `.with(OpaqueStep)`; wire `camel lint --profile worker` and `camel test`.
6. **Worker adapter as a separate artifact** (7), only after 1-5. A generated wrapper crate (`worker-build`) embedding the document store and a `Camel.toml`; **no `camel compile` change, no new flavor** in the first release. Gates: workerd smoke suite in CI (`probes/*.mjs` become tests), `cargo check -p <adapter> --target wasm32-unknown-unknown` lane, pinned `worker`/`wasm-bindgen`, ADR-0061 amendment, secrets only through `Env`.
7. **Static `https://` egress** (option 1) only with the disclosure text and a production verification of the `fetch` private-address behaviour. Until then Service Binding only.
8. **Storage providers** only on demand and each with its own ADR (R2/D1/DO idempotent and cache first); aggregate/resequencer need new contracts first.

Do not publish crates, add a flavor, or describe Workers as supported before gates 1-6 pass and a real deployment has been measured.

---

## 15. Remaining blockers and unresolved architectural decisions

Blocking for any public claim:

1. **`OpaqueStep` classification** (section 6.4). Until opaque processors carry declared requirements, "unknown capabilities cannot bypass validation" is only true for hosts that leave `OpaqueStep` unavailable (which excludes YAML).
2. **Production behaviour of `fetch` and Service Bindings** (private-address handling, `request_signal_passthrough` semantics, subrequest limits) is **[UNV]**; only workerd was used.
3. **CPU budget**: an 8.8 MB module and per-request CPU on the real platform are unmeasured; the 10 ms free-plan limit may be too small. A paid plan (30 s default) is assumed.
4. **ADR-0061** must name the Worker edge; **ADR-0075** must say the artifact is not a native executable + trailer.
5. **Clock semantics**: on Workers `Date.now()`/`performance.now()` advance only on I/O. `throttle` refill, circuit-breaker windows and any elapsed-time measurement are coarse; `wasmtimer`-style timers are unusable. Needs a documented contract per step.
6. **Per-instance state**: rate limits, breaker state, idempotent/cache/aggregate state are per isolate and evictable. The profile rejects them by default; a deployment accepting them must say so.

Architectural decisions still open for the maintainers: whether native should expose the cooperative mode explicitly rather than by ambient runtime; whether `ExecutionProfile` becomes user-visible (`camel lint --profile`, `camel test`); whether to give `OpaqueProcessor` declared requirements (tuple-struct change) or classify at the DSL seam; where the Worker adapter lives (a `crates/platforms/`-style directory is *not* appropriate: it is not a `PlatformService`); whether to pursue a DO lease provider at all.

Open items from the prompt that were **not done**: native `camel compile`/artifact tests (no change touched them, but they were not run); slim/full flavor builds (only regular + the workspace check); the Docker/bridge lanes; any measurement on Cloudflare; JWT validation in workerd; `${env:}` mapping; the static-URL egress implementation.

---

## 16. Updated questions for the requester of issue #77

1. Is **Service-Binding-only egress** acceptable for the first version (calling other Workers you own), or do you need to call arbitrary public HTTPS APIs? The latter needs the static-URL contract and an explicit security disclosure.
2. Which authentication do you need at the edge: static bearer tokens from Worker secrets (what exists), JWT with a fixed JWKS, or remote JWKS/introspection? (The last needs an `fetch`-based provider.)
3. Do you need `delay`/`throttle`/`circuit_breaker` with **global** semantics, or are per-isolate semantics acceptable? (They are per isolate today.)
4. Do you need state across requests (dedup, aggregation, ordering)? If yes: KV, R2, D1 or Durable Objects, and is eventual consistency acceptable for any of it?
5. Do you need consumers (cron, queues, WebSocket) or only request/response?
6. Is a ~9 MB module acceptable, and which Cloudflare plan will you run on (the free plan's 10 ms CPU limit is likely too small)?
7. Would calling the pipeline from an **existing Worker you write** (library embedding) satisfy you, instead of a generated Worker?

---

## Appendix A. Proposed ADR material (only what the findings justify)

1. **ADR: Execution capability profiles and load-time route validation.** Decision: a host declares an `ExecutionProfile`; routes needing an unavailable capability fail to compile with a typed error; the default profile is native and accepts everything; `BuilderStep` is walked exhaustively; unknown/opaque/dynamic steps are requirements, not exemptions. Consequences: new `BuilderStep` variants must classify themselves; `OpaqueProcessor` needs declared requirements. Rejects: a `Spawn`/`Clock` trait, a platform generalization.
2. **ADR amendment: ADR-0061** to list a host-specific HTTP edge (Worker fetch handler) as a kernel transport using `TransportId::Http`, with the rule that the edge must call `kernel_authenticate` + `enforce_dispatch` and strip `Camel*` headers.
3. **ADR: Worker egress contract v0** (section 8.3), including the disclosure text and the explicit statement that DNS-level SSRF protection is absent.
4. **Send-confinement policy**: prefer local-task bridging; a dependency wrapper only in one wasm32-only crate with the `atomics` guard and a lint.

## Appendix B. Reproduction

```
# toolchain (wasm32-unknown-unknown + musl) from the repo lock
nix build --impure --extra-experimental-features 'nix-command flakes' --expr '
  let flake = builtins.getFlake "<repo>"; pkgs = import flake.inputs.nixpkgs {system="x86_64-linux"; overlays=[(import flake.inputs.rust-overlay)];};
  in pkgs.rust-bin.stable.latest.default.override {targets=["wasm32-unknown-unknown" "x86_64-unknown-linux-musl"];}' --out-link rust
export PATH=$PWD/rust/bin:$PATH
# kernel compiles for wasm32 (note the rustflag for getrandom)
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-api -p camel-processor -p camel-core -p camel-dsl -p camel-auth -p camel-component-api --target wasm32-unknown-unknown
# native tests of the new pieces
cargo test -p camel-processor --test cooperative_branches
cargo test -p camel-core --test route_capability
cargo test -p camel-dsl --test route_capability_yaml
cargo test -p camel-cf-spike
# Worker
cd crates/camel-cf-spike && worker-build --release
npx wrangler dev --local -c fixture/wrangler.toml --port 8788 &
npx wrangler dev --local -c wrangler.run.toml --port 8787 &      # needs .dev.vars (see below)
npx wrangler dev --local -c wrangler.throttle.toml --port 8789 &
node probes/e2e.mjs; node probes/eips.mjs; node probes/perf.mjs
# .dev.vars (git-ignored; copy .dev.vars.example): CREDENTIALS=[{"token":"writer-token","subject":"alice","roles":["order-writer"]},...]
```

Evidence files copied under `evidence/phase2/` (platform map, execution-primitive audit, Send audit, storage semantics, egress security, hygiene script, probe logs).
