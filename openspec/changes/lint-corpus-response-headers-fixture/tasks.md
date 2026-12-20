# Tasks: lint-corpus-response-headers-fixture

Single-phase change (design.md has no `## Phases` section). Blessed spec:
hash `sha256:9ec4520a9aa1e4969352d6af27bf67c2ccb03d1a40c9ceb3f18cccb75ebba5f8`,
verdict APPROVE (round 3, e_gpt). `skip_specs: true` — no spec deltas; the
self-review spec-coverage item is satisfied by design.md §Spec impact (no
requirements to cover; acceptance criteria live in proposal.md and are owned
by Tasks 1.1-1.3).

## camel-lint

### Task 1.1: typed-AP dispatch pins + branch comment + CONTEXT.md sentence

**Files:**
- `crates/camel-lint/src/document.rs` (modified — comment block at the
  undeclared-but-permitted arm, lines ~386-411, plus one new test appended
  inside the existing `#[cfg(test)] mod tests` at the file bottom)
- `crates/camel-lint/src/schema_context.rs` (modified — one new test
  appended inside the existing `#[cfg(test)] mod tests` ending at line 623)
- `crates/camel-lint/CONTEXT.md` (modified — one sentence in the
  `LintRoute / Endpoint / LintOption` Language entry)

**Steps:**
1. In `document.rs`, extend the comment above the `if let Some(ap) =
   typed_ap_schemas(ctx).find(|ap| is_container(ap, &SCHEMA))` dispatch
   (currently lines 386-397) so it reads: the arm is a guarded no-op today —
   the schema's only two container-typed `additionalProperties` live on
   `CounterSpec.labels` and `HistogramSpec.labels` (AP `{"$ref":
   "LabelExpr"}`, container via the anyOf's object variant `ProjectedLabel`),
   and both owners are FREE-FORM (`{type: object, additionalProperties:
   $ref}`, no `properties`), so the walk's free-form arm classifies `labels`
   as an opaque leaf and never descends — the AP never enters a walk
   context; `CounterSpec`/`HistogramSpec` themselves carry node-level
   `additionalProperties: false` so undeclared keys there take the legacy
   fallback. Keep the existing "Exactly ONE dispatch: the FIRST container AP
   wins" sentence and append: policy pinned by
   `typed_ap_dispatch_first_container_wins` (this file's tests); the
   free-form-owner invariant is pinned by `container_typed_ap_owners_are_free_form`
   (schema_context.rs tests). Do NOT change any executable code in this file
   outside `mod tests`.
2. Append `typed_ap_dispatch_first_container_wins` to `document.rs`
   `mod tests` (has `use super::*`, so private `walk`/`cst`/`Value` and
   crate-visible `LintRoute` are callable) per the Tests spec below.
3. Append `container_typed_ap_owners_are_free_form` to `schema_context.rs`
   `mod tests` per the Tests spec below.
4. In `crates/camel-lint/CONTEXT.md`, REPLACE the sentence
   "An undeclared key the schema permits is opaque." in the
   `LintRoute / Endpoint / LintOption` entry (~line 196) with:
   "An undeclared key the schema permits is dispatched on the FIRST
   container-typed `additionalProperties` schema among the candidates when
   one exists (first-container-wins, pinned by
   `typed_ap_dispatch_first_container_wins`) and is opaque otherwise; today
   every container-typed AP owner in `ROUTE_SCHEMA` is free-form
   (`CounterSpec.labels`, `HistogramSpec.labels`), so the dispatch is a
   guarded no-op — see `container_typed_ap_owners_are_free_form`."
   (Replacing — not appending — so the blanket "is opaque" claim cannot
   contradict the dispatch rule two sentences above it.)

**Tests:** (executable spec — name, arrange, act, assert)
- `typed_ap_dispatch_first_container_wins` (in `document.rs` `mod tests`):
  setup — source string
  `"anykey:\n  to: direct:winner\n  uri: direct:second\n"` parsed via
  `cst::parse_document(source)` (expect Ok), root `Value` cloned as in
  `Document::parse` (`(*noya_doc.as_value()).clone()`); synthetic ctx =
  two `serde_json::json!` candidates, each `{"type": "object",
  "additionalProperties": <inner>}` where FIRST inner is
  `{"type": "object", "properties": {"to": {"type": "string"}}}` and SECOND
  inner is `{"type": "object", "properties": {"uri": {"type": "string"}}}`;
  act — call the private `walk(&root, "", &noya_doc, &mut None, &mut
  Vec::new(), &[], OptionOrigin::StepParameters, &[&first, &second])`, wrap
  the returned nodes in `LintRoute { from: None, from_parameters:
  Vec::new(), nodes }`, collect `route.endpoints()` URIs; assert —
  `assert_eq!(uris, vec!["direct:winner"])` (dispatch-via-second would give
  `["direct:second"]`; a dispatch-all mutation would give both; no-dispatch
  gives empty — the exact-list assertion rejects all three mutations).
  command — `cargo test -p camel-lint typed_ap_dispatch_first_container_wins`;
  expected — before Step 2 the name matches nothing: cargo reports
  "0 ran" and exits 0 (NOT a red state — the assertion is exercised only
  after Step 2 exists); after Step 2 the output must show
  `test document::tests::typed_ap_dispatch_first_container_wins ... ok`
  (lib unit tests print MODULE-QUALIFIED names — require exactly this
  one passing line). The test passes because the production `walk`
  already implements find-first.
- `container_typed_ap_owners_are_free_form` (in `schema_context.rs`
  `mod tests`): setup — none beyond the existing static `SCHEMA`; act —
  recursive scan over `&*SCHEMA` (match `serde_json::Value::Array` → scan
  items; `Object` → if `map.get("additionalProperties")` is `Some(ap)` with
  `ap.is_object()` && `is_container(ap, &SCHEMA)`, then
  `assert!(is_free_form(node), "... owner at {path} is not free-form: the
  undeclared-key dispatch (document.rs) becomes reachable for this owner —
  re-check typed_ap_dispatch_first_container_wins and this guard
  deliberately")` and record `path` (threaded string, `/`-joined keys),
  then recurse into all values; assert — the sorted collected paths equal
  EXACTLY `["/$defs/CounterSpec/properties/labels",
  "/$defs/HistogramSpec/properties/labels"]` (exact-path pin: a moved or
  renamed owner, or any NEW container-typed AP owner anywhere — including
  an `items` position, which enters walk contexts through `items_ctx` —
  trips the assertion for a deliberate re-check). Document in the test
  comment that this is a CURRENT-SCHEMA GUARD for the declared-property
  dispatch path, NOT a general reachability proof.
  command — `cargo test -p camel-lint container_typed_ap_owners_are_free_form`;
  expected — NO pre-implementation red state (before the test exists the
  filter matches nothing: cargo reports "0 ran", exit 0); after Step 3 the
  output must show
  `test schema_context::tests::container_typed_ap_owners_are_free_form ... ok`
  (module-qualified name, exactly this one passing line). The test passes
  against today's schema (both owners free-form) and FAILS if a future
  schema adds or moves a container-typed AP owner.

**Acceptance:**
- `cargo test -p camel-lint typed_ap_dispatch_first_container_wins` exits 0
  AND its output shows `test document::tests::typed_ap_dispatch_first_container_wins ... ok`
  (module-qualified name — confirm this exact passing line, since a
  "0 ran" run also exits 0); then the same single-filter check for
  `cargo test -p camel-lint container_typed_ap_owners_are_free_form`
  showing `test schema_context::tests::container_typed_ap_owners_are_free_form ... ok`.
  (Alternatively `cargo test -p camel-lint --lib` and confirm BOTH
  module-qualified names as `... ok`.)
- No executable (non-test) code changed in `camel-lint`:
  `git diff` on `crates/camel-lint/src/document.rs` touches only the comment
  block and the `mod tests` region; `schema_context.rs` only `mod tests`.
- `cargo clippy -p camel-lint --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-lint` exits 0.

- [x] 1.1

## camel-cli

### Task 1.2: corpus fixture + lock test + membership proof

**Files:**
- `crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml`
  (new — content already drafted and probe-verified in the worktree; commit
  it verbatim as staged)
- `crates/camel-cli/tests/lint_corpus.rs` (modified — two new tests appended
  after `ws_plain_uri_fixture_is_discovered` at the file end; no existing
  test or helper modified)
- `crates/camel-cli/tests/fixtures/lint-corpus-baseline.ron` (NOT modified —
  acceptance asserts the diff on it is empty)

**Steps:**
1. Commit the fixture exactly as already drafted (currently an untracked
   file in the worktree — stage and commit it as-is, no content edits) at
   `crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml`
   (REST envelope `rest: - host: 0.0.0.0, port: 8080, path: /api` with one
   GET operation, `to: "direct:ok"`, and `response.headers` carrying
   `uri: "timer:foo?frequency=1s"`, `to: "log:out"`, `endpoints:
   ["direct:a","direct:b"]`, `Content-Type: "application/json"`; header
   comment cites bd rc-sy2zg / rc-ni8qu and the narrowed coverage claim).
2. Append `rest_response_headers_fixture_emits_no_diagnostics` to
   `lint_corpus.rs` per the Tests spec below (mirrors
   `ws_plain_uri_emits_no_diagnostics` Act A/Act B structure).
3. Append `rest_response_headers_fixture_is_discovered` to `lint_corpus.rs`
   per the Tests spec below (mirrors `ws_plain_uri_fixture_is_discovered`).

**Tests:** (executable spec — name, arrange, act, assert)
- `rest_response_headers_fixture_emits_no_diagnostics` (tokio::test, async):
  setup — read
  `crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml`
  via `workspace_root().join("crates/camel-cli/tests/fixtures/lint-corpus/
  rest-response-headers.yaml")`; build `production_engine()` (await,
  expect ok); act A — `engine.lint(&source)` on the raw fixture,
  `assert!(diags.is_empty(), "response.headers fixture must emit no
  diagnostics after rc-ni8qu; got: {diags:?}")`; act B (non-vacuity
  control) — `let control = source.replace("to: \"direct:ok\"", "to:
  \"timer:foo?frequency=1s\"")`, `assert_ne!(control, source, "control
  mutation must apply")`, `engine.lint(&control)`: collect diagnostics
  whose `code.to_string() == "R-URI-known:unknown-option"`; assert
  EXACTLY ONE is collected (the header copy of the same URI stays opaque —
  a leak would add a second) AND its `span.start` equals the position of
  `frequency` INSIDE the mutated operation-level assignment — computed as
  `let mutated = "to: \"timer:foo?frequency=1s\""; let op =
  control.find(mutated).expect("mutated operation to: present");
  let expected = op + mutated.find("frequency").unwrap();` and compare
  `d.span.start == expected`. Do NOT use a bare
  `control.find("frequency")` — the fixture COMMENT also contains the word
  "frequency" and would mis-anchor. This proves the walk validates the
  real endpoint at a byte-exact span while Act A's zero is meaningful.
  Production timer options are period/delay/repeatCount/fixedRate/
  includeMetadata — `frequency` is unknown, `camel-timer/src/lib.rs:48-74`.
  command — `cargo test -p camel-cli --test lint_corpus
  rest_response_headers_fixture_emits_no_diagnostics`; expected — NO
  pre-implementation red state for the test-name filter (before the test
  exists: "0 ran", exit 0); after Step 2, Act A passes ONLY because the
  rc-ni8qu opacity fix is live (a walk rewrite that leaks the timer header
  as an endpoint emits an unbaselined `R-URI-known:unknown-option` and
  fails Act A); Act B passes with the production catalog as verified in
  design.md §3. Confirm the output shows
  `test rest_response_headers_fixture_emits_no_diagnostics ... ok`.
- `rest_response_headers_fixture_is_discovered` (plain #[test]): setup —
  none; act — `discover_corpus()` mapped to relative-path strings; assert —
  `rels.iter().any(|rel| rel == "crates/camel-cli/tests/fixtures/
  lint-corpus/rest-response-headers.yaml")` with the discovered list in the
  panic message. command — `cargo test -p camel-cli --test lint_corpus
  rest_response_headers_fixture_is_discovered`; expected — before the test
  exists the name filter matches nothing (cargo reports "0 ran", exit 0 —
  no red state); once the fixture file exists the output must show
  `test rest_response_headers_fixture_is_discovered ... ok` (exactly this
  name as passed). Discovery needs no code change; the glob
  `crates/**/tests/fixtures/**/*.yaml` matches the sibling ws fixture the
  same way.

**Acceptance:**
- Record `BASE=$(git rev-parse HEAD)` BEFORE any commit of this task.
  After committing: `git diff --stat "$BASE"..HEAD --
  crates/camel-cli/tests/fixtures/lint-corpus-baseline.ron` is EMPTY
  (baseline untouched, checked against the pre-implementation commit so a
  committed change cannot hide).
- `cargo test -p camel-cli --test lint_corpus` — ALL tests pass, including
  the pre-existing `corpus_zero_false_positives` (fixture contributes zero
  diagnostics, no baseline entry) and both new tests (each name appears as
  `... ok` in the output).
- `git diff --stat "$BASE"..HEAD --name-only` lists EXACTLY:
  `crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml`
  and `crates/camel-cli/tests/lint_corpus.rs` (scope containment).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-cli` exits 0.

- [x] 1.2

## gate sweep

### Task 1.3: mission gate sweep (policy-adjacent sanity + validation)

**Files:**
- none (verification-only task; no file may change in this task)

**Steps:**
1. `cargo test -p camel-cli --test compile_asset_test` — policy-adjacent
   sanity (compilation/asset surface near the lint path).
2. `cargo test -p camel-cli --lib compile::` — CLI compile module unit
   filter.
3. `cargo clippy -p camel-cli -p camel-lint --all-targets -- -D warnings`
   (full ordered list per mission order gates).
4. `cargo fmt --check --all`.
5. `openspec validate lint-corpus-response-headers-fixture --type change
   --json` — must report `valid: true`.
6. `bash scripts/gates-local.sh` is NOT run here — it is the conductor's
   STAGE 4 merge-gate precondition (transient unit, polled in-turn). Record
   in the task result that it is deferred to STAGE 4 by design.

**Tests:**
- (no new tests; this task verifies existing + Tasks 1.1/1.2 surfaces)
- `compile_asset_test` suites pass; `compile::` lib filter passes.
  command — as in Steps 1-2; expected — exit 0 on the blessed-plan tree.

**Acceptance:**
- Steps 1-5 all exit 0 (record exit codes in the task result).
- Worktree-state containment, checked against commits (not status): record
  `BASE=$(git rev-parse HEAD)` at task start (the tree with Tasks 1.1/1.2
  committed). `git diff --stat "$BASE"..HEAD --name-only` is EMPTY after
  this task (verification-only — no commit, no file change), and
  `git status --short` is byte-identical before and after the task
  (captured at entry and exit; this task must leave the entry state
  unchanged). Tasks 1.1/1.2 outputs live in commits, not in status.

- [x] 1.3
