# Tasks: rhai-lean-transaction-spike

All tasks touch `crates/languages/camel-language-rhai` only. Every added item
is `#[cfg(test)]` or compiles out outside tests (blessed design, "Spec
impact"). ONE size rule throughout: ~300 added Rust LOC is the target; STOP
and report `size-gate: <detail>` when cumulative added LOC (measured with
`git diff --stat <merge-base>..HEAD` against the fixed pre-spike base
commit, including prior task commits) exceeds **450**, when a generator
exceeds the COMPARATOR ALONE, or when the prototype starts to resemble the
phase-2 implementation. Task 1.3 is the predicted offender; the park note
records the actual number for phase 2. Design reference:
`openspec/changes/rhai-lean-transaction-spike/design.md` (delta protocol,
branch table, oracle pins, counter construction).

## crates/languages/camel-language-rhai

### Task 1.1: Counters + their prescribed pins (red first)

**Files:**
- `crates/languages/camel-language-rhai/src/converter.rs` (modified)
- `crates/languages/camel-language-rhai/src/transaction.rs` (modified)
- `crates/languages/camel-language-rhai/src/lib.rs` (modified — clone site +
  tests module)

**Steps (strict TDD: the pins are the red step):**
1. FIRST write the two pin tests in the lib tests module — they must fail to
   compile (counters do not exist yet), which IS the red step:
   - Helper `fn flat_buf_exchange(n: usize) -> Exchange`: text-body exchange
     (`Exchange::new(Message::new(camel_language_api::Body::Text(String::
     new())))`) with one property `buf` = object of `n` zero-padded scalar
     keys `k000..k{n-1}` (zero padding makes lexicographic order = numeric
     order; the LAST key is `k999` for n=1000), values `Value::from(i as
     i64)`.
   - Test `outbound_counter_is_zero_today`: compile the mutating script
     `properties.buf.k999 = 42;`; measure `crate::converter::
     outbound_node_visits()` delta around `RhaiLanguage::eval_mut_sync(&ast,
     &limits, exchange.input.body.clone(), exchange.input.headers.clone(),
     exchange.properties.clone())` on `flat_buf_exchange(1000)`. Doc
     comment: the name is the phase-2 TARGET (zero EXTRA full-map write-back
     conversions beyond the touched entry; consultation target "outbound
     1"); the assertion pins today's reality so phase 2 rewrites it
     deliberately. LEVEL PIN for the direct `map_deltas` measurement:
     `pre_map` is the PROPERTIES-LEVEL map (one key `buf` holding the
     nested N-entry object, built via `json_to_dynamic` on the whole
     property value); `post_map` is that map deep-cloned with the nested
     `k999` entry mutated — at this level the predicted `N + 1` holds (1
     visit for the `buf` container + N child visits); buf-level numbers
     would differ (N differ / 1 outbound) and must NOT be recorded as a
     design discrepancy. Assertions: outbound delta `== N + 1` for the
     properties-level `map_deltas` call and `== N + 2` around
     `eval_mut_sync` (extra +1: the scalar eval result conversion); inbound
     delta (`crate::converter::convert_node_visits()`) `== N + 1` for the
     same evaluation — the pinned contract that hides the outbound work.
     Verify empirically (run once, read actual deltas) and pin the VERIFIED
     numbers with a comment explaining each +1; if reality differs from the
     prediction, pin reality and note the discrepancy in the worker report.
   - Test `diff_counter_counts_the_full_walk_today`: same fixture and
     script; measure `crate::transaction::diff_node_visits()` delta around
     the same PROPERTIES-LEVEL `crate::transaction::map_deltas(&pre_map,
     &post_map, "property entry")` call — expected `N + 1` (the walk visits
     the `buf` container and all N children because `k999` is
     lexicographically last, so no early exit) — then around `eval_mut_sync`
     — expected `N + 2` (extra +1: the unchanged text body diff). Verify
     empirically and pin verified numbers with comments.
2. THEN add the instrumentation (counters) until both tests are green:
   - In `converter.rs`, mirror the `CONVERT_NODE_VISITS` pattern (lines
     19-29): `#[cfg(test)] thread_local! { pub(crate) static
     OUTBOUND_NODE_VISITS: std::cell::Cell<usize> = const {
     std::cell::Cell::new(0) }; }` plus `#[cfg(test)] pub(crate) fn
     outbound_node_visits() -> usize`. Doc comment: one increment per
     `dynamic_to_value` invocation (mirrors the inbound counter). Add the
     increment at the top of `dynamic_to_value` (line 97).
   - In `transaction.rs`, same pattern: `#[cfg(test)] thread_local!
     pub(crate) static DIFF_NODE_VISITS` + reader `diff_node_visits()`;
     doc: one increment per `rhai_values_differ` invocation; increment at
     the top of `rhai_values_differ` (line 37).
   - In `transaction.rs`, `#[cfg(test)] thread_local! { pub(crate) static
     GUARD_FALLBACK_CLONES: std::cell::Cell<usize> }` + reader
     `guard_fallback_clones()` with `#[allow(dead_code)]` and a comment:
     inert in phase 1 — no prescribed test reads it (reading requires the
     async `evaluate` path); phase-2 guard tests pin it. Doc comment: unit
     = ONE whole-container deep clone event on the mutating handoff path;
     the increment site runs on the caller thread before `spawn_blocking`,
     so a single-threaded test reads its own delta; these are the clones
     the phase-2 drop guard eliminates with `mem::take` (a phase-2 fallback
     clone happens only when `Arc::try_unwrap` fails).
   - In `lib.rs` `RhaiMutatingExpression::evaluate` (lines 1389-1391), add
     three `#[cfg(test)]` increments — one immediately before each of
     `headers.clone()`, `properties.clone()`, `body.clone()` — incrementing
     `crate::transaction::GUARD_FALLBACK_CLONES`. Do NOT touch any other
     line.
3. Do NOT modify the existing tests `each_eval_converts_each_bound_value_
   exactly_once`, `repeated_evaluations_do_not_accumulate_copies`, or
   `probe_conversions_per_evaluation_scale_with_total_buffer` — their
   rewrite is deliberate phase-2 work.

**Tests:** (executable spec — the red step above)
- `outbound_counter_is_zero_today`: setup = `flat_buf_exchange(1000)` +
  compiled one-key script; action = counter deltas around properties-level
  `map_deltas` and around one `eval_mut_sync`; assert = verified outbound
  `N + 1` / `N + 2`, inbound `N + 1` (comments explaining each +1).
  Command: `cargo test -p camel-language-rhai
  outbound_counter_is_zero_today`. Expected: red before the counters exist
  (compile error), green after step 2.
- `diff_counter_counts_the_full_walk_today`: same shape; assert = verified
  differ `N + 1` (map_deltas) and `N + 2` (eval_mut_sync). Command: `cargo
  test -p camel-language-rhai diff_counter_counts_the_full_walk_today`.
  Expected: red before, green after step 2.

**Acceptance:**
- Both pins pass; the FULL `cargo test -p camel-language-rhai` suite exits 0
  with the existing probes untouched.
- `cargo fmt --check --all` and `cargo clippy -p camel-language-rhai
  --all-targets -- -D warnings` exit 0 (the inert guard reader carries
  `#[allow(dead_code)]`).
- Exactly two counters have executable pins; `GUARD_FALLBACK_CLONES` ships
  unpinned (the park note must claim two pins, not three).
- `git diff --stat <merge-base>..HEAD` reported (size rule above).

- [x] 1.1

### Task 1.2: Comparator prototype `dynamic_matches_json` + agreement tests

**Files:**
- `crates/languages/camel-language-rhai/src/transaction.rs` (modified — new
  `#[cfg(test)] mod lean_prototype` at the end of the file)

**Steps:**
1. Add `#[cfg(test)] mod lean_prototype` containing
   `fn dynamic_matches_json(post: &Dynamic, pre: &Value) -> bool`,
   implementing EXACTLY the branch table in `design.md` ("The delta
   protocol"): dispatch on post's type; int via `as_int()` vs
   `pre.as_i64() == Some(i)`; `JsonNumber` via `read_lock::<JsonNumber>()`
   token vs `pre` Number with `as_i64()` None, `as_u64() == Some(u)` and
   `u.to_string() == token`; float via `as_float()` vs `pre` Number with
   `as_i64`/`as_u64` both None and `as_f64() == Some(x)` with
   `x.to_bits() == f.to_bits()`; bool via `as_bool()`; string via
   `as_immutable_string_ref()`; unit vs `Value::Null`; map via
   `read_lock::<rhai::Map>()` — same length, every key present in the pre
   object and recursively matching; array via `read_lock::<rhai::Array>()` —
   same length, pairwise recursion; char and blob → false (non-matching but
   convertible outbound); anything else (FnPtr, Instant, stream marker,
   `crate::json::JsonValue`, exotic) → false. ALL comparisons native and
   borrowed; a failed downcast is a non-match; NEVER script-level rhai `==`.
   Reuse `crate::converter::json_to_dynamic` only in tests to build
   dynamics, never inside the comparator.
2. Write test `dynamic_matches_json_agrees_on_every_scalar_kind` FIRST
   (TDD): a table of `(name, pre: Value, post: Dynamic)` rows covering:
   bool true/true agree, true/false differ; int 42/42 agree, 42/43 differ;
   JSON int 2 vs post float 2.0 DIFFER and JSON float 2.0 vs post int 2
   DIFFER (type boundary); float 1.5/1.5 agree (bit-equal), 1.5/2.5 differ;
   signed zero: pre `-0.0` vs post `0.0` and pre `0.0` vs post `-0.0` —
   comparator says MISMATCH (documented deliberate `to_bits` divergence)
   while `rhai_values_differ` says equal; wide integer: pre `u64::MAX` vs
   `JsonNumber::new("18446744073709551615")` agree; pre `u64::MAX` vs
   `JsonNumber::new("5")` differ; `JsonNumber` token vs pre float differ;
   unit vs `Value::Null` agree, unit vs int 0 differ; string agree/differ;
   char `'x'` and blob `rhai::Blob` rows → comparator false (pre side for
   both rows: `Value::String("x")` — json_to_dynamic can never produce a
   char/blob Dynamic, so the agreement formula compares comparator-false
   against differ-true; note in a comment: non-matching but
   outbound-convertible); post `f64::NAN` vs pre 1.5 → false. For every row
   EXCEPT the two signed-zero rows assert
   `dynamic_matches_json(&post, &pre) == !rhai_values_differ(&pre_dyn,
   &post)` where `pre_dyn = json_to_dynamic(&pre, "value").unwrap()`; for
   the signed-zero rows assert the divergence explicitly.
3. Write test `dynamic_matches_json_agrees_on_nested_maps_and_arrays`
   (TDD) with a CONCRETE `(pre: Value, post_value: Value,
   expected_match)` table — post dynamics built via `json_to_dynamic` on
   `post_value`; each row asserts BOTH `dynamic_matches_json(post, pre) ==
   expected_match` AND parity `expected_match == !rhai_values_differ(
   pre_dyn, post_dyn)`:

   | name | pre | post_value | match |
   |---|---|---|---|
   | nested-same | `{"m":{"a":1},"arr":[1,"x"]}` | identical shape | true |
   | nested-deep-equal | `{"m":{"a":{"b":2}}}` | identical 3-level | true |
   | nested-len | `{"m":{"a":1,"b":2}}` | `{"m":{"a":1}}` | false |
   | nested-missing-key-same-len | `{"m":{"a":1,"b":2}}` | `{"m":{"a":1,"c":2}}` (same length, key absent — reaches key lookup, not the length check) | false |
   | nested-deep-leaf | `{"m":{"a":{"b":2}}}` | `{"m":{"a":{"b":3}}}` | false |
   | arr-len | `{"arr":[1,2]}` | `{"arr":[1]}` | false |
   | arr-elem | `{"arr":[1,2]}` | `{"arr":[1,3]}` | false |
   | arr-nested | `{"arr":[[1,2],[3]]}` | identical | true |
   | map-in-arr | `{"arr":[{"k":1}]}` | identical | true |
   | type-change-map-vs-array | `{"x":{"a":1}}` | `{"x":[1]}` | false |
   | empty-containers | `{}` | `{}` | true |
   | unicode-keys | `{"ключ":{"v":1}}` | identical | true |

**Tests:** (executable spec — the two `#[test]` fns above)
- `dynamic_matches_json_agrees_on_every_scalar_kind`: setup = the row
  table; action = compare via `dynamic_matches_json` and
  `rhai_values_differ`; assert = equality for all rows except the two
  documented signed-zero divergence rows. Command: `cargo test -p
  camel-language-rhai dynamic_matches_json_agrees_on_every_scalar_kind`.
  Expected: fails before the comparator exists, passes after.
- `dynamic_matches_json_agrees_on_nested_maps_and_arrays`: setup = the
  12-row table above; action + assert = both match expectation and differ
  parity per row. Command: `cargo test -p camel-language-rhai
  dynamic_matches_json_agrees_on_nested_maps_and_arrays`. Expected: fails
  before, passes after.

**Acceptance:**
- Both tests pass; `cargo test -p camel-language-rhai` exits 0.
- `cargo fmt --check --all` and `cargo clippy -p camel-language-rhai
  --all-targets -- -D warnings` exit 0.
- No `#[cfg(not(test))]` leakage: `cargo build -p camel-language-rhai`
  succeeds with the module compiled out.
- Comparator never calls rhai `==` / `Engine` (grep-able: no
  `Dynamic::eq`, no `Engine::new` in `lean_prototype`).
- `git diff --stat <merge-base>..HEAD` reported (size rule above).

- [x] 1.2

### Task 1.3: Path-delta prototype + oracle equivalence test

**Files:**
- `crates/languages/camel-language-rhai/src/transaction.rs` (modified —
  extend `mod lean_prototype`)

**Steps:**
1. Add `enum PathDelta { Set { path: Vec<String>, value: Value }, Remove {
   path: Vec<String> } }` (`Value` = `camel_language_api::Value`).
2. Add `fn build_path_deltas(post: &rhai::Map, pre_obj: &serde_json::Map<
   String, Value>, path: &mut Vec<String>, stats: &mut PrototypeStats,
   target: &str) -> Result<Vec<PathDelta>, LanguageError>` implementing the
   design's path rules: post key absent from pre → `Set` whole subtree;
   pre key absent from post → `Remove`; both present and BOTH maps →
   recurse; both present otherwise → `dynamic_matches_json` decides, a
   difference is a whole-value `Set` at that path; arrays and type changes
   NEVER descend. All `dynamic_to_value` conversions happen during the
   build (count each CONVERSION in `PrototypeStats { outbound_conversions:
   usize }` — conversions only, no separate node-visit field), a refusal
   returns `Err` with no partial patch (validate-all-then-commit).
3. Add `fn apply_patch(pre: &Value, deltas: &[PathDelta]) -> Value`: deep
   clone `pre` once; navigate object chains for `Set` (existing keys assign
   IN PLACE — serde_json `Map` under `preserve_order` keeps position; new
   keys append) and `Remove` (use `shift_remove`, never `swap_remove`;
   missing intermediate → no-op); return the patched map.
4. Add a deterministic RNG (`struct XorShift(u64)` with `next_u64()`,
   documented as test-only — no new dependency) and two generators:
   `random_property_map(rng, max_depth)` producing objects with unicode
   keys, strings/bools/null/ints/floats/`u64::MAX`-scale wide ints, nested
   maps and arrays; `random_mutations(rng, map)` producing 3-8 ops
   (set-leaf with a random JSON kind, type-change at an existing path,
   remove leaf, add key, nested set) plus, with ~5% probability per op, a
   refusal value: `f64::NAN` (as post float) or
   `JsonNumber::new("1.5")` (rejected token) — char/blob are NOT refusal
   values (they convert outbound).
5. Write test `prototype_writeback_equals_map_deltas_on_random_inputs`
   FIRST: constants `const SEED: u64 = 0x517C_C1B0_6666_0001;` and `const
   CASES: usize = 256;` (bounded fixed-seed run). Per case: generate `pre`
   (as `Value::Object`) and a mutation program; build the post map by
   `json_to_dynamic(pre)` then a deep `rhai::Map` clone mutated by the ops.
   Path A (today): `map_deltas(&pre_map, &post_map, "property entry")` → on
   `Ok`, apply the `EntryDelta`s to a deep copy of `pre` exactly as
   production does (`lib.rs:1029-1039`); on `Err`, destination untouched.
   Path B (prototype): `build_path_deltas` + `apply_patch` on ANOTHER deep
   copy of `pre`. Assert: outcomes agree (both `Ok` or both `Err`), and for
   `Ok` the resulting `Value`s are equal (serde_json object equality is
   order-insensitive under `preserve_order`). Accumulate
   `PrototypeStats.outbound_conversions` across `Ok` cases into a local
   total and print it (`println!`) for the park note.
6. In the SAME test, after the random run, three deterministic pins:
   (a) leaf-set pin: pre `{"buf": {"k0": 1, "k1": 2}}`, mutation sets
   `buf.k1 = 42`; assert the prototype patch is EXACTLY one `Set` at path
   `["buf","k1"]`, `stats.outbound_conversions == 1`, and today's
   `map_deltas` produces one `Set` for key `"buf"` whose value equals the
   whole patched `buf` object; (b) survivor-order pin: pre `{"a": 1, "b":
   2, "c": 3, "d": 4}`, mutation removes `"b"`; assert `apply_patch` result
   key order is EXACTLY `a, c, d` (via `as_object().unwrap().keys()`) —
   `{"a":1,"c":3}` after removing from a 3-key map would also pass under
   `swap_remove`, so four keys are required to distinguish `shift_remove`
   from `swap_remove`; (c) no-partial-commit pin: pre `{"a_good": 1,
   "z_bad": 2}`, mutations set `a_good = 9` (valid) then `z_bad = NaN`
   (refusal); the sorted `changed` map converts `a_good` BEFORE `z_bad`
   refuses, so assert BOTH paths refuse, BOTH destinations still hold
   `{"a_good": 1, "z_bad": 2}` — a valid pending change must not survive a
   later refusal — and BOTH conversion counters prove both scalar
   conversions were attempted (`OUTBOUND_NODE_VISITS` delta `== 2` around
   today's `map_deltas` call; prototype `stats.outbound_conversions == 2`).

**Tests:** (executable spec)
- `prototype_writeback_equals_map_deltas_on_random_inputs`: setup = RNG
  seeded `SEED`, `CASES` iterations; action = run both write-backs over
  identical `(pre, post)` pairs; assert = outcome parity + value parity +
  the three deterministic pins. Command: `cargo test -p
  camel-language-rhai prototype_writeback_equals_map_deltas_on_random_inputs`.
  Expected: fails before the prototype exists, passes after.

**Acceptance:**
- Test passes; `cargo test -p camel-language-rhai` exits 0.
- `cargo fmt --check --all` and `cargo clippy -p camel-language-rhai
  --all-targets -- -D warnings` exit 0.
- Generator code (RNG + two generators) is SMALLER than the COMPARATOR
  ALONE; if not, STOP and report `size-gate: generator outgrew comparator`.
- Cumulative size rule from the preamble holds (report the number).
- `git diff --stat <merge-base>..HEAD` reported.

- [x] 1.3
