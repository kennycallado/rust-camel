# Design: route-sweep-scenario-doc-exclusion

## Approach

Close the single unbaselined ParseError (`docs/src/testing/camel-test.md`
fence 8) with a **recorded exclusion outcome**, parallel to the existing
`ForeignExcluded`/`PartialExcluded` machinery — the smallest honest
classification that keeps the document truthful without a fence-side edit
and without a grammar lens.

### Probe record (verified against worktree at `a65c13318`)

1. **Failure mechanism.** `select_envelope_yaml`
   (`route_example_parser_sweep.rs:101-146`) first tries the route parser;
   fence 8 fails it (`unknown field: inputs`), then the key scanner sees
   top-level `routes` → `Envelope::Ready(raw)` → `parse_normalized` →
   `LedgerOutcome::ParseError("Route error: YAML DSL error: YAML parse
   error: unknown field: inputs")`. The fence is a camel-test scenario
   document fragment (`inputs`/`routes`/`beans`/`expectFailure`, embedded
   route `id: failing-route`, string `from: "direct:start"`, `bean:` step),
   added by `4d15c9f32` (2026-12-18).
2. **Affected sites, precisely enumerated (full sweep ledger, 362 sites,
   pristine run recorded):** the ONLY `Ready`+foreign-key site under
   `docs/src/testing/**` is `camel-test.md` fence 8. The family has exactly
   **33** selected fences: 31 `PartialExcluded` (`camel-test.md` 0-7 and
   9-11; `scenario-documents.md` 0-7; `scenario-redis.md` 0 and 2-4;
   `scenario-sql.md` 0-3; `scenario-surreal.md` 0-3), one `Parsed`
   (`scenario-redis.md` fence 1 — `routes:`/`from:`/`steps:` — the family's
   single route fence, MUST stay parsed), one `ParseError`
   (`camel-test.md` fence 8). The assertions compare these as FIXED key
   literals, never as a complement derived from the observed ledger.
3. **Scenario files with external routes are unaffected.** Every scenario
   document under `examples/` (`*.test.yaml`, 12 files) declares
   `routeFiles:` (no inline `routes:`) → never `Ready` → `PartialExcluded`
   today, unchanged. The predicate is additionally fence-only, so whole-file
   sites can never match.
4. **Discriminator safety.** The route-DSL envelope
   (`RouteDslRoutesMapping`, `crates/camel-dsl/src/route_ast.rs`,
   `deny_unknown_fields`) admits only `$schema`, `routes`, `templates`,
   `templated_routes`, `rest`, `mcp`. `inputs`, `expectFailure`,
   `intercepts` are all foreign to it, so the conjunction `routes` +
   discriminator cannot classify a legitimate route fence. The
   discriminator conjunction is a heuristic for the unit-tier test
   fragments `docs/src/testing/camel-test.md` documents (the fence under
   fix is unit-tier); it is NOT a general scenario-document classifier —
   integration-tier `scenario:` documents have a distinct grammar
   (`scenario-documents.md`) and are not targeted. Grammar ownership
   mirrors ADR-0062's reserved-suffix contract (`.test.yaml` names a camel
   test document, not a route) applied to the markdown-documented unit-tier
   fragments of the same grammar.
5. **Not a blanket `docs/src/testing/**` exclusion.** The predicate requires
   ALL of: Markdown-fence site (`FenceIndex::Fence`), repo-relative path
   under `docs/src/testing/`, raw fence text generic-parses into a YAML
   mapping, and the parsed mapping carries a top-level `routes` key AND a
   top-level discriminator key (`inputs`/`expectFailure`/`intercepts`).
   Key membership is decided on the PARSED mapping (`parse_generic_value`),
   not on `yaml_top_level_keys` — the line scanner would miss a
   discriminator that follows `routes` inside a one-line flow mapping
   (`{routes: [...], inputs: []}` records only the first key). `Ready`
   alone is NOT the trigger: envelope selection also returns `Ready` for
   `rest:`-shaped documents (`route_example_parser_sweep.rs:139`), so a
   `rest:` + `inputs:` fence (no `routes`) is NOT excluded — pinned in the
   flags test. Non-mapping fences and route-shaped fences in the family
   keep envelope selection's outcome. If a future fence in the family is a
   pure route document it still parses; a future unit-tier scenario fence
   with embedded routes is excluded by the same rule, visibly, as a
   recorded ledger row.

### Implementation shape (all inside `crates/camel-test/tests/route_example_parser_sweep.rs` + fixture comments)

- `LedgerOutcome::ScenarioDocumentExcluded` variant (category
  `ScenarioDocumentExcluded`, empty detail, like the other exclusions).
- `is_scenario_document_excluded(rel_path: &str, fence: &FenceIndex,
  raw: &str) -> bool` beside `is_foreign_excluded` (classifier code;
  `rel_path` is the repo-relative path so tests can fabricate paths):
  fence-only (`FenceIndex::Fence(_)`), `rel_path` starts with
  `docs/src/testing/`, generic-YAML mapping check (`parse_generic_value`),
  and key membership on the parsed mapping: top-level `routes` present AND
  a top-level `inputs`/`expectFailure`/`intercepts` discriminator present.
  Never the route parser, never a duplicated grammar, never the line
  scanner.
