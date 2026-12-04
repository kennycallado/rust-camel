# Tasks: rhai-clone-floor

Single-phase change (design.md has no `## Phases` section). All tasks
live in `crates/languages/camel-language-rhai`. The blessed design is
`openspec/changes/rhai-clone-floor/design.md`; the 667 reference branch is
`/home/shared/rust-camel-worktrees/rhai-lean-transaction` (port source for
the guard and gate machinery ONLY — its lean transaction, comparator, path
deltas, and write-back are superseded and must NOT be ported; its `commit`
replacement-arm ORDER is explicitly overridden, see design.md).

Task order is dependency-true: 1.1 wires the gate (all its non-test
consumers land in the same task), 1.2 changes the worker protocol on top,
1.3 adds the guard and the gateless restore tests, 1.4 the gated tests
(they need both the gate and the guard), 1.5 docs + measurement.

## camel-language-rhai

### Task 1.1: Wire the test gate through the mutating eval path

**Files:**
- `crates/languages/camel-language-rhai/src/lib.rs` (modified)

**Steps:**
1. Port the gate types from the 667 branch (lib.rs:1505-1548), renaming the script hook `__lean_gate` → `__eval_gate`: `pub(crate) struct GateChannels { entered: Arc<AtomicBool>, release_rx: std::sync::mpsc::Receiver<()> }` (NOT cfg-gated — `TestGate` must compile in every build), `#[derive(Clone, Default)] pub(crate) struct TestGate(Arc<Mutex<Option<GateChannels>>)>` with `fn disabled() -> TestGate { TestGate::default() }`. (`TestGate::install` is DEFERRED to Task 1.4 — it lands together with its caller so the test target never carries an uncalled fn.) Make `Mutex`, `AtomicBool`, and `Ordering` UNCONDITIONAL imports at the top of lib.rs; keep any `AtomicUsize` import test-only. One module per `use` statement per ADR-0091.
2. Port `fn register_test_gate(engine: &mut Engine, gate: &TestGate)` (667 lib.rs:1163-1198) as an associated fn on `RhaiLanguage`: no-op unless the slot carries channels; registers `__eval_gate` which takes the channels out of the mutex, sets `entered` (SeqCst), then blocks on `release_rx.recv_timeout(Duration::from_secs(30))` — `Ok(())`/`Disconnected` → `Ok(())`, `Timeout` → rhai runtime error "eval gate watchdog expired" (a watchdog FAILURE, never a success path). In the SAME channels-present branch also register `__test_panic`: `move || -> Result<(), Box<rhai::EvalAltResult>> { panic!("test-requested worker panic") }` — a deterministic way to unwind the worker so the panic exit path is exercisable. Production (empty slot) registers neither hook.
3. Add the field `gate: TestGate` to `RhaiMutatingExpression` (no cfg — compiles in every build; production always holds `TestGate::disabled()`). Set `gate: TestGate::disabled()` in `create_mutating_expression` (lib.rs:~1757).
4. Add a `gate: &TestGate` parameter to `eval_mut_sync` (last parameter) and call `RhaiLanguage::register_test_gate(&mut engine, gate);` right after `register_mutating_readers` (lib.rs:1094-1098). Thread it from the two existing callers: `eval_mut_sync_with_plan` (lib.rs:990) passes `&TestGate::disabled()`; the interim `evaluate` (lib.rs:1641-1643) reads `let gate = self.gate.clone();` (unconditional — the field exists in every build and is `disabled()` in production; one `Arc` bump + one `Option` check per eval, the cost the reviewed 667 shape accepted) and passes `&gate`. No other behaviour changes in this task — the protocol rewrite is Task 1.2.
5. `cargo fmt --check --all`; `cargo clippy -p camel-language-rhai --lib -- -D warnings` (the `#[cfg(test)]` constructor helpers arrive with their callers in Task 1.4; until then the lib target is the honest clippy scope for this task).

**Tests:**
- `command`: `cargo test -p camel-language-rhai`
- `expected`: full suite green — this task adds machinery and one inert parameter; production path unchanged (empty slot ⇒ hooks never registered).

