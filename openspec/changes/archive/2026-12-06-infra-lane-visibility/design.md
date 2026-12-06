# Design: infra-lane-visibility

> Round-2 draft, BLESSED 2026-12-06. Round-1 spec bless (e_gpt, session
> ses_db50c0beaffe9IoDF7RuNUqtUR) REJECTED the narrow skip-scope shape;
> its counter-shape is applied here. Round-2 spec bless (e_gpt, session
> ses_db5081c43ffeqXuP39j3xktpo5) returned APPROVED-WITH-FIXES (four minor,
> wording-level fixes, all applied: strict-mode proposal wording, report
> header only when rows exist + extended crate-skip remedy, exit-1/NO-LANE
> exit-class wording, case_55 Docker-stand-in wording). Verdict recorded in
> .bless.json; hash at bless time sha256:05dad914bcdc6759001a7f9a790cdc8f9c
> 65cd84f67243dc988158baca170d21 (the plan bless recomputes it over the
> fixed artifacts + tasks.md).

## Approach

All work lands in `scripts/gates-local.sh`, `scripts/gates-lanes-test.sh` and
one prose paragraph in AGENTS.md. No Rust, no crates, no CI, no spec deltas
(`skip_specs: true` — gate behaviour is tooling; the AGENTS.md paragraph is
the contract).

### Ownership and states (glossary)

A crate **owns** a docker row when the lane table's first field (the crate
column — the same identity the lane dispatcher keys on) equals the crate's
package name and the row's mode field is `docker`. The command's `-p` target
is irrelevant; the table's crate field is the owner. Three row states:

- **ran** — the row executed (only possible under `GATES_LANES=all`). A row
  that ran and failed still reports `ran`; the lane failure itself already
  fails the sweep exactly as today (exit class 1).
- **skipped (opt-in)** — the docker opt-in skipped it: `mode == docker`,
  crate not dropped by `GATES_SKIP`, `GATES_LANES != all`.
- **skipped (GATES_SKIP)** — the crate was dropped by `GATES_SKIP=<crate>`:
  every row of that crate, docker rows included, was skipped by explicit
  operator choice.

### Required-infra report (gates-local.sh)

The lane phase already computes, per touched crate (merge-base diff ∪
untracked, mapped through `cargo metadata`), every declared row and its skip
decision. The report rides that computation — no second discovery pass:

- During the existing row loop, each `docker` row of a touched crate records
  an entry `state<TAB>crate<TAB>command` into a new `infra_rows` array —
  **regardless of why it did not run** (opt-in skip or `GATES_SKIP` crate
  skip) or that it did (`GATES_LANES == all`). Entries split on the FIRST
  TWO tabs only; the command is the unsplit remainder, so commands containing
  tabs (case_21 pins byte-exactness) or any non-NUL bytes survive verbatim.
  `state` is one of `ran` / `optout` / `crateskip`; `crate` is tab-free by
  the parser's `BAD_FIELD` guard.
- After the `──── component lanes ────` summary (and only when the lane
  phase is on), print the report on stdout. The section header
  `──── required infra ────` prints ONLY when at least one touched crate
  owns a docker row; with no rows the report is exactly one line:
  - **No touched crate owns a docker row** (includes the zero-touched-crates
    tree): the single line
    `required infra: no docker lane for touched crates — nothing skipped`.
  - **Rows exist**: the header, then one line per row —
    `docker lane <crate> :: <command> — ran`, or
    `docker lane <crate> :: <command> — skipped (GATES_LANES=all would run it)`
    (opt-in), or
    `docker lane <crate> :: <command> — skipped (remove <crate> from GATES_SKIP to run it; set GATES_LANES=all if not already set)`
    (crate skip) — and, when zero rows were skipped, the closing single line
    `required infra: no docker lane skipped for touched crates`.

