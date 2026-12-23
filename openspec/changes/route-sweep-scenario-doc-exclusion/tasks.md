# Tasks: route-sweep-scenario-doc-exclusion

<!--
Single-phase change (design.md has no `## Phases` section). Spec contract is
FROZEN at the rule-close state (ruling-eopus-824): the four-condition
ScenarioDocumentExcluded predicate, one affected site (docs/src/testing/
camel-test.md fence 8), pinned 33-fence family, baseline unchanged
{(docs/src/cli/job.md, 0)}, camel-test.md#8 never baselined, guard semantics
(non-empty route list, explicit DocKind::Yaml parse, all embedded scripts
Mutating), Transacted arm on script_languages.

Hash provenance (bless-hash.sh hashes the change dir EXCLUDING .bless.json):
- sha256:d0d13f331fb978ccb58bf28bdbdf7115a781081c7a3212ba84bedff0eb04cd05 =
  rule-close state (spec artifacts only: .openspec.yaml + proposal.md +
  design.md; verified at resume AFTER the rule-close commit dc559c6ef).
- The spec artifact files are UNCHANGED since that pin (design.md content
  identical to 713350eed; git verifies). tasks.md is NOT part of the
  frozen contract and is not self-referentially hashed here; the plan
  bless dispatches against the post-edit dir hash computed fresh at
  dispatch time.
- A bare sha256 of design.md alone is a DIFFERENT quantity
  (3aeb31ae8ceb4a33f8aeceb6d6f6e495b489ad5d0f18e8c8784740bde2cb52e1) and is
  not the freeze pin.

All tasks touch ONLY crates/camel-test (test target + fixture). bd: rc-l4kxi.

ERRATA (holistic review, minor-absurd): frozen design.md executable-spec item 4
says the EMPTY fixture names "no embedded routes"; design's own implementation
shape (:92-93) and the shipped code/tests correctly use "embedded routes are
empty" for a present-but-empty routes list ("no embedded routes" fires only on
an ABSENT key). tasks.md governs; design.md is hash-frozen, not edited.
Plan-review deltas from design.md's executable spec, all mission-order or
reviewer mandated: guard-bites test carries FOUR literal fixtures (design
listed three + real-zero assertion; the fourth operationalizes the
Transacted-arm task); the forwarding test
ledger_outcome_for_text_preserves_dispatch_outcomes proves wrapper
forwarding only, while DISPATCH PRESERVATION is proven by the Task 1.1
pre-change ledger diff (exactly one changed line: fence 8) and the Task
1.2 unchanged-ledger diff.
-->

## camel-test route_example_parser_sweep

### Task 1.1: ScenarioDocumentExcluded outcome, predicate, and text-keyed ledger classification

**Files:**
- `crates/camel-test/tests/route_example_parser_sweep.rs` (modified)

**Steps:**
1. Add variant `ScenarioDocumentExcluded` to `enum LedgerOutcome` (after
   `ForeignExcluded`); in `impl LedgerOutcome` return category
   `"ScenarioDocumentExcluded"` and empty detail via the existing `_ =>`
   arm of `detail()`. Fix any now-non-exhaustive `match` on
   `LedgerOutcome` the compiler flags (category() must name it; no other
   match arm may classify it as a failure).
2. Add free fn beside `ledger_outcome`:
   `fn is_scenario_document_excluded(rel_path: &str, fence: &FenceIndex, raw: &str) -> bool`
   returning true only when ALL four conditions hold:
   a. `matches!(fence, FenceIndex::Fence(_))` (whole-file sites never match);
   b. `rel_path.starts_with("docs/src/testing/")`;
   c. `parse_generic_value(raw, DocKind::Yaml)` yields `Value::Object`
      (non-mapping fragments never match);
   d. the parsed mapping has a top-level `routes` key AND a top-level
      `inputs` / `expectFailure` / `intercepts` key (membership via
      `serde_json::Map::contains_key`, never the line scanner).
   Doc-comment it: unit-tier scenario-fragment heuristic mirroring the
   ADR-0062 reserved-suffix grammar-ownership contract; bd rc-l4kxi.