**Acceptance:**
- `cargo test -p camel-language-rhai` exits 0.
- `cargo clippy -p camel-language-rhai --lib -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `rg -n "__lean_gate" crates/languages/camel-language-rhai/src/lib.rs` finds ZERO hits (rename complete).

- [x] 1.1

### Task 1.2: Borrow-in/deltas-out worker protocol in `eval_mut_sync`

**Files:**
- `crates/languages/camel-language-rhai/src/lib.rs` (modified)
- `crates/languages/camel-language-rhai/src/transaction.rs` (modified)

**Steps:**
1. Redefine the type alias at `lib.rs:222`: `type EvalMutResult = Result<(Value, Option<Vec<(String, EntryDelta)>>, Option<Vec<(String, EntryDelta)>>, Option<Body>), LanguageError>` — the worker returns the VALIDATED deltas, not recovered maps. Update the alias doc comment: `None` deltas mean the container is unmutated; the caller applies deltas onto its recovered originals.
2. Change the `eval_mut_sync` (lib.rs:1044) container parameters to borrows: `body: &Body, headers: &Arc<HashMap<String, Value>>, properties: &Arc<HashMap<String, Value>>` (the `gate` parameter from Task 1.1 stays last). Inside, replace `let headers_json = Arc::new(headers);` / `let properties_json = Arc::new(properties);` (lib.rs:1053-1054) with `Arc::clone(headers)` / `Arc::clone(properties)` — handle clone only, no deep copy. `bind_body` already takes `&Body` — pass `body` directly.
3. Delete the worker-side recovery and application (lib.rs:1171-1207): the `drop(engine)/drop(view)` + `Arc::unwrap_or_clone` block and the two delta-application loops. KEEP the `drop(engine); drop(headers_view); drop(properties_view);` lines (reader views must release their handles before returning) and return `Ok((result_value, header_deltas, property_deltas, body_change))` where `header_deltas`/`property_deltas` are the `Option<Vec<(String, EntryDelta)>>` already computed at lib.rs:1144-1163 and `body_change` from lib.rs:1164-1168. Update `eval_mut_sync`'s doc comment (the "Ownership protocol" paragraph): the caller-side guard owns the originals behind `Arc`s; this fn clones handles, never recovers the maps; the caller applies the validated deltas.
4. Adapt `eval_mut_sync_with_plan` (lib.rs:990, test-only) to the new signature: `Self::eval_mut_sync(ast, plan, limits, &body, &Arc::new(headers), &Arc::new(properties), &TestGate::disabled())`.
5. Add ONE test-module helper `fn commit_deltas(result: super::EvalMutResult, headers_orig: &HashMap<String, Value>, properties_orig: &HashMap<String, Value>) -> Result<(Value, Option<Body>, HashMap<String, Value>, HashMap<String, Value>), LanguageError>`: clone the originals, on the `Ok` arm apply the returned deltas exactly as the future guard's `commit` will (iterate each `Vec<(String, EntryDelta)>`: `EntryDelta::Set(v)` → `insert(k, v)`, `EntryDelta::Remove` → `remove(&k)`), return the old four-tuple; propagate the error with `?` on the `Err` arm. Adapt the FIVE direct call sites through it: `write_back_diff_never_evaluates_script_code` (lib.rs:6182), `eval_planned` (lib.rs:6295 — now returns the SAME `Result` type; its callers already `.expect(...)`), `eval_forced_full` (lib.rs:6312 — same), the probe closure (lib.rs:6533), and the `None`-override call (lib.rs:6769 — wrap BOTH override arms of `eval_mut_sync_with_plan` with `&TestGate::disabled()` AND wrap both legs at the call site with `commit_deltas` so `recomputed == big_out` compares like-for-like).
6. Adapt the production caller `RhaiMutatingExpression::evaluate` (lib.rs:~1635) INTERIM: keep the three upfront clones and their `#[cfg(test)] GUARD_FALLBACK_CLONES` increments (removed in Task 1.3), wrap each clone in `Arc::new` on the CALLER side, pass only the handles (`&Arc`) into the worker, and on success RECOVER each caller-owned `Arc` with `Arc::try_unwrap(arc).expect("the worker consumed its borrowed handle")` and apply the deltas onto the recovered maps before assigning `exchange.input.headers` / `exchange.properties` / conditionally `exchange.input.body` (same arm structure as today; no second copy of any container). Replaced whole by Task 1.3. NOTE: from this task the execution-timeout deadline covers worker eval + validation only — the design.md timeout-boundary deviation STARTS HERE (delta application moves to the async side).
7. Update the `GUARD_FALLBACK_CLONES` comment in `transaction.rs:275-296`: the counter's unit becomes ONE fallback deep clone at the guard's sole recovery site (`unwrap_or_clone_arc`, Task 1.3) — zero on clean handoffs, one per container while the dispatch worker still holds its `Arc` handle; the pre-dispatch clone-site increments disappear in Task 1.3.

