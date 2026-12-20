# Tasks: dsl-step-inner-diagnostics

Implementation plan for the post-rejection step-diagnostics pass. Design of
record: `design.md` (v2, CLOSED-BY-RULING, closed_hash 6b9cf260…). The
`#[serde(untagged)]`/`#[derive(Deserialize)]` derives on `RouteDslStep` and
the ten payload enums are NEVER touched (sole acceptance authority). All new
diagnostic items live in `crates/camel-dsl/src/route_ast.rs` inside a single
new `pub(crate) mod diagnostics` (crate-private; the concrete export surface
is exactly: `crate::route_ast::diagnostics::{KeyProvenance, StepTag,
PositionVerdict, STEP_TAG_TABLE, render_cause, augment_untagged_error,
augment_json_parse_error, scan_raw_document, RawScan, classify_step_positions,
replay_step_tag, replay_step_tag_json}` and nothing else; helper items
(e.g. `wire_key`, `is_skip_arm`, the TYPE_LABELS closed set) stay private to
the module). `KeyProvenance` is a RENDERING
policy for the suffix only — it is not env repair's `ProvenancePath`
(DSL CONTEXT.md:111-135). Eligible errors keep the serde canonical prefix
`data did not match any variant of untagged enum RouteDslStep` and append
exactly ONE suffix ` — step key \`<tag>\` rejected: <cause>` after the
ENTIRE original error (path + `at line X column Y` never truncated); BLOCKED
cases keep the original byte-identical with NO suffix; existing YAML log text
is preserved whenever no suffix applies. All helpers take the existing
`crate::input_format::InputFormat` enum explicitly (Yaml/Json) — no implicit
format detection.

## camel-dsl

### Task 1.1: Diagnostics core — provenance enum, typed tag table, exhaustive fixed-form renderer, baselines

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified — adds `pub(crate) mod diagnostics`)
- `crates/camel-dsl/tests/step_diagnostics_matrix.rs` (new — created HERE with
  the pinned baseline literals for every matrix fixture, captured from
  TODAY'S parser before any wiring: blocked, quiet, lowering and corpus
  expectations as string literals)
- `crates/camel-dsl/src/yaml.rs` (modified — adds `#[cfg(test)]
  mod step_diagnostics_quiet_tests` with today's-message assertions, green
  immediately and unchanged after wiring)
- `crates/camel-dsl/src/json.rs` (modified — adds `#[cfg(test)]
  mod step_diagnostics_quiet_tests` likewise for the JSON quiet twin)

