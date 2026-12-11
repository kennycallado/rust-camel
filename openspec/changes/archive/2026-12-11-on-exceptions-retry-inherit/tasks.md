# Tasks: on-exceptions-retry-inherit

Environment for every task: worktree `/home/shared/rust-camel-worktrees/on-exceptions-retry-inherit`, `export CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target`, `export TMPDIR=/home/shared/tmp`. Never run cargo without `CARGO_TARGET_DIR`.

## camel-dsl

### Task 1.1: Red-first integration test — the five-case inheritance matrix

**Files:**
- `crates/camel-dsl/tests/on_exceptions_retry_inherit_test.rs` (new)

**Steps:**
1. Read `crates/camel-dsl/tests/on_exception_code_tests.rs` end to end and mirror its harness exactly: `yaml_route`-style YAML route builder (`direct:start` + `error_handler` block + steps calling the failing route), a Rust-built failing `RouteDefinition`, a `run(definitions, exchange)` helper that builds a `CamelContext`, registers `DirectComponent` + `MockComponent`, adds the definitions, starts, and fires `direct:start` via producer `oneshot`.
2. Extend the harness with:
   - `counting_failing_route(from: &str, counter: Arc<AtomicUsize>) -> RouteDefinition` — a `direct:fail` route whose single `BuilderStep::Processor` increments `counter` and returns `Err(CamelError::ProcessorError("boom".into()))` on every call (clone the Arc into the closure, same style as `camel-core/tests/error_handler_retry_without_dlc_test.rs::failing_step`).
   - `retry_4()` = `"      retry:\n        max_attempts: 4\n        initial_delay_ms: 1\n        multiplier: 1.0\n        max_delay_ms: 1\n"` and `retry_2()` = `"          retry:\n            max_attempts: 2\n            initial_delay_ms: 1\n            multiplier: 1.0\n            max_delay_ms: 1\n"` — both return the full four-field YAML string with 1 ms backoff so no test ever waits on the serde defaults (100 ms / 2.0 / 10 000 ms, `route_ast.rs:470-479`).
   - `ex.input.header(name)` returns `Option<&Value>` (`crates/camel-api/src/message.rs:39`): `assert_eq!(ex.input.header(HEADER_REDELIVERY_MAX_COUNTER), Some(&Value::Number(serde_json::Number::from(4))))`; absence is `assert_eq!(ex.input.header(HEADER_REDELIVERED), None)` (`use camel_api::error_handler::{HEADER_REDELIVERED, HEADER_REDELIVERY_COUNTER, HEADER_REDELIVERY_MAX_COUNTER}`), in the same `serde_json::Value` style as `crates/camel-test/tests/on_exceptions_handled_by_test.rs:247-258`.
3. Write the five test functions below. All use `#[tokio::test(flavor = "multi_thread")]`. All YAML routes declare `from: direct:start`, steps `- to: "direct:fail"`, and the error_handler shown. Absorbing clauses are `{message_contains: <needle>, handled: true}` with NO `steps` and NO `handled_by` — the proven `CODE_CLAUSE` shape of `on_exception_code_tests.rs:94-105`. Do not use `steps: [- to: …]`: a `to:` step is not executable inline in a clause, and `handled: true` then fails the load (`compile.rs:1129-1135`). Compose each error_handler YAML by interpolating ONLY the complete helper string from `retry_4()`/`retry_2()` (never a partial retry fragment), so the helpers are used and no dead code trips clippy. The two DLC scenarios use `dead_letter_channel: "mock:dlc"`. The test owns the mock: `let mock = MockComponent::new();` then `run(definitions, mock.clone())`; `run` registers the clone it is given (`MockComponent` is `Clone`, every clone shares one registry — `crates/components/camel-mock/src/lib.rs:205-222`). Read the delivery with `mock.get_endpoint("dlc")` (name without scheme; `Option<Arc<MockEndpointInner>>`, `lib.rs:242`), then `.get_received_exchanges().await` (`async`, `Vec<Exchange>`, `crates/components/camel-mock/src/inner.rs:75`).
   - `inherited_by_clause_without_retry` — error_handler: route-level `retry` block (4 attempts, 1 ms, 1.0, 1 ms) plus clause `{message_contains: "boom", handled: true}` (no clause retry). Act: fire one exchange. Assert: `counter == 5`; returned exchange is `Ok` and its input carries `CamelRedeliveryMaxCounter == Number(4)` and `CamelRedelivered == Bool(true)`.
   - `clause_retry_overrides_route_retry` — error_handler: route-level `retry` block (4 attempts, 1 ms, 1.0, 1 ms) plus clause `{message_contains: "boom", handled: true, retry: {max_attempts: 2, initial_delay_ms: 1, multiplier: 1.0, max_delay_ms: 1}}`. Assert: `counter == 3`; returned exchange carries `CamelRedeliveryMaxCounter == Number(2)`.
   - `unmatched_error_gets_route_policy` — error_handler: `dead_letter_channel: "mock:dlc"`, route-level `retry` block (4 attempts, 1 ms, 1.0, 1 ms), clause `{message_contains: "never-matches", handled: true}`. Assert: `counter == 5`; `run` returns `Err` whose message contains `boom` (the clause must not have absorbed it); the `mock:dlc` endpoint holds exactly 1 received exchange and it carries `CamelRedeliveryMaxCounter == Number(4)`.
   - `no_retry_anywhere_runs_once` — error_handler: clause `{message_contains: "boom", handled: true}` only, no route retry. Assert: `counter == 1`; returned exchange is `Ok`; input has NO `CamelRedelivered` and NO `CamelRedeliveryMaxCounter` header.
   - `route_retry_only_no_clauses` — error_handler: `dead_letter_channel: "mock:dlc"`, route-level `retry` block (4 attempts, 1 ms, 1.0, 1 ms), no `on_exceptions`. Assert: `counter == 5`; `run` returns `Err`; the `mock:dlc` endpoint holds exactly 1 received exchange carrying `CamelRedeliveryMaxCounter == Number(4)`.
