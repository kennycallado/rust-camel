# Platform bounded context — map for the Cloudflare Workers hypothesis

Worktree: `cf-workers-spike` (branch `spike/cf-workers`). READ-ONLY investigation; no cargo run.
Paths are relative to the worktree root. `file:line` evidence is from the checked-out tree.

> Hypothesis under test: Cloudflare Workers fit a broader "platform" architecture next to Kubernetes.
> Result in one line: the existing `PlatformService` is a *K8s-shaped deployment-environment port bundle*
> (identity + leadership + readiness push). A Worker would not implement leadership or readiness push
> in any meaningful way; only identity/config-like data transfers. See §6.

---

## 1. Inventory of the platform bounded context

### 1.1 Port definitions (all in `crates/camel-api/src/platform.rs`; re-exported `camel-api/src/lib.rs:139-143`)

| Item | Kind | Line | Notes |
|---|---|---|---|
| `PlatformIdentity { node_id, namespace: Option, labels: HashMap }` | struct | 16-20 | `local(node_id)` ctor at 23. Doc says "In Kubernetes: pod name, namespace, labels from Downward API" (13). |
| `LeadershipEvent { StartedLeading, StoppedLeading }` | `#[non_exhaustive]` enum | 35-38 | |
| `PlatformError { LockAlreadyActive, StepDownFailed, NotAvailable, Config }` | `#[non_exhaustive]` enum | 43-52 | |
| `LeadershipHandle` | struct | 55-69 | pub `events: watch::Receiver<Option<LeadershipEvent>>`; private `is_leader: Arc<AtomicBool>`, `leader_epoch: Arc<AtomicU64>`, `cancel: CancellationToken`, `terminated: oneshot::Receiver<()>`. Public `new()` at 74 (exists because the K8s crate is separate). `step_down()` (109-119) cancels, then awaits termination with a hard 10 s `tokio::time::timeout` → `StepDownFailed`. `Drop` cancels (122-126). |
| `trait LeadershipService { async fn start(&self, lock_name) -> Result<LeadershipHandle, PlatformError> }` | trait | 130-132 | per-lock; one call = one attempt/handle |
| `trait PlatformService { identity(); readiness_gate(); leadership() }` | trait | 135-139 | Sync accessors returning `PlatformIdentity` / `Arc<dyn ReadinessGate>` / `Arc<dyn LeadershipService>`. **Not** a `Lifecycle`. No `start/stop`. |
| `trait ReadinessGate { notify_ready / notify_not_ready(reason) / notify_starting }` | async trait | 149-153 | push model; doc lists precedence (144-147) |
| `NoopLeadershipService`, `NoopPlatformService`, `NoopReadinessGate` | structs | 161, 209, 246 | defaults |

Related (not platform, but adjacent seams): `trait Lifecycle` (`camel-api/src/lifecycle.rs:41`), `HealthSource`/`AsyncHealthCheck` (`camel-api/src/health.rs`, re-export `lib.rs:122`), `ComponentContext::platform_service()` (`crates/components/camel-component-api/src/component_context.rs:82`, default impls at 115 and `runtime_observability.rs:169`).

Docs vocabulary (`crates/services/CONTEXT.md`):
- **PlatformService** = "Abstraction over the deployment environment. Provides identity and cluster-aware behavior to the Runtime (e.g., Kubernetes pod metadata, readiness signaling). _Avoid_: cloud provider, environment, infrastructure".
- **ReadinessGate** = push to the orchestrator; **HealthSource** = pull (`crates/services/CONTEXT.md`, entries "ReadinessGate"/"HealthSource").
- `docs/src/platforms/index.md:1-14`: "Platforms connect rust-camel to the deployment environment … exposes three capabilities: Identity, Leader election, Readiness gate. The default `NoopPlatformService` serves single-node deployments and tests."

### 1.2 NoopPlatformService (the implicit "standalone" platform)

- No identifier named "standalone" exists in code (grep). `NoopPlatformService` plays that role: the builder defaults to it (`crates/camel-core/src/context_builder.rs:290-292`) and config defaults to `PlatformCamelConfig::Noop` (`crates/camel-config/src/config.rs:329-334`, `#[default]` at 333; doc "Defaults to noop (always leader, always ready)" at 329).
- Identity: `PlatformIdentity::local("noop")` (`platform.rs:225-228`); namespace `None`, no labels.
- Leadership: `NoopLeadershipService::start` (`platform.rs:176-205`) — immediately `StartedLeading` in the watch channel (178), `is_leader=true` (182), constant `leader_epoch = 1` (187; "no split-brain risk — see ADR-0035"). **Always leader, no cross-route or cross-process exclusion.** Multiple `start()` for the same lock return independent handles (doc 158-160). A `tokio::spawn` task (190-196) waits for cancel, then flips `is_leader=false`, sends `StoppedLeading`, signals termination. **Uses `tokio::spawn` → needs a reactor** (spike REPORT line 15: `tokio::spawn` panics in workerd).
- Readiness: `NoopReadinessGate` all three methods `Ok(())`, never blocks (`platform.rs:246-259`).
- `camel-master/README.md` ("Lock sharing"/"Backends") confirms: "default Noop platform reports every route as leader".
- The spike already constructs `NoopPlatformService::default()` for the Worker (`crates/camel-cf-spike/src/lib.rs:6,26`).