3. Refactor classification to a text-keyed pure fn
   `fn ledger_outcome_for_text(rel_path: &str, fence_index: &FenceIndex, raw: &str, kind: DocKind, languages: &LangMap) -> LedgerOutcome`:
   move the existing body of `ledger_outcome` into it, replacing the
   `sweep_io::is_foreign_excluded(&site.path)` check with
   `sweep_io::is_foreign_excluded(std::path::Path::new(rel_path))`
   (component check equivalent for repo-relative paths), and inside the
   `Envelope::Ready(text)` arm — BEFORE `parse_normalized` — return
   `LedgerOutcome::ScenarioDocumentExcluded` when
   `is_scenario_document_excluded(rel_path, fence_index, raw)` is true.
   `ledger_outcome(site, languages)` then becomes: derive
   `let rel_path = relative_path(&sweep_io::repo_root(), &site.path);`,
   read via `sweep_io::read_site_text(site)` with the existing panic
   message, delegate to `ledger_outcome_for_text`. Outcomes for every
   existing site must be unchanged (the only classification delta is
   camel-test.md#8 ParseError → ScenarioDocumentExcluded).
4. Do NOT touch: `key_only_baseline_keys()`, the baseline guard
   `baseline_entries_do_not_mask_change_owned_steps`, `read_baseline`,
   `route_sweep_baseline.tsv` (Task 1.5 owns comments), envelope selection.

**Tests:**
- `route_examples_parse_without_new_rejection` (existing): setup — the
  corpus with Task 1.1 applied; action — run the sweep; assert — the main
  test PASSES from this task onward: the ParseError set shrinks to
  {(docs/src/cli/job.md, 0)} which EQUALS the unchanged baseline set (the
  equality at :1489-1505 is satisfied by the reclassification alone — the
  baseline reason substring and HEAD-consistency checks on job.md#0 are
  untouched and keep passing). No assertion in the pre-1.5 test observes
  `ScenarioDocumentExcluded` (the outcome loop's `_ => {}` arm ignores
  it), so green here is expected, not a mask — Task 1.5 adds the explicit
  pins. Command:
  `cargo test -p camel-test --test route_example_parser_sweep`.
  expected — PASSES at this task (exit 0, 31 passed: 29 existing + 2 new
  tests), whereas the BEFORE run at a65c13318 exits 101 with 28 passed /
  1 failed.
- `sweep_flags_scenario_document_exclusion` (new, the design's 9-case
  truth table): setup — the real fence-8 and scenario-redis texts via
  `sweep_io::read_site_text` on their real sites, plus literal fixtures
  for the negative cases; action — call
  `is_scenario_document_excluded` directly; assert —
  real fence-8 text under rel `docs/src/testing/camel-test.md` with
  `&FenceIndex::Fence(8)` → `true`; real
  `docs/src/testing/scenario-redis.md` fence-1 text (routes-only route
  fence) → `false`; fence-8-shaped literal with `&FenceIndex::File` →
  `false`; fence-8-shaped literal under rel `docs/src/eip/script.md` →
  `false`; literal with every discriminator deleted (only `routes:` +
  `beans:` remain) → `false`; route-shaped literal
  `routes:\n  - id: r\n    from: direct:x\n    steps:\n      - to: direct:out`
  under a testing rel path → `false`; root-sequence literal
  `- inputs: []` → `false`; literal
  `rest:\n  - post: direct:x\ninputs: []` (no `routes`) → `false`;
  one-line flow mapping
  `{routes: [{id: r, from: "direct:x", steps: [{to: "direct:out"}]}], inputs: []}`
  under a testing rel path → `true`. Command:
  `cargo test -p camel-test --test route_example_parser_sweep sweep_flags_scenario_document_exclusion`.
  expected — PASSES at this task.
- `ledger_outcome_for_text_preserves_dispatch_outcomes` (new, forwarding
  proof only): setup — real corpus; action — for every `collect_sites()`
  site, compare `ledger_outcome(site, languages)` against
  `ledger_outcome_for_text(&relative_path(&root, &site.path),
  &site.fence_index, &raw, site.kind, languages)` (read raw once via
  `sweep_io::read_site_text`) per site, and assert
  `ledger.len() == sites.len()` (do NOT pin the corpus size as a literal —
  the 362-site count is the recorded probe evidence, not an assertion);
  assert — all per-site pairs equal, and exactly
  one site classifies `ScenarioDocumentExcluded` keyed
  `docs/src/testing/camel-test.md` fence `8`. NOTE: both sides of this
  comparison use the new classifier, so it proves wrapper forwarding
  only — dispatch preservation is proven by the ledger DIFF below.
  Command:
  `cargo test -p camel-test --test route_example_parser_sweep ledger_outcome_for_text_preserves_dispatch_outcomes`.
  expected — PASSES at this task.
- Dispatch-preservation ledger DIFF (task step, not a unit test): BEFORE
  editing any code, run
  `cargo test -p camel-test --test route_example_parser_sweep -- --show-output`
  (it fails with exit 101 exactly as the recorded BEFORE run — the ledger
  is still fully written before the failing assertion). `CARGO_TARGET_TMPDIR`
  is a COMPILE-TIME `env!` inside the test (`route_example_parser_sweep.rs:1399-1411`),
  NOT a shell variable — capture the ABSOLUTE ledger path from the test's
  stdout line `route sweep ledger: 362 sites -> <ABSOLUTE PATH>` and copy
  that file to `<ledger-dir>/route_sweep_ledger_dispatch.tsv` (362 sites,
  fence 8 = ParseError). AFTER implementing steps 1-3, rerun the target
  (now green, same `-- --show-output` capture), resolve the fresh ledger
  path the same way, and diff
  `<ledger-dir>/route_sweep_ledger_dispatch.tsv` against the fresh file:
  assert diff exits 1 (files differ) with EXACTLY ONE changed line —
  `docs/src/testing/camel-test.md` fence `8` from
  `ParseError<TAB>Route error: YAML DSL error: YAML parse error: unknown field: inputs`
  to `ScenarioDocumentExcluded<TAB>` (empty detail) — and zero
  added/removed lines. Command (paths resolved from the captured stdout):
  `diff <ledger-dir>/route_sweep_ledger_dispatch.tsv <ledger-dir>/route_sweep_ledger.tsv`.
  expected — diff exit 1, the single fence-8 replacement hunk only
  (dispatch preservation proven against the PRE-CHANGE classifier, not
  the new one).

**Acceptance:**
- `cargo test -p camel-test --test route_example_parser_sweep` exits 0
  with 31 passed / 0 failed (29 existing + 2 new; the main test is green
  from this task — the ParseError set {(job.md, 0)} equals the unchanged
  baseline set).
- `cargo fmt --check --all` and
  `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- No changes outside `crates/camel-test/tests/route_example_parser_sweep.rs`.

- [x] 1.1

### Task 1.2: Transacted arm on the typed script walker (`script_languages`)

**Files:**
- `crates/camel-test/tests/route_example_parser_sweep.rs` (modified)

**Steps:**
1. In `fn script_languages(steps: &[DeclarativeStep], out: &mut
   Vec<(String, String)>)` (`route_example_parser_sweep.rs:462-503`; the
   ruling's `:462-519` advisory over-counted into `collect_route_scripts`,
   `:506-520`), add
   the arm `DeclarativeStep::Transacted(t) => script_languages(&t.steps, out)`
   next to the other parent-verb arms (the field is
   `TransactedStepDef.steps: Vec<DeclarativeStep>`, `camel-dsl/src/model.rs:575`).
   This is the TYPED walker both the main sweep's `Parsed`-row capability
   check (`route_examples_parse_without_new_rejection`, ~:1429-1438) and
   `collect_route_scripts` consumers pick up; `collect_parent_children`
   (:1801, generic JSON walker for baseline isolation) is NOT touched.
2. Comment the arm with a PLAIN `//` line comment placed just above the
   match arm (NOT a `///` doc comment — `unused_doc_comments` fires on
   match arms and `clippy -D warnings` rejects it). Content: without this
   arm a `transacted:`-wrapped `script:` step
   is invisible to the sweep's capability check (corpus `transacted`
   fences — `docs/src/sql-transactions.md`, `docs/src/components/database.md`
   — carry only `to:` steps, so the addition changes no existing outcome;
   bd rc-l4kxi).

