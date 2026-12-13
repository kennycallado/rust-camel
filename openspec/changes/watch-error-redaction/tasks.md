# Tasks: watch-error-redaction

<!--
Single-phase change. Q1 implementation (camel-dsl class()/path() + closed-set
unit test, camel-cli flatten_discovery_error + watch-closure wiring + three
flatten tests, camel-core fixed WARN shape + discover_fn rustdoc contract +
renderer deletion) landed during the ruling execution (commits 1153c3de0 and
follow-ups on feature/watch-error-redaction) and is covered by the tasks below
as verification anchors; the tasks carry the REMAINING work to completion.
-->

## camel-core

### Task 1.1: watcher abort test — seeded route survives an aborted pass (spec scenario 4)

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified — inside the existing `#[cfg(test)] mod tests`)

**Steps:**
1. In `mod tests`, add a SYNC `#[test] fn
   aborted_discovery_pass_keeps_seeded_route_and_publishes_nothing()` (NOT an
   async tokio test — see the capture recipe in step 5). Timing follows the
   existing real-fs watcher test (`reload_watcher.rs:2987+`): real time, no
   pause, no clock advance — the 20ms debounce elapses naturally and the 2s
   helper timeouts fail fast instead of hanging.
2. Build a stateful stub `discover_fn`: an `Arc<AtomicUsize>` call counter in a
   `move ||` closure — call 1 returns `Ok(vec![seeded_def])` where `seeded_def`
   is the canonical minimal route `RouteDefinition::new("direct://seed",
   vec![]).with_route_id("seeded")` (precedent `controller_actor.rs:549`);
   calls ≥2 return
   `Err(camel_api::CamelError::RouteError("routes/api.yaml (yaml_parse)".to_string()))`
   — the exact PAYLOAD `flatten_discovery_error` produces (its Display renders
   `Route error: routes/api.yaml (yaml_parse)`; do NOT double the prefix).