### 1.3 Kubernetes adapter — `crates/platforms/camel-platform-kubernetes`

Files and sizes: `src/identity.rs` (330), `leadership_fsm.rs` (505), `platform_service.rs` (1521), `readiness_gate.rs` (186), `lib.rs` (20); `tests/wiring_test.rs` (134, tolerates no cluster: `Client::try_default()` Err → early `return`, lines 17-25).

**Identity** (`identity.rs`)
- Node id chain `POD_NAME` → `HOSTNAME` → `hostname::get()` (`identity.rs:30-49, 91-113`); all empty → `PlatformError::Config` (52-56). Fallback logs warn (61-73).
- Also reads `POD_NAMESPACE`, `POD_NODE_NAME`, `POD_SERVICE_ACCOUNT` (109-111) → `into_platform_identity` (163-181): `node_name` and `service_account` become labels.
- Env-var reading is the only "config from environment" in the crate. **No ConfigMap/Secret access anywhere** (grep: only `Lease` and `Pod` APIs are used).

**Kubernetes API calls (complete list)**
| Call | Where | Purpose |
|---|---|---|
| `Api<Lease>::get_opt(name)` | `platform_service.rs:689, 829` | read lease (reconcile / release) |
| `Api<Lease>::create` | `:693` | first-time lease, annotation `camel.io/leader-term="1"`, label `provider=camel` (`:654-679`, `LEADER_TERM_ANNOTATION` `:799`) |
| `Api<Lease>::replace` (optimistic via `resourceVersion`) | `:726, 777, 852` | renew / takeover / release |
| `Api<Pod>::patch_status` (merge patch, `status.conditions[{type:"camel.apache.org/ready"…}]`) | `readiness_gate.rs:42-59` | readiness push |
No `watch`, no `list`, no `delete`, no events, despite README RBAC listing `delete`/`patch` (`README.md:135-143`). Non-409/404 errors are not typed (`readiness_gate.rs:8-15` TODO K8S-013).

**Timing config** `KubernetesPlatformConfig` (`platform_service.rs:34-42`), defaults (96-107): `lease_duration=15s`, `renew_deadline=10s`, `retry_period=2s`, `jitter_factor=0.2`, `lease_name_prefix="camel-"`, `namespace=""` (fallback chain config → identity ns → `"default"`, `:620-634`). `validate()` (56-93): `renew_deadline<lease_duration`; `retry_period<renew_deadline`; `lease_duration-renew_deadline>=retry_period`; jitter ∈ [0,1]; `retry_period*(1+jitter) < renew_deadline`.

**Dependencies** (`Cargo.toml:11-29`): `camel-api`, `async-trait`, `kube` (workspace `kube = {version="5", features=["runtime","derive"]}`, root `Cargo.toml:190`; locked 5.2.0), `k8s-openapi` (`0.29`, `v1_35`, root `:191`), `tokio`, `tokio-util`, `thiserror`, `tracing`, `serde_json`, `rand`, `hostname`, `rustls 0.23 +ring`. `kube-client 5.2.0` pulls (Cargo.lock) `hyper`, `hyper-rustls`, `hyper-timeout`, `hyper-util`, `rustls`, `rustls-platform-verifier`, `tower`, `tower-http`, `jiff`. Dev: `camel-component-api` (test-support), `camel-core`, `tower`, `http`, `tracing-test`. TLS: crate installs the ring provider itself (`platform_service.rs:18-20, 572`).
Dependency-boundary doc: `CONTEXT.md:35-41` — `kube::Client` is deliberately the public injection point; no project wrapper.