**Tests:**
- `sweep_flags_transacted_scripts_are_collected` (new): setup — literal
  yaml with one route whose `steps` nest a script inside transacted:
  `routes:\n  - id: t\n    from: "direct:start"\n    steps:\n      - transacted:\n          datasource: pg\n          steps:\n            - script:\n                language: simple\n                source: "${body}"`;
  action — `parsed_scripts(yaml, DocKind::Yaml)`; assert — equals
  `vec![("simple".to_string(), Capability::NonMutating)]` (same
  NonMutating spelling as the existing `sweep_flags_non_mutating_script`
  literal, proving the walker reached INSIDE `transacted.steps`; without
  the arm the result is an empty vec). Command:
  `cargo test -p camel-test --test route_example_parser_sweep sweep_flags_transacted_scripts_are_collected`.
  expected — PASSES only after the arm exists (fails with empty vec
  before).
- Existing regression proof: `sweep_flags_non_mutating_script` runs
  green explicitly; the ledger is UNCHANGED across this task — after
  Task 1.1 save a copy of its captured ledger path as
  `<ledger-dir>/route_sweep_ledger_1_1.tsv`, rerun the sweep target with
  `-- --show-output`, resolve the fresh path identically, and diff the
  two copies: assert diff exits 0 (zero changed lines — the `Transacted`
  arm is corpus-neutral: the corpus `transacted` fences carry no
  scripts). Command (paths resolved from the captured stdout):
  `cargo test -p camel-test --test route_example_parser_sweep -- --show-output && diff <ledger-dir>/route_sweep_ledger_1_1.tsv <ledger-dir>/route_sweep_ledger.tsv`.
  expected — diff exit 0 (empty diff).

