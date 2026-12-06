# Proposal: assurance-followups

## Why

Mission 679's evidence run on `crates/camel-dsl/src/route_ast.rs` (cargo-mutants
27.1.0, 12 cores, 80/80 mutants) completed cleanly and left exactly three
scoped findings, one per ticket:

1. **rc-wnw98** — `route_ast.rs:357` (`permission_value_source_oneof`) is the
   only genuine survivor: nothing asserts the generated JSON Schema `oneOf`
   node the transform inserts. `:111`/`:118` are equivalent mutants
   (`BTreeMap::new()` and `BTreeMap::default()` are the same empty map), so no
   test can kill them — they must be recorded with that argument, not ignored
   silently.
2. **rc-r83ne** — the run completed (81 outcomes, one `Timeout` outcome at
   `route_ast.rs:2875 default_cache_size`) yet cargo-mutants exited **3** and
   `scripts/xtask/src/mutants.rs::classify_exit` maps 3 to operational
   failure. A completed run with timeouts is a partial success, not an infra
   error; today the monthly jobs fail with an infra-looking error whenever any
   mutant times out.
3. **rc-udgmb** — the descoped in-step retry cannot fire on a runner teardown
   (`if: always()` followers are skipped before any loop can run, and a
   wrapper-level kill surfaces as exit 1, not 143). Retry needs a job-level
   mechanism. The rotating job also lacks the exit-code record and leg summary
   the baseline legs have (presence-only today).

## What Changes

- **Kill the `:357` survivor**: a `#[cfg(feature = "schema")]` test in the
  `route_ast.rs` test module asserting the generated schema's `oneOf` node
  (exactly three branches, one `required` key each, sibling properties typed
  `null`) — placed where the mutant's behavior is observable, mirroring the
  sibling `schema_set_body_data_restricts_literal_branch` test.
- **Equivalent-mutant allowlist**: `.cargo/mutants-equivalents.toml` records
  `:111` and `:118` with file/line/function and the equivalence argument.
  Every entry carries its argument; entries without one are a
  review-rejection. It is documentation of triage, never a cargo-mutants
  `--exclude` (no blanket ignore; the mutants still run).
- **Classifier truth table** in `classify_exit`: exit code x evidence
  distinguishes all-caught (0, including the zero-mutant no-op with no
  outcomes file), survivors (2), completed-with-timeouts (3 + FINALIZED
  outcomes carrying at least one named Timeout mutant), and
  did-not-complete (3 without finalized outcomes, partial evidence on 0/2,
  plus the existing operational codes and signal). A completed-with-timeouts
  run is informational: the wrapper exits 0, still prints survivor JSONL,
  and prints a stderr summary line naming every timed-out mutant
  (file + function + mutation).
- **Job-level retry** in `.github/workflows/assurance-monthly.yml`: a second
  matrix job `mutants-baseline-retry` gated on the first matrix job's result
  (`needs: [mutants-baseline-matrix, mutants-baseline]`,
  `if: always() && needs.mutants-baseline.result == 'failure'`), reading the
  SAME emitted matrix (the leg list stays in one place — no hand copy), with
  `fail-fast: false`, retry-suffixed artifact names, and a `RETRY` marker so
  the leg summary names the retried leg. The report script becomes
  retry-aware: per leg, the COMPLETE evidence (outcomes + `exit=0`) wins
  with retry preference on ties, and both jobs keep their raw result rows —
  a retry recovers evidence, it never rewrites the failed job's conclusion.
- **Rotating job parity**: `mutants-rotating` gains the exit-code record,
  stderr capture, and leg summary the baseline legs have (no retry — the
  mechanism is matrix-shaped; recorded as a limit).
- **Contract paragraph**: AGENTS.md gains a `MUTANTS HARNESS (INFORMATIONAL)`
  section pinning the classification classes, the equivalence-argument
  allowlist policy, and the job-level retry shape.

## Spec impact

**skip_specs: true.** Tooling-only change; no crate production behavior moves
(the only crate-file edit is a test inside `route_ast.rs`'s existing test
module). The `assurance-tooling` spec's normative statements keep holding:
exit status carries no gating semantics; exit 0 is informational (survivors
listed, timeouts named); non-zero is reserved for operational failure and
runs that did not complete. The durable contract for the new behavior is the
AGENTS.md paragraph named above.

## Capabilities

No spec deltas (skip_specs). Affected surfaces:

- `scripts/xtask/src/mutants.rs` — classifier, timeout extraction, summary line.
- `.cargo/mutants-equivalents.toml` — new allowlist file.
- `crates/camel-dsl/src/route_ast.rs` — test module only (`cfg(feature = "schema")`).
- `.github/workflows/assurance-monthly.yml` — retry job, rotating parity.
- `scripts/assurance-report-body.sh` — retry-aware evidence resolution.
- `scripts/tests/assurance-workflow-shape-test.sh`,
  `scripts/tests/assurance-report-body-test.sh` — shape + scenario coverage.
- `AGENTS.md` — contract paragraph.