4. Run the suite on the UNFIXED tree (the code tree equals `9dfc77c12`; HEAD `c60be08cc` adds only the four `openspec/` files of the blessed spec): `CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl --test on_exceptions_retry_inherit_test`. Capture the full output to `/home/shared/tmp/on-exceptions-retry-inherit/red-on-main.txt`.
5. Extract the exact failure text of the two red cases (the `assert_eq!` panics with the counter left/right values and the panic test names) and return it verbatim in your report.

**Tests:** (the five functions above ARE the deliverable of this task)
- `inherited_by_clause_without_retry`: setup = YAML route (route retry 4, absorbing clause without retry) + `direct:fail` counting route → action = one `direct:start` fire → assert = 5 invocations, `CamelRedeliveryMaxCounter: 4`, `Ok` reply. Command: `cargo test -p camel-dsl --test on_exceptions_retry_inherit_test inherited_by_clause_without_retry`. Expected NOW: **FAIL** (counter is 1 on `9dfc77c12`).
- `clause_retry_overrides_route_retry`: setup = route retry 4 + clause retry 2 → action = one fire → assert = 3 invocations, header `2`. Command: `cargo test -p camel-dsl --test on_exceptions_retry_inherit_test clause_retry_overrides_route_retry`. Expected NOW: **PASS** (pinning guard).
- `unmatched_error_gets_route_policy`: setup = DLC route + route retry 4 + non-matching absorbing clause → action = one fire → assert = 5 invocations, `Err` reply, 1 DLC exchange with header `4`. Command: `cargo test -p camel-dsl --test on_exceptions_retry_inherit_test unmatched_error_gets_route_policy`. Expected NOW: **FAIL** (counter is 1: `left: 1`, `right: 5`; the reply is `Err(ProcessorError("boom"))` and `mock:dlc` holds 1 exchange with no redelivery headers).
- `no_retry_anywhere_runs_once`: setup = absorbing clause only → action = one fire → assert = 1 invocation, `Ok`, no redelivery headers. Command: `cargo test -p camel-dsl --test on_exceptions_retry_inherit_test no_retry_anywhere_runs_once`. Expected NOW: **PASS** (scenario (a) guard).
- `route_retry_only_no_clauses`: setup = DLC + route retry 4, no clauses → action = one fire → assert = 5 invocations, `Err`, DLC header `4`. Command: `cargo test -p camel-dsl --test on_exceptions_retry_inherit_test route_retry_only_no_clauses`. Expected NOW: **PASS** (pinning guard).

**Acceptance:**
- The suite output in `red-on-main.txt` shows exactly: `inherited_by_clause_without_retry` FAILED and `unmatched_error_gets_route_policy` FAILED (assertion text captured verbatim), the other three PASSED.
- Each red case fails on its counter `assert_eq!` (`left: 1`, `right: 5`), not on a load panic.
- `cargo fmt --check -p camel-dsl` exits 0 (fmt the new file if needed before the red run so the red text is the only diff).
- Report contains the two red assertion lines verbatim.

- [x] 1.1

### Task 1.2: Inheritance lowering in `compile_error_handler_with` + compile-level override pin

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)