**Acceptance:**
- `cargo test -p camel-test --test route_example_parser_sweep` exits 0
  with 32 passed / 0 failed (31 + the new transacted-walker test); the
  Task 1.1 tests keep passing and the ledger diff is empty.
- `cargo fmt --check --all` and
  `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- No changes outside the one test file.

- [x] 1.2

### Task 1.3: Embedded-routes violations helper and corpus guard

**Files:**
- `crates/camel-test/tests/route_example_parser_sweep.rs` (modified)

**Steps:**
1. Add free fn
   `fn scenario_embedded_route_violations(rel_path: &str, raw: &str, languages: &LangMap) -> Vec<String>`
   that, for a text already classified `ScenarioDocumentExcluded`:
   a. generic-parses `raw` (`parse_generic_value(raw, DocKind::Yaml)`);
      a non-mapping result is the violation
      `"scenario document is not a mapping"`;
   b. extracts the top-level `routes` value; absence is the violation
      `"no embedded routes"` (a mapping without `routes` cannot be
      classified excluded — this names the traversal gap if the predicate
      is ever widened);
   c. re-renders the value under `routes:`:
      `serde_yml::to_string(&routes_value)` — map `Err(err)` to an
      internal-invariant panic naming the site (`to_string` of a
      `serde_json::Value` cannot fail in practice) — then
      `indent_block(&yaml, 2, "routes:")`
      (serializer exists: noyalib shim `to_string`, cf.
      `camel-dsl/src/env_interpolation.rs:395`);
   d. parses the re-rendered text EXPLICITLY as
      `parse_normalized(&envelope, DocKind::Yaml)`; `Err(err)` is the
      violation `format!("embedded routes do not parse: {err}")`
      (malformed routes that generic YAML accepts, e.g. an unknown route
      field, land here);
   e. on `Ok(routes)`: an EMPTY route list is the violation
      `"embedded routes are empty"` (`routes: []` parses successfully to
      zero routes); otherwise for each route run `collect_route_scripts`
      and for each `(language, source)` require
      `capability(languages, &language, &source) == Capability::Mutating`,
      else the violation
      `format!("script language '{language}' is {cap:?}, not Mutating")`.
      Returns all violations and never panics on classifiable input (the
      only panic is the `to_string`-Err internal invariant from step c) —
      this picks up the Task 1.2
      `Transacted` arm via `collect_route_scripts` → `script_languages`.
2. Add `#[test] fn scenario_document_exclusion_keeps_embedded_routes_parseable()`:
   setup — real corpus; action — for every `collect_sites()` site whose
   `ledger_outcome(site, languages)` is `ScenarioDocumentExcluded`, run
   the helper on its text; assert — the classified set equals exactly
   `{("docs/src/testing/camel-test.md", Fence(8))}` (one-of-each:
   not ParseError, not Parsed, not baselined — also assert
   `read_baseline()` contains no camel-test.md key) and all helper
   results are empty — the assert message MUST name the site (rel path,
   fence ordinal) and the violations on failure, per design.md's
   "the guard test panics naming the site" (a bare `assert!(violations.is_empty())`
   with no context is a silent pass shape; use
   `assert!(violations.is_empty(), "route sweep guard: {rel_path}#{fence} embedded-route violations: {violations:?}")`
   equivalent) (the real fence's embedded `failing-route` route is
   valid: id/from/steps with a `bean:` step, zero scripts).