**Wiring quirk (important)**: `KubernetesPlatformService::try_default` (`platform_service.rs:559-594`) always installs `NoopReadinessGate` and logs a warn ("cluster readiness checks disabled", 584-587). `camel-config` only calls `try_default` (`camel-config/src/context_ext.rs:933`). So via `Camel.toml`, `[platform] type="kubernetes"` yields **real leadership + real identity, but a Noop readiness gate**; `KubernetesReadinessGate` is reachable only by manual `from_parts` (README 87-99). Also: no production caller of `notify_starting/ready/not_ready` outside the K8s health-poll task (grep; only `camel-core/src/context_tests.rs:1349-1352`) and no production caller of `CamelContext::readiness_gate()` / `platform_identity()` (accessors at `camel-core/src/context.rs:714-721`).

**Readiness/health poll**: `with_health_source` (`platform_service.rs:518-548`) spawns a `tokio::spawn` task: every 10 s (541) `HealthSource::readiness()` → `Healthy|Degraded` → `notify_ready`; anything else → `notify_not_ready("Unhealthy")` (fail closed, 532-535); cancelled via `cancel_token` or `Drop` (`:611-618`). `camel-config` passes the health source only when `observability.health.enabled` and platform is K8s (`context_ext.rs:609-619, 937-939`).

---

## 2. Leader election semantics

### 2.1 K8s loop (`platform_service.rs:208-441`, decisions in `leadership_fsm.rs`)

- **Start**: `start(lock)` returns immediately with a handle (no API call at start). Per-lock `CachedLock` map (`:147-153`): a second `start()` for the same lock reuses the running elector and ref-counts (`:177-203, 209-218`); the loop is cancelled when the last handle terminates (188-191). Lease name = `{prefix}{lock}` (246). Holder = `"{namespace}/{node_id}"` (`:640-647`); empty node_id → `PlatformError::Config` (a node must never compete anonymously).
- **Initial state**: `is_leader=false`, `leader_epoch=0`, watch value `None` (`:220-222`).
- **Cycle** (loop 314-396): `reconcile_lease` (681-794) under `bound_attempt` timeout (`leadership_fsm.rs:208-220`, budget = remaining renewal budget or `renew_deadline` when contending, `platform_service.rs:344-345`):
  - no lease → `create` with term 1 → `Acquired` (693-698); 409 → `Conflict`.
  - lease held by us → `replace` w/ new `renewTime`, term preserved → `Renewed` (710-739); 409 → `Conflict`.
  - lease held by other and expired (`lease_is_expired`, 813-822, **wall clock** `JiffTimestamp::now()` at 687 vs `renewTime+leaseDurationSeconds`) → takeover: `term = annotation+1`, `replace` → `Acquired` (742-791); otherwise `ForeignHolder` → `Lost`.
- **Acquire**: `decide` → `BecomeLeader{term}` → sets `is_leader=true`, **stores `leader_epoch=term`**, sends `StartedLeading` (`:270-285`).
- **Renew**: cadence = jittered `retry_period` (`jittered_duration` 448-455) ≈ every 2 s ±20 %. `ContinueLeading` adopts a higher term silently (no event), ignores regressions (`clamp_epoch` `leadership_fsm.rs:75-80`, `note_renewal_epoch` `platform_service.rs:479-491` warn "ignoring epoch regression").
- **Loss / self-fence**: `Failed`/`Conflict` while leading keep leadership until `renew_deadline` since last success (`budget_exhausted` `leadership_fsm.rs:47-56`); at exhaustion → `StepDown{BudgetExhausted}` (`:183-189`, also pre-attempt fence `platform_service.rs:327-340`): `is_leader=false`, `StoppedLeading`, no lease observation. `ForeignHolder` while leading → `StepDown{LostLease}` (`:168-177`). After step-down the loop re-enters contender path after `retry_sleep` (`:298-309`).
- **Release on shutdown**: on cancel, if `currently_leader`, `release_lease` sets `renewTime = unix epoch` (does **not** delete, to preserve the term annotation, `:840-850`), tolerates 409/404 (857); then `is_leader=false` + `StoppedLeading` (411-423). The self-fence path does not release (408-410).
- **Fencing epoch** (ADR-0035, `docs/adr/0035-leader-epoch-fencing-token.md`): K8s = server-authoritative annotation `camel.io/leader-term` on the Lease, incremented on takeover through optimistic concurrency, preserved on renew; Noop = constant 1. Epoch 0 = "no token" (`platform.rs:61-65, 94-99`). Sink enforcement is opt-in/deferred (ADR-0035 invariant 3). Local pin is monotonic-clamped; global recovery after lease deletion is documented as a known limit (`CONTEXT.md:26-33`).
- **Unavailable API server**: per-attempt errors → `CycleOutcome::Failed`, warn log (`:357-376`). Contender: loops forever (`SleepAcquiring`), `start()` already returned `Ok` so a `master:` route starts and simply never leads. Leader: keeps leading until budget exhausted then steps down, emits `StoppedLeading`, continues retrying. Construction-time failure is fatal instead: `Client::try_default()` Err → `PlatformError::NotAvailable` (`:574-576`) → `CamelError::Config` (`context_ext.rs:935`) → context build fails. Loop terminating without cancellation is logged `error!` "system-broken" (`:398-406`, `CONTEXT.md:3-7`). Release errors on shutdown are only warned (412-420).
- **Events exposed**: `watch::Receiver<Option<LeadershipEvent>>` (latest-value, **not** a queue: consumers can miss intermediate edges and may see a duplicate `StartedLeading`), `is_leader()` atomic, `leader_epoch()` atomic, `leader_epoch_arc()` (`platform.rs:90-104`).