**Tests:** (behaviour is identical — the deltas are the same ones the worker applied in step 8 before, now applied by the caller; no new tests)
- `write_back_diff_never_evaluates_script_code`: asserts `out_properties.get("big")` equals the original with only `k0` changed and `diff_engine_evals` delta 0 — via `commit_deltas` the same assertion stands.
- Counter pins (`each_eval_converts_each_bound_value_exactly_once`, `probe_conversions_per_evaluation_scale_with_total_buffer`, the `big_delta == 0` skip pin): they read counters INSIDE `eval_mut_sync`, unaffected by the return-shape change; `commit_deltas` preserves the compared maps bit-identically (untouched entries keep their original value handle).
- Computed-vs-forced oracle (lib.rs:~6740): `commit_deltas` on both legs keeps `recomputed == big_out` and `big_out.3 == big.properties`.
- `command`: `cargo test -p camel-language-rhai`
- `expected`: full suite green.

**Acceptance:**
- `cargo test -p camel-language-rhai` exits 0.
- `cargo clippy -p camel-language-rhai --lib -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.
- `rg -n "Arc::unwrap_or_clone\(headers_json\)|Arc::unwrap_or_clone\(properties_json\)" crates/languages/camel-language-rhai/src/lib.rs` finds ZERO hits (worker no longer recovers the maps).

- [x] 1.2

### Task 1.3: `MutatingEvalGuard` + new `evaluate` + gateless restore tests

**Files:**
- `crates/languages/camel-language-rhai/src/lib.rs` (modified)

**Steps:**
1. Add `fn unwrap_or_clone_arc<T: Clone>(arc: Arc<T>) -> T` (free fn, port of 667 lib.rs:1566-1575): `Arc::try_unwrap` → owned; `Err(arc)` → increment `crate::transaction::GUARD_FALLBACK_CLONES` under `#[cfg(test)]` then `(*arc).clone()`. Doc comment: THE sole fallback site — zero on a clean handoff, one per container while the dispatch worker provably still holds the handle.
2. Add `struct MutatingEvalGuard<'a> { exchange: &'a mut Exchange, headers: Option<Arc<HashMap<String, Value>>>, properties: Option<Arc<HashMap<String, Value>>>, body: Option<Arc<Body>> }` ported from 667 (lib.rs:1587-1654) with the design.md ordering OVERRIDES:
   - `take`: `Arc::new(std::mem::take(&mut exchange.input.headers))`, same for `exchange.properties` and `exchange.input.body` (all three impl `Default`).
   - `commit(&mut self, header_deltas: Option<Vec<(String, EntryDelta)>>, property_deltas: Option<Vec<(String, EntryDelta)>>, body_change: Option<Body>)`: **unassigned-body path restores the body FIRST** — `if let Some(arc) = self.body.take() { self.exchange.input.body = unwrap_or_clone_arc(arc); }` (`try_unwrap` is a move, no destructor runs); then headers (recover via `unwrap_or_clone_arc(self.headers.take().expect("guard owns headers until commit"))`, apply the deltas Set→insert / Remove→remove, assign `self.exchange.input.headers`); then properties the same. **assigned-body path**: headers → properties (recover+apply+assign), THEN assign the new body (drops the `Default` placeholder — trivial), and drop the ORIGINAL body `Arc` LAST — CRITICAL MIR ORDERING: clear the slot BEFORE running the destructor with `drop(self.body.take());`, NOT `self.body = None;` (assignment is drop-THEN-write: a destructor panic mid-drop leaves a zombie `Some(Arc<Body>)` in the field with its strong count already at zero, and the guard's post-panic `Drop` would try_unwrap-fail into cloning partially-destroyed data over the committed NEW body). With `drop(self.body.take())` the field is `None` before any destructor runs; a panicking destructor cannot re-enter the guard and the exchange keeps the complete NEW state on all three containers, never mixed. A panicking destructor of ANY `Body` variant — `Stream`'s boxed stream or `Bytes`' custom owner — is therefore survivable with the complete NEW state. THIS ORDER OVERRIDES 667 (whose replacement arm dropped the original body `Arc` BEFORE assigning the replacement — the exact panic window; do not copy it). Carry design.md's ordering rationale into the doc comment.
   - `impl Drop`: headers, then properties, then body LAST — each `if let Some(arc) = self.X.take() { self.exchange.X = unwrap_or_clone_arc(arc); }`. A panic in the body fallback's leftover-`Arc` drop happens after the body assignment, leaving complete as-of-dispatch state.
3. Rewrite `RhaiMutatingExpression::evaluate` (lib.rs:~1622): delete the three clone statements and their `#[cfg(test)] GUARD_FALLBACK_CLONES` increments (lib.rs:1626-1636); construct `let mut guard = MutatingEvalGuard::take(exchange);`; move `Arc::clone`s of the guard's three `Option`s (each with `.expect("guard owns the containers through dispatch")`) plus `self.ast.clone()`, `self.plan.clone()`, `self.limits.clone()`, and `let gate = self.gate.clone();` into `tokio::task::spawn_blocking(move || RhaiLanguage::eval_mut_sync(&ast, &plan, &limits, &body, &headers, &properties, &gate))`; keep the `tokio::time::timeout` + four-arm match with the SAME `LanguageError` values as today (lib.rs:1657-1679, unchanged text): success → `guard.commit(header_deltas, property_deltas, body_change)` then `Ok(value)`; eval error / join error / elapsed arms return their errors with NO restore code — the guard's `Drop` covers every non-success arm.
4. Add the test helpers (test module, ported from 667 lib.rs:7100-7136): `fn nonempty_mutation_exchange() -> Exchange` (`Message::new(Body::Text("orig".to_string()))`, header `h = "pre"`, property `k0 = 1`), `fn assert_dispatch_state_restored(exchange: &Exchange)` (k0 == 1, h == "pre", body Text("orig")), `fn current_thread_runtime() -> tokio::runtime::Runtime`.
5. Add the two GATELESS prescribed tests (tests-first: write them, watch BOTH fail against the interim evaluate — each reads a fallback delta of 3 from the interim clone increments — then make them pass with the guard):
   - `handoff_performs_no_container_clone_on_success`: exchange with `k0=1`; expression `properties.k0 = 5;`; read `crate::transaction::guard_fallback_clones()` before; `current_thread_runtime().block_on(expr.evaluate(&mut exchange))`; assert delta == 0 AND `exchange.properties.get("k0") == Some(&Value::from(5))`. Command: `cargo test -p camel-language-rhai handoff_performs_no_container_clone_on_success`.
   - `eval_error_restores_containers_without_applying`: `nonempty_mutation_exchange()`; expression `properties.k0 = 5; no_such_function();`; loop 10 iterations; per iteration assert result.is_err(), fallback delta == 0 (tokio 1.54.1 consumes the closure before `Ready` — move-back, no clone), and `assert_dispatch_state_restored`. Command: `cargo test -p camel-language-rhai eval_error_restores_containers_without_applying`.
6. `cargo fmt --check --all`; `cargo clippy -p camel-language-rhai --all-targets -- -D warnings` (test target compiles from this task on — helpers have callers).

**Tests:** (the two specs above; plus regression)
- Existing suite green, notably `test_mutating_rollback_on_error`, `test_mutating_rollback_on_error_includes_body`, `test_mutating_rollback_on_error_includes_property` (lib.rs:2254-2300 — the observable rollback contract must not move), `timeout_detail_names_custom_bound_mutating` (lib.rs:5957), and the Task 1.2 counter/oracle pins.
- `command`: `cargo test -p camel-language-rhai`
- `expected`: pass after this task.

**Acceptance:**
- `cargo test -p camel-language-rhai` exits 0.
- `cargo clippy -p camel-language-rhai --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.
- `rg -n "clone\(\)" crates/languages/camel-language-rhai/src/lib.rs` shows NO `exchange.input.headers.clone()` / `exchange.properties.clone()` / `exchange.input.body.clone()` inside `RhaiMutatingExpression::evaluate` (clone-upfront gone).
- No new `unwrap()` outside tests (`cargo xtask lint-unwrap` exits 0).

- [x] 1.3

### Task 1.4: Gated restore tests + skipped-container + partial-transaction pins

**Files:**
- `crates/languages/camel-language-rhai/src/lib.rs` (modified — test module only)

**Steps:**
1. Add the gate-side test helpers WITH their callers (defined and used in the same task so nothing is dead): `#[cfg(test)] fn install(channels: GateChannels) -> TestGate { TestGate(Arc::new(Mutex::new(Some(channels)))) }` on `TestGate` (deferred from Task 1.1), `#[cfg(test)] pub(crate) struct GateHandle { entered: Arc<AtomicBool>, release_tx: std::sync::mpsc::Sender<()> }` (667 lib.rs:1544-1548), `#[cfg(test)] fn create_mutating_expression_with_test_gate(&self, script: &str) -> Result<(Box<dyn MutatingExpression>, GateHandle), LanguageError>` (667 lib.rs:1852-1875: build `Arc::new(AtomicBool::new(false))` + `std::sync::mpsc::channel()`, install `TestGate::install(GateChannels { entered: Arc::clone(&entered), release_rx: rx })`, return expression + `GateHandle { entered, release_tx: tx }`), and `#[cfg(test)] fn wait_for_gate_entered(entered: &AtomicBool)` as a FIXED-ITERATION spin: `for _ in 0..10_000 { if entered.load(Ordering::SeqCst) { return; } std::thread::sleep(Duration::from_millis(1)); } panic!("the gated worker never reported entered");` — NO wall-clock comparison anywhere (the mission forbids wall-time assertions; the helper form keeps the sleep out of `lint-test-sleep` scope).
2. Add the three gated restore tests (gated script `properties.k0 = 5; headers["h"] = "changed"; body = "written";` then the hook; own the future plainly — `tokio::pin!` would shadow the owner and dropping the `Pin<&mut _>` would NOT cancel; single-poll dispatch proof via `std::future::poll_fn` asserting pending exactly once; `wait_for_gate_entered`; read the counter before the destructive step; release via `handle.release_tx.send(())` and `runtime.shutdown_background()` AFTER all assertions):
   - `timeout_restores_containers_without_applying`: `RhaiLanguage::with_limits(RhaiLimitsConfig { execution_timeout_ms: Some(20), ..RhaiLimitsConfig::default() })`; script ends `__eval_gate();`; `block_on(fut)` → expect `LanguageError::EvalFailure { class: ExpressionErrorClass::Timeout, .. }`; assert delta == 3 (one counted fallback per container while the gated worker holds the Arcs — the gated test's exact pin, not a production guarantee) and `assert_dispatch_state_restored`. Command: `cargo test -p camel-language-rhai timeout_restores_containers_without_applying`.
   - `dropped_future_restores_containers_without_applying`: same limits and script; `drop(fut);` (dropping the OWNING future cancels it; the worker stays gated); assert delta == 3 and `assert_dispatch_state_restored`. Command: `cargo test -p camel-language-rhai dropped_future_restores_containers_without_applying`.
   - `worker_panic_restores_containers`: DEFAULT limits (`RhaiLanguage::new()`); the hooks register only on a gated expression, so build via `create_mutating_expression_with_test_gate` with script `properties.k0 = 5; headers["h"] = "changed"; body = "written"; __test_panic();` — but NO gate preamble: `__test_panic()` never sets `entered` and the worker may finish before the first poll, so there is NO single-poll proof, NO `wait_for_gate_entered`, and NO release step (the channels stay in the slot — the worker panics before `__eval_gate` ever takes them — and drop with the expression); simply `block_on(fut)` and assert Err `LanguageError::EvalFailure { class: ExpressionErrorClass::Runtime, position: None, detail: None }` (the join-error arm), fallback delta == 0 (the closure is consumed during unwind — move-back), and `assert_dispatch_state_restored`. Command: `cargo test -p camel-language-rhai worker_panic_restores_containers`.
3. Add `skipped_container_is_not_cloned_either`: `nonempty_mutation_exchange()` plus property `k1`; ungated expression using the COERCED reader form through a method callback — `let v = ["k0"].map("property"); headers["h"] = "written"; v[0]` (rhai coerces the string to `FnPtr` for `map`; reader reachability is NOT a binding input — AMENDMENT 4 — so `properties` stays `Skip`); ALSO compute the plan test-side over the same script (`RhaiLanguage::create_base_engine(&limits)` + `engine.compile(script)` + `BindingPlan::compute(&ast)` — the same computation the constructor caches) and assert `plan.properties == ContainerPlan::Skip`; assert the result value equals the pre-run `k0` value (the reader answers from the pre-run JSON), fallback delta == 0, `exchange.properties` unchanged (k0 and k1 both intact), `exchange.input.headers.get("h") == Some(&Value::String("written".into()))`. Command: `cargo test -p camel-language-rhai skipped_container_is_not_cloned_either`.
4. Add `exchange_never_observes_a_partial_transaction`: expression `headers["h"] = "v"; properties["p"] = 0.0 / 0.0;` on `nonempty_mutation_exchange()` — the post-eval diff computes header deltas fine, then the properties outbound conversion REFUSES the non-finite float (`dynamic_to_value`, converter.rs:129-132), nothing commits; assert result.is_err() matching `LanguageError::ConversionError { target: "property entry", .. }`; then compare the COMPLETE containers, not spot keys: `exchange.properties` equals the ORIGINAL fixture map exactly (k0 == 1 present, NO `p` key inserted), `exchange.input.headers` equals the original (`h == "pre"`, no `v`), body still `Text("orig")`. Command: `cargo test -p camel-language-rhai exchange_never_observes_a_partial_transaction`.
5. Confirm the pre-existing coerced-reader pin still passes (same AMENDMENT-4 semantics): `reader_reachable_from_a_coerced_string_reads_a_skipped_container` (lib.rs:7449).
6. `cargo fmt --check --all`; `cargo clippy -p camel-language-rhai --all-targets -- -D warnings`.

**Tests:** (the five specs above are the Tests block)
- `command`: `cargo test -p camel-language-rhai`
- `expected`: pass after this task (these five complete the mission-prescribed matrix plus the expert-added panic pin and all-three-container refusal assertion).

**Acceptance:**
- `cargo test -p camel-language-rhai` exits 0 (full suite — the 347+ count, binding-plan plan tests and oracle included).
- The five new test names all appear in the passing output.
- `cargo fmt --check --all` and `cargo clippy -p camel-language-rhai --all-targets -- -D warnings` exit 0.

- [x] 1.4

### Task 1.5: docs audit + A/B acceptance on the persistent harness

**Files:**
- `docs/src/languages/rhai.md` (modified)

**Steps:**
1. Audit the cost section (docs/src/languages/rhai.md ~130-145). Rewrite the sentence "The caller-side exchange field clones are still paid; the saving covers conversion, binding, and diff only." — it becomes FALSE under this change (the ownership guard eliminates the caller-side clones on the success path). State it factually without invented numbers: a script step now moves the exchange containers into the evaluation dispatch and restores or commits them without a whole-container copy on the completed path, so the saving covers the caller-side clone AND conversion, binding, and diff. QUALIFY the wording so it does not overclaim: on a timeout or cancellation the restore may still deep-clone a container from its `Arc` while the worker holds a handle (the counted fallback). Do not quote new ms figures in user docs (measured medians live in the mission record, not docs).
2. Sweep the rest of rhai.md's rhai-cost prose for other sentences made false by the guard (any remaining claim that exchange fields are cloned per script-step evaluation); fix ONLY sentences that became false; touch nothing else. SCOPE ADJUDICATION for the "Measured cost" section: the measurement TABLES and the plan-build HISTORY stay untouched (they are records of the measured binaries); the PRESENT-TENSE residual sentence inside it (~line 181, "That residual is the unconditional pre-evaluation deep clone ... taken before the binding plan is consulted") describes live behaviour that this change removes — treat it as stale and update it to the new mechanism (containers moved into the dispatch, no whole-container copy) without invented numbers.
3. Build the A/B binary: `CARGO_TARGET_DIR=/home/shared/tmp/rhai-clone-floor/target cargo build -p camel-cli --release --no-default-features --features flavor-regular` (flavor-full is unbuildable in this environment: cmake/librdkafka; cold build ~25 min — poll in-turn, never detach), then `mkdir -p /home/shared/tmp/rhai-ab/floor && cp /home/shared/tmp/rhai-clone-floor/target/release/camel /home/shared/tmp/rhai-ab/floor/camel`.
4. Run the persistent-exchange harness with the EXACT FIXED-COUNT recipe from the archived `openspec/changes/archive/2026-12-02-rhai-binding-plan/tasks.md` steps 2-3 (lines 566-603), adapted: LOCAL COPIES of the scripts under `/home/shared/tmp/rhai-clone-floor/var/` (never the originals, never inside the repo), driver invocations substituting `floor` for `plan` against the same baseline directory names; keep the loop defaults (R=4 small fixture, R=12 at the 5001-entry fixtures, both loop counts on the SAME payload), 3 valid samples per endpoint, at most 2 retries per endpoint, a class that cannot produce 3 valid samples is FAILED with whatever it collected (no median over fewer than three, no invented number, never an unbounded wait); classes: A — 5001-key `properties.buf`, literal-only loop script (`1 + 1`), target ≤0.05 ms; B — same fixture, `let x = properties.buf["k0"]; x`, target ≤1.90 ms (no regress); C — wide fixture `properties.p0..p5000`, read variant `let x = properties.p0; let y = properties.p5000; [x, y]`, target ≤0.06 ms; D — `properties.buf` nested, `let x = properties.buf["k0"]; properties.buf["k0"] = x + 1;`, target ≤2.0 ms (no regress); the archived C' write-variant may be run and recorded with NO target, like the archived change did. Normalization: `per_eval_ms = 1000 * (median_seconds_big − median_seconds_small) / (n_big − n_small)` with n_big=12, n_small=4 at the 5001 fixtures; report BOTH endpoint medians AND the normalized per-eval figure for every class; raw samples before normalization. ALL FOUR mission classes govern and any miss is reported, never tuned away: the blessing did not waive them; a miss parks the mission with the numbers and the diagnosis. (The supplied baseline figures in the harness docs are historical; label rerun shapes accordingly.)
5. Keep `/home/shared/tmp/rhai-clone-floor/target` under 20 G (another mission builds in parallel).

**Tests:** (docs + measurement; no new unit tests)
- `command`: `cargo test -p camel-language-rhai` (suite stays green after the docs edits; `doc-guide-test`/mdbook is CI-owned — if a local mdbook toolchain exists, also `cd docs && mdbook test`, else note it as deferred to CI).
- `expected`: pass; harness medians recorded for all four classes.

**Acceptance:**
- `rg -n "caller-side exchange field clones are still paid" docs/src/languages/rhai.md` finds ZERO hits.
- The four raw medians are recorded with their class letters in the task report.
- `cargo test -p camel-language-rhai` exits 0.

- [x] 1.5
