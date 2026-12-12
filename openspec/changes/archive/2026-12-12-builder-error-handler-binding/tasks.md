# Tasks: builder-error-handler-binding

## camel-test

### Task 1.1: Author the five binding/dispatch regression tests (red-first capture)

**Files:**
- `crates/camel-test/tests/error_handler_binding_test.rs` (new)

**Steps:**
1. Create the file with the file-local harness copied from the
   `business_error_policy_test.rs` pattern: the `#[ctor::ctor(unsafe)]`
   process-global registry subscriber install, `JsonLogBuffer` +
   `MakeWriter`, `capture_debug_records` (DEBUG-level fmt-json,
   `without_time`), `block_on` (current-thread runtime),
   `build_direct_producer` (via `acquire_deadline(h.ctx(), ...)` +
   `ctx.producer_context()` + registry `get("direct")` +
   `create_endpoint` + `create_producer`), and `send_when_registered`
   (5 s deadline, retry while `direct endpoint '...' not registered`).
2. Implement `builder_dlc`: `RouteBuilder::from("direct:ehb-builder-dlc")`
   `.route_id("ehb-builder-dlc")` `.process(|_| async { Err(CamelError::
   TypeConversionFailed("builder-dlc".into())) })` (via `StepAccumulator`)
   `.error_handler(ErrorHandlerConfig::dead_letter_channel("mock:dlc"))`
   `.build().unwrap()`; `h.add_route(route)`; `h.start()`; wrap the whole
   flow (context build → add → start → send → stop) in
   `capture_debug_records(|| block_on(async { ... }))`; send one
   `Exchange::default()` via `send_when_registered`.
3. Implement `canonical_dlc`: build a failing step without the builder —
   a `FailingStep` implementing
   `tower::Service<Exchange, Response = Exchange, Error = CamelError>`
   plus `Clone + Send + Sync` (required by the internal
   `BoxCloneSyncService`; `OpaqueProcessor` is `pub struct
   OpaqueProcessor(pub BoxProcessor)` in `camel-api/src/processor.rs:65`)
   with `poll_ready` → ready, `call` →
   `Err(CamelError::TypeConversionFailed("canonical-dlc".into()))`;
   wrap as `BuilderStep::Processor(OpaqueProcessor(failing_box))`;
   `RouteDefinition::new("direct:ehb-canonical-dlc", vec![step])`
   `.with_route_id("ehb-canonical-dlc")`
   `.with_error_handler(ErrorHandlerConfig::dead_letter_channel("mock:dlc"))`;
   register via `h.add_route`, send one `Exchange::default()`.
4. Implement `yaml_dlc`: `camel_dsl::parse_yaml` a route
   `id: ehb-yaml-dlc`, `from: "direct:ehb-yaml-dlc"`,
   `error_handler: { dead_letter_channel: "mock:dlc" }`,
   `steps: [- convert_body_to: "xml"]`; register via `h.add_route`; send
   `Exchange::default()` (its body is `Body::Empty`, which
   `convert_body_to: xml` fails with `TypeConversionFailed` —
   `camel-api/src/body_converter.rs:138`).
5. Implement `log_only_dispatch_record`: builder route
   `direct:ehb-log-only` `.route_id("ehb-log-only")` failing step
   `TypeConversionFailed("log-only-dispatch")` `.error_handler(
   ErrorHandlerConfig::log_only().on_exception(|e| matches!(e,
   CamelError::TypeConversionFailed(_))).build())`; capture logs; send one
   `Exchange::default()`; keep the send `Result` for the outcome assert.
6. Implement `no_handler_default_record`: builder route
   `direct:ehb-no-handler` `.route_id("ehb-no-handler")` failing step
   `TypeConversionFailed("no-handler-default")`, NO
   `.error_handler(...)` call; capture logs; send one
   `Exchange::default()`.
