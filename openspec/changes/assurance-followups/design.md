# Design: assurance-followups

## Context

Mission 679 (`f86779137`) shipped the mutants harness gating and left exactly
three findings from its `route_ast.rs` evidence run (cargo-mutants 27.1.0,
12 cores, 80/80 mutants, run COMPLETED): one genuine survivor (`:357`), two
equivalent mutants (`:111`/`:118`), one `Timeout` outcome (`:2875`) that made
cargo-mutants exit 3 which the wrapper classifies as operational failure, and
the descoped job-level retry. This change lands all three follow-ups
(rc-wnw98, rc-r83ne, rc-udgmb).

**Probe status (obligation met).** The behavioral probe for the only runtime
semantics this design depends on — "exit 3 with a complete outcomes.json is a
completed run" — was performed by mission 679's evidence run and recorded in
bd rc-r83ne: 81 outcomes in `mutants.out/outcomes.json` (Counter: Caught 62,
Unviable 14, Missed 3, Success 1, Timeout 1) with child exit 3. No design
decision below rests on unprobed tool behavior. The evidence log under
`/home/shared/tmp` is purged; bd is the record.

**Blessed limitation:** the `:357` kill is verified structurally (the test
asserts the exact node the mutant removes), not by re-running cargo-mutants
(~2 h on the shared machine, outside this change's budget and disk cap). The
kill argument is recorded in the task and the design.

## Goals / Non-Goals

- Goals: kill `:357`; classify exit 3 honestly; report timed-out mutants by
  name; job-level retry firing on failures GitHub reports as job `failure`
  (including the cited runner teardown, which concluded `failure`); rotating
  job gets the same evidence record as baseline legs; contract paragraph.
- Non-Goals: no change to the mutant set, the profile, or baseline matrix
  semantics from mission 679; no blanket survivor ignores; no
  `--min-test-timeout` workaround (the table change is the fix per
  rc-r83ne); no retry for the rotating job; no reusable-job refactor
  (D5-rejected); no report-script consumption of the rotating exit record
  (presence-only, as recorded in the shape-test header).

## Decisions

### D1 — Classifier truth table (`classify_exit`)

Completion is EVIDENCE, not an exit code. Pinned cargo-mutants 27.1.0 writes
`outcomes.json` with a non-null root `end_time` in `finish()`; a killed run
can flush parseable-but-partial outcomes with `end_time: null` (recorded in
mission 679's evidence). Conversely 27.1.0 legitimately exits 0 with NO
`outcomes.json` when it examined zero mutants (the plain-mode no-op run) —
today's json-mode read would error on that; the new wiring preserves the
no-op in both modes.

Signature: `classify_exit(code: Option<i32>, evidence: Option<OutcomesEvidence>)
-> Result<ExitClass, String>` with

```rust
enum ExitClass { AllCaught, Survivors, CompletedWithTimeouts }
struct OutcomesEvidence { finalized: bool, timed_out: usize }
```

`evidence` is `None` only when reading `outcomes.json` fails with
`io::ErrorKind::NotFound` — that and only that is the no-op shape. ANY other
read failure (permission, I/O) is an operational error, never silently
mapped to the no-op. The caller derives `evidence` for codes `{0,2,3}` in
BOTH modes; a PRESENT file that fails to parse is a schema-drift operational
error before classification (unchanged discipline); `finalized` = root
`end_time` present and non-null; `timed_out` = count of
`.summary == "Timeout"` entries carrying `scenario.Mutant`. A present,
parseable, non-finalized file is "partial evidence". Truth table:

| exit code | evidence                                   | result                                          |
|-----------|--------------------------------------------|-------------------------------------------------|
| `Some(0)` | `None`                                     | `Ok(AllCaught)` — zero-mutant no-op, preserved  |
| `Some(0)` | finalized                                  | `Ok(AllCaught)`                                 |
| `Some(0)` | present, NOT finalized                     | `Err` did-not-complete (partial evidence)       |
| `Some(2)` | `None`                                     | `Err` did-not-complete (survivors, no evidence) |
| `Some(2)` | finalized                                  | `Ok(Survivors)`                                 |
| `Some(2)` | partial                                    | `Err` did-not-complete                          |
| `Some(3)` | finalized, `timed_out >= 1`                | `Ok(CompletedWithTimeouts)` (partial success)   |
| `Some(3)` | finalized, `timed_out == 0`                | `Err` contradictory evidence (exit says timeout, outcomes disagree — fail loudly) |
| `Some(3)` | `None` or partial                          | `Err` did-not-complete (hard failure kept — the teardown case) |
| `Some(1/4/5/6/70)` | not read (evidence ignored)       | `Err` operational failure (unchanged)           |
| `None`    | not read                                   | `Err` signal (unchanged)                        |
| other     | not read                                   | `Err` unknown code (unchanged)                  |

A did-not-complete / contradictory error is a hard failure (wrapper exit 1).
The pinned-table doc comment and the `PINNED_VERSION` one-commit rule (pin +
parser + tests) are updated in the same commit. Table-driven tests enumerate
the matrix above: exit codes × evidence `None`/partial/finalized ×
`timed_out` 0/≥1, plus malformed-JSON handling upstream of classification.

### D2 — Timeout extraction and the summary line

`timeout_lines(outcomes_json)` mirrors `survivor_lines`: entries with
`.summary == "Timeout"` and a `.scenario.Mutant` object render
`{file, function, mutation, status:"Timeout"}` JSON lines; a Timeout entry
without a Mutant scenario is schema drift and fails loudly (same discipline
as `survivor_lines`). The wrapper's summary line goes to **stderr in both
modes** (stdout ownership in `--json` mode is survivor JSONL only — the
baseline step tees stdout to `run.json`, stderr to `stderr.log`):

```
mutants: run completed with N timed-out mutant(s): <file> <function> <name>[; <file> <function> <name>...]
```

On `CompletedWithTimeouts` the wrapper: exits 0, prints survivor JSONL in
json mode (a run may carry both Missed and Timeout outcomes — the evidence
run had 3 missed + 1 timeout), and always prints the naming line. On
`AllCaught`/`Survivors` behavior is unchanged (no new stdout contract).
Fixtures cover mixed `MissedMutant` + `Timeout` outcomes and the partial /
contradictory evidence shapes from D1.

### D3 — Equivalent-mutant allowlist (data + argument, not `--exclude`)

New tracked file `.cargo/mutants-equivalents.toml`: `[[equivalent]]` entries
with `file`, `line`, `function`, `mutation`, `argument`. `:111`/`:118`
(`visit_unit`/`visit_none` returning `BTreeMap::new()`, mutated to
`Default::default()`) carry the argument: for
`StringParametersVisitor::Value = BTreeMap<String, String>`,
`BTreeMap::new()` and `BTreeMap::default()` construct the identical empty map
(`new` is std's `Default` impl), so no input distinguishes them — no test can
kill them; they are equivalent, not uncovered. The file is a TRIAGE RECORD,
not an exclusion list: cargo-mutants never reads it, no `--exclude` is added,
the mutants keep running in every run (the assurance-tooling informational
survivor contract is untouched), and an entry without an `argument` is a
review-rejection (mission order). A parser or lint over a documentation
file is ceremony; the file is asserted by review and referenced from
AGENTS.md (D8).

### D4 — The `:357` kill test

Placement: `crates/camel-dsl/src/route_ast.rs` test module, next to its
sibling `schema_set_body_data_restricts_literal_branch`, gated
`#[cfg(feature = "schema")]` (the mutant only exists under the feature; the
rotating harness runs with `--features schema`). The test generates
`schemars::schema_for!(RouteDslPermissionValueSource)` and asserts the
transform's output: `/oneOf` is an array of exactly 3 branches; branch i
`required` is exactly `{literal|header|property}` and the other two sibling
properties are typed `null`. Kill argument: pinned cargo-mutants reports the
`:357:5` mutant as `replace permission_value_source_oneof with ()` — the
transform function's body is emptied, so the `oneOf` insertion never happens
and the `/oneOf` node vanishes from the generated schema; the presence
assertion fails. (Not a string-literal mutation — corrected from the first
draft.) Crate source is touched for
the test module only — that is where the mutant's observable behavior lives,
and it mirrors how 679 killed `:829`/`:837`.

### D5 — Job-level retry (second matrix job, steps duplicated)

New job `mutants-baseline-retry` in `assurance-monthly.yml`:

- `needs: [mutants-baseline-matrix, mutants-baseline]`,
  `if: always() && needs.mutants-baseline.result == 'failure'` — fires on
  wrapper operational failure AND on runner teardown (a killed runner marks
  the job failed; `if: always()` on the JOB escapes the skipped-followers
  trap that killed the in-step idea). Scope limit: the gate covers failures
  GitHub reports as the job result `failure` (teardown job 145619241787
  concluded `failure` — the cited incident); a `cancelled` result does not
  fire the retry, and the retry does not erase the original job's failed
  conclusion — raw results stay visible in the report table (D6).
- Matrix: `file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}`
  — the leg list stays in the ONE emitter job (`.cargo/mutants.toml` →
  output). No hand copy.
- `fail-fast: false`, `timeout-minutes: 330`, same toolchain/cache/install
  steps as `mutants-baseline` (leg machinery duplicated; GitHub Actions has
  no reusable steps, and a `workflow_call` reusable-job refactor moves
  ~120 lines into a new file and rewrites the shape test for no behavioral
  gain — rejected; the mission's hard rule is only "no copy of the matrix").
- Retry leg summary heading carries `(RETRY)` so the summary names the
  retried leg; artifacts upload as `art-mutants-baseline-retry-${slug}`
  (upload-artifact names are per-run unique — the base name would collide
  with the failed attempt's upload).

`report` job `needs` gains `mutants-baseline-retry` (with the existing
`if: always()`), and passes `RETRY_RESULT` to the body script.

### D6 — Report-script retry-awareness (evidence preference, raw results)

`assurance-report-body.sh` currently globs `art-mutants-baseline-*/`, which
would double-count a retried leg (failed base + healthy retry = duplicate
outcomes; the base `exit=1` record would flag PARTIAL forever). Change: per
expected glob, resolve the leg dir by RANKED evidence, not by recency:
rank 2 = complete (`outcomes.json` present AND `exit-code` record
`exit=0`), rank 1 = partial outcomes (`outcomes.json` present, record
missing or non-zero), rank 0 = no outcomes. Pick the highest rank; retry
wins ties WITHIN a rank. Ranking (not completeness alone) keeps the
base-partial vs retry-stderr-only case honest: the retry must not turn a
PARTIAL leg into MISSING by discarding the only outcomes file. Effects:
complementary successes keep the healthy base evidence, a genuinely
unrecovered leg stays PARTIAL, and the merge (BASE_DOC) uses resolved dirs
only — no duplicate outcomes.

Job results stay RAW and visible: the table gains a
`mutants-baseline-retry` row showing the retry job's own GitHub result, and
the `mutants-baseline` row keeps showing the base job's result — evidence
recovery never rewrites the workflow conclusion. `INFRA_MISSING` stays
evidence-based only (resolved legs complete → no INFRA_MISSING → the issue
publishes even though the base job failed; anti-obstruction: the month is
saved), and a failed retry keeps the PARTIAL/MISSING → infra red path.
The wrapper exit-0 semantics from D1 flow through unchanged (an
`exit=0` record on completed-with-timeouts ends the PARTIAL
misclassification). report-body-test scenarios pin: base-partial +
retry-stderr-only (rank keeps PARTIAL, never MISSING), complementary
successes (no PARTIAL, no INFRA_MISSING), an unrecovered leg (PARTIAL +
INFRA_MISSING), and no retry dirs (baseline evidence and survivor markers
byte-identical to today; the table gains the retry row). New `RETRY_RESULT` env (default `unknown`) is passed by
the report job; `report` `needs:` gains `mutants-baseline-retry` under the
existing `if: always()`.

### D7 — Rotating parity (record, no retry)

`mutants-rotating` gains: stderr capture
(`2> >(tee target-mutants/stderr.log >&2)`), the pipeline exit capture with
the `exit-code` record (mirroring the baseline run step, replacing its bare
`| tee`), and an `if: always()` leg summary (memory, dmesg, stderr tail,
exit record) headed `## mutants-rotating leg: <file>`. Its upload list gains
`exit-code` and `stderr.log`. No retry: the mechanism is matrix-shaped
(second matrix job over emitted legs); a rotating retry would need its own
gating pair for a single job — recorded as a limit (extends 679's D7 note;
the ticket scopes retry to the baseline matrix).

### D8 — Contract paragraph (AGENTS.md)

New AGENTS.md section `## MUTANTS HARNESS (INFORMATIONAL)`: the four
classification classes and their wrapper exits; timeout mutants are named on
stderr; `.cargo/mutants-equivalents.toml` entries require an equivalence
argument (review rejects an argument-less entry; `--exclude` is never used
for survivors); the job-level retry shape (gating, same emitted matrix,
retry-marked summary/artifacts, no in-step loop); rotating records evidence
without retry. This paragraph is the durable contract per the mission order
(skip_specs).

## Risks / Trade-offs

- [D1] Exit 0 + `NotFound` becomes the zero-mutant no-op in BOTH modes
  (today json mode errors on it — that is a bug fix, not a behavior loss);
  non-NotFound read failures stay operational errors (loud, unchanged from
  today's json mode).
- [D5] The retry re-runs ALL legs, including legs that succeeded in the base
  matrix (per-leg result pinning would need per-leg outputs and a dynamic
  retry matrix — rejected as fragile; legs are monthly and independent, and
  retry evidence supersedes base evidence in D6). Cost accepted by the
  mission order.
- [D5] `if: always() && result == 'failure'` fires the retry on any base
  failure including legitimate wrapper refusals (config drift) — the retry
  fails the same way and the report stays red. Accepted: simplicity over a
  failure-class taxonomy in YAML.
- [D2] cargo-mutants 27.1.0 may in principle exit 3 for other timeout
  classes (test-binary timeout vs global). We classify only "run completed
  with Timeout outcomes"; a future pin bump re-derives the table (existing
  one-commit rule).
- [D6] The retry-artifact glob shadowing relies on the `-retry-` suffix
  convention; the shape test pins both the artifact name and the resolver
  behavior (report-body-test scenario).

## Migration Plan

Not a data change. The monthly workflow changes shape on merge; the next
scheduled run uses the retry. No backfill.

## Open Questions

None — the mission order fixed the design shape (D5's mechanism, the
classifier classes, the allowlist-with-argument rule).