**Steps:**
1. In `pub(crate) mod diagnostics` add: `pub(crate) enum KeyProvenance {
   SourceAuthored, Substituted }` (rendering policy only); `pub(crate) enum
   StepTag` with one variant per authorable step kind (46; the `Loop`
   variant's wire key is the renamed `loop`); `STEP_TAG_TABLE` mapping the 46
   wire keys → `StepTag` (skip arms `set_header`(SetHeaderIfAbsent),
   `consumes`(ContentNegotiation), `marshal`(ResponseMarshal) are NOT table
   entries; the enum has 49 variants / 3 skip arms — the tests pin these
   counts); TYPED WRAPPER DISPATCH: `pub(crate) fn replay_step_tag(tag:
   StepTag, v: serde_yml::Value) -> Result<(), serde_yml::Error>` (plus the
   `serde_json::Value` twin) implemented as a `match tag { StepTag::To =>
   serde_yml::from_value::<ToStep>(v).map(drop), … }` over all 46 concrete
   wrapper structs — dispatch is by the typed match, never by string lookup of
   struct names; BOTH twins take OWNERSHIP (the YAML twin an owned
   `serde_yml::Value`, compat `from_value` semantics; the JSON twin an owned
   `serde_json::Value`) — two explicit dispatch fns, never a shared generic;
   OWNERSHIP ONLY: no `&serde_yml::Value` / `&serde_json::Value` signature
   variant exists anywhere;
   `pub(crate) enum PositionVerdict { RenderableFail(StepTag,
   String), RenderablePass, Unverifiable }` (the `String` is the raw replay
   error).
2. Implement `pub(crate) fn render_cause(raw_inner: &str, provenance:
   KeyProvenance) -> Option<String>` with an EXHAUSTIVE raw-grammar →
   fixed-label mapping — NEVER copy any substring from the input error:
   recognize BOTH replay grammars (Noyalib `unknown field: <name>`, serde
   ``unknown field `<name>` ``), ``missing field `<name>` ``,
   ``duplicate field `<name>` ``, and `invalid type: <label>` where
   `<label>` is matched against the closed set built from BOTH grammars:
   the serde unexpected-type labels {string, integer, floating point `…`,
   boolean, unit, map, sequence, char, unit variant, newtype struct, other}
   AND the REAL Noyalib deserializer labels (checked against noyalib-0.0.54
   `de/deserializer.rs`/`streaming.rs`/`value.rs`): {mapping, sequence,
   string, integer, unsigned integer, signed integer (i64), float, boolean,
   null, bytes, char, enum, identifier, variant name, int, bool} → each
   maps to its fixed label (`string`, `integer`, `floating point number`,
   `boolean`, `null`, `map`, `sequence`, `char`, `bytes`, …; `mapping` →
   `map`; `unsigned integer` / `signed integer (i64)` / `int` / `bool` →
   `integer` / `boolean`; `float` → `floating point number`); the Noyalib
   shim's OWN forms are equally recognized — `missing field: <name>` and
   `type mismatch: expected <A>, found <B>` (noyalib error.rs:1005-1013) map
   to the same fixed missing-field / invalid-type labels, `<A>`/`<B>`
   rendered only when both are members of the closed label set (including
   the real Noyalib labels above), else the cause drops; an `invalid type`
   error whose label is outside the closed set, or any input not matching an
   allowlisted form, returns `None` (cause dropped — never copy the
   type-description substring). Field names
   render ONLY for `SourceAuthored` (identifier-like, ≤64 chars, else the
   whole cause drops to `None` for that form); `Substituted` renders the
   shape category only, name-free. Values (quoted strings, numbers, booleans,
   chars) are never copied under either provenance.
3. Implement `pub(crate) fn augment_untagged_error(raw_doc: &str, original:
   &str, format: InputFormat, provenance: KeyProvenance) -> String`: returns
   `original` unchanged unless the full pipeline (Task 1.2) attributes exactly
   one cause, then `format!("{original} — step key \`{tag}\` rejected:
   {cause}")` — exactly one suffix, after the entire original.
4. Create `tests/step_diagnostics_matrix.rs` with the BASELINE literal for
   every matrix fixture (Task 1.7's list): capture today's `parse_yaml` /
   `parse_json` / discovery / quiet outputs as `const BASELINE_*: &str`
   literals; the tests below assert against them (green today, proving
   before/after identity). Add the two in-crate quiet test mods asserting
   today's exact quiet messages (they must stay green unchanged after
   Tasks 1.3/1.4 wire the seams — that is their purpose).
5. Add `#[cfg(test)] mod diagnostics_tests` inside `mod diagnostics` with the
   unit tests below. Do NOT gate this task on `clippy -D warnings` or a
   warning-free `cargo check` — several `pub(crate)` helpers have no
   consumers until Tasks 1.2-1.4; the crate-wide lint gates run in Task 1.8.

**Tests:** (in `route_ast.rs` `mod diagnostics_tests`)
- `tag_table_covers_authorable_variants`: assert the enum has 49 variants, 3
  `skip_deserializing` arms (SetHeaderIfAbsent/ContentNegotiation/
  ResponseMarshal), `STEP_TAG_TABLE` has exactly 46 entries, every authorable
  variant's wire key present exactly once, no skip-arm key pair present,
  `loop` (renamed) present.
- `tag_table_keys_unique`: no duplicate keys in `STEP_TAG_TABLE`.
- `replay_step_tag_dispatch_is_typed`: for one representative tag per
  category, `replay_step_tag` deserializes the matching concrete wrapper (a
  valid `to` mapping → Ok; the same Value under `StepTag::Script` → Err) —
  proves typed dispatch, no string-based struct lookup.
- `render_cause_source_authored_names_field`: both grammars for unknown
  field → `Some("unknown field \`lang\`")`; missing/duplicate likewise.
- `render_cause_substituted_name_free`: same inputs with `Substituted` →
  `Some("unknown field")` etc.
- `render_cause_type_labels_exhaustive`: every label in the closed set maps
  to its fixed label with any attached value text gone (`invalid type: string
  "x"` → `Some("invalid type: string")`; `invalid type: integer 42` →
  `Some("invalid type: integer")`); a made-up label (`invalid type:
  wibble`) → `None`.
- `render_cause_strips_values`: quoted secrets / 16-digit numbers never
  appear in any returned cause.
- `render_cause_rejects_non_identifier_names`: names with spaces / `>` / 128
  chars → `None` under SourceAuthored.
- `render_cause_drops_unrecognized`: free-form serde prose → `None`.
- `render_cause_noyalib_forms`: actual YAML wrapper replay errors captured
  from `replay_step_tag` (real noyalib strings) — `throttle: {}` produces the
  real `missing field: max_requests` error → fixed missing-field cause
  (`ScriptData` cannot produce a missing-field error because all its fields
  default, so `max_requests` is the pinned field); ``missing field `max_requests` ``
  serde form → same fixed cause; `type mismatch: expected …, found …` → the
  fixed invalid-type label pair, no copied text.
- `render_cause_noyalib_type_labels`: real Noyalib type labels map to fixed
  output — `invalid type: mapping …` → fixed `map` label, `invalid type:
  unsigned integer …` → fixed `integer` label, `float` → `floating point
  number`, `signed integer (i64)`/`int` → `integer`, `bool` → `boolean`;
  values stripped; a label outside the closed set still drops the cause.
- `render_cause_throttle_missing_field_pin`: `throttle: {}` through the
  authoritative YAML replay yields an error containing `missing field:
  max_requests`, and `render_cause` returns the fixed missing-field cause
  naming `max_requests` under `SourceAuthored` (name-free under
  `Substituted`).

**Acceptance:**
- `cargo test -p camel-dsl --lib diagnostics` passes.
- `cargo test -p camel-dsl --test step_diagnostics_matrix` passes (baselines
  green against today's parser).
- The two in-crate quiet mods pass.
- `git diff` shows NO change to any `#[derive(...)]`/`#[serde(...)]` line and
  NO manifest change.

- [x] 1.1

### Task 1.2: Raw scan, walker/classifier, splice-based replacement evidence, BLOCK rules

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified — extends `mod diagnostics`)

**Steps:**
1. Implement `pub(crate) fn scan_raw_document(raw: &str, format:
   InputFormat) -> RawScan` — a bounded RAW scan run BEFORE any Value
   materialization. `RawScan { lossy: bool, spans: Vec<(usize, usize,
   std::ops::Range<usize>)> }`: the span table carries `(route_idx,
   step_idx, byte Range)` for EVERY top-level `routes[i].steps[j]` element
   in document order and attribution selects the span for the EXACT
   `routes[i].steps[j]` candidate. SPAN BOUNDARIES: a YAML BLOCK-STYLE step
   span starts immediately AFTER its `- ` dash and ends at the end of the
   step node (exclusive); a JSON step span starts at the mapping's `{` and
   ends after its matching `}` (exclusive). FLOW-STYLE YAML (`routes:` /
   `steps:` as flow collections, e.g. `[{to: x}]`) records NO span — the
   splice phase then BLOCKS and the original message is returned unchanged.
   With DECODED-KEY duplicate detection (JSON `\uXXXX` escapes normalized
   before comparison — a KEY escape counts: `{"id":"a","\u0069d":"b"}` is a
   duplicate; YAML plain scalar keys decoded likewise), FAIL-CLOSED:
   `lossy` is true on any duplicate key (raw or decoded-equivalent), any
   construct the scanner cannot fully classify (YAML anchors/aliases it
   cannot resolve, merge keys `<<`, unsupported explicit tags, non-orderable
   non-string keys, span/depth/size budget exhausted). Uncertainty is
   `lossy = true` (lossy → block); the fail-open `unwrap_or(false)` helper
   at json.rs:218-222 is NOT reused.
2. Implement the typed position inventory EXACTLY as these 19 anchored paths
   (spelled out; each maps to its route_ast.rs field): 1 `routes[].steps`
   (:220) · 2 `routes[].error_handler.on_exceptions[].steps` (:432) · 3
   `routes[].circuit_breaker.fallback` (:465) · 4
   `rest[].operations[].steps` (:1999) · 5 `routes[].steps[].loop.steps`
   (:556, renamed key `loop`) · 6 `routes[].steps[].filter.steps`
   (:1013-1044, `FilterStep.filter: PredicateBlock`) · 7
   `routes[].steps[].choice.when[].steps` (:1044 via `ChoiceData.when:
   Vec<PredicateBlock>` :1059) · 8
   `routes[].steps[].aggregate.completion_predicate.steps` (:1225
   `Option<PredicateBlock>` → same `PredicateBlock.steps`) · 9
   `routes[].steps[].choice.otherwise[]` (:1061) · 10
   `routes[].steps[].do_try.steps` (:1075) · 11
   `routes[].steps[].do_try.catch[].steps` (:1095) · 12
   `routes[].steps[].do_try.finally.steps` (:1103) · 13
   `routes[].steps[].split.steps` (:1134) · 14
   `routes[].steps[].multicast.steps` (:1278) · 15
   `routes[].steps[].transacted.steps` (:1306) · 16
   `routes[].steps[].idempotent_consumer.steps` (:1568) · 17
   `routes[].steps[].cache.on_miss` (:1643) · 18
   `routes[].steps[].throttle.steps` (:1827) · 19
   `routes[].steps[].load_balance.steps` (:1850). `stream_cache`,
   `resequence`, `scatter_gather` have NO step arrays (:1407-1426,
   :3129-3179, :1379-1390). The walk is a complete depth-bounded recursive
   descent over the parsed document Value keyed by these container field
   names; a container node that does not match its typed shape (positional
   sequence where a mapping is required, wrong value type) is
   `PositionVerdict::Unverifiable`; no early exit.
3. Implement candidate attribution per design rule 4: the CANDIDATE is a
   top-level `routes[].steps[i]` mapping with exactly one table key; the
   candidate = wrapper + payload as ONE unit (`replay_step_tag` covers the
   whole step mapping; nested step arrays inside the candidate are checked
   separately under the BLOCK rule — a candidate with ANY non-empty nested
   step container is BLOCKED in v1, no independent evidence path,
   `rc-krkst` owns nested attribution). REPLACEMENT EVIDENCE for everything
   outside the candidate — RAW-SPAN SPLICE + native same-format `from_str`:
   select the span for the EXACT `routes[i].steps[j]` candidate from the
   Task-1.2 span table, splice the RAW TEXT — replacing exactly that span
   with the single known-valid mapping `{ "to": "direct:x" }` (YAML
   block-style span, dash excluded) / `{"to":"direct:x"}` (JSON span,
   `{`..`}`), leaving every other byte untouched — then deserialize the
   spliced text NATIVELY (`serde_yml::from_str::<RouteDslRoutes>` /
   `serde_json::from_str::<RouteDslRoutes>`); that replay must fully
   succeed. SPLICING IS BLOCK-STYLE YAML ONLY: a flow-style YAML document
   has no recorded span and BLOCKS (original message unchanged); JSON is
   always spliced at its `{`..`}` mapping span. Do NOT substitute at the `Value` level and do not use
   `from_value` for this evidence — Noyalib's typed `from_str` and
   `from_value` take different code paths (noyalib de.rs:438-467, 1176), so
   a duplicate-free tree does not establish from_str equivalence. Do NOT
   round-trip `RouteDslRoutes` through `Serialize` (it has no `Serialize`
   impl). If the spliced replay fails, the span is not proven, or more than
   one span would need splicing, BLOCK.
4. Apply the BLOCK rules — the suffix fires ONLY when ALL hold: the raw scan
   found no lossy construct; the walk found exactly one top-level
   RENDERABLE-FAIL; every other position/container (all 19 paths) is
   RENDERABLE-PASS with the replaced-document evidence (or is the
   candidate); NO Unverifiable anywhere; NO nested-array position failing
   anywhere (incl. inside the candidate); the replaced-document replay
   succeeded. Every BLOCK path returns `original` byte-identical from
   `augment_untagged_error`.
5. Wire `augment_untagged_error`: raw scan (lossy → original) → Value parse
   (fail → original) → walk + classify → attribution → raw-span splice +
   native spliced replay → render cause → append exactly one suffix. Move
   the pipeline-dependent test `augment_returns_original_when_no_cause`
   HERE from Task 1.1 (it needs the full pipeline; Task 1.1 keeps only the
   renderer/table/dispatch unit tests).
6. Add the unit tests below to `mod diagnostics_tests`.

**Tests:**
- `inventory_paths_count_19_and_match_design`: assert the inventory table
  has exactly 19 entries equal to the literal list in step 2 (full prefixes,
  incl. `rest[].operations[].steps` and `routes[].circuit_breaker.fallback`).
- `classifier_verdicts`: hand-built documents — mapping step with table key +
  invalid field → RenderableFail; valid `to` step → RenderablePass; scalar
  step / unknown-key step / two-table-key step / skip-arm key step /
  positional-sequence step → Unverifiable.
- `duplicate_scan_fail_closed_and_decoded`: YAML duplicate `steps:` twice in
  one route → `lossy == true`; JSON duplicate key
  `{"routes":[{"id":"a","id":"b"}]}` → `lossy == true`; JSON DECODED-KEY
  duplicate `{"routes":[{"id":"a","\u0069d":"b"}]}` (the KEY is escaped —
  `\u0069d` decodes to `id`) → `lossy == true`; constructs the scanner
  cannot classify (YAML anchor/alias pair it refuses to resolve, a merge key
  `<<`, an explicit tag, an exhausted scan budget) → `lossy == true`; clean
  doc → `lossy == false`.
- `splice_spans_exact_yaml_and_json`: pin the EXACT span table on a fixture
  with two routes and multiple steps: each YAML block-style span range starts
  at the first byte AFTER the `- ` dash and ends at the end of that step
  node (exclusive; before the next dash/line/EOF), each JSON span starts at
  the step mapping's `{` and ends right after its matching `}` (exclusive);
  assert the recorded `(route_idx, step_idx)` pairs are in document order;
  the splice replacement over those exact ranges produces text that
  deserializes natively.
- `flow_yaml_passthrough`: a flow-style YAML document (`steps: [{script: {}}]`)
  with a malformed step records NO span → pipeline BLOCKS and returns the
  original error byte-identical (no suffix).
- `candidate_with_nested_steps_blocked`: candidate `filter` with unknown
  field AND non-empty `filter.steps` → attribution `None`, pipeline returns
  original byte-identical.
- `all_pass_replay_blocks`: a document where the typed parse fails but
  every walked position replays PASS → original (lossy class (b)).
- `unverifiable_container_blocks`: positional-sequence first route + bad
  script second route → `None`.
- `spliced_replay_gates_suffix`: one bad `script` route + one valid sibling
  route; the raw-span splice replays natively and succeeds → `Some`; then
  the same document with an added route-level unknown field → spliced
  replay fails → BLOCK.
- `augment_returns_original_when_no_cause`: empty-steps doc → byte-identical
  original (moved here from Task 1.1 — pipeline-dependent).

**Acceptance:**
- `cargo test -p camel-dsl --lib diagnostics` passes.
- All BLOCK paths verifiably return the input unchanged (unit tests).
- grep: `scan_raw_document` does NOT call
  `json_has_duplicate_keys`.

- [x] 1.2

### Task 1.3: YAML seam wiring (SourceAuthored + Substituted, typed-stage evidence)

**Files:**
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/src/discovery.rs` (modified — YAML discovery logging-
  replay call site only, ~:926-938)

**Steps:**
1. In `parse_yaml_to_declarative_inner`'s `DeserializeStageError::FromStr`
   branch (yaml.rs:190-195): this branch IS the typed stage — the error comes
   from `serde_yml::from_str::<RouteDslRoutes>` — so run
   `augment_untagged_error(yaml, &formatted, InputFormat::Yaml, provenance)`
   BEFORE the `error!` log and use the augmented text for BOTH the log and
   the returned `CamelError::RouteError`. The same PARSER-OWNED-PREFIX guard
   applies to the SAVED first error augmented in `parse_routes_with_env`,
   matching the PARSER-OWNED PATH GRAMMAR: `YAML parse error: ` + an
   OPTIONAL path prefix (`routes[N].steps([M])?: ` — today's actual recorded
   error is `YAML parse error: routes[0].steps: data did not match any
   variant …`, design.md:216) + the canonical sentence `data did not match
   any variant of untagged enum RouteDslStep` (never a bare substring, for
   the same pre-scan echo reason as the JSON side). When no suffix applies,
   the log text is preserved exactly as today — including the bare `error`
   log field at yaml.rs:192-195.
2. Thread `KeyProvenance` from the callers per the design seam table.
   SourceAuthored: `parse_yaml`, `parse_yaml_to_declarative`,
   `parse_yaml_with_threshold(_and_security)`, `parse_yaml_to_canonical`.
   Substituted: `load_from_file`, `load_from_file_with_env` (both enter
   interpolation even with an empty lookup), `parse_routes_with_env`
   (yaml.rs:2959-2972), YAML discovery's logging replay (discovery.rs
   ~:926-938, the `.or_else` retry whose error becomes
   `DiscoveryError::Yaml`). There is NO SourceAuthored YAML loader entry —
   the file loaders interpolate. For `parse_routes_with_env`: route the
   final-failure logging replay (currently `let _ = parse_yaml(&text);`) through
   a new internal fn taking `KeyProvenance`, pass the EXACT replay input
   `text` (the interpolated document), and augment the SAVED `first` error
   with `Substituted` before returning `RoutesEnvError::Parse(first)`; the
   speculative probe closure stays on the quiet path. The quiet twin
   `parse_yaml_for_probe` is NOT touched (grep-verified).
3. The transacted / set_body raw pre-scans (route_ast.rs:1327, yaml.rs:2517)
   stay untouched. Both JSON pass-1 chains stay untouched here.

**Tests:** (in `crates/camel-dsl/tests/step_diagnostics_matrix.rs`)
- `yaml_source_authored_script_unknown_field_names_it`: the design-probe
  route (`script: {lang: rhai, source: "1"}`) through `parse_yaml` → assert
  the full error equals the baseline prefix + exactly one suffix ` — step
  key \`script\` rejected: unknown field \`lang\`` (suffix AFTER the entire
  original, which keeps the `at line …` location).
- `yaml_env_substituted_error_is_name_free`: a key-expanding env route
  (lookup None) through the env entry point → assert the saved first error
  carries the name-free suffix (`unknown field`, no field name) and no
  sentinel.
- `yaml_discovery_replay_substituted`: a discovery final-failure fixture →
  the `DiscoveryError::Yaml` message carries the name-free suffix on
  eligible inputs.
- `yaml_path_prefix_guard_and_bare_error_field`: the saved-first-error path
  (`parse_routes_with_env`, path-prefixed `YAML parse error: routes[0].steps:
  data did not match …`) is recognized by the parser-owned path-grammar
  guard and receives the suffix; a non-eligible error carrying the same
  sentence text in a non-path position is NOT augmented; when no suffix
  applies the YAML `error` log field is byte-identical to today (yaml.rs
  bare `error` field, :192-195).

**Acceptance:**
- `cargo test -p camel-dsl --test step_diagnostics_matrix` passes; the
  in-crate `yaml.rs` quiet mod still passes unchanged.
- grep: `augment_untagged_error` is NOT called from `parse_yaml_for_probe`
  or any quiet path; `load_from_file*` are wired Substituted.

- [x] 1.3

### Task 1.4: JSON seam wiring (explicit non-probe adapter, typed-stage evidence)

**Files:**
- `crates/camel-dsl/src/json.rs` (modified)
- `crates/camel-dsl/src/discovery.rs` (modified — JSON discovery saved-first-
  error call site only, ~:996-1037)
- `crates/camel-dsl/src/template/materializer.rs` (modified)

**Steps:**
1. Add `pub(crate) fn augment_json_parse_error(err: CamelError, raw: &str,
   provenance: KeyProvenance) -> CamelError` in `mod diagnostics`
   (route_ast.rs — its home is the diagnostics module, re-exported through
   the module path, not json.rs): the typed-stage guard is a match on the
   PARSER-OWNED wrapper prefix, not a bare substring scan — the error text
   must match `JSON parse error: data did not match any variant of untagged
   enum RouteDslStep` (allowing the optional `{fmt} DSL error: ` format
   annotation in front), because that exact composition is produced only by
   the `serde_json::from_str::<RouteDslRoutes>` stage at json.rs:65-66. A
   bare substring is NOT sufficient evidence: the transacted pre-scan can
   echo an unknown key that itself contains the canonical sentence
   (route_ast.rs:1343-1345 formats unknown keys into
   `CamelError::RouteError`). On a guard match return
   `RouteError(augment_untagged_error(raw, &msg, InputFormat::Json,
   provenance))`, else return `err` unchanged.
2. Wire it at every NON-probe JSON caller of
   `parse_json_to_declarative_inner` / the threshold inner chain — OUTSIDE
   `parse_json_to_declarative_inner` itself (its error mapping at
   json.rs:65-66 stays as-is). Seam mapping with the EXACT replay input for
   each site: `parse_json`, `parse_json_with_threshold(_and_security)`,
   `parse_json_to_canonical`, `parse_json_to_declarative`,
   `load_json_from_file` (json.rs:548-563) → `SourceAuthored` (raw =
   the caller's own text);
   `parse_json_to_declarative_with_script_ctx` callers used by template
   materialization (template/materializer.rs:283) → `Substituted` (raw =
   the materialized body);
   `parse_json_routes_with_env` (json.rs:487-517) → augment ONLY the saved
   `first_error` on the `Ok(None)` repair-failure path, `Substituted`
   (raw = `spliced`, the interpolated document); JSON discovery
   (discovery.rs:996-1037) → saved first error after repair fails,
   `Substituted` (raw = `content`). `parse_json_with_threshold_and_security_quiet`
   (json.rs:180-195) and both JSON pass-1 probe chains MUST NOT be wrapped
   (grep-verified). ADAPTER GUARD: the adapter attaches ONLY at the named
   entry points / call sites above — NEVER inside the shared fns
   `parse_json_to_declarative_with_script_ctx` (json.rs:44) or
   `parse_json_with_threshold_and_security_with_script_ctx` (json.rs:145),
   which are called from three provenance classes and would mislabel or
   double-augment. Exactly ONE suffix per error.
3. Leave the JSON template readers (template/json.rs:14-30) untouched.

**Tests:** (append to `tests/step_diagnostics_matrix.rs`)
- `json_source_authored_script_unknown_field_names_it`: the design-probe
  JSON route through `parse_json` → assert baseline prefix + exactly one
  suffix ` — step key \`script\` rejected: unknown field \`lang\``.
- `json_env_saved_first_error_augmented_substituted`: env-key-substituted
  unknown field through `parse_json_routes_with_env` lookup None → the
  returned `RoutesEnvError::Parse` message carries the name-free suffix
  (no field name, no path) and no sentinel.
- `json_quiet_twin_unchanged`: (in `json.rs` `#[cfg(test)]
  mod step_diagnostics_quiet_tests`, NOT in tests/ — the quiet fn is
  `pub(crate)`) same malformed doc through
  `parse_json_with_threshold_and_security_quiet` → exact original opaque
  message (no suffix).
- `json_pre_scan_counterexample_byte_identical`: a route whose `transacted:`
  block contains an unknown key LITERALLY spelling the canonical sentence
  (the pre-scan echoes it verbatim, route_ast.rs:1343-1345) → the returned
  error is byte-identical to the baseline — the parser-owned-prefix guard
  must NOT fire on pre-scan output.
- `json_materializer_substituted`: a template whose materialized body
  carries a malformed step → the materialization error carries the name-free
  suffix on eligible inputs.

**Acceptance:**
- `cargo test -p camel-dsl --test step_diagnostics_matrix` passes; the
  in-crate `json.rs` quiet mod still passes unchanged.
- grep: no `augment` call inside `parse_json_to_declarative_inner`,
  `parse_json_with_threshold_and_security_with_script_ctx`, or
  `parse_json_with_threshold_and_security_quiet`.
- Existing `cargo test -p camel-dsl --lib` green.

- [x] 1.4

### Task 1.5: Acceptance-invariant guardrails (zero-diff derive snapshot + corpus table)

**Files:**
- `crates/camel-dsl/tests/step_diagnostics_matrix.rs` (modified — appends;
  baselines were captured in Task 1.1)

**Steps:**
1. Add `derives_untagged_surface_unchanged`: read
   `crates/camel-dsl/src/route_ast.rs` from `CARGO_MANIFEST_DIR`, extract
   every line containing `#[serde(untagged)]` and every `#[derive(...)]` /
   `#[serde(...)]` attribute adjacent to the eleven untagged enums
   (`RouteDslStep`, `DelayBody`, `LoopData`, `SetBodyData`, `LogBody`,
   `LogMessageData`, `SplitExpressionYaml`, `StreamCacheBody`,
   `SamplingBody`, `CacheBody`, `EnrichBody`), and assert the exact expected
   attribute strings (snapshot literals in the test). Also assert the
   manifests (`crates/camel-dsl/Cargo.toml`, workspace `Cargo.toml` deps
   section) are byte-identical to pinned copies (containment: no new
   dependencies).
2. Add `corpus_accept_reject_set_identical`: a corpus of documents covering —
   valid route; `script: {lang: rhai}` (reject); `script: 42` scalar (reject,
   restored from the first ruling); `{"to":"direct:a","to":"direct:b"}`
   duplicate-key JSON (reject); positional seq→struct step
   `steps: [["direct:b"]]` in JSON (ACCEPT per round-1 evidence) AND the YAML
   twin — the YAML row's expectation comes from the Task 1.1 captured
   baseline (accept-with-AST-snapshot or reject-with-message-snapshot);
   `loop: 3` and `loop: {count: 2}` (`LoopData` untagged payloads); `delay:
   3` — action: parse each through `parse_yaml`/`parse_json` and the quiet
   surfaces → assert: accept/reject booleans equal the baseline column and
   accepted ASTs match the pinned snapshots.

**Tests:** as named in steps 1-2.

**Acceptance:**
- `cargo test -p camel-dsl --test step_diagnostics_matrix` passes.
- The corpus includes duplicate JSON keys, positional seq→struct, LoopData
  untagged, quiet twin, and `script: 42`.

- [x] 1.5

### Task 1.6: Provenance sentinel tests (single-failure fixtures; both directions)

**Files:**
- `crates/camel-dsl/tests/step_diagnostics_matrix.rs` (modified — appends)

**Steps:**
1. Build a log capture helper in the test file following the in-crate
   precedent (`env_int_probe.rs:900` `error_counting_subscriber`): a
   `tracing::Subscriber` recording `error!` event messages (including the
   `error` field) into `Arc<Mutex<Vec<String>>>` under
   `tracing::subscriber::set_default`.
2. Sentinels: a secret-looking string `sentinel-str-776`, a 16-digit number
   planted as a QUOTED string `"4111111111111111"` (a bare number under
   `throttle.max_requests` is a valid u64 and would not reject), and an
   env-substituted KEY `sentinel-key-776`.
3. EVERY fixture in this task carries EXACTLY ONE bad step (single-failure
   documents) so attribution stays eligible — multi-bad-step documents BLOCK
   and would prove nothing here. Tests below. For each eligible Substituted
   return: assert the literal name-free suffix IS present (hook-ran proof)
   AND all three sentinels are absent from BOTH the returned error AND the
   captured YAML `error` log field; for the SourceAuthored direction: the
   suffix names `` \`lang\` ``.

**Tests:**
- `env_sentinel_absent_from_returned_error_and_log`: THREE single-failure
  env fixtures — (1) string sentinel as the unknown-field VALUE under
  `script`, (2) quoted numeric sentinel `"4111111111111111"` under
  `throttle.max_requests`, (3) substituted KEY sentinel as the unknown field
  name — each returns the name-free suffix, and all three sentinels are
  absent from every returned error AND the captured YAML `error` log field.
- `discovery_sentinel_absent`: THREE single-failure discovery fixtures in a
  temp dir (same three sentinel placements) → each `DiscoveryError::Yaml`
  string carries no sentinel; log clean.
- `discovery_json_sentinel_absent`: a single-failure JSON discovery fixture
  (JSON route document in the discovery temp dir) → the `DiscoveryError::Json`
  variant carries the exact name-free suffix AND no sentinel (explicit JSON
  discovery canary; `DiscoveryError::Yaml` alone does not cover it).
- `template_materializer_sentinel_absent`: THREE single-failure templates —
  the third plants an ALREADY-SUBSTITUTED key sentinel in the template body
  (the materializer substitutes VALUES, not keys —
  template/materializer.rs:113-129) → all materialization errors carry no
  sentinel; assert sentinel absence in any materializer log events that
  exist, WITHOUT requiring a log event to have been emitted (an empty
  capture satisfies absence).
- `source_authored_direct_parse_may_name_field`: `parse_yaml` malformed
  script → suffix contains `` \`lang\` `` (positive pin).

**Acceptance:**
- `cargo test -p camel-dsl --test step_diagnostics_matrix` passes.
- All three sentinels asserted absent in all substituted sinks; `lang`
  asserted present in the SourceAuthored suffix; every fixture
  single-failure.

- [x] 1.6

### Task 1.7: Behavior matrix tests (Q2 matrix, per-class exact assertions)

**Files:**
- `crates/camel-dsl/tests/step_diagnostics_matrix.rs` (modified — appends;
  baseline literals already pinned in Task 1.1)

**Steps:**
1. Implement the matrix as table-driven tests over the Task 1.1 baselines;
   every case runs through its applicable surfaces (YAML `parse_yaml` or env
   entry, JSON `parse_json` or env entry, discovery final-failure surface,
   quiet/probe surfaces via the in-crate quiet modules):
   - ELIGIBLE (cause appended): `script: {lang: rhai}`; `script: 42`;
     `script: [{}]` (invalid list → shape-category cause); `throttle:`
     missing `max_requests`; `throttle.max_requests: "x"` (invalid-type);
     `script: {lang: rhai}` + valid sibling `{to: "mock:out"}`;
     filter candidate with an unknown field WITHOUT nested steps (the
     control — eligible + suffix).
   - BLOCKED (no suffix, original error byte-identical to the Task 1.1
     baseline): nested failure (bad `script` inside `loop.steps`); candidate
     `filter` with the SAME unknown field AND a non-empty `filter.steps`
     (differs from the control ONLY by the `steps` key); invalid parent
     field after a bad child (`sequential: "not-a-bool"` in another route);
     lossy duplicate-key case (duplicate-key step followed by malformed
     script); unknown step key (`step_typo:`); authored `response_marshal`;
     mixed positional/mapping routes; non-renderable
     `circuit_breaker.fallback` step followed by malformed main step.
   - LOWERING-UNCHANGED: `script: {source: "1"}` without language — fails at
     lowering with today's message byte-identical (yaml.rs:1313-1330).
   - QUIET/PROBE (exact original error): asserted by the in-crate
     `#[cfg(test)] mod step_diagnostics_quiet_tests` modules (Tasks
     1.1/1.3/1.4) and re-run here through the same fixtures — the actual
     quiet matrix lives in `yaml.rs`/`json.rs` and runs under
     `cargo test -p camel-dsl --lib`.
2. Assert per class exactly: eligible → canonical prefix + exactly one
   literal suffix per provenance (SourceAuthored names `` \`lang\` `` /
   the missing field name / the type label; Substituted name-free and
   pathless) after the ENTIRE original error; blocked → full string equality
   with the baseline; quiet/probe → full string equality with the baseline.

**Tests:**
- `matrix_eligible_cases_carry_exact_suffixes` (table-driven, all surfaces)
- `matrix_blocked_cases_byte_identical_original` (table-driven, all surfaces)
- `matrix_quiet_and_probe_paths_unchanged` (cross-checks the same fixtures
  through public surfaces; the crate-private quiet twins are asserted in the
  in-crate modules under `--lib`)
- `filter_candidate_nested_steps_blocked_and_control_eligible` (the two
  ruling-named tests, fixtures differing only by the `steps` key)
- `source_without_language_lowering_message_unchanged`

**Acceptance:**
- `cargo test -p camel-dsl --test step_diagnostics_matrix` passes.
- Every matrix class from the ruling list is present.

- [x] 1.7

### Task 1.8: Containment audit + full gates (no test edits)

**Files:**
- none (audit + gates only; no source or test file is modified in this task)

**Steps:**
1. CONTAINMENT AUDIT: pin the IMPLEMENTATION-START commit as the first commit
   that touches any of the six allowed source/test paths (record its sha in
   the task report) and ANCHOR AT ITS PARENT `<first-impl-commit>^` so the
   range INCLUDES that first commit itself. PER-COMMIT AUDIT: for every
   commit in `<first-impl-commit>^..HEAD`, list that commit's changed paths
   (`git show --name-only --format=` per commit) and assert each commit's
   paths are a SUBSET of the six allowed paths — a reversion commit (add-then-
   delete of a stray path) must still show its stray path. UNION CHECK:
   `git diff --name-only <first-impl-commit>^..HEAD` PLUS
   `git diff --cached --name-only` (staged) PLUS `git diff --name-only`
   (unstaged) PLUS `git status --porcelain` (untracked) — the union must list
   EXACTLY the six allowed paths —
   `crates/camel-dsl/src/route_ast.rs`, `crates/camel-dsl/src/yaml.rs`,
   `crates/camel-dsl/src/json.rs`, `crates/camel-dsl/src/discovery.rs`,
   `crates/camel-dsl/src/template/materializer.rs`,
   `crates/camel-dsl/tests/step_diagnostics_matrix.rs` — nothing else (the
   `merge-base..<first-impl-commit>^` range intentionally still shows the
   OpenSpec artifact commits; they predate implementation). The zero-diff
   derive snapshot (Task 1.5) plus this allowlist are the containment proof.
   A broken message pin anywhere (env_int_probe.rs:704, 720, 746, 815, 1203;
   yaml.rs:6545, 6569, 7181; envtyped_route_docs.rs:307) is a REGRESSION in
   the diagnostics code — fix the diagnostics; the pinned test files are NOT
   editable in this change. Record the per-commit audit output in the park /
   done report.
2. Run the full gate set and record exit codes: `cargo check -p camel-dsl`;
   `cargo fmt --check --all`; `cargo clippy -p camel-dsl --all-targets --
   -D warnings`; `cargo test -p camel-dsl`; `cargo xtask schema --check`;
   `openspec validate dsl-step-inner-diagnostics --type change --strict
   --json`; `bash scripts/gates-local.sh` (transient `systemd-run --user
   --unit=gates-dsl-step-inner-diagnostics --collect` unit, polled in-turn to
   exit; `nix develop -c bash scripts/gates-local.sh` inside the unit when
   `$IN_NIX_SHELL` is unset; check `df -h /home/shared` before starting —
   abort/park if free < 15 G).
3. Delete the build target dir if parking.

**Tests:**
- `cargo test -p camel-dsl` exit 0 with ALL nine pinned sites green
  untouched.

**Acceptance:**
- Diff allowlist exact (six paths); manifests unchanged; guarded attributes
  zero-diff (Task 1.5 snapshot).
- Full gate set exit 0 (recorded table).

- [x] 1.8