7. Run the file and RECORD the red/green evidence verbatim in the task
   report: `log_only_dispatch_record` MUST fail on main with a failure text
   naming the old message ("Exchange failed with no error handler
   configured" present, truthful message absent — probe B shape); the
   other four MUST pass on main (probe A/C pins).

**Tests:** (executable spec — name, arrange, act, assert)
- `builder_dlc`: builder route + DLC handler as in step 2 → send one
  exchange → `mock:dlc` received exactly 1 exchange whose error matches
  `TypeConversionFailed("builder-dlc")`; no captured record contains
  `Exchange failed with no error handler configured`.
  Command: `cargo test -p camel-test --test error_handler_binding_test builder_dlc`.
  Expected: pass on main (regression pin, probe A evidence).
- `canonical_dlc`: canonical `RouteDefinition` + DLC handler as in step 3 →
  send one exchange → `mock:dlc` received exactly 1 exchange whose error
  matches `TypeConversionFailed("canonical-dlc")`. Command:
  `cargo test -p camel-test --test error_handler_binding_test canonical_dlc`.
  Expected: pass on main (regression pin).
- `yaml_dlc`: YAML route + DLC handler as in step 4 → send one
  `Body::Empty` exchange → `mock:dlc` received exactly 1 exchange whose
  error matches `TypeConversionFailed`. Command:
  `cargo test -p camel-test --test error_handler_binding_test yaml_dlc`.
  Expected: pass on main (regression pin).
- `log_only_dispatch_record`: log-only builder route as in step 5 → send
  one exchange → assert (a) no captured record contains
  `Exchange failed with no error handler configured`; (b) exactly one
  record with target `camel_processor::error_handler`, level ERROR,
  message exactly `Exchange failed; the configured error handler has no
  delegate for this error`, and fields.error carrying
  `TypeConversionFailed("log-only-dispatch")`; (c) the send returned
  `Err(CamelError::TypeConversionFailed("log-only-dispatch"))`.
  Command: `cargo test -p camel-test --test error_handler_binding_test log_only_dispatch_record`.
  Expected: **FAIL on main** with the failure text showing the old message
  present (this is the red test; the fix lands in Task 2.1).
- `no_handler_default_record`: no-handler builder route as in step 6 →
  send one exchange → assert (a) the caller received
  `Err(CamelError::TypeConversionFailed("no-handler-default"))`; (b) a
  record with target `camel_component_direct`, level ERROR, message
  `direct consumer pipeline error` exists; (c) NO record contains
  `Exchange failed with no error handler configured` and NO record
  contains `Exchange failed; the configured error handler has no delegate
  for this error` (neither terminal handler message).
  Command: `cargo test -p camel-test --test error_handler_binding_test no_handler_default_record`.
  Expected: pass on main AND after the fix (default-behavior pin, probe C).

**Acceptance:**
- `cargo test -p camel-test --test error_handler_binding_test` compiles and
  runs; red/green evidence for all five tests recorded verbatim in the task
  report (`log_only_dispatch_record` red on main, others green).
- `cargo fmt --check -p camel-test` exits 0;
  `cargo clippy -p camel-test --test error_handler_binding_test -- -D warnings`
  exits 0.
- No modification to any existing test file or production crate in this
  task.

- [x] 1.1

## camel-processor

### Task 2.1: Make the producer-less dispatch record truthful (the fix)

**Files:**
- `crates/camel-processor/src/error_handler.rs` (modified)

**Steps:**
1. In `send_to_handler`'s `None` arm (the only definition site of the old
   message, `error_handler.rs` near line 1012–1032), replace the
   `tracing::error!` message text
   `Exchange failed with no error handler configured` with
   `Exchange failed; the configured error handler has no delegate for this error`.
2. Keep everything else byte-identical: the ERROR level, the
   `error = ?exchange.error` structured field, the
   `!matches!(..., CamelError::Business { .. })` suppression guard above
   it, and the `Ok(exchange)` return. Do NOT touch the `Some(producer)`
   arm, the dealer policy chain, dispositions, retry, DLC dispatch, or
   `use_original_message`.
