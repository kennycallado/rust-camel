# Design: route-sweep-job-doc-lens

## Approach

Close the job-document lens gap in the route-example parser sweep with an
**explicit, shape-scoped exclusion** (option (b) per bd rc-fvkum) plus the
extracted-inline-route guard demanded by the e_gpt round-3 directive from the
rejected 822 gate (preserved in bd rc-82oh2). This is the job-document half
of the 822 mission; the scenario half landed as `ScenarioDocumentExcluded`
(bd rc-l4kxi, archive `2026-12-23-route-sweep-scenario-doc-exclusion`) and is
frozen here.

### Probe record (verified against worktree at `8d48b958c`)

1. **Prerequisite landed.** The job.md fence 0 inline route was repaired on
   main (`7e9fc3f03`, rc-82oh2): the embedded `routes` block now spells
   `id: "report-route"`, `from: "direct:report"`, `steps: [- to: "log:report"]`
   — `RouteDslRoute` requirements (id + string `from`,
   `crates/camel-dsl/src/route_ast.rs`, `deny_unknown_fields`) are met. The
   fence is therefore a truthful job document whose *envelope* alone
   (`description`/`args`/`execute`) is foreign to the route-DSL lens. Do NOT
   edit `docs/**`.
2. **A real job-grammar lens is not clean.** The job grammar lives in
   `camel_cli::commands::job::document`, but `camel-cli` declares ~91
   workspace dependency entries; `camel-test` is the publish-order leaf sink
   (ADR-0055; `cargo xtask lint-publish-cycles`). Adding `camel-cli` as a
   dependency of `camel-test` inverts the layering. A duplicated grammar is
   explicitly not acceptable. → shape-scoped exclusion.
3. **Affected fences, precisely enumerated.** `docs/src/cli/**` contributes
   exactly three swept fences: `job.md` fence 0 (yaml) and
   `openapi-plugin.md` fences 0 (yaml) and 1 (json). A `grep -rn "^execute:"`
   over `docs/src` hits only `job.md:55`. The dispatch ledger (BEFORE run,
   recorded below) pins: `openapi-plugin.md` 0 = `Parsed`, 1 =
   `PartialExcluded`, `job.md` 0 = `ParseError("unknown field: description")`.
   Nothing else under `docs/src/cli/**` is swept.
4. **Envelope path of the affected fence.** `select_envelope_yaml`
   (`route_example_parser_sweep.rs:101-152`): `parse_yaml_to_declarative`
   fails (`unknown field: description`, not a value-source mapping error) →
   not a root sequence → block-key scan finds top-level `routes` →
   `Envelope::Ready` at :145-147. `parse_normalized` then fails → today a
   `ParseError` ledger row, kept alive by the baseline entry.
5. **Discriminator safety.** The DSL envelope (`RouteDslRoutesMapping`,
   `deny_unknown_fields`) admits only `$schema`, `routes`, `templates`,
   `templated_routes`, `rest`, `mcp`. `execute` is foreign to it, so a
   legitimate route fence can never match the job predicate. The predicate
   also requires **exactly one** top-level route-source key
   (`routes`/`routeFiles`/`routeFilesFromRoot`), mirroring the job grammar's
   "exactly one route source" rule (`crates/camel-cli/src/commands/job/
   document.rs:430-445` rejects source conflicts), and runs only on `Ready`
   envelopes — non-route-producing fragments stay `PartialExcluded`. A
   mixed-source job fence (`routes` + `routeFiles`) is therefore NOT
   excluded: it falls through to `parse_normalized` and classifies
   `ParseError` (pinned by a unit fixture). An execute-only job fragment
   (no route source) never becomes `Ready` and stays `PartialExcluded` —
   it never reaches the predicate or the guard. A whole-file
   (`FenceIndex::File`) job document never matches (fence-only predicate,
   like the scenario precedent).
6. **DSL parse alone does not prove a loadable endpoint.** The DSL accepts
   an arbitrary `from` string (`crates/camel-dsl/src/yaml.rs:1026-1062`:
   `from: "not-an-endpoint"` deserializes; the URI is only merged/validated
   later at route load). The guard therefore runs
   `camel_endpoint::parse_uri` (`crates/camel-endpoint/src/uri.rs:106`) on
   each parsed route's `from`. Reachable without a manifest change:
   `camel-endpoint` is already a direct dependency of `camel-test`
   (`crates/camel-test/Cargo.toml` `[dependencies]`).
7. **Canon check.** The sweep canon
   (`openspec/specs/language-value-boundary/spec.md:1553`) requires the sweep
   to report zero change-caused failures and that "incomplete-fragment
   exclusions and unrelated failures SHALL be recorded". A recorded
   `JobDocumentExcluded` ledger row satisfies the exclusion wording; no
   requirement text changes → `skip_specs: true` (reason in
   `.openspec.yaml`, mirroring the landed scenario half).

### Implementation shape (all inside `crates/camel-test/tests/route_example_parser_sweep.rs` + fixture)

- `LedgerOutcome` gains `JobDocumentExcluded` (category
  `"JobDocumentExcluded"`, empty detail, like the other exclusions).