**Tests:**
- `scenario_document_exclusion_keeps_embedded_routes_parseable` (new):
  command
  `cargo test -p camel-test --test route_example_parser_sweep scenario_document_exclusion_keeps_embedded_routes_parseable`.
  expected — PASSES at this task (real corpus has exactly the one site,
  zero violations).

**Acceptance:**
- `cargo test -p camel-test --test route_example_parser_sweep` exits 0
  with 33 passed / 0 failed (32 + the new corpus-guard test); Task 1.1/1.2
  tests unchanged in outcome.
- `cargo fmt --check --all` and
  `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- No changes outside the one test file.

- [x] 1.3

### Task 1.4: Guard-bites regression fixtures asserting the actual ledger outcome

**Files:**
- `crates/camel-test/tests/route_example_parser_sweep.rs` (modified)

**Steps:**
1. Add `#[test] fn sweep_flags_scenario_embedded_route_guard_bites()` with
   FOUR literal fixtures, each under rel path
   `docs/src/testing/fixture.md` and fence `&FenceIndex::Fence(0)`:
   - EMPTY: `inputs: []\nroutes: []\nexpectFailure: {}`
   - MALFORMED: `inputs: []\nroutes:\n  - id: broken\n    from: "direct:x"\n    bogus: 1\n    steps:\n      - to: "direct:out"\nexpectFailure: {}`
     (generic YAML accepts it; the route parser rejects the unknown
     `bogus` route field — the mechanism proven by the existing
     `sweep_flags_flow_single_route_malformed_is_not_partial`);
   - NON-MUTATING SCRIPT: `inputs: []\nroutes:\n  - id: ro\n    from: "direct:x"\n    steps:\n      - script:\n          language: simple\n          source: "${body}"\nexpectFailure: {}`;
   - TRANSACTED NON-MUTATING SCRIPT:
     `inputs: []\nroutes:\n  - id: ro\n    from: "direct:x"\n    steps:\n      - transacted:\n          datasource: pg\n          steps:\n            - script:\n                language: simple\n                source: "${body}"\nexpectFailure: {}`
     (the NON-MUTATING SCRIPT route with the script step nested one level
     deeper inside `transacted.steps`).
