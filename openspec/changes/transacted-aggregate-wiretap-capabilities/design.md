# Design: transacted-aggregate-wiretap-capabilities

## Probe evidence (design-time, verified in the worktree at a5347bcf4)

- `BuilderStep::Transacted` arm (`host_profile.rs:1275-1284`) declares only
  `Transactions` ("interactive transaction") and walks nested steps.
  `TransactedSegment::run_in` (`crates/camel-core/src/transacted_segment.rs`)
  reads `tokio::time::Instant::now()` at block entry (line 228), at open
  adjudication start (269) and in the `PoolExhausted` tie guard (275), plus
  `finalize` (359), and awaits `tokio::time::sleep_until(block_abs)` for the
  open race (288) and the body deadline (304). This is raw tokio time outside
  the `camel_api::clock` seam (the file has zero `clock::` uses); declarations
  describe what executes today, so the step needs `MonotonicClock`
  ("block/open deadline clock") and `AsyncSleep` ("block/open deadline sleep").
- `BuilderStep::Aggregate` arm (`host_profile.rs:1111-1124`) declares
  `BackgroundTasks` ("completion timers and queue sampling"), `MonotonicClock`
  ("bucket age"), `SharedState` ("buckets"). The `clock::now()` bucket-age
  reads (`aggregator.rs:234/241/251`) are covered by the declared clock, but
  `spawn_timeout_task` awaits `clock::sleep(timeout)` (`aggregator.rs:1234`)
  and `shutdown_inner` awaits `clock::timeout(Duration::from_secs(5), ...)`
  (`aggregator.rs:604`) → needs `AsyncSleep` ("timeout task sleep / shutdown
  handoff timeout").
- `BuilderStep::WireTap` arm (`host_profile.rs:816-824`) declares
  `DetachedTasks` ("detached tap") plus the tap-target producer URI need.
  `WireTapLifecycle::shutdown` awaits
  `clock::timeout(grace, tracker.wait())` (`wire_tap.rs:240`) with default
  `shutdown_grace` 5 s (`wire_tap.rs:30-37`) → needs `AsyncSleep` ("shutdown
  drain grace timeout").
- No other missed waits in the three paths: aggregator production code beyond
  the sites above only reads `clock::now()` for bucket age (the `tokio::time::
  sleep` hits past line 1872 are inside the test module); wire_tap production
  code has exactly one production wait (line 240); `transacted_segment.rs`
  uses raw tokio time only at the six lines listed.
- Sibling arms already declaring the variants (`needed_for` style anchors):
  `Delay` (host_profile.rs:948, "delay"), `Throttle` (959, "delay strategy"),
  `Multicast` (1093, "branch timeout"), `PollEnrich` (timeout, 833). Prior
  art: rc-clogm declared `CachePeekStale` `WallClock` and `Resequence`
  `MonotonicClock` with admission tests in
  `crates/camel-core/tests/cache_resequence_clock_admission_test.rs`; rc-7y3j6
  did the same for eager `IdempotentConsumer` in
  `idempotent_clock_admission_test.rs`.
- Restricted-profile admission harness: `cache_resequence_clock_admission_
  test.rs` helpers (`restricted_providing`, `profile_providing_all_but`,
  `build_profiled` via `RuntimeExecutionAdapter`). WireTap routes additionally
  need the tap-target producer scheme allowlisted
  (`with_component_schemes(["mock"])` — a `WireTap` uri produces a
  `NeedKind::Component("mock")` producer need, `host_profile.rs:645-653`).
- Canonical spec requirement to amend: `openspec/specs/host-capability-
  contracts/spec.md` lines 64-206, "Classified processor representation and
  the normative walk" (walk table rows for `WireTap` line 90, `Aggregate`
  102, `Transacted` 109; eight canonical scenarios, all preserved verbatim).

## Approach

Three arms change; four capability additions total (`needed_for` exactly as
listed above, locations `steps[0].transacted`,
`steps[0].aggregate`, `steps[0].wire_tap` — the Transacted arm adds two).
No `BackgroundTasks` additions:
the block body and tap tasks are not long-lived route drivers beyond the
already-declared `DetachedTasks` (WireTap); Aggregate already declares
`BackgroundTasks`. The nested-steps walk (Transacted) and the producer URI
need (WireTap) stay as they are.

Tests: a new `crates/camel-core/tests/transacted_aggregate_wiretap_admission_
test.rs` copies the `cache_resequence_clock_admission_test.rs` harness
conventions. Red evidence is captured by running the four rejection tests
before the fix (each must fail because the route is admitted); the fix turns
them green. The seven named tests:

- `transacted_route_rejected_without_monotonic_clock`: profile providing every
  capability except `MonotonicClock`; expect `CamelError::HostCapability` with
  a violation whose `requirement == Capability(MonotonicClock)`,
  `location == "steps[0].transacted"`, `needed_for == "block/open deadline
  clock"`. Red before the fix.
- `transacted_route_rejected_without_async_sleep`: same with
  `AsyncSleep` withheld; violation `needed_for == "block/open deadline
  sleep"`, `location == "steps[0].transacted"`. Red before the fix.
- `transacted_route_admitted_with_exact_declared_set`: profile providing
  exactly `Transactions` + `MonotonicClock` + `AsyncSleep`; assert `Ok(())`.
  Red-sensitivity: guards against over-declaration (which causes false
  rejections of restricted hosts).
- `aggregate_route_rejected_without_async_sleep`: `AsyncSleep` withheld;
  violation `needed_for == "timeout task sleep / shutdown handoff timeout"`,
  `location == "steps[0].aggregate"`. Red before the fix.
- `aggregate_route_admitted_with_exact_declared_set`: exactly `BackgroundTasks`
  + `MonotonicClock` + `SharedState` + `AsyncSleep`; assert `Ok(())`.

The Aggregate fixture in every Aggregate test is concrete: `AggregatorConfig::
correlate_by("orderId")` (direct lookup of the `orderId` header — the
constructor selects `CorrelationStrategy::HeaderName`, not an expression) with
`.complete_when_size(1)` and `.build()` — no custom expressions or closures
(the exact fixture at `host_profile.rs:2404-2410`). An arbitrary Aggregate
config can introduce extra host requirements, so the concrete fixture is what
guarantees the stated exact-set admission.
- `wire_tap_route_rejected_without_async_sleep`: `AsyncSleep` withheld;
  violation `needed_for == "shutdown drain grace timeout"`,
  `location == "steps[0].wire_tap"`. Red before the fix.
- `wire_tap_route_admitted_with_exact_declared_set`: exactly `DetachedTasks` +
  `AsyncSleep`; assert `Ok(())`.

Fixtures (per the no-database pattern in `crates/camel-core/src/lifecycle/
application/commands_tests.rs:1777-1798`):

- Every Transacted fixture registers a walk-seam `pg` transaction manager
  (`TransactionManager` stub: `datasource() == "pg"`, `open_session()` panics —
  load never opens a session, `acquire_deadline()` 1 s) via
  `ctx.register_transaction_manager("pg", ...)` and installs a PostgreSQL URL
  catalog (`DatasourceCatalog` returning a `DatasourceConfig` for `"pg"`) via
  `ctx.install_datasource_catalog(...)` BEFORE admission. Registration
  resolves the datasource in a preflight walk that runs before host admission
  (`commands.rs:283-310`), even for an empty block, so an unregistered
  datasource would surface as a `TransactionError` instead of the typed
  capability rejection the tests must prove.
- Every WireTap fixture registers the built-in
  `camel_component_mock::MockComponent` producer (`ctx.register_component`);
  allowlisting the `mock` component scheme alone does not install the
  producer, which registration resolves
  (`endpoints.rs:204-212`, `resolve_producer_with_lifecycle`).
- Walk-level `needs_for` unit assertions remain as the over-declaration guard
  only (the three updated unit tests); admission-level tests carry the
  red-then-green proof.

Unit tests updated in `host_profile.rs` (over-declaration guard):
`transacted_needs_transactions` → exact set `Transactions` + `MonotonicClock`
+ `AsyncSleep`; `aggregate_needs_shared_state_background_and_clock` → adds
`AsyncSleep`; `wire_tap_needs_detached_tasks` → additionally asserts the
`AsyncSleep` need with its `needed_for`. The DSL parity test
(`camel-dsl/tests/host_capability_parity_test.rs`) asserts violation presence
(`.any(SharedState)`), not exact sets, so it is expected to stay green; run it
and update only if red.

Spec delta: one MODIFIED requirement — "Classified processor representation
and the normative walk". The `WireTap`, `Aggregate` and `Transacted` rows gain
the new capabilities; all eight canonical scenarios are preserved verbatim;
seven new admission scenarios are added.

## Affected crates

- camel-core: `src/host_profile.rs` walk + unit tests, plus a new integration
  test file under `tests/`.
- camel-processor: no change (the read sites stay as they are).

## Architecture boundaries

Runtime-only (camel-core admission seam, ADR-0103). The declarations state
what the host must provide; processor behaviour is unchanged; the data/control
plane split is untouched; DSL, builder, components, languages and services
are unaffected.

## Alternatives considered

- Migrating `transacted_segment` to `camel_api::clock` first: rejected for
  this change — declarations describe what executes today; the raw-time
  migration is tracked separately and does not block the declaration fix.
- Declaring `BackgroundTasks` for Transacted/WireTap: rejected — the block
  body and tap tasks do not outlive the exchange beyond the declared
  `DetachedTasks`; over-declaration causes false rejections of restricted
  hosts that could otherwise run the route.
- One combined `AsyncSleep` declaration spanning Aggregate's two wait sites
  with separate `needed_for` entries: one `self.cap` with a combined
  `needed_for` ("timeout task sleep / shutdown handoff timeout") matches the
  sibling-arm style of one declaration per reason at the step level.