- `is_job_document_excluded(rel_path, fence, raw)` beside
  `is_scenario_document_excluded`, commented with the grammar it mirrors and
  bd rc-fvkum:
  - `fence` is a Markdown fence (never `FenceIndex::File`);
  - `rel_path` starts with `docs/src/cli/`;
  - `raw` generic-parses (`parse_generic_value`, YAML) into a mapping;
  - the mapping carries top-level `execute` (the job-document discriminator,
    never a route-DSL key) AND **exactly one** route-source key — the count
    of `{routes, routeFiles, routeFilesFromRoot}` keys present must be 1
    (the job grammar rejects source conflicts,
    `crates/camel-cli/src/commands/job/document.rs:430-445`).
  Membership is decided on the parsed mapping, never the line scanner.
  Classification inputs are pinned: only Markdown-fence sites match, the
  repository-root prefix is stripped before matching (callers pass the
  repo-relative path), and the shape check is generic-YAML — never the route
  parser, never a duplicated grammar. A fence that does not generic-parse
  into a mapping (marker-only fragment, bare sequence) is never excluded.
- `ledger_outcome_for_text`: in the `Envelope::Ready` arm, after the
  scenario check, `if is_job_document_excluded(rel_path, fence_index, raw)`
  return `LedgerOutcome::JobDocumentExcluded` — before `parse_normalized`.
  Fences that never become `Ready` keep `PartialExcluded`.
- **Extracted-inline-route guard** (the e_gpt round-3 directive):
  `job_document_embedded_route_violations(rel_path, raw, languages) ->
  Vec<String>`, mirroring `scenario_embedded_route_violations`
  (`:1346-1388`): generic-parse the raw text (violation "job document is not
  a mapping" if it fails); take the inline `routes` value (violation
  "no embedded routes" if absent — LOAD-BEARING, not merely defensive: the
  `Ready` gate is also triggered by top-level `rest`/`mcp`
  (`select_envelope_yaml:145-147`), so an `execute` + `routeFiles` fence
  that also carries a `rest`/`mcp` block becomes `Ready`, passes the
  exactly-one-source predicate, and is excluded without inline routes —
  the guard refuses to exclude an envelope whose embedded route content it
  cannot verify); re-render with `serde_yml::to_string` (panic only
  on the internal invariant), wrap under `routes:` via
  `indent_block(&yaml, 2, "routes:")`, and `parse_normalized` it:
  parse failure → violation "embedded routes do not parse: {err}", empty
  list → "embedded routes are empty", else for every parsed route:
  (a) `camel_endpoint::parse_uri(route.from)` must succeed — violation
  "embedded route has invalid from URI syntax" WITHOUT the raw URI (a
  URI error can carry credentials in query parameters; echoing `{from}`
  would undo the redaction `parse_uri` applies, and the sweep's own
  baseline rule — "never a raw variable value" — forbids it), and (b) every
  embedded script must resolve to
  `Capability::Mutating` (same corpus-wide script rule the scenario guard
  enforces). "Valid route sources" therefore means: DSL-accepted `id` +
  string `from` (`deny_unknown_fields` rejects unknown keys) AND a
  `parse_uri`-loadable endpoint. The job grammar's consumer scheme
  allowlist is deliberately NOT duplicated: `parse_uri` is the honesty
  boundary, and duplicating grammar constants invites drift.
  A new guard test runs this checker over every `JobDocumentExcluded` site
  in the corpus (the real `job.md` fence 0 must yield ≥1 route and zero
  violations), and negative fixtures prove it bites: a job-document-shaped
  fixture with `routes: []` trips "embedded routes are empty", one with a
  route missing its `id` trips "embedded routes do not parse", one with a
  DSL-parseable but unloadable
  `from: "not-an-endpoint?password=route-sweep-needle"` trips the URI-syntax
  violation, and the assertions check both that the violation text appears
  and that the sentinel `route-sweep-needle` appears NOWHERE in it
  (redaction proof), and one with a non-mutating `script:` step trips the
  Mutating check — each fixture still classifies `JobDocumentExcluded` (the
  guard never changes classification).
- Main sweep test `route_examples_parse_without_new_rejection`:
  - assert exactly one `JobDocumentExcluded` keyed to
    `docs/src/cli/job.md`/`0`, detail empty, never a baseline entry;
  - the ParseError key set == baseline key set assertion already covers the
    now-empty baseline (both sides empty; any new ParseError still fails);
  - family key-set pins over `docs/src/cli/**` rows (fixed sets, never a
    complement of the observed ledger): exactly 3 rows; `Parsed` set ==
    {`openapi-plugin.md` 0}; `PartialExcluded` set == {`openapi-plugin.md`
    1}; `JobDocumentExcluded` set == {`job.md` 0}; `ParseError` set empty —
    so an over-matching predicate cannot silently shrink route coverage and
    the family's route yaml fence (`openapi-plugin.md` 0) demonstrably still
    parses;
  - prior scenario pins (`camel-test.md` 8, 33 testing rows) untouched;
  - extend the summary print with the job-document-excluded count.
