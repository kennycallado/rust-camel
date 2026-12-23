# Proposal: route-sweep-scenario-doc-exclusion

## Why

`cargo test -p camel-test --test route_example_parser_sweep` is red on local
`main` at the dispatch commit `a65c13318` (CI run `51177522576`, step
`Test (full workspace)`): `route_examples_parse_without_new_rejection` fails
its ParseError-set == baseline-set invariant because
`docs/src/testing/camel-test.md` fence 8 reports `ParseError("unknown field:
inputs")` and has no baseline entry. Fence 8 was added by `4d15c9f32`
(2026-12-18, `camel test` `expectFailure` documentation) and is a camel-test
**scenario document fragment** — top-level `inputs`/`routes`/`beans`/
`expectFailure` — not a route document. The sweep validates every route-producing
yaml fence with the route-DSL lens; fence 8's `routes:` key makes envelope
selection return `Ready`, and the route parser then rejects the
scenario-only keys. The local camel-test lane is compile-only (`--no-run`),
but CI's `Test (full workspace)` step runs `cargo test --workspace
--no-fail-fast`, which executes the sweep — that is how run `51177522576`
went red. bd: **rc-l4kxi** (context:
rc-s2kuk; the sibling job-document fence `docs/src/cli/job.md`#0 is
explicitly OUT of scope — it stays baselined, and no job-document grammar
lens is added here).

## What Changes

- The sweep gains a parallel exclusion outcome
  `ScenarioDocumentExcluded` for `docs/src/testing/**` scenario-document
  fragments that embed inline `routes:` route sources: a Markdown-fence site
  (never a whole file) whose raw text generic-parses into a YAML mapping
  that carries BOTH a top-level `routes` key AND a scenario-only
  discriminator key (`inputs`, `expectFailure`, `intercepts` — all foreign
  to the route-DSL envelope). The discriminator conjunction is a heuristic
  for the unit-tier test fragments `docs/src/testing/camel-test.md`
  documents, not a general scenario-document classifier. NOT a blanket
  `docs/src/testing/**` exclusion: route fences in the family
  (`docs/src/testing/scenario-redis.md` fence 1) keep parsing, and
  non-mapping or fragment fences keep their existing classification.
- Excluded fences keep their route content checked: the embedded `routes:`
  value must still parse with the route lens AND yield at least one route
  (an empty `routes:` list parses successfully to zero — still a guard
  failure). A guard test runs this over every classified site; empty or
  malformed embedded routes fail the guard while the classification stays
  excluded.
- Baseline ledger unchanged: `docs/src/cli/job.md`#0 stays the single
  ParseError entry; `camel-test.md`#8 is NEVER baselined. Fixture comments
  updated to name the exclusion and bd rc-l4kxi.
- Explicitly excluded: no `docs/**` edits, no grammar changes, no new crate
  dependencies, no job-document lens (rejected option (a) of mission 822:
  `camel-cli` is unreachable from the publish-order leaf sink `camel-test`,
  ADR-0055).

## Acceptance criteria

- The sweep test passes with ParseError keys == `{("docs/src/cli/job.md",
  "0")}` exactly (the baseline set), both directions.
- Exactly one `ScenarioDocumentExcluded` site, keyed
  `docs/src/testing/camel-test.md` fence `8`; it is not Parsed, not
  ParseError, not baselined.
- `docs/src/testing/scenario-redis.md` fence 1 stays `Parsed`; every other
  `docs/src/testing/**` fence keeps its dispatch classification, pinned by
  FIXED family-scoped key sets (33 fences total: Parsed = {`scenario-redis.md`
  /1}, ScenarioDocumentExcluded = {`camel-test.md`/8}, ParseError = {}, and
  exactly 31 enumerated `PartialExcluded` keys — compared as fixed literals,
  never as a complement of the observed ledger).
- The embedded `routes:` of the excluded fence still parses via the route
  lens and yields ≥ 1 route, and every embedded `script:` capability is
  `Mutating` (reusing the sweep's capability check); empty embedded route
  lists, malformed embedded routes, and non-mutating embedded scripts in
  scenario-shaped fixtures are guard violations without changing the
  fences' classification.
- A reintroduced ParseError (predicate regression) fails the exact-key-set
  invariant: a flags test proves `classify_text` on the real fence yields
  `Classified::ParseError` containing `unknown field: inputs` when the
  predicate does not fire.
- Before/after recorded: BEFORE 28 passed / 1 failed (pristine run at
  `a65c13318`); AFTER the whole sweep target passes.

## Risk budget

In-bounds: the camel-test sweep test target + baseline fixture comments only
(test-harness classification, ledger outcome variants, summary counts).
Out of bounds: `docs/**` edits, crate manifests, grammars, the baseline
compare contract, any non-test crate. bd: rc-l4kxi.