### 2.2 How `master:` consumes it (`crates/components/camel-master`)

- URI `master:<lock>:<delegate-uri>` (`config.rs:185-199`). `MasterComponent::create_endpoint` captures `ctx.platform_service()` and `ctx.metrics()` (`component.rs:93-106`). Component/bundle registration: `MasterBundle` (`bundle.rs:9-55`, config key `master`, `drain_timeout_ms` default 5000, `reconnect`).
- `MasterConsumer::start` (`supervision.rs:47-368`): `platform_service.leadership().start(&lock)` (52-59; error → `EndpointCreationFailed`) → clones `handle.events`, `leader_epoch_arc` → spawns a supervision task selecting on stop token, route cancel, `events.changed()`, and a 200 ms `retry_tick` (`DELEGATE_RETRY_INTERVAL`, 17).
- On `StartedLeading` → `reconcile_event` (`leadership.rs:278-448`): epoch-idempotent (no-op if `Active.epoch == published`, 290-300); a different epoch = term bump → drain + recreate (302-315); consult `NetworkRetryPolicy` budget (323-336); `delegate_component.create_endpoint(...)` then `create_consumer(...)`; snapshot epoch **once** (394); spawn `spawn_epoch_bridge` (37-80) that stamps property **`x-camel-leader-epoch`** (`LEADER_EPOCH_PROPERTY`, `leadership.rs:21`, `stamp_epoch` 98-103) on every `ExchangeEnvelope` (128-deep mpsc); spawn delegate `consumer.start(...)` + `supervise_background` (421-433).
- On `StoppedLeading` → `stop_delegate` bounded by `drain_timeout` per phase (`leadership.rs:184-246, 449-459`); drain may overlap a successor's lease — safety comes from the epoch, not drain ordering (`README.md` "How It Works").
- Tick path: stale-stamp redispatch when renewal adopted a newer term without an event (`supervision.rs:207-229`), dead-delegate teardown + transient retry/permanent fatal (231-277), backoff via `reconnect.delay_for` (314-326).
- Graceful tail: `stop_delegate` then `leadership_handle.step_down()` within `drain_timeout` (`supervision.rs:344-352`); `stop()` bounds all phases by `3 × drain_timeout`, then aborts (389-407). `background_task_handle` is a proxy so the route controller cannot abort the graceful tail (412-427).
- Metrics: `master_leadership_transitions_total`, `master_delegate_lifecycle_total`, leadership gauge (`leadership.rs:105-148`; specs `openspec/specs/master-component/spec.md`).
- Producer side is passthrough, unaffected by leadership (`endpoint.rs:172-186`).
- Requires from the platform only: `LeadershipService::start` + `LeadershipHandle`. It uses `tokio::spawn`, `tokio::select!`, `tokio::time::interval`, mpsc, `JoinHandle` — i.e. long-lived tasks (`supervision.rs:90, 94`).

---

## 3. Registration / config flow