- Baseline fixture `route_sweep_baseline.tsv`: drop the entry row, the
  job-doc grammar-mismatch comment block, and the key-only comment block;
  keep the format contract and state that a zero-entry baseline is the
  steady state (entries are transient: add for a genuinely unrelated parse
  failure, remove when fixed). `read_baseline()` then returns an empty vec.
- Remove `key_only_baseline_keys()` and the test
  `sweep_flags_key_only_baseline_is_job_doc_only`. Simplify
  `baseline_entries_do_not_mask_change_owned_steps`: drop the
  `!baseline.is_empty()` assertion (a zero-entry baseline is legitimate),
  drop the key-only parameter/branch, and remove the terminal
  `isolated_total` assertion and its counter — the per-entry checks are the
  whole guard and stay intact for any future baseline entry.
- New tests, mirroring the landed scenario block:
  - `sweep_flags_job_document_exclusion`: real `job.md` fence-0 text
    excluded; the same shape outside `docs/src/cli` not excluded; a
    whole-`FenceIndex::File` site never excluded; a route-shaped fence in
    the family not excluded; `execute` without a route-source key not
    excluded via the predicate (and pinned `PartialExcluded` through
    `ledger_outcome_for_text` — the `Ready` gate keeps it out); a file-backed
    job fence (`execute` + `routeFiles`, no DSL shaping keys) pinned
    `PartialExcluded` through `ledger_outcome_for_text` (never `Ready`,
    never reaches the guard); a mixed-source job fence (`routes` +
    `routeFiles` + `execute`) not excluded and pinned `ParseError` through
    `ledger_outcome_for_text`;
    `description`+`args` without `execute` not excluded; a non-mapping
    fence body never excluded; a one-line flow mapping with the envelope
    shape excluded.
  - `job_document_exclusion_keeps_embedded_routes_parseable`: corpus
    `JobDocumentExcluded` set == {`job.md` 0}; zero guard violations for it;
    `job.md` never baselined.
  - `sweep_flags_job_embedded_route_guard_bites`: the five negative
    fixtures above (empty routes, missing id, unloadable
    `from: "not-an-endpoint?password=route-sweep-needle"` with a
    sentinel-omission redaction assertion, non-mutating script, and a
    `rest`-carrying `execute`+`routeFiles` fence tripping "no embedded
    routes"), each still `JobDocumentExcluded`, each tripping the named
    violation; real fence-0 text yields zero violations.
  - `sweep_job_exclusion_parse_error_mechanism_pinned`: real fence-0 text
    selects `Envelope::Ready` and `classify_text` yields
    `ParseError` containing `unknown field: description` — pinning the
    mechanism the exclusion exists for.
  - `ledger_outcome_for_text_preserves_dispatch_outcomes`,
    `sweep_flags_scenario_document_exclusion`,
    `scenario_document_exclusion_keeps_embedded_routes_parseable`,
    `sweep_flags_scenario_embedded_route_guard_bites`,
    `sweep_scenario_exclusion_parse_error_mechanism_pinned` are untouched
    (prior behavior frozen; the wrapper-equals-text-keyed invariant
    continues to hold for the new outcome).

### BEFORE/AFTER evidence plan

BEFORE (dispatch `8d48b958c`): `cargo test -p camel-test
--test route_example_parser_sweep` — expected 35 passed / 0 failed; the
ledger written to `CARGO_TARGET_TMPDIR/route_sweep_ledger.tsv` pins the
`docs/src/cli/**` rows above. AFTER: same command green with a zero-entry
baseline, plus `cargo test -p camel-test --features integration-tests
--no-run` (lane), `cargo build --workspace`,
`cargo test --workspace --lib`, the hexagonal boundary suite, clippy
`-p camel-test --features integration-tests --all-targets -D warnings`,
`cargo fmt --check --all`, and `bash scripts/gates-local.sh`.

## Affected crates

- `camel-test`: the sweep test target + baseline fixture only. No crate
  manifest change.

## Architecture boundaries

Test-harness only. No Runtime/DSL/Components/Services/Languages/Functions
code paths change; the route-DSL parser, job grammar and scenario grammar
are consumers, not targets. The exclusion mirrors grammar ownership and the
CONTEXT-MAP.md reserved-suffix contracts (`.job.yaml` "names a `camel job`
document, not a route"): the sweep keeps one lens per grammar instead of
forcing one parser onto every document, while the extracted-route guard
keeps checking the route content embedded inside the foreign envelope.

## Alternatives considered

- **Real job-grammar lens** (parse job documents with
  `camel_cli::commands::job::document`): rejected — dependency inversion of
  the publish-order leaf sink, ~91-entry dependency drag, and a duplicated
  grammar would be worse (822 probe record, unchanged).
- **Blanket `docs/src/cli/**` exclusion**: rejected (mission order forbids
  it) — it would exempt future route fences in the family from the sweep.
  The envelope-shape predicate + fixed family key-set pins keep coverage
  exact.
- **Fence-side doc fix**: impossible — no fence-side edit can make a job
  document parse as a route-DSL document (bd rc-fvkum); the truthful
  document already exists after rc-82oh2.