2. For EACH fixture assert BOTH:
   a. classification survives:
      `ledger_outcome_for_text("docs/src/testing/fixture.md", &FenceIndex::Fence(0), literal, DocKind::Yaml, languages())`
      equals `LedgerOutcome::ScenarioDocumentExcluded` (the ACTUAL ledger
      outcome, which subsumes Envelope::Ready + the predicate — not just
      predicate truth);
   b. the guard bites: calling
      `scenario_embedded_route_violations("docs/src/testing/fixture.md", literal, languages())`
      returns a non-empty Vec — EMPTY
      names `"embedded routes are empty"` (the `routes` key is PRESENT but
      its list parses to zero routes; the `"no embedded routes"` violation
      is reserved for an ABSENT key, which no classified fixture can
      have), MALFORMED names
       `"embedded routes do not parse"`, NON-MUTATING SCRIPT and
       TRANSACTED each name the capability precisely: their violation
       contains `NonMutating` (assert `contains("NonMutating")`, not
       merely `"not Mutating"` — the latter would also pass on
       `CreationError` or `Unresolved`; the message shape is
       `script language 'simple' is NonMutating, not Mutating`). A
      non-empty violation for the transacted literal is the proof the
      Task 1.2 arm makes nested scripts visible; without it the helper
      would report zero violations).
3. Assert in the same test that the REAL fence-8 text (via
   `sweep_io::read_site_text` on the real site) yields zero violations —
   the guard has no false positive on the valid embedded route.
4. Add `#[test] fn sweep_scenario_exclusion_parse_error_mechanism_pinned()`:
   setup — real fence-8 text; action — `select_envelope(text,
   DocKind::Yaml)` and `classify_text(text, DocKind::Yaml, languages())`;
   assert — the envelope matches `Envelope::Ready(_)` and the class
   matches `Classified::ParseError(message)` with
   `message.contains("unknown field: inputs")` (the sweep category, so a
   predicate regression re-enters the exact-key-set invariant and fails
   the sweep; classify_parse_error can otherwise yield BareMap/WrongType —
   this pins the actual variant).

**Tests:**
- `sweep_flags_scenario_embedded_route_guard_bites` (new): command
  `cargo test -p camel-test --test route_example_parser_sweep sweep_flags_scenario_embedded_route_guard_bites`.
  expected — PASSES at this task.
- `sweep_scenario_exclusion_parse_error_mechanism_pinned` (new): command
  `cargo test -p camel-test --test route_example_parser_sweep sweep_scenario_exclusion_parse_error_mechanism_pinned`.
  expected — PASSES at this task.

**Acceptance:**
- `cargo test -p camel-test --test route_example_parser_sweep` exits 0
  with 35 passed / 0 failed (33 + the two new Task 1.4 tests); Task
  1.1-1.3 tests unchanged in outcome.
