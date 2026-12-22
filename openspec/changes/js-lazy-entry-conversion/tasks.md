# Tasks: js-lazy-entry-conversion

Frozen contract: e_opus ruling 808, F1–F6 (see `design.md`). Probe facts
P1–P6 already pinned and green (`tests/pending_entry_probe_facts.rs`,
commit 93fb19479). Single phase, one crate: `camel-language-js`.

Task shape note (plan-bless round 1): pending installation, snapshot skip,
and extraction classification land ATOMICALLY in Task 1.2 — activating
pending accessors without the snapshot skip would force the getter in the
pre-run snapshot walk and turn the existing refusal test into a Runtime
error before the script runs. Task 1.1 is module-only (no strict-clippy
gate; strict clippy lands with the first production consumers in 1.2).
Task 1.3 is the delta scenario matrix (pure tests, no new production code
beyond residual plumbing).

## camel-language-js

### Task 1.1: Pending-state module — registries, host accessors, classification

**Files:**
- `crates/languages/camel-language-js/src/pending.rs` (new)
- `crates/languages/camel-language-js/src/lib.rs` (modified — `mod pending;`)
- `crates/languages/camel-language-js/src/error.rs` (modified)

**Steps:**
1. Create `src/pending.rs`, the single owner of pending state and classification:
   - `pub(crate) struct RefusalMark(JsObject)` mirroring `ReadOnlySentinel` (readonly.rs:42-55): `RefusalMark::new() -> Self` and `pub(crate) fn matches(&self, err: &JsError) -> bool` via `JsValue::strict_equals` on `err.as_opaque()` — no standalone constructor function (dead_code under `-D warnings`).
   - `pub(crate) struct PendingEntry { key: String, getter_fn: JsObject, raw: Value }` with private fields; the raw JSON leaves the module only as an owned clone.
   - `pub(crate) struct PendingMap { entries: Vec<PendingEntry> }` with:
     - `pub(crate) fn install(&mut self, data: &JsObject, key: &str, raw: Value, mark: &RefusalMark, readonly: Option<&ReadOnlySentinel>, ctx: &mut Context) -> JsResult<JsValue>` — the ONE mutable registration path. Defines on `data` the F2 accessor: configurable + enumerable; getter = `NativeFunction::from_copy_closure_with_captures` capturing the marker and ALWAYS returning `Err(JsError::from_opaque(marker))` (never materializes); setter = `throwing_mutator(readonly, ctx)` when `readonly` is `Some` (F6: read-only pending writes keep the read-only refusal), else a `NativeFunction::from_copy_closure_with_captures` capturing the backing `data` object and redefining `data[key]` via `define_property_or_throw` with a writable/enumerable/configurable data descriptor (through the captured object, never the receiver — the `camel.body` pattern, bindings.rs:316-330). Registers `PendingEntry { key, getter_fn, raw }` and returns the getter function value.
     - `pub(crate) fn classify(&self, data: &JsObject, key: &PropertyKey) -> PendingDisposition` — the CALLER supplies the backing object (the live `__data` resolved through `map_data`, bindings.rs:633-650; never a proxy, never a captured-stale object — the captured object is for descriptor inspection of the probe's ordinary-storage reads only, not a substitute for a replaced map). Resolves `PropertyKey::Index(i)` to its decimal string form (Boa emits `Index` for `"0"`-style keys; the registry is string-keyed) and `PropertyKey::String` directly, then inspects the live descriptor via `data.borrow().properties().get(&resolved_key)`. Returns `PendingDisposition` — `enum { Untouched, Written, Removed, Foreign }`: Untouched iff the descriptor is an accessor whose getter is `strict_equals` to the registered `getter_fn` (probe P5); Written iff it is a data descriptor; Removed iff no own descriptor; Foreign iff an accessor that is not ours.
     - `pub(crate) fn raw_for(&self, key: &PropertyKey) -> Option<Value>` — same Index resolution; returns an OWNED CLONE of the raw JSON (the snapshot skip and passthrough insert this clone directly; `Value: Clone` is cheap relative to conversion).
     - `pub(crate) fn is_empty(&self) -> bool`.
   - `pub(crate) fn classify_refusal(err: &JsError, mark: &RefusalMark) -> Option<JsLanguageError>` — lives HERE (bindings.rs and worker.rs both call it): `Some(TypeConversion { message: PENDING_REFUSAL_MESSAGE.to_string() })` on identity match, else None (F5).
   - `pub(crate) enum PendingDisposition { Untouched, Written, Removed, Foreign }`.
2. In `error.rs`, add `pub(crate) const PENDING_REFUSAL_MESSAGE: &str = "header or property value is beyond the JS safe integer range (±2^53-1)"` — the operand-free public message (F5); no operand formatting anywhere in the pending path.
3. Do NOT touch `worker.rs` `classify_eval_error` in this task: the classifier needs the WINNING attempt's mark, which only exists after Task 1.2 wires `AttemptPending` — Task 1.2 wires `pending::classify_refusal` into `classify_eval_error` at worker.rs:619 passing the winning mark.
4. Wire `mod pending;` into `lib.rs` (crate-private: nothing new is `pub`).

**Tests:** (unit, `#[cfg(test)] mod tests` in `pending.rs`)
- `pending_accessor_getter_always_throws_marker`: seed `JsObject::with_null_proto()` data, `PendingMap::install(&data, "big", json!(9_007_199_254_740_993i64), &mark, None, &mut ctx)` → `data.get(js_string!("big"))` → Err; `mark.matches` true; repeat read → Err again, same identity (never materializes).
- `pending_setter_replaces_accessor_with_data_property`: after install with `readonly: None`, `data.set(js_string!("big"), JsValue::from(1), false, ctx)` → Ok(true); descriptor is a data property holding 1, no getter.
- `pending_readonly_setter_throws_readonly_sentinel`: install with `readonly: Some(&sentinel)` → `data.set(...)` throws the READ-ONLY sentinel, not the refusal mark (F6; descriptor-invoked setter case — the read-only proxy's `set` trap and this throwing setter are the two write-refusal surfaces).
- `classify_dispositions`: four states — untouched accessor (identity), data property (after set), removed key (after delete), foreign accessor (`Object.defineProperty` with a script getter) → `{Untouched, Written, Removed, Foreign}`.
- `classify_resolves_index_keys`: install pending under key `"0"`, then `classify(&data, &PropertyKey::from(0u32))` → `Untouched` (numeric keys resolve to the same registry entry; after a data write through `__data[0]`, → `Written`).
- `refusal_message_is_operand_free`: `PENDING_REFUSAL_MESSAGE` contains no digit sequence beyond the `2^53-1` range constant.

**Acceptance:**
- `cargo test -p camel-language-js --lib` passes with the six new unit tests (module exercised by its own tests — no dead_code issue).
- `cargo fmt -p camel-language-js --check` exits 0.
- `cargo check -p camel-language-js` exits 0 (strict `-D warnings` clippy is deferred to Task 1.2's acceptance, after the first production consumers land).

- [x] 1.1

### Task 1.2: Activation — threshold wrapper, pending install, snapshot skip, extraction classification (F1–F5)

**Files:**
- `crates/languages/camel-language-js/src/value.rs` (modified — entry-only recursive threshold wrapper + internal `EntryError`)
- `crates/languages/camel-language-js/src/bindings.rs` (modified — `build_map_object` ~365-380; `extract_map` bindings.rs:698+, `extract_maps_from` bindings.rs:633, `extract_camel_state` bindings.rs:529; `build_camel_global` signature)
- `crates/languages/camel-language-js/src/engines/worker.rs` (modified — per-attempt state in the recycle loop; snapshot skip; extraction classification)
- `crates/languages/camel-language-js/src/expression.rs` (modified — plumb the registries to `apply_result_to_exchange` unchanged contract)

**Steps:**
1. In `value.rs`, add the crate-internal enum `enum EntryError { SafeRange, Other(JsLanguageError) }` — `JsLanguageError` itself is UNTOUCHED (it is `pub` and re-exported; a `pub(crate)` variant would be E0449, and a plain public variant would silently widen the published enum shape). `value_to_js_entry` returns `Result<JsValue, EntryError>`.
2. In `value.rs`, add `pub(crate) fn value_to_js_entry(value: &Value, ctx: &mut Context) -> Result<JsValue, EntryError>` — the map-entry-only conversion. The threshold pre-check is a RECURSIVE scan of the entry's entire `Value` subtree (the unsigned fall-through sits inside the recursive `value_to_js_inner` at value.rs:49, so a top-level-only check would leave `{"inner": u64::MAX}` degrading silently): any signed `i64` with `i.unsigned_abs() > JS_MAX_SAFE_INT_I64 as u128` (unsigned_abs handles `i64::MIN` without overflow) or any `u64` above `i64::MAX` at ANY depth → `EntryError::SafeRange`. Bound the walk at `MAX_DEPTH` (value.rs:11): past that depth stop scanning and delegate — `value_to_js` produces the proper depth `TypeConversion` refusal, so the depth error class is preserved (F1: depth/alloc errors fail install as today). Below the depth bound, delegate to the existing `value_to_js`, mapping its Err to `EntryError::Other`. The BODY path (`bindings.rs:338`) keeps plain `value_to_js` unchanged (F6; pinned by `js_body_conversion_unchanged_signed_and_unsigned`).
3. In `build_map_object`, call `value_to_js_entry` per entry. Match — `Ok(js_val)` → `deep_readonly_wrap` when read-only (unchanged) and install the data property exactly as today; `Err(EntryError::SafeRange)` → `registry.install(data, k, raw.clone(), mark, readonly, ctx).map_err(host_error)?` (pending accessor; the raw JSON is registered for snapshot/passthrough; `host_error` is the existing JsError→JsLanguageError bridge, bindings.rs:50-54); `Err(EntryError::Other(e))` → propagate `e` with `?` — depth/alloc errors fail the install as today (F1).
4. `build_camel_global` accepts the attempt state: `pending: &AttemptPending` (see step 5) plus the per-container mutable registries; thread headers/properties registries into their `build_map_object` calls. Lifecycle — ONE OWNER, PER INSTALL ATTEMPT: `run_eval` creates `AttemptPending { mark: RefusalMark, headers: PendingMap, properties: PendingMap }` INSIDE its 0..2 recycle loop (worker.rs:508-524, the `attempt_sentinel` pattern) and carries the winning attempt's state out of the loop (mirroring sentinel/stream handling), so getter identities always belong to the live bindings — a stale registry would classify untouched pending keys as `Foreign` and spuriously refuse after a recycle. Plumbing hops: `run_eval` → `install_bindings` (worker.rs:326) → `InstalledGlobals` (worker.rs:301) → `build_camel_global` → `build_map_object`. No `pub` struct gains a field.
5. Snapshot skip (F3): `extract_maps_snapshot` (worker.rs:806, riding the `bindings::extract_map` calls at worker.rs:817/824) resolves `__data` LIVE through `map_data` (bindings.rs:633-650) — never a captured-stale object — and consults the registries per key. The walk must handle `PropertyKey::Index` for REGISTERED pending keys (resolve to the decimal string and apply the pending disposition; bindings.rs:726-747 currently admits only `PropertyKey::String`, which would silently drop numeric pending entries from BOTH maps) while keeping non-pending key behavior byte-identical. `Untouched` → insert `raw_for(key)` (owned clone) and skip `js_to_value` entirely (never forces the getter); `Written`/`Foreign` → existing `extract_map` conversion; a pending key can never be `Removed` in the pre-run snapshot (removal happens during the script, after the snapshot) — `debug_assert!`.
6. Post-run extraction (F4): `extract_camel_state` (bindings.rs:529) → `extract_maps_from` (bindings.rs:633) → `extract_map` (bindings.rs:698+) keep LIVE-map resolution for ordinary extraction (bindings.rs:633-650, 703-718 — a script can REPLACE `__data` on the facade, so extraction must resolve the current backing object, not a captured one) and apply the registries per pending key, including `Index`-key resolution after overwrite (a numeric pending key that was written becomes a data property and must extract, not vanish): `Untouched` → `raw_for(key)` passthrough into the post map; `Removed` → key absent; `Written`/`Foreign` → existing `js_to_value` extraction. CLASSIFY EVERY ENTRY-READ ERROR: in the extraction error path, run `classify_refusal(err, mark)` FIRST on any error surfaced by an entry read — a script-authored accessor on a NEW non-pending key (the `spy` case) or on a pending key both surface the marker through the ordinary extraction read, and it must map to `TypeConversion { PENDING_REFUSAL_MESSAGE }` (F5), NOT the existing `ExchangeAccess` mapping at bindings.rs:726-734.
7. Worker wiring: `classify_eval_error` gains the refusal-mark check at worker.rs:619, passing the WINNING attempt's `AttemptPending.mark` (this is the first worker.rs touch of the classifier — Task 1.1 deliberately defers it).
8. `apply_result_to_exchange`/`apply_map_changes` (expression.rs:422-470) stay UNCHANGED — raw-vs-raw for untouched pending compares equal (bit-identical clones), raw-vs-extracted commits writes, present-vs-absent commits removals; only plumbing of the already-populated maps is allowed here.
9. Integrity baseline check (reviewer-verified: `integrity.rs` baselines only `eval` + prototypes + the global key set; `install_verify` compares only global own values — nothing descends into `__data`): re-grep during implementation to confirm, note in the completion summary.

**Tests:** (unit + engine level)
- `install_representable_entries_as_data_properties_today` (bindings unit): `{"ok": json!(1), "f": json!(10.0)}` → both data properties with converted values; enumeration unchanged.
- `install_refusing_entry_as_pending_accessor` (bindings unit): `{"ok": json!(1), "big": json!(9_007_199_254_740_993i64)}` → build SUCCEEDS (rc-97et2 headline at engine level); `big` is an accessor (getter = registered one); `ok` stays a data property.
- `install_unsigned_beyond_i64_entry_pending_not_f64` (bindings unit): `{"u": json!(u64::MAX)}` → build succeeds; `u` is a pending accessor, NOT a data property holding a degraded float (value.rs:36-55 fall-through must not apply on the map path).
- `entry_threshold_scan_is_recursive_nested_unsigned_refuses` (value unit): `value_to_js_entry` on `json!({"inner": u64::MAX})` → `EntryError::SafeRange`; control `json!({"inner": 1})` → Ok; `json!({"inner": 9_007_199_254_740_993i64})` → SafeRange.
- `entry_threshold_scan_respects_depth_bound` (value unit): a 200-level nested fixture (MAX_DEPTH = 128 at value.rs:11; `test_depth_limit` at value.rs:435-445 precedent) whose OVERSIZED integer leaf sits BEYOND the depth bound → `EntryError::Other` wrapping the depth `TypeConversion` — NOT SafeRange (an unbounded pre-scan would return SafeRange and mask the depth refusal; this fixture proves the bound). Complement: a fixture with an oversized integer at depth < 128 and a depth overflow deeper still → `EntryError::SafeRange` (the scan, like the converter at value.rs:27-30/63-68, stops at the first error — an earlier depth failure cannot be masked by a later oversized sibling and vice versa).
- `install_other_conversion_error_fails_as_today` (bindings unit): 200-level nested-array fixture → whole build fails with `JsLanguageError::TypeConversion` (the depth-overflow variant; NOT `Limit`, which is `RuntimeLimit`-only per error.rs:23-27).
- `pending_getter_throws_through_map_object` (bindings unit): after the mixed build, `data.get(js_string!("big"))` → Err matched by the attempt's `RefusalMark`.
- `numeric_pending_key_write_and_removal_commit` (EXPRESSION level, through `JsMutatingExpression` — worker-map results alone do not prove an Exchange commit, expression.rs:560-562): fresh exchange with header key `"0"` (numeric, `PropertyKey::Index`) holding the beyond-safe integer; two steps — `camel.headers.set("0", 1)` and `camel.headers.remove("0")` on two fresh fixtures — assert the EXCHANGE holds `1` after the first and the key is absent after the second (Index keys resolve through the registries in BOTH walks; without this the raw snapshot is missing and `apply_map_changes` cannot commit, expression.rs:460-468).
- `recycle_attempt_reinstalls_pending_registries` (worker unit, NON-WRITABLE `camel` fixture at worker.rs:1404-1434 forces the install retry; the SCRIPT READS the pending key so classification is proven on the winning retry, not a subsequent fresh-bindings eval): source reads `big` after triggering the poison → assert exactly ONE recycle happens, the read REFUSES with Conversion class (classified with the winning attempt's mark — no spurious Foreign), and `big` passes through untouched (no Exchange mutation).
- Existing-pin (green before AND after, run don't edit): `js_conversion_refusal_maps_to_conversion_class` (expression.rs:1626 — reads `big`; with the snapshot skip in place the refusal surfaces at the script read, classified Conversion, unchanged).

**Acceptance:**
- `cargo test -p camel-language-js` passes (unit + probe suites).
- `js_conversion_refusal_maps_to_conversion_class` green.
- `cargo clippy -p camel-language-js --all-targets -- -D warnings` exits 0 (strict clippy lands here, with the production consumers wired).
- `cargo fmt -p camel-language-js --check` exits 0.

- [x] 1.2

### Task 1.3: Delta scenario matrix — executable spec tests (no new production code beyond residual plumbing)

**Files:**
- `crates/languages/camel-language-js/src/expression.rs` (modified — add tests; residual plumbing only)

**Steps:**
1. Add the delta scenario matrix as `#[cfg(test)]`/`#[tokio::test]` tests, using `JsMutatingExpression::new(source.to_string(), engine(), 5_000)` / read-only expression / predicate fixtures exactly like `js_conversion_refusal_maps_to_conversion_class`. Each entry lists fixture + exact assertion; all are NEW tests except the run-only pins at the end:
   - `js_untouched_pending_header_passes_and_stays_bit_identical` — fixture: header `big` = 9007199254740993, step assigns header `h` = `"x"`; assert: step SUCCEEDS, `big` still `json!(9007199254740993i64)` AND `h` holds `"x"` (committed-write assertion per spec.md:53-59).
   - `js_untouched_pending_property_passes_and_stays_bit_identical` — property `big`, step assigns the body `"b"`; assert success, `big` bit-identical, body committed.
   - `js_untouched_pending_passes_in_predicate_mode` — fixture per spec.md:18-20 ("read-only expression, or predicate"): a `js` predicate over an exchange with pending header `big`, predicate source never reading `big`; assert the predicate evaluates (true/false per its source) and `big` stays bit-identical.
   - `js_pending_read_refuses_operand_free_and_repeatable` — two sequential evaluates of `camel.headers.get('big')` on the same exchange; both fail `LanguageError::ConversionError`; `!err.to_string().contains("9007199254740993")`; exchange unchanged; the SECOND refusal is IDENTICAL in class and rendering to the first (repeatable, never materializes).
   - `js_pending_reader_aliases_refuse` — `camel.header('big')` and (fresh fixture) `camel.property('pbig')` → ConversionError each.
   - `js_caught_pending_refusal_stays_handled` — try/catch wraps `camel.headers.get('big')`, returns the constant `"handled"`; assert the step RESULT equals `"handled"` AND `big` unchanged.
   - `js_staged_writes_before_uncaught_refusal_rollback` — assigns `h` + body, then reads `big` uncaught; assert full pre-step state (`big`, `h`, body unchanged).
   - `js_pending_reader_aliases_refuse` additionally asserts the Exchange is UNCHANGED after each alias failure (fresh fixture per alias; pre-step state preserved).
   - `js_extraction_refusal_rolls_back_staged_writes` — assigns `h` + body, `Object.defineProperty(camel.headers.__data, 'spy', { get() { return camel.headers.__data.big; }, configurable: true, enumerable: true })`, never invoked, returns a primitive; evaluation succeeds but extraction reads `spy` → assert `ConversionError` operand-free + full rollback.
   - Write matrix, each on its own fresh pending fixture, asserting the exact committed value: `js_pending_facade_set_commits_without_read` (`camel.headers.set('big', 1)` → 1); `js_pending_mutator_alias_commits_without_read` (`camel.set_header('big', 1)` → 1); `js_pending_direct_backing_assignment_commits_without_read` (`camel.headers.__data.big = 1` → 1); `js_pending_properties_facade_set_commits_without_read`; `js_pending_properties_alias_commits_without_read`; `js_pending_define_property_data_replacement_commits` (`{ value: 7, writable: true, enumerable: true, configurable: true }` → 7); `js_pending_define_property_getter_replacement_commits` (`{ get() { return 9; }, configurable: true, enumerable: true }` → 9); `js_numeric_pending_key_write_and_removal_commit` lives in Task 1.2 (key `"0"`).
   - `js_pending_remove_commits` (`remove('big')` → header absent); `js_pending_remove_then_reinsert_commits` (remove then `set('big', 1)` → holds 1).
   - `js_whole_map_enumeration_refuses` — `({...camel.headers.__data})` and `JSON.stringify(camel.headers.__data)` variants → ConversionError, no mutation.
   - `js_presence_and_key_reads_do_not_refuse` — `camel.has_header('big')`, `camel.headers.has('big')`, `camel.headers.keys().includes('big')`, `Object.keys(camel.headers.__data).includes('big')` → all true.
   - `js_repeat_reads_of_converted_entry_return_equal_values` — read `camel.headers.get('n')` twice on `10.0`; comparison holds.
   - `js_read_but_unmodified_float_keeps_representation` — read `camel.headers.get('n')` on `10.0`, assign a different header; `n` still `json!(10.0)`.
   - `js_read_entry_deep_mutation_is_detected` — read `camel.properties.__data.obj` = `{"a": 1}`, set `.a = 2`; property holds `{"a": 2}`.
   - `js_representable_overwrite_equivalent_skipped_and_changed_written` — fresh fixture A: `set('n', 10)` on `10.0` → still `10.0`; fresh fixture B: `set('h', "new")` on `"old"` → `"new"`.
   - `js_script_authored_replacement_of_pending_commits` — `delete camel.headers.__data.big; camel.headers.__data.big = 7;` → 7.
   - `js_readonly_passes_untouched_pending` — header AND property variants (read-only expression never reading `big`); bit-identical.
   - `js_readonly_pending_read_refuses` — `camel.header('big')` read-only → ConversionError.
   - `js_pending_state_does_not_leak_across_evals` — engine reused after a caught-refusal eval; second eval over a representable exchange behaves as fresh.
   - `js_unsigned_beyond_i64_map_entry_refuses_on_read` — header `u64::MAX`; read → ConversionError; exchange still holds the original u64 value after the failed step.
   - `js_nested_pending_integer_read_refuses` — property `obj` = `{"inner": 9007199254740993}`; entry read → ConversionError before any nested access.
   - `js_nested_unsigned_in_entry_pending_not_f64` — property `obj` = `{"inner": u64::MAX}`; entry read installs pending → step reading it refuses ConversionError; exchange keeps the original u64.
   - `js_body_conversion_unchanged_signed_and_unsigned` — body `9007199254740993` read → ConversionError as today (EAGER, unchanged); body `u64::MAX` read → keeps today's f64 fall-through (assert the degraded-numeric result — pinning F6 no-body-change).
   - Run-only regression pins (existing tests, stay green, do not edit): `js_untouched_float_header_keeps_representation` (expression.rs:1317), `js_untouched_nested_property_preserved` (expression.rs:1362), `js_header_only_preserves_integral_float_json_body` (expression.rs:1300), `js_conversion_refusal_maps_to_conversion_class` (expression.rs:1626).
2. Route every failure through the class assertions used by the existing refusal test (`LanguageError::ConversionError` + `ExpressionErrorClass::Conversion` + operand-free rendering) so the matrix proves classification, not just failure.

**Tests:** the 31 named tests above (each entry = executable spec: fixture, source, exact assertions; command `cargo test -p camel-language-js`).

**Acceptance:**
- `cargo test -p camel-language-js` passes at default features (lane command; includes probe + proof suites + all matrix tests).
- Every ADDED delta scenario and every JS MODIFIED delta scenario maps to at least one named test above (28 ADDED + 4 JS MODIFIED, reviewer-walked).
- `cargo clippy -p camel-language-js --all-targets -- -D warnings` and `cargo fmt -p camel-language-js --check` exit 0.

- [x] 1.3

### Task 1.4: CONTEXT.md pending-entries paragraph + STAGE 4 gate sweep

**Files:**
- `crates/languages/camel-language-js/CONTEXT.md` (modified)

**Steps:**
1. Add a `Pending entries` paragraph to CONTEXT.md (after the map-surface section, ~CONTEXT.md:65-79 region): eager install detects the beyond-safe-range refusal and installs the accessor; the getter always refuses (native-or-refuse, owner decision 2026-10-02) and the setter redefines `__data[k]` as a data property so facade/alias/direct writes commit; untouched pending entries pass write-back bit-identically; `Object.getOwnPropertyDescriptor` shows an accessor for pending keys; whole-map enumeration refuses when an entry is pending. Reference bd rc-97et2 and rc-cyoda (full per-entry laziness out of scope).
2. Run the mission's STAGE 4 gate set from the worktree, recording exit codes:
   - `cargo build --workspace` (mission-order local build gate)
   - `cargo test -p camel-language-js` (declared lane; default features; probe + all suites)
   - `cargo test --workspace --lib` and `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` (conductor local substitutes for CI's Docker suites)
   - `bash scripts/gates-local.sh` (AGENTS.md registry sweep; `lint-commits`/`doc-guide-test`/`cargo-audit` skipped by the script itself)
3. Report the gate table verbatim in the completion summary.

**Tests:**
- no new tests; the gate commands above are the executable acceptance.

**Acceptance:**
- `bash scripts/gates-local.sh` exits 0.
- `cargo build --workspace` exits 0.
- `cargo test --workspace --lib` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `cargo test -p camel-language-js` exits 0 (includes `pending_entry_probe_facts`).
- CONTEXT.md paragraph present; `bash scripts/gates-local.sh` covers `lint-doc-links`/`lint-missing-docs-ratchet` for the doc edit.

- [x] 1.4