- `ledger_outcome`: inside the `Envelope::Ready` arm, before
  `parse_normalized`, check the predicate and return
  `ScenarioDocumentExcluded`. Fences that never become `Ready` keep
  `PartialExcluded` — the predicate only reclassifies route-producing
  foreign-grammar documents that would otherwise be `ParseError`.
- **Embedded route content stays checked.** A violations-returning helper
  (used by a guard test and by regression fixtures) processes every
  `ScenarioDocumentExcluded` site: extract the mapping's `routes` value,
  re-render it as YAML under `routes:` (`serde_yml::to_string` +
  `indent_block`), parse it EXPLICITLY as `DocKind::Yaml` via
  `parse_normalized`, require success WITH a non-empty route list
  (`routes: []` parses successfully to zero routes — emptiness is a
  violation), and require every embedded `script:` capability to be
  `Mutating`. Script collection uses the TYPED walker
  `collect_route_scripts` → `script_languages`
  (`route_example_parser_sweep.rs:461-519`) — the same walker the main
  sweep's `Parsed`-row capability check uses — and `script_languages` is
  EXTENDED with a `DeclarativeStep::Transacted` arm recursing into its
  steps: today it has no `Transacted` arm, so a transacted-wrapped
  `script:` is invisible to both the main sweep and the guard (the
  generic-JSON `collect_parent_children` walker serves baseline step
  isolation only and is NOT the fix site). The corpus `transacted` fences
  (`sql-transactions.md`, `components/database.md`) carry only `to:`
  steps, so the traversal addition is corpus-neutral today and closes the
  blind spot for both consumers. A non-empty route whose `script:` step
  (at any traversed nesting, including `transacted.steps`) resolves
  `NonMutating`/`CreationError`/`Unresolved` is a violation — the main
  sweep's capability check only covers `Parsed` rows,
  `route_example_parser_sweep.rs:1421-1440`, so an excluded fence could
  otherwise acquire a read-only script undetected.
  The guard test panics naming the site when violations are non-empty.
  Regression fixtures prove the guard bites without changing
  classification (actual ledger outcome stays
  `ScenarioDocumentExcluded` for each literal): an empty embedded
  `routes:` list, a malformed embedded route, a non-mutating embedded
  `script:`, and a transacted-wrapped non-mutating embedded `script:`
  each produce violations.
- Main sweep test `route_examples_parse_without_new_rejection`:
  assert exactly one `ScenarioDocumentExcluded` keyed
  `docs/src/testing/camel-test.md`/`8`; assert it is not a baseline entry;
  pin the family-scoped key sets as FIXED literals — Parsed =
  {`scenario-redis.md`/1}, ScenarioDocumentExcluded = {`camel-test.md`/8},
  ParseError = {} within `docs/src/testing/**`, and the 31 enumerated
  `PartialExcluded` keys compared exactly (33 fences total, never a
  complement of the observed ledger); extend the summary print with the new
  count.