**Steps:**
1. In `compile_error_handler_with` (`crates/camel-dsl/src/compile.rs:1007`), add one local helper beside the function:
   `fn apply_redelivery(builder: camel_api::error_handler::ExceptionPolicyBuilder, retry: &DeclarativeRedeliveryPolicy) -> camel_api::error_handler::ExceptionPolicyBuilder` — body: `let builder = builder.retry(retry.max_attempts); let builder = builder.with_backoff(Duration::from_millis(retry.initial_delay_ms), retry.multiplier, Duration::from_millis(retry.max_delay_ms)); if retry.jitter_factor > 0.0 { builder.with_jitter(retry.jitter_factor) } else { builder }`. (If `ExceptionPolicyBuilder` is not reachable at that path, use the path compile.rs already has in scope for the builder's methods — check the `use` block first; do NOT add new camel-api visibility.)
2. In the clause loop, replace the block at lines 1061-1070 (the `if let Some(retry) = clause.retry` block that applies `builder.retry(retry.max_attempts)` + `with_backoff` + conditional `with_jitter`) with:
   `let effective_retry = clause.retry.as_ref().or(def.retry.as_ref());` then `if let Some(retry) = effective_retry { builder = apply_redelivery(builder, retry); }` with the comment: clause retry overrides the route default entirely; an omitting clause inherits it. No field-wise merge.
3. Replace the `} else if let Some(retry) = def.retry {` arm at line 1168 with a standalone block placed AFTER the whole `if let Some(on_exceptions)` block, shaped exactly `if let Some(retry) = def.retry { let builder = config.on_exception(|_e| true); config = apply_redelivery(builder, &retry).build(); }` (the catch-all `on_exception(|_e| true)` passes the owned policy by reference), with the comment: catch-all fallback appended LAST so authored clauses keep first-match-wins; unmatched errors get the route policy. Preserve the existing `use_original_message` copy and the `Ok((config, extension_requirements))` tail exactly.
4. **Red first.** Add the three unit tests below BEFORE steps 1–3 touch `compile_error_handler_with`, run `cargo test -p camel-dsl --lib -- clause_retry_override_is_total_and_route_retry_is_default clause_without_retry_inherits_route_policy no_retry_blocks_produce_no_redelivery_policy`, and append the output to `red-on-main.txt`. Expected on the unfixed function: `clause_retry_override_is_total_and_route_retry_is_default` FAILED at `assert_eq!(config.policies.len(), 2)` (`left: 1`, `right: 2` — the route-policy catch-all is absent); `clause_without_retry_inherits_route_policy` FAILED at its first assertion (`left: None`, `right: Some(4)`); `no_retry_blocks_produce_no_redelivery_policy` PASSED. Then implement steps 1–3.
5. Add a `#[cfg(test)]` unit test in compile.rs next to the existing `test_compile_error_handler_*` tests (precedent at `compile.rs:3061`), named `clause_retry_override_is_total_and_route_retry_is_default`:
   - setup: a `DeclarativeErrorHandler` with `retry: Some(route policy: max_attempts 4, initial_delay_ms 100, multiplier 2.0, max_delay_ms 1000, jitter_factor 0.0)` and `on_exceptions: Some(vec![one clause])` where the clause has `kind: Some("Io")` and `retry: Some(clause policy: max_attempts 2, initial_delay_ms 5, multiplier 3.0, max_delay_ms 50, jitter_factor 0.0)`; fill the remaining fields exactly as the existing `test_compile_error_handler_use_original_message_retry_only` test fills them → call the same entry that test uses (`compile_error_handler`).
   - act: none (pure compile).
   - assert: `config.policies[0].retry` field-by-field equals the CLAUSE values (`retry.as_ref().map(|p| p.max_attempts) == Some(2)`, plus separate asserts for `initial_delay == Duration::from_millis(5)`, `multiplier` == 3.0, `max_delay == Duration::from_millis(50)` — `RedeliveryPolicy` derives only `Debug, Clone`, no `PartialEq`, so mirror the field-wise style of `test_compile_error_handler_on_exceptions_order_preserved`, compile.rs:3034-3041) — the override is total; `config.policies` has exactly 2 entries and `config.policies[1].retry` field-by-field equals the ROUTE values — the catch-all carrying the route default is appended last.
   - add a second unit `clause_without_retry_inherits_route_policy`: same route policy, clause `{kind: Some("Io")}` without retry; assert `policies[0].retry` equals the ROUTE values (inheritance materialized per clause) and `policies[1]` still carries the route values; and a third unit `no_retry_blocks_produce_no_redelivery_policy` with neither block: assert every `policies[i].retry.is_none()`.
6. Run the full dsl suite plus the new integration file:
   `CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl`
7. `cargo fmt --check -p camel-dsl` and `CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target cargo clippy -p camel-dsl --all-targets -- -D warnings`; fix any issue.

**Tests:**
- `clause_retry_override_is_total_and_route_retry_is_default`: setup = handler with route retry (4/100/2.0/1000) + clause retry (2/5/3.0/50) → action = compile → assert = policies[0].retry == clause values, policies.len() == 2, policies[1].retry == route values. Command: `cargo test -p camel-dsl --lib clause_retry_override_is_total_and_route_retry_is_default`. Expected AFTER Task 1.2: **PASS**. (Added in Task 1.2 before the fix: red on the unfixed function, see step 4.)
- `clause_without_retry_inherits_route_policy`: setup = route retry only, clause without → assert = policies[0].retry == route values, policies[1].retry == route values. Command: `cargo test -p camel-dsl --lib clause_without_retry_inherits_route_policy`. Expected AFTER: **PASS**.
- `no_retry_blocks_produce_no_redelivery_policy`: setup = no retry anywhere, one clause → assert = all `policies[i].retry.is_none()`. Command: `cargo test -p camel-dsl --lib no_retry_blocks_produce_no_redelivery_policy`. Expected AFTER: **PASS**.
- All five Task 1.1 integration tests: Command: `cargo test -p camel-dsl --test on_exceptions_retry_inherit_test`. Expected AFTER: all five **PASS** (the two red cases flip green).
- Regression: `cargo test -p camel-dsl` (whole crate) — every pre-existing test, including the pinned scenario (a) surface in `tests/on_exception_code_tests.rs` and transacted rejections, must stay green. The runtime pin of scenario (a) itself is `zero_retry_delegation_runs_once_then_delegates` (`camel-test/tests/on_exceptions_handled_by_test.rs:139`) — it builds its `ErrorHandlerConfig` with the camel-api builder and never passes through the lowering, so it cannot move; the in-crate guard for the same semantics is `no_retry_anywhere_runs_once`. Expected: PASS.

**Acceptance:**
- The three new unit tests pass; the integration matrix passes 5/5; `cargo test -p camel-dsl` exits 0.
- `red-on-main.txt` also holds the unit section with exactly those two FAILED and the guard PASSED.
- `cargo fmt --check -p camel-dsl` exits 0; `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `git -C $WT diff` shows compile.rs changed ONLY inside `compile_error_handler_with` + the new helper + the new `#[cfg(test)]` tests (no other function touched, no camel-api change).

- [x] 1.2

### Task 1.3: Docs alignment + pinned-oracle verification

**Files:**
- `crates/camel-dsl/README.md` (modified)
- `docs/src/concepts/error-handling.md` (modified)

**Steps:**
1. `crates/camel-dsl/README.md` around line 585: the route-level `retry` block inside the `error_handler` YAML example is commented "Legacy single catch-all retry (still supported)". Keep that comment and add one line directly after the retry block's YAML — a `#` comment inside the yaml fence, same style as the two existing comment lines — saying: the route-level retry is the default redelivery policy for the whole handler — a clause that omits `retry` inherits it, a clause that declares `retry` overrides it entirely, and an error that matches no clause still gets it.
2. `docs/src/concepts/error-handling.md` around line 192: the sentence "With no `retry` block, the step runs once and then delegates; no `CamelRedelivered` header is set." is only true when the route declares no retry block either. Rewrite that sentence to: "With no `retry` block in the clause and no route-level `retry` block, the step runs once and then delegates; no `CamelRedelivered` header is set. When the route declares a `retry` block, a clause without its own inherits it, and an error that matches no clause is retried by the route policy." Read the whole surrounding section first and touch nothing else.
3. Run the pinned oracle suite that guards the business-error exemption (must be untouched): `CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target TMPDIR=/home/shared/tmp cargo test -p camel-core --test error_handler_retry_without_dlc_test`.
4. Run the mission gate pair for the touched crates: `CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl` and `CARGO_TARGET_DIR=/home/shared/tmp/on-exceptions-retry-inherit/target TMPDIR=/home/shared/tmp cargo test -p camel-core --lib`.
5. Report every command with its exit code.

**Tests:**
- `error_handler_retry_without_dlc_test` (existing, pinned): Command: `cargo test -p camel-core --test error_handler_retry_without_dlc_test`. Expected: **PASS** (4/4 cases — proves the runtime contract did not move).
- `cargo test -p camel-dsl`: Expected: **PASS**. `cargo test -p camel-core --lib`: Expected: **PASS**.

**Acceptance:**
- All commands exit 0; exit codes recorded in the report.
- `git -C $WT diff` for this task touches only the two doc files.

- [x] 1.3