3. Confirm the only remaining references to the old string are the
   expected post-fix set — `grep -rn "no error handler configured"
   crates/ examples/ docs/ README.md` must match ONLY these four files
   (zero hits in production code outside the comment): the
   absence-assertions in
   `crates/camel-test/tests/error_handler_binding_test.rs`
   (from Task 1.1) and
   `crates/camel-test/tests/business_error_policy_test.rs` (which must
   keep passing), the `route_compiler_ext.rs:289` structural comment
   ("Old path: Tower layer wrapping"), and the log-site table row in
   `crates/camel-processor/CONTEXT.md` (whose tail text Task 3.1 updates
   to the new truthful message).
4. Run the Task 1.1 test file — all five tests must now pass, with the
   Task 1.1 red evidence demonstrating the flip.

**Tests:** (executable spec — name, arrange, act, assert)
- `log_only_dispatch_record` (from Task 1.1, same assertions): must flip
  from red to green after this fix. Command:
  `cargo test -p camel-test --test error_handler_binding_test`.
  Expected: all five tests green.
- Existing neighbor suites stay green: `cargo test -p camel-processor` and
  `cargo test -p camel-test --test business_error_policy_test` (the
  business-error suppression pin at line 624 asserts the generic ERROR
  record never fires for business errors — it must stay true).

**Acceptance:**
- `cargo test -p camel-test --test error_handler_binding_test` exits 0.
- `cargo test -p camel-processor` exits 0;
  `cargo test -p camel-test --test business_error_policy_test` exits 0.
- `cargo fmt --check -p camel-processor` exits 0;
  `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- The diff of this task touches ONLY the one log-record message string in
  `send_to_handler`.

- [x] 2.1

## docs

### Task 3.1: Verify no builder doc claims a non-working error-handler surface

**Files:**
- `crates/camel-processor/CONTEXT.md` (modified — the one log-site table
  row tail, per step 2)
- `docs/**` (only if a false claim is found — expected: none)

**Steps:**
1. `grep -rn "error_handler" docs/ crates/camel-builder/ README.md` and
   review every prose hit for a claim that the builder route-level error
   handler does NOT bind, or that `log_only()` swallows errors. Known-good
   rustdoc/README claims ("Set a per-route error handler. Overrides the
   global error handler on `CamelContext`.", "Log-only error handler:
   errors are logged but not forwarded anywhere.") are accurate post-fix
   and stay.
2. Sweep `grep -rln --include='CONTEXT.md' "no error handler configured"
   crates/` and `grep -rln "no error handler configured" docs/src/` (ADRs
   under `docs/adr/` are out of bounds per `proposal.md`) for prose
   repeating the retired false text. In
   `crates/camel-processor/CONTEXT.md`
   the log-site table row tail (the text after `// log-policy:
   system-broken` at the `send_to_handler` `None` row, ~line 290) repeats
   the old message: update exactly that tail to the new truthful message
   (`Exchange failed; the configured error handler has no delegate for
   this error`), keeping the marker comment and the policy column
   unchanged. Any OTHER prose hit repeating the retired text gets the same
   one-line treatment; nothing else in those files changes.
3. If and only if a false builder-doc prose claim is found in step 1,
   correct that one line in place (English, ASD-STE style). If none is
   found, change nothing and record that conclusion in the task report.

**Tests:** (executable spec — name, arrange, act, assert)
- No new test. Verification is the grep sweep of step 1 plus:
  `cargo test -p camel-test --test error_handler_binding_test` still green.

**Acceptance:**
- The grep sweeps of steps 1–2 are recorded in the task report; the
  `camel-processor/CONTEXT.md` row tail carries the new truthful message;
  the no-false-claim conclusion for builder docs is recorded (or the
  one-line doc fix is applied).
- `cargo xtask lint-context-citations` exits 0 after the CONTEXT.md edit;
  `cargo fmt --check --all` exits 0 if any file changed; no test churn.

- [x] 3.1