- Baseline fixture `route_sweep_baseline.tsv`: entry rows unchanged (only
  `docs/src/cli/job.md`#0); comments updated to state that
  `camel-test.md`#8 is classified `ScenarioDocumentExcluded` (bd rc-l4kxi)
  and must never be baselined.
- `ledger_outcome` gains a testable pure variant
  `ledger_outcome_for_text(rel_path, fence, raw, kind, languages) ->
  LedgerOutcome` holding the full classification logic keyed on text;
  `ledger_outcome(site, languages)` reads the site text and delegates
  (the `is_foreign_excluded` path-components check moves onto the
  repo-relative path, equivalent for the corpus). Fixture tests assert the
  ACTUAL ledger outcome via this variant, not just the predicate.
- New flags tests: predicate narrowness (real fence-8 text excluded; the
  same text at a non-testing path, as a whole-file site, with the
  discriminator removed, as route-shaped text, or as a non-mapping fragment
  NOT excluded; a `rest:` + `inputs:` fence with no `routes` NOT excluded;
  a one-line flow mapping `{routes: [...], inputs: [...]}` excluded via the
  parsed mapping; `scenario-redis.md`#1 text not excluded) and the
  ParseError-mechanism pin (`select_envelope` on the real fence-8 text is
  `Ready`, and `classify_text` on it yields `Classified::ParseError` whose
  message contains `unknown field: inputs` — the sweep category, not just a
  raw `Err`, so a predicate regression re-enters the exact-key-set invariant
  and fails the sweep). `key_only_baseline_keys()` and the baseline guard
  are untouched.

### Executable test specification (new tests, exact)

1. `sweep_flags_scenario_document_exclusion` — predicate truth table.
   Arrange: real fence-8 text via `sweep_io::read_site_text` on the real
   site; literal fixtures for the negative cases. Act: call
   `is_scenario_document_excluded`. Assert:
   - real fence-8 text, rel `docs/src/testing/camel-test.md`, Fence(8) → true;
   - same text, rel `docs/src/eip/script.md` → false (path scope);
   - same text, rel `docs/src/testing/camel-test.md`, `FenceIndex::File` → false;
   - same text with EVERY discriminator key deleted (literal variant
     retaining only `routes:` and `beans:`) → false;
   - `routes:\n  - id: r\n    from: direct:x\n    steps:\n      - to: direct:out`
     under a testing rel path → false (route fence still parses);
   - `- inputs: []` (root sequence, non-mapping) under a testing rel path → false;
   - `rest:\n  - post: direct:x\ninputs: []` (no `routes`) under a testing
     rel path → false;
   - `{routes: [{id: r, from: "direct:x", steps: [{to: "direct:out"}]}], inputs: []}`
     (one-line flow mapping) under a testing rel path → true;
   - real `docs/src/testing/scenario-redis.md` fence-1 text → false.
2. `sweep_scenario_exclusion_parse_error_mechanism_pinned` — Arrange: real
   fence-8 text. Act: `select_envelope(text, DocKind::Yaml)` and
   `classify_text(text, DocKind::Yaml, languages())`. Assert envelope is
   `Ready(_)` and classified is `Classified::ParseError(message)` with
   `message.contains("unknown field: inputs")`.
3. `scenario_document_exclusion_keeps_embedded_routes_parseable` — Arrange:
   none (corpus). Act: for each `collect_sites()` site whose
   `ledger_outcome` is `ScenarioDocumentExcluded`, run the violations
   helper. Assert: the classified set equals exactly
   {(`docs/src/testing/camel-test.md`, Fence(8))}; violations empty.
4. `sweep_flags_scenario_embedded_route_guard_bites` — Arrange: four
   literals under rel `docs/src/testing/fixture.md`:
   - empty: `inputs: []\nroutes: []\nexpectFailure: {}`;
   - malformed: `inputs: []\nroutes:\n  - id: broken\n    from: "direct:x"\n    bogus: 1\n    steps:\n      - to: "direct:out"\nexpectFailure: {}`
     (generic YAML accepts; route parser rejects the unknown `bogus` field,
     same mechanism as `sweep_flags_flow_single_route_malformed_is_not_partial`);
   - non-mutating script: `inputs: []\nroutes:\n  - id: ro\n    from: "direct:x"\n    steps:\n      - script:\n          language: simple\n          source: "${body}"\nexpectFailure: {}`;
   - transacted-wrapped non-mutating script: same route with the script
     step nested under `- transacted:\n    datasource: pg\n    steps:\n      - script: ...`.
   Act: `ledger_outcome_for_text` + violations helper per literal. Assert:
   `ledger_outcome_for_text` returns `ScenarioDocumentExcluded` for all
   four (the classification survives the guard findings — this asserts the
   actual ledger outcome, which subsumes `Envelope::Ready` + predicate);
   helper violations non-empty — empty literal names "no embedded routes"
   (non-empty), malformed literal names the parse failure, script literal
   names the `NonMutating` capability, transacted literal ALSO names it
   (proving the traversal extension); and the REAL fence-8 violations are
   empty (no false positive on the valid embedded route).
5. Main test `route_examples_parse_without_new_rejection` additions:
   exactly one `ScenarioDocumentExcluded` at
   (`docs/src/testing/camel-test.md`, `8`), not in the baseline; FIXED
   family key sets: `ScenarioDocumentExcluded` = {8-key above},
   `Parsed` = {(`docs/src/testing/scenario-redis.md`, `1`)},
   `ParseError` = {} within `docs/src/testing/**`, `PartialExcluded` = the
   31 enumerated keys (camel-test.md 0-7, 9-11; scenario-documents.md 0-7;
   scenario-redis.md 0, 2-4; scenario-sql.md 0-3; scenario-surreal.md 0-3),
   compared as `BTreeSet` literals; summary print includes the new count.

## Affected crates

- `camel-test`: the sweep test target + baseline fixture comments only. No
  manifest change, no new dependency (generic YAML via the existing
  `noyalib::compat::serde_yaml` shim and `serde_yml` re-render).

## Architecture boundaries

Test-harness only. No Runtime/DSL/Components/Services/Languages/Functions
code path changes; the route-DSL parser and the camel-test scenario grammar
are consumers, not targets. `camel-test` stays the publish-order leaf sink
(ADR-0055): no new dependency edges. The exclusion mirrors the
grammar-ownership line of ADR-0062 (reserved suffixes) and the
CONTEXT-MAP.md reserved-suffix contracts: the sweep keeps one lens per
grammar instead of forcing the route parser onto scenario documents, while
its embedded-routes guard keeps checking the route content inside the
foreign envelope.

## Canon check

`openspec/specs/language-value-boundary/spec.md:1553`: the post-change DSL
parser sweep SHALL report zero change-caused failures; "incomplete-fragment
exclusions and unrelated failures SHALL be recorded". A recorded
`ScenarioDocumentExcluded` ledger row satisfies that wording; no requirement
or scenario text changes → `skip_specs: true` in `.openspec.yaml` (reason
recorded there). Master mirror item for the park: none required —
`docs/src/cli/job.md`#0 stays baselined under bd rc-fvkum (rc-82oh2,
master-owned, out of scope).