1. **Config**: `[platform]` in `Camel.toml` → `CamelConfig.platform: PlatformCamelConfig` (`camel-config/src/config.rs:70`), `#[serde(tag="type", rename_all="snake_case")]` enum `Noop | Kubernetes(KubernetesPlatformCamelConfig)` (`:327-336`); K8s struct `deny_unknown_fields` with defaults 15/10/2/0.2/`camel-` (`:338-385`); validated at `:2643-2663` (non-zero durations, jitter range). Root key `platform` is in `root_key_policy.rs:44`. `CONTEXT.md` of config (`crates/camel-config/CONTEXT.md:59`) states a future `Aws`/`Gcp` variant would be additive — i.e. the authors model `[platform]` as a **deployment-target taxonomy**.
2. **Build**: `CamelConfig::configure_context` (`camel-config/src/context_ext.rs:621-624`) → `build_platform_service` (`:901-911`) → Noop or `build_kubernetes_platform`, which is `#[cfg(feature="kubernetes")]` (`:913-942`) with an error stub when the feature is off (`:944-952`: "requires camel-config feature `kubernetes`"). Namespace fallback also reads `POD_NAMESPACE` env here (`:918-922`).
3. **Injection**: `CamelContextBuilder::platform_service(Arc<dyn PlatformService>)` (`camel-core/src/context_builder.rs:126-128`), default `NoopPlatformService` at build (`:290-292`), passed to `DefaultRouteController` constructors (`route_controller.rs:149-254`), stored in `CamelContext` (`context.rs:69,114,145`), exposed via `platform_service()/readiness_gate()/platform_identity()/leadership()` (`context.rs:708-726`) and the `ComponentContext` impls (`context.rs:1133`, `controller_component_context.rs:88`, `registry.rs:189`). Components get it only through `ComponentContext::platform_service()`.
4. **Ownership/lifetime**: shared `Arc<dyn PlatformService>`, owned by `CamelContext`. **Not** a `Lifecycle` (no `with_lifecycle`; `Lifecycle` registration is `context_builder.rs:170-177`). `CamelContext::start/stop` never touch it (only accessor references in `context.rs`). Background work is started lazily (per-lock loops on `leadership().start`, health-poll task at `with_health_source` build time) and torn down by handle `step_down`/`Drop` and `KubernetesPlatformService::Drop` (`:611-618`). Consequence: the health poll starts before context start and has no stop hook besides drop.
5. **Dependency direction**: `camel-core` has no dependency on `camel-platform-kubernetes` (grep on `camel-core/Cargo.toml`: no match) — it depends only on the `camel-api` trait. Only `camel-config` (optional dep `Cargo.toml:41`, feature `kubernetes = ["dep:camel-platform-kubernetes"]` `:53`) names the concrete crate. ✅ Constraint satisfied.
6. **camel-bundles**: registers `MasterBundle` unconditionally (`camel-bundles/src/lib.rs:435`); no platform bundle exists — the platform is **not** a `ComponentBundle`/registrar item. `camel-cli`: `register_bundle_empty!(ctx, camel_master::MasterBundle)` for the lint catalog (`camel-cli/src/lib.rs:147`), feature `kubernetes = ["camel-config/kubernetes"]` (`camel-cli/Cargo.toml:168-170`), included in `flavor-regular` (`:189`).

---

## 4. Dependency / ownership map

| Crate | Depends on (relevant) | Owns port | Implements port |
|---|---|---|---|
| `camel-api` (`crates/camel-api`) | `tokio` (`sync`; `platform.rs` also uses `tokio::spawn`/`time::timeout`, which come via workspace feature unification), `tokio-util`, `async-trait` | `PlatformService`, `LeadershipService`, `LeadershipHandle`, `ReadinessGate`, `PlatformIdentity`, `PlatformError`, `LeadershipEvent` (`platform.rs`); `Lifecycle`; `HealthSource`; `IdempotentRepository`/`CacheRepository`/`ClaimCheckRepository`; `SecurityPolicy` | `Noop*` platform types |
| `camel-component-api` (`crates/components/camel-component-api`) | `camel-api` | `ComponentContext` (exposes `platform_service()`), `Component`, `Consumer`, `ComponentBundle`, `CronService` SPI (`cron_service.rs:56`), `NetworkRetryPolicy` | — |
| `camel-core` | `camel-api`, `camel-component-api` | `CamelContextBuilder.platform_service(...)` composition root; `NamedRegistry<T>` (`camel-core/src/registry.rs`) | passes `Arc<dyn PlatformService>` through; default Noop; **no** dependency on kubernetes crate |
| `camel-config` | `camel-core`, `camel-api`, optional `camel-platform-kubernetes` | `PlatformCamelConfig`, `[platform]` config schema | builds platform service (only place that names the concrete K8s type) |
| `camel-bundles` | `camel-master` (`Cargo.toml:47`), other components | — | registers `MasterBundle` |
| `camel-cli` | `camel-config`, `camel-master`, `camel-bundles`; feature `kubernetes` | — | forwards feature `kubernetes` |
| `camel-master` | `camel-api`, `camel-component-api`, `camel-language-api` (no `camel-core`, no K8s) | component scheme `master:` | `Component`, `Consumer`, `ComponentBundle`; **consumer** of `PlatformService`/`LeadershipService` |
| `camel-platform-kubernetes` | `camel-api`, `kube`, `k8s-openapi`, `rustls`, `hostname`, `rand`, `tokio` | — (K8s-specific config `KubernetesPlatformConfig`) | `PlatformService`, `LeadershipService`, `ReadinessGate` (+ `KubernetesPlatformIdentity` → `PlatformIdentity`) |

---

## 5. Existing abstractions in neighbouring seams