3. Inside the lifecycle: register `DirectComponent` on the `CamelContext`
   builder (the seeded route's `direct://seed` needs it) and `start` the
   context BEFORE spawning the watcher; pass
   `ctx.runtime_execution_handle()` as the controller — the survival
   assertion queries `controller.runtime_route_ids().await` (the
   `RuntimeExecutionHandle`, NOT the `CamelContext`).
4. Seed the temp route dir and sequence the two passes on the reconciliation
   version WITHOUT mistaking readiness for pass 1: the watcher sends version
   `1` BEFORE readiness (`reload_watcher.rs:229-237`), so read the version
   baseline AFTER `await_ready(ready_rx)`; create the first `.yaml` file
   (empty — the stub does not read it), wait for a version greater than that
   baseline (`await_version_after`), verify the seed (assertion in step 6)
   and the first publication, then read a FRESH baseline before creating the
   second (failing-pass) `.yaml` and waiting for a version greater than it.
5. Capture recipe (SYNC closure over a dedicated runtime, modeled on
   `route_controller_trait_tests.rs:71-149`): first call the module-local
   `ensure_global_tracing_default` guard (add a private
   `fn ensure_global_tracing_default()` in `mod tests` with the OnceLock +
   `tracing::subscriber::set_global_default(tracing_subscriber::registry())` pattern
   from `route_controller_trait_tests.rs:54-68`; `mod tests` has no such guard yet);
   then call
   `camel_component_api::test_support::log_capture::capture_logs` with a
   synchronous closure whose body (a) builds a dedicated current-thread
   runtime `tokio::runtime::Builder::new_current_thread().enable_all().build()`
   — NO start_paused, (b) `block_on`s the whole lifecycle (context build →
   DirectComponent registration → context start → watcher spawn → pass-1
   seed sequence → pass-2 failing sequence → route + publication assertions
   → stop_watcher → context stop), so the thread-local subscriber spans
   every emission including the WARN from the spawned watcher task
   (current-thread runtime). Never nest a runtime inside an async context;
   never put the route/publication assertions outside `block_on`. Only the
   captured-log inspection happens after the closure returns.
6. Assertions, all inside the `block_on` body except the capture checks:
   the publish recorder (reuse the existing `publish_logger`/`PublishLog`
   collector, `reload_watcher.rs:1310-1322` — the `spawn_watcher` helper
   hardcodes `noop_publish`, so inline the `watch_and_reload_with_barriers`
   invocation and replicate its dev-provider closure) holds exactly one
   entry after pass 2 (pass 1's rebuilt = `["seeded"]`); 
   `controller.runtime_route_ids().await` still contains `"seeded"`. After
   the capture closure returns, assert the WARN contract on the captured
   text: exactly one captured line carries ` WARN ` and a
   discovery-abort message, and that message is ENTIRELY
   `hot-reload: route discovery failed (reload aborted): Route error: routes/api.yaml (yaml_parse)`
   (the fmt line ends with this text; no appended payload, no second
   abort line), and no capture line contains document-derived detail
   (`step 'to'`, `URI '`).
7. `stop_watcher(shutdown, handle).await` and the context stop run inside the
   `block_on` body; drop the temp dir at test end.

**Tests:**
- `aborted_discovery_pass_keeps_seeded_route_and_publishes_nothing`: setup = temp route
  dir + DirectComponent + started context + seeded route applied by pass 1; action =
  failing pass 2 via the stub discover_fn; assert = exactly one WARN line whose
  message is entirely the fixed shape, no document-derived text in the capture;
  `controller.runtime_route_ids()` contains `seeded`; the publish recorder has exactly
  one entry; command = `cargo test -p camel-core --lib
  aborted_discovery_pass_keeps_seeded_route`; expected = pass (spec scenario 4).

**Acceptance:**
- `cargo test -p camel-core --lib aborted_discovery_pass_keeps_seeded_route` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- No `loud_reload_error_text` or `redact_url` reference exists in
  `crates/camel-core/src/hot_reload/` (grep count 0).

- [x] 1.1

## verification (all crates)

### Task 1.2: gate sweep — lanes, clippy, fmt, log lints, validate (exit codes recorded)

**Files:**
- none (verification only; re-runs the landed surfaces)

**Steps:**
1. `cargo test -p camel-dsl` — the camel-dsl lane (AGENTS.md `## COMPONENT LANES`,
   sqltrans-portmodel row): the `class_strings_are_distinct_and_brace_colon_free`
   unit test plus the crate's own suite.
2. `cargo test -p camel-cli --no-default-features --features flavor-regular,exec
   --no-fail-fast` — the camel-cli lane (mission gate): includes the three
   `watch_flatten_*` tests in `run_tests.rs` (spec scenarios 1-3).
3. `cargo test -p camel-core --lib --features test-support` — the camel-core lane:
   includes the scenario-4 watcher test (task 1.1) and the hot_reload suite.
4. `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` — the
   camel-core boundary lane (AGENTS.md).
5. `cargo clippy -p camel-cli -- -D warnings` and `cargo clippy -p camel-cli
   --no-default-features --features flavor-regular,exec --all-targets -- -D warnings`
   and `cargo clippy -p camel-core --all-targets -- -D warnings` — mission clippy gates.
6. `cargo fmt --check --all`, `cargo xtask lint-log-levels`,
   `cargo xtask lint-log-redaction`, `cargo xtask lint-context-citations` —
   mission lint gates.
7. `cargo test -p camel-test --features integration-tests --no-run` — the ruling's
   master-verification lane: compile-only check that camel-test's integration
   surface still builds against the changed camel-core.
8. `openspec validate watch-error-redaction --type change` — must stay `valid: true`.
9. Record every exit code in the mission report; any failure loops back to the
   owning task.

**Tests:**
- No new tests; this task runs the suites named in steps 1-8 and records exit codes.

**Acceptance:**
- Every command in steps 1-8 exits 0. A failing gate is a task failure: a follow-up
  bd records it for the master, but the mission cannot park green with a failing
  gate (the ruling's master verification requires green lanes and lints).
- `grep -rn "redact_url\|loud_reload" crates/camel-core/src/hot_reload/
  crates/camel-cli/src/commands/` returns no hits.
- The spec scenarios 1-3 are covered by the three `watch_flatten_*` tests and scenario
  4 by task 1.1's test — all four passing in the suites above.

- [x] 1.2