Summary contract order preserved: registry → registry summary → lanes →
lane summary → required infra → enforcement. The report is stdout; it never
suppresses the registry report (same guarantee as the lane phase's).

### `GATES_REQUIRE_INFRA=1` enforcement

Checked after the report. Exact-match `GATES_REQUIRE_INFRA=1` (any other
value, including unset and `0`, means off — default exit semantics are
unchanged; only stdout gains the report). Two strict violations exit **2**
with named stderr — exit 2 is the script's existing misconfiguration /
fail-closed class (unparseable table, missing merge base, metadata failure).
Otherwise the existing exit calculation is preserved unchanged, including
executed gate/lane failures AND a blocking `NO LANE` (both exit class 1) —
a demanded-infra violation must never read as either:

1. **Disabled lane detection** (`GATES_LANES=0`, `GATES_SKIP=lanes`, or a
   `GATES_ONLY` that excludes `lanes`): the existing disable notice still
   prints (default selector behaviour untouched when strict mode is off),
   then — under strict mode —
   `gates-local: GATES_REQUIRE_INFRA=1: the lane phase is disabled (<selector that disabled it>) — strict mode requires lane detection`
   and exit 2. A strict sweep that cannot see lanes is a misconfigured
   strict sweep, not a green one; the case_32 bypass precedent applies only
   when strict mode is off.
2. **Skipped rows**: with one or more skipped entries, one stderr line per
   skipped row naming the actual remedy —
   - opt-in: `gates-local: GATES_REQUIRE_INFRA=1: docker lane skipped for <crate> :: <command> — run with GATES_LANES=all (Docker required)`
   - crate skip: `gates-local: GATES_REQUIRE_INFRA=1: docker lane skipped for <crate> :: <command> — remove <crate> from GATES_SKIP (then GATES_LANES=all if Docker lanes are still opt-in)`
   then exit 2.
3. Otherwise (all touched docker rows ran, or none declared): no
   enforcement; the existing exit table applies as-is — 0 when green, 1 when
   an executed gate/lane failed or a `NO LANE` blocks, 2 on any other
   fail-closed condition.

### AGENTS.md paragraph

One short paragraph directly under the `**Local sweep**` paragraph of
`## QUALITY GATES` — outside the fenced registry (the fence is parsed
verbatim; prose inside it would fail every parse). It names the env var,
says when a mission order should set it (infra-backed suites covering the
touched components must have actually run before parking), and requires the
park report to state the required-infra outcome. The registry is not
rewritten.

### Hermetic tests (scripts/gates-lanes-test.sh)

Harness fix first: `run_sweep`'s `env -u` list gains `GATES_REQUIRE_INFRA`,
so an exported strict flag can never leak into a default-env case and fail
it for the wrong reason. Then five new cases (`case_51`–`case_55`) appended
to `CASES`, in the existing throwaway-tree + stub-cargo style, running the
production script unmodified via `GATES_ONLY=lanes` (or the named selector
under test):

- **case_51 (a)** — touched crate with one docker row, default env, two
  sub-runs: opt-in path (no other selector): exit 0; stdout has the
  `— skipped (GATES_LANES=all would run it)` row line; the section header
  precedes it; `lanes skipped: 1`; argv log empty. Crate-skip path
  (`GATES_SKIP=<crate>`): exit 0; stdout has the
  `— skipped (remove <crate> from GATES_SKIP to run it)` row line.
- **case_52 (b)** — strict enforcement, sub-runs on the same docker-row
  fixture: (i) opt-in skip + `GATES_REQUIRE_INFRA=1`: exit 2; stderr names
  the crate, the exact command, and `GATES_LANES=all`; the stdout report
  still printed. (ii) crate skip + strict: exit 2; stderr names the
  `GATES_SKIP` remedy. (iii) strict + `GATES_LANES=0`: exit 2, stderr names
  the selector. (iv) strict + `GATES_SKIP=lanes`: exit 2, named. (v) strict
  + excluding `GATES_ONLY` (`fmt check`): exit 2, named. Each bypass sub-run
  re-run without strict exits exactly as today (0 for the disable paths).
- **case_53 (c)** — touched crate with only a local row: exit 0; no
  `docker lane` row line and no `— skipped`; the single
  `no docker lane for touched crates` line present; local lane ran (argv).
- **case_54 (d)** — tooling-only touch (no crate mapped, case_07 style):
  exit 0; exactly the single required-infra line; argv log empty. Sub-run
  with `GATES_REQUIRE_INFRA=1`: still exit 0 (no docker rows — nothing to
  demand).
- **case_55 (e)** — `GATES_LANES=all` on the docker-row fixture with a
  failing command (`false` — a deterministic stand-in for a Docker-row
  failure that does not invoke Docker; `run_sweep` inherits the host
  `PATH`, so the row must not need a Docker daemon): the row executes and
  fails — existing behaviour, `FAIL lane`, exit **1** exactly — and the
  report says `— ran`, never `— skipped`. Sub-run adding
  `GATES_REQUIRE_INFRA=1`: still exit **1** (the failure is the row's, not
  a skip violation), stderr carries no `GATES_REQUIRE_INFRA` line (a row
  that RAN is not a skipped row).

No new fixture helper is needed: `fixture_agents`, `crate_seed`,
`fixture_meta`, `run_sweep` and the assertion set cover all five.

## Affected crates

None. Tooling only: `scripts/gates-local.sh`, `scripts/gates-lanes-test.sh`,
AGENTS.md (prose).

## Architecture boundaries

Unaffected — no runtime / DSL / component / service surface changes. The
gate registry in AGENTS.md is untouched byte-for-byte inside its fence, so
`gates-local.sh`'s parser and CI's `lint-gates-lanes` step see an unchanged
grammar.

## Alternatives considered

- **Crate-level report lines** — rejected: the mission order has reviewers
  refuse any report that names crates rather than the specific skipped rows;
  row granularity (crate :: command) is the point.
- **Opt-in skips only in the report (round-1 draft)** — rejected by the
  round-1 bless: `GATES_LANES=all GATES_SKIP=<crate>` would report "nothing
  skipped" and exit 0 under strict mode while no infra row ran — exactly the
  parking gap this change closes. Explicit `GATES_SKIP` is recorded with its
  own remedy line instead.
- **Enforcement exit 1 via the final `[[ ]]` conjunction** — rejected: 1
  means an executed gate/lane failure or a blocking `NO LANE`; conflating a
  demanded-infra violation with either hides the cause (pinned by case_55
  asserting exit 1 for the failed-row path). A distinct exit 2 also keeps
  default exit semantics unchanged.
- **Strict mode honouring disabled lane phases silently** — rejected by the
  round-1 bless: a selector-disabled phase defeats strict mode invisibly;
  strict mode names the disabling selector and exits 2 (default selector
  behaviour unchanged when strict mode is off).
- **Sibling report script** — rejected: a second discovery pass invites
  drift from the lane phase's row loop; recording entries inside that loop
  is the single-source version.