| Concern | Defined / where | Implementors | Seam style |
|---|---|---|---|
| **Clock/time** | No global `Clock` trait (grep `trait Clock|TimeSource|Sleeper`: none). Point seams only: `ClockFn = Arc<dyn Fn()->SystemTime>` in `camel-redis-repo/src/cache_repo.rs:38-40,118`; `OffloadClock` in `camel-core/src/cache/offload.rs:44-49,114`; `TxTimer` trait (crate-private) in `camel-sql/src/session.rs:361-375` (default `TokioTimer`, tokio paused clock). K8s uses `Instant::now()` (`leadership_fsm.rs`, `platform_service.rs:320`) and wall `JiffTimestamp::now()` (`:687`, `readiness_gate.rs:49`) directly; `camel-processor/src/delayer.rs`, `circuit_breaker.rs`, `aggregator.rs` use `Instant::now()` directly (spike REPORT §: ~30 sites, 4 EIPs panic in workerd). | closures / tokio | injected fn/trait object only in 3 places; everywhere else concrete `std::time` / `tokio::time` |
| **Scheduling** | `trait CronService` SPI (`camel-component-api/src/cron_service.rs:56`): `run(schedule, callback, cancel)` | `TokioCronService` (`camel-cron/src/tokio_impl.rs`) default; injection `CronComponent::with_service(Arc<dyn CronService>)` (`camel-cron/src/lib.rs:444`) | trait object injection (the only real scheduler seam; a Worker cron trigger could implement it conceptually, but its push model ≠ `run` loop) |
| **Cancellation** | `tokio_util::sync::CancellationToken` everywhere: `LeadershipHandle` (`platform.rs:66`), `ConsumerContext::cancel_token()`, `ComponentContext::shutdown_token()` (`component_context.rs:~60-80`), ADR-0043 per-start `task_local!` cancel checked between pipeline steps (`docs/adr/0043-…`). Convention: parent token → `child_token()` per run (`leadership.rs:404,408`). | — | concrete `tokio-util` type (not abstracted) |
| **Repositories** | `IdempotentRepository` (`camel-api/src/idempotent.rs:21`, ADR-0023), `ClaimCheckRepository` (`claim_check.rs:27`, ADR-0028), `CacheRepository` (`cache.rs:72`, ADR-0056). Registered **by name** into `CamelContext` (`context.rs:980-1044`) backed by `NamedRegistry<T>` (`camel-core/src/registry.rs`, fallible duplicate detection); defaults `"memory"` (`context_builder.rs:484-571` tests), `"redb"`, `"redis"` (`camel-redis-repo`, ADR-0063). | memory, redb, redis, OffloadRepository decorator (ADR-0065) | trait-object by-name registry; repository services are "not necessarily Lifecycle" (`services/CONTEXT.md` "Repository service") |
| **Authentication** | `camel-auth` (`crates/services/camel-auth`): `TokenAuthenticator` (`token_authenticator.rs:27`), `JwtValidator` (`jwt.rs:12`), `JwksProvider` (`jwks.rs:23`), `TokenIntrospector` (`introspection.rs:59`), `ClaimsMapper` (`claims.rs:6`), `PermissionEvaluator` (`permission.rs:44`), `TokenProvider` (`oauth2.rs:25`); `SecurityPolicy`/`Principal`/`AuthPrincipal` in `camel-api/src/security_policy.rs:13,100,118`. Own DashMap `NamedRegistry<T>` (`registry.rs:8`, infallible overwrite — a *different* type from core's). HTTP uses SSRF-pinned `reqwest` (`http_client.rs`) with DNS pinning via tokio resolver. ADR-0061 kernel. Spike already added wasm32 cfgs here (`camel-auth/src/{jwks,introspection,http_client,oauth2,lib}.rs`). | JWT/JWKS/introspection | trait-object injection; HTTP client concrete `reqwest` |
| **Runtime/spawner** | **No `Spawn`/`Executor`/runtime-abstraction trait** (grep). Concrete `tokio::spawn`/`spawn_blocking`/`JoinSet` in ~124 non-test files. `RuntimeHandle` (`camel-api`) is the CQRS command bus handle (`context.rs:729`), **not** a task spawner. | — | concrete tokio |
| **Health** | `HealthSource` (pull), `AsyncHealthCheck`, `HealthCheckRegistry` (`camel-api/src/health.rs`) | `ContextHealthSource` in `camel-config/src/context_ext.rs:604` | trait objects; the K8s service consumes `HealthSource` (`platform_service.rs:518`) |
| **Metrics** | `MetricsCollector`/`MetricsHandle` (ADR-0066), `Lifecycle` auto-registration | OTel, Prometheus | trait-object, late-bound slot |

Note: `camel-core` `NamedRegistry` is the pattern for "capability registered by name", whereas the platform is a **single un-named slot** (`Option<Arc<dyn PlatformService>>`, `context_builder.rs:39`).

---

## 6. Classification judgement

**Verdict: (a) deployment infrastructure (deployment environment adapter), with coordination (b) as one of its three capabilities — NOT (c) an execution environment and NOT (d) a composition of independently registered capabilities.**

Evidence:
- Authoritative vocabulary: "Abstraction over the deployment environment" (`crates/services/CONTEXT.md`, PlatformService) with explicit _Avoid_: "cloud provider, environment, infrastructure"; docs: "Platforms connect rust-camel to the deployment environment" (`docs/src/platforms/index.md:3`).
- A **single slot** with a **single selector** `[platform] type = noop|kubernetes` (`config.rs:332-336`), a bundle of three ports returned together (`platform.rs:135-139`), not independently registered (no per-capability registration, no `NamedRegistry`, no `ComponentBundle`). Contrast repositories/auth/CronService, which are independently pluggable.
- Capabilities are K8s-shaped: identity = Downward API (13, `identity.rs`), readiness = pod `status.conditions` push (`readiness_gate.rs`), leadership = coordination.k8s.io Lease + term annotation. `ReadinessGate` is explicitly "push to the orchestrator" (`services/CONTEXT.md`).
- It is not an execution environment: nothing in the platform contract governs how tasks run, how time is read, or how I/O happens. That is concrete tokio, spread across the code base (§5). Execution-environment concerns are exactly what the spike found missing (clock/spawn seams, `camel-cf-spike/REPORT.md` lines 15, 45, 132, 207).
- Partial (d): *internally* the trait is three independently usable ports (`PlatformService::{identity,readiness_gate,leadership}`) and `KubernetesPlatformService::from_parts(identity, gate, leadership)` composes them (`platform_service.rs:503-516`; `try_default` already mixes a K8s leadership with a Noop gate). So decomposition is feasible, but it is not how the system is wired today.

### What would NOT fit a Cloudflare Worker

1. **Leadership loop**: `KubernetesLeadershipService::start` spawns an unbounded `tokio::spawn` loop with `tokio::time::sleep`, `Instant::now()` budget measuring, `rand` jitter (`platform_service.rs:255-437`). Worker isolates are ephemeral, request-scoped, can be evicted; the spike observed `tokio::spawn` → "no reactor running" and `Instant::now()` → "time not implemented" panics (REPORT line 15). A background renewal loop cannot exist in a Worker. The `LeadershipHandle` contract (`watch` channel + atomics + `step_down` with 10 s tokio timeout, `platform.rs:109-119`) assumes a persistent task.
2. **Self-fencing math**: `renew_deadline` budgeting relies on a monotonic clock progressing independent of I/O; in Workers, `Date.now()/performance.now()` advance only on I/O (REPORT line 218).
3. **`master:` consumer**: consumers (long-running `start`, 200 ms tick, delegate supervision, mpsc bridge) do not exist in a request/response Worker; the spike's scope is a stateless pipeline runner (REPORT line 17, 49).
4. **`NoopLeadershipService`** itself calls `tokio::spawn` (`platform.rs:190`); `NoopPlatformService` is constructed in the spike only because construction doesn't call `start`. Any route using `master:` would panic at runtime in workerd.
5. **K8s deps**: `kube`/`hyper`/`rustls`/`hostname`/`std::env::var(POD_*)` — none meaningful on wasm32-unknown-unknown (no kubeconfig, no in-cluster service account, no env by default).
6. **Readiness push** (`ReadinessGate`): Workers have no orchestrator readiness concept to patch; pull health (`HealthSource`) maps to a request handler, not a push loop. The K8s health poll is also a `tokio::spawn` loop (`:523-545`).
7. **Fencing epoch source**: a Lease annotation; the Worker analogue would be a Durable Object / KV CAS counter — new code, different failure model (not derivable from the current trait without redefinition).

### What could fit

- **Identity** (`PlatformIdentity{node_id, namespace, labels}`): a Worker could supply script name / environment / colo / version-id as `node_id`/`namespace`/labels via `PlatformIdentity::local(..)`-like construction. No async or tokio needed. Pure data.
- **Config source** (not a trait today): `[platform]` plus `${env:}` interpolation (`camel-config/CONTEXT-MAP.md` entry) (`CONTEXT-MAP.md`, Config entry) could map to Worker bindings, but no current abstraction owns this; K8s doesn't use ConfigMap/Secret either, so there is no precedent.
- **NoopLeadership semantics** (always leader, epoch 1) is semantically valid for a stateless Worker **if** `start` didn't `tokio::spawn` (a spawn-free variant would be needed).
- **Readiness**: Noop (never blocks) is the only coherent behaviour.
- **Epoch/fencing**: a Worker emitting `x-camel-leader-epoch` is meaningless without a coordination primitive; a DO-backed leadership would be a new `LeadershipService` implementation but still needs a persistent object, not the Worker isolate.

Net: Kubernetes and Cloudflare do **not** share a natural interface today beyond identity. A Cloudflare target is better expressed as an execution-environment/capability-profile concern (clock, spawn, I/O egress, load-time rejection of unsupported steps — what the spike report recommends), with `PlatformService = NoopPlatformService`-like (spawn-free) as its platform, rather than as a sibling of `camel-platform-kubernetes` implementing leadership/readiness.

---

## 7. Where Camel code distinguishes environments today

| # | Location | Mechanism |
|---|---|---|
| 1 | `camel-config/src/config.rs:327-336` | `PlatformCamelConfig` enum tag `type = noop|kubernetes` (default Noop) |
| 2 | `camel-config/src/context_ext.rs:609-619` | branch `matches!(config.platform, PlatformCamelConfig::Kubernetes(_))` to decide whether to give the K8s service a `HealthSource` |
| 3 | `camel-config/src/context_ext.rs:901-911` | `match` Noop → `NoopPlatformService::default()`, K8s → `build_kubernetes_platform` |
| 4 | `camel-config/src/context_ext.rs:913-952` | `#[cfg(feature="kubernetes")]` / `#[cfg(not(...))]` with config-time error stub |
| 5 | `camel-config/src/context_ext.rs:918-922` | env `POD_NAMESPACE` fallback for namespace |
| 6 | `camel-platform-kubernetes/src/identity.rs:92-111` | env `POD_NAME`, `HOSTNAME`, `POD_NAMESPACE`, `POD_NODE_NAME`, `POD_SERVICE_ACCOUNT` + `hostname::get()` |
| 7 | `camel-platform-kubernetes/src/platform_service.rs:574` | `kube::Client::try_default()` (in-cluster / kubeconfig auto-detect — implicit environment detection inside kube) |
| 8 | `camel-config/Cargo.toml:41,53`; `camel-cli/Cargo.toml:168-170,189`; `camel-test/Cargo.toml:74,133,149` | Cargo features `kubernetes` (cli `flavor-regular` includes it; `slim`/`full` flavor sets per `distribution-flavors` spec) |
| 9 | `camel-core/src/context_builder.rs:290-292` | default `NoopPlatformService` when none supplied |
| 10 | `camel-config/src/config.rs:2643-2663` | K8s-only validation of `[platform]` fields |
| 11 | `crates/camel-config/CONTEXT.md:59` | documented expectation that `Aws`/`Gcp` variants are additive |
| 12 | Spike-only (this branch): `#[cfg(target_arch = "wasm32")]` in `camel-core/src/cache/mod.rs`, `camel-core/src/lifecycle/application/runtime_bus.rs`, `camel-component-api/src/lib.rs` (tls_source), `camel-auth/src/*`; wasm32-only deps in `camel-api/Cargo.toml` | commits `8c6312ba4`, `7bc0afe5c` ("not for merge"); not a platform branch, but the first target-environment branching in the kernel |
| 13 | No other `platform_service` branching in `camel-core`: it only forwards the `Arc` (`route_controller.rs`, `controller_component_context.rs`, `registry.rs:189`). No `standalone` mode string. No `KUBERNETES_SERVICE_HOST` / `/var/run/secrets` detection in code (grep). Consumers of the port: only `camel-master` (`component.rs:103`, `supervision.rs:52`). |

---

## Findings worth flagging to the hypothesis owner

1. `PlatformService` is documented as deployment-environment abstraction; its only production consumer is `camel-master` (leadership). Identity and readiness have **no production caller** except the K8s health-poll task.
2. Config-driven K8s path uses `NoopReadinessGate` (`try_default`), so the readiness port is effectively unused in production configs.
3. `NoopLeadershipService::start` and `master:` need a tokio reactor — they cannot run in workerd; `NoopPlatformService` construction does not.
4. K8s leader election is wall-clock-dependent for lease expiry across pods (`lease_is_expired`) and monotonic-clock-dependent for self-fencing — both are clock concerns the spike already found unabstracted.
5. No `Clock`, `Spawn`, or `Executor` seam exists; adding one is orthogonal to the platform port and larger in scope (spike estimate: ~30 time sites, ~60 spawn/time sites in camel-processor).