- `cargo fmt --check --all` and
  `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- No changes outside the one test file.

- [x] 1.4

### Task 1.5: Main-sweep assertions, summary count, fixture comments, AFTER run

**Files:**
- `crates/camel-test/tests/route_example_parser_sweep.rs` (modified)
- `crates/camel-test/tests/fixtures/route_sweep_baseline.tsv` (modified, comments only)

**Steps:**
1. In `route_examples_parse_without_new_rejection`, after the existing
   ParseError==baseline equality block, add:
   a. exactly one ledger entry classifies `ScenarioDocumentExcluded`,
      keyed `("docs/src/testing/camel-test.md", "8")`, detail empty, and
      that key is NOT in the baseline set `expected` (camel-test.md#8 is
      never baselined);
   b. FIXED family key-set pins over `docs/src/testing/**` rows compared
      as `BTreeSet<(String, String)>` literals (never a complement of the
      observed ledger):
      - `ScenarioDocumentExcluded` == {("docs/src/testing/camel-test.md", "8")};
      - `Parsed` == {("docs/src/testing/scenario-redis.md", "1")};
      - `ParseError` == {} (empty within the family);
      - `PartialExcluded` == exactly these 31 keys: camel-test.md 0,1,2,3,4,5,6,7,9,10,11;
        scenario-documents.md 0-7; scenario-redis.md 0,2,3,4; scenario-sql.md
        0-3; scenario-surreal.md 0-3;
      - total family rows == 33;
      - route fences in the same doc family still parse: the
        scenario-redis.md/1 entry above is asserted `Parsed` by the set
        equality itself.
   c. extend the summary `println!` with a
      `{n} scenario-document-excluded` count in the same style as the
      existing counts.
2. In `crates/camel-test/tests/fixtures/route_sweep_baseline.tsv` add a
   comment block (entry row and all other content untouched):
   `# docs/src/testing/camel-test.md fence 8 is a unit-tier camel-test scenario` /
   `# document fragment (inputs/routes/beans/expectFailure). It is NOT a baseline` /
   `# entry: the sweep records it as ScenarioDocumentExcluded and its embedded` /
   `# routes stay guarded (bd rc-l4kxi). Never list it here.` — and keep
   the existing wording that the single remaining entry is the job-document
   mismatch.
3. AFTER verification run (the change's primary acceptance):
   `cargo test -p camel-test --test route_example_parser_sweep` must EXIT 0
   with every test passing (BEFORE at a65c13318 exits 101: 28 passed /
   1 failed; AFTER: 35 passed / 0 failed — 29 existing + 6 new tests:
   sweep_flags_scenario_document_exclusion,
   ledger_outcome_for_text_preserves_dispatch_outcomes,
   sweep_flags_transacted_scripts_are_collected,
   scenario_document_exclusion_keeps_embedded_routes_parseable,
   sweep_flags_scenario_embedded_route_guard_bites,
   sweep_scenario_exclusion_parse_error_mechanism_pinned).
   Record the exact counts in the task report.

**Tests:**
- `route_examples_parse_without_new_rejection` (existing, now green):
  command `cargo test -p camel-test --test route_example_parser_sweep`;
  expected — exit 0, all 35 tests pass (the main test is green from
  Task 1.1; this task adds the explicit pins that COMPLETE the
  exact-key-set contract: ParseError set == baseline set ==
  {(docs/src/cli/job.md, 0)} both directions, fence 8 excluded not
  baselined, family pinned).

**Acceptance:**
- `cargo test -p camel-test --test route_example_parser_sweep` exits 0;
  record passed/failed counts.
- `cargo test -p camel-test --features integration-tests --no-run` (the
  camel-test lane compile row) exits 0.
- STAGE 4 CLOSE lane requirements (recorded here, executed at close):
  ALL camel-test `local` rows from AGENTS.md ## COMPONENT LANES must be
  run and green before the merge-gate park —
  `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`,
  the integration compile row
  (`cargo test -p camel-test --features integration-tests --no-run`),
  the camel-test workspace dev-watch suites row, and
  `cargo test -p camel-test --test telemetry_emission_proof_test`;
  camel-test `docker` rows stay opt-in (GATES_LANES=all, repository
  policy — a machine without Docker passes the registry sweep). The
  task-local compile row above does NOT replace these close lanes.
- `cargo fmt --check --all` and
  `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- Baseline fixture entry rows byte-identical to dispatch (only comment
  lines added; `git diff` shows no changed non-comment line).
- No changes outside the two files listed above.

- [x] 1.5
