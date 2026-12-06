# Tasks: infra-lane-visibility

Single-phase change (design.md has no `## Phases` section). Task order is
TDD: the harness cases are authored first and must FAIL against the
unmodified production script (red), then the implementation turns them green.

All pinned output strings use `—` (U+2014 em-dash), matching the existing
gates-local.sh message style. "Case NN" below refers to the case functions
in `scripts/gates-lanes-test.sh`; the driver dispatches `case_NN` by index
from the `CASES` array, so exactly five entries are appended and the new
functions are `case_51` … `case_55`.

## scripts

### Task 1.1: hermetic cases for the required-infra report and strict mode (authored red)

**Files:**
- `scripts/gates-lanes-test.sh` (modified)

**Steps:**
1. In `run_sweep` (currently `env -u GATES_ONLY -u GATES_SKIP -u GATES_LANES`), add
   `-u GATES_REQUIRE_INFRA` to the `env -u` list so an exported strict flag
   can never leak into a default-env case.
2. Append `case_51` through `case_55` with the exact fixture shape used by
   the existing lane cases: `fixture_new` tag, `fixture_init_repo`,
   `fixture_agents` with the rows named below, `crate_seed` for each crate,
   `fixture_base_commit`, a `printf '// touched\n' >>src/lib.rs` touch,
   `commit_work`, `fixture_meta` with the packages named below, then
   `run_sweep` sub-runs and assertions. Shared fixture (all five cases):
   lane table row `camel-test | docker | cargo test -p camel-test --features integration-tests --test redis_test`,
   crate seeded at `crates/test` as package `camel-test` (with
   `tests/basic.rs` so it has an integration surface, mirroring case_17),
   metadata `camel-test:crates/test:lib,test`. Case-specific rows/sub-runs:
   - `case_51` (default env, exit 0): sub-run (i) plain `GATES_ONLY=lanes` —
     assert `assert_rc 0`; `assert_out_has '──── required infra ────'`;
     `assert_out_has 'docker lane camel-test :: cargo test -p camel-test --features integration-tests --test redis_test — skipped (GATES_LANES=all would run it)'`;
     `assert_out_order '──── required infra ────' 'docker lane camel-test'`;
     `assert_out_has_re '^lanes skipped: +1( |$)'`; `assert_argv_empty`.
     Sub-run (ii) `GATES_ONLY=lanes GATES_SKIP=camel-test` — assert
     `assert_rc 0` and
     `assert_out_has 'docker lane camel-test :: cargo test -p camel-test --features integration-tests --test redis_test — skipped (remove camel-test from GATES_SKIP to run it; set GATES_LANES=all if not already set)'`.
   - `case_52` (strict, exit 2 everywhere): on the same fixture, sub-run (i)
     `GATES_ONLY=lanes GATES_REQUIRE_INFRA=1` — `assert_rc 2`; stderr has
     `gates-local: GATES_REQUIRE_INFRA=1: docker lane skipped for camel-test :: cargo test -p camel-test --features integration-tests --test redis_test — run with GATES_LANES=all (Docker required)`;
     stdout still has `──── required infra ────` and the opt-in skipped row
     line (visibility survives enforcement); `assert_argv_empty`. Sub-run
     (ii) `GATES_ONLY=lanes GATES_REQUIRE_INFRA=1 GATES_SKIP=camel-test` —
     `assert_rc 2`; stderr has
     `gates-local: GATES_REQUIRE_INFRA=1: docker lane skipped for camel-test :: cargo test -p camel-test --features integration-tests --test redis_test — remove camel-test from GATES_SKIP (then GATES_LANES=all if Docker lanes are still opt-in)`.
     Sub-run (iii) `GATES_LANES=0 GATES_REQUIRE_INFRA=1` (registry gate
     `noop` runs, lanes disabled) — `assert_rc 2`; stderr has
     `gates-local: GATES_REQUIRE_INFRA=1: the lane phase is disabled (GATES_LANES=0) — strict mode requires lane detection`;
     the existing notice `component lanes: DISABLED (GATES_LANES=0)` still
     precedes it on stdout; `assert_argv_empty`. Sub-run (iv)
     `GATES_ONLY=lanes GATES_SKIP=lanes GATES_REQUIRE_INFRA=1` — `assert_rc 2`;
     stderr has
     `gates-local: GATES_REQUIRE_INFRA=1: the lane phase is disabled (GATES_SKIP=lanes) — strict mode requires lane detection`.
     Sub-run (v) `GATES_ONLY="fmt check" GATES_REQUIRE_INFRA=1` — `assert_rc 2`;
     stderr has
     `gates-local: GATES_REQUIRE_INFRA=1: the lane phase is disabled (GATES_ONLY) — strict mode requires lane detection`.
     Sub-run (vi) the DEFAULT twins: `GATES_LANES=0` alone, `GATES_ONLY=lanes GATES_SKIP=lanes`,
     and `GATES_ONLY="fmt check"` (no strict flag) each `assert_rc 0` —
     selector behaviour unchanged when strict mode is off.
   - `case_53` (local-only rows): lane table
     `camel-test | local | cargo test -p camel-test` plus the untouched
     docker-row owner `camel-component-redis | docker | true` (seeded at
     `crates/redis`, NOT touched — proves only touched crates report);
     metadata `camel-test:crates/test:lib,test` and
     `camel-component-redis:crates/redis:lib`. `GATES_ONLY=lanes`:
     `assert_rc 0`; `assert_out_has 'PASS lane camel-test'`;
     `assert_argv_exact 'test -p camel-test'`; the report is exactly one
     line: `assert_out_line 'required infra: no docker lane for touched crates — nothing skipped'`;
     `assert_out_lacks '──── required infra ────'`; `assert_out_lacks 'docker lane camel-test'`;
     `assert_out_lacks 'docker lane camel-component-redis'`.
   - `case_54` (no touched crates): case_07-style tooling-only touch (add
     `scripts/x` + append to AGENTS.md), lane table carries the camel-test
     docker row, metadata `camel-test:crates/test:lib,test`.
     `GATES_ONLY=lanes`: `assert_rc 0`;
     `assert_out_line 'required infra: no docker lane for touched crates — nothing skipped'`;
     `assert_out_lacks '──── required infra ────'`; `assert_argv_empty`.
     Sub-run with `GATES_REQUIRE_INFRA=1`: still `assert_rc 0` (no docker
     rows — nothing to demand) and the same single line.
   - `case_55` (GATES_LANES=all, failing row): lane row
     `camel-test | docker | false` (no Docker involved — `false` is a
     deterministic stand-in). `GATES_ONLY=lanes GATES_LANES=all`:
     `assert_rc 1` (exactly 1 — executed lane failure, not 2);
     `assert_out_has 'FAIL lane camel-test :: false'`;
     `assert_out_has 'docker lane camel-test :: false — ran'`;
     `assert_out_lacks '— skipped'`; report has the closing line
     `assert_out_line 'required infra: no docker lane skipped for touched crates'`;
     `assert_argv_empty` (positively proves no cargo ran — consistent with
     the no-Docker stand-in). Sub-run
     `GATES_ONLY=lanes GATES_LANES=all GATES_REQUIRE_INFRA=1`:
     `assert_rc 1`; `assert_err_lacks 'GATES_REQUIRE_INFRA'` (a row that
     RAN is not a skipped row).
3. Append exactly five entries to the `CASES` array, in order:
   `"required infra report: default env names the skipped row, exit 0"`,
   `"GATES_REQUIRE_INFRA=1: named exit 2 for skipped rows and disabled lane detection; defaults unchanged"`,
   `"required infra: local-only touched rows print the single no-docker line, exit 0"`,
   `"required infra: no touched crates print the single no-docker line, exit 0"`,
   `"GATES_LANES=all: failing docker row reports ran, exit 1 exactly, strict mode does not fire"`.

**Tests:** (this task IS the test authoring; verification is the suite run)
- `case_51`..`case_55`: fixtures as specified above → run the production
  script unmodified → the pinned assertions above.
- command: `bash scripts/gates-lanes-test.sh`
- expected BEFORE Task 1.2: existing cases 1–50 PASS; cases 51–55 FAIL
  (gates-local.sh prints no required-infra section, no strict exit, and the
  `— skipped (...)` lines). After Task 1.2: 55/55 green. (expected for THIS
  task's acceptance: 50 PASS + 5 FAIL, suite exit 1)

**Acceptance:**
- `run_sweep`'s `env` line carries `-u GATES_REQUIRE_INFRA`.
- `bash scripts/gates-lanes-test.sh` runs 55 cases: 50 pass, exactly the 5
  new cases fail, exit code 1.
- `bash -n scripts/gates-lanes-test.sh` exits 0 (syntax).
- No placeholder tokens (`TBD`, `TODO`, `...` as content) anywhere in the
  new case bodies.

- [x] 1.1

### Task 1.2: implement the required-infra report and GATES_REQUIRE_INFRA in gates-local.sh

**Files:**
- `scripts/gates-local.sh` (modified)

**Steps:**
1. Header comment: extend the Usage block (after the `GATES_LANES=all` line)
   with
   `#   GATES_REQUIRE_INFRA=1 bash scripts/gates-local.sh # exit 2 if lane detection is disabled or a touched crate's docker row was skipped`
   and extend the summary paragraph (the sentence about `passed:/failed:/skipped:`)
   with one sentence: after the lane summary, the REQUIRED INFRA section
   names every touched crate's docker row and whether it ran or was skipped.
   Also add one sentence to the `# Exit:` comment at the top: with
   `GATES_REQUIRE_INFRA=1`, exit 2 also when lane detection is disabled or a
   touched crate's docker row was skipped.
2. Add `infra_rows=()` and `infra_skipped=0` to the lane counters block
   (the `declare -A lane_crates=` block, `gates-local.sh:464-472`,
   immediately after the selector if/elif chain). No earlier code reads
   them — the strict-disabled exit path of step 3 only prints stderr and
   exits.
3. Selector precedence: give each disable branch a reason string — in the
   `GATES_LANES=0` branch `lane_disable_reason='GATES_LANES=0'`, in the
   `GATES_SKIP=lanes` branch `lane_disable_reason='GATES_SKIP=lanes'`, in
   the `GATES_ONLY` branch `lane_disable_reason='GATES_ONLY'` (initialise
   `lane_disable_reason=''` next to `lane_phase=on`). Immediately after the
   selector if/elif chain, add: when `lane_phase` is off AND
   `"${GATES_REQUIRE_INFRA:-}" == "1"`, print to stderr
   `gates-local: GATES_REQUIRE_INFRA=1: the lane phase is disabled (<reason>) — strict mode requires lane detection`
   and `exit 2` (the existing stdout notice stays; default behaviour when
   the var is unset/non-1 is byte-identical).
4. Row loop, GATES_SKIP crate-skip branch (the `if [[ " $SKIP " == *" $crate "* ]]`
   block): before its `continue`, add — only when `mode` is `docker` —
   `infra_rows+=("crateskip"$'\t'"$crate"$'\t'"$command")` AND
   `infra_skipped=$(( infra_skipped + 1 ))`. The branch's `continue`
   prevents double counting with step 5.
5. Row loop, docker opt-in skip branch (`if [[ "$mode" == "docker" && "$LANES_ENV" != "all" ]]`):
   inside it, add `infra_rows+=("optout"$'\t'"$crate"$'\t'"$command")` and
   `infra_skipped=$(( infra_skipped + 1 ))` alongside the existing counters.
6. Row loop, execution branch: immediately before the
   `printf '\n=== lane %s :: %s\n'` line, add
   `[[ "$mode" == "docker" ]] && infra_rows+=("ran"$'\t'"$crate"$'\t'"$command")`
   (a row that runs and fails still reports `ran`; place it before the
   dispatch so failure cannot skip the recording).
7. After the `──── component lanes ────` summary block (the second
   `if [[ "$lane_phase" == on ]]` block), add a new
   `if [[ "$lane_phase" == on ]]` block that prints the report:
   - when `${#infra_rows[@]}` is 0: exactly one line
     `required infra: no docker lane for touched crates — nothing skipped`;
   - otherwise: the header line `──── required infra ────`, then for each
     entry (split `state` = up to the first tab, `crate` = up to the second
     tab, `command` = the whole remainder — commands may contain tabs):
     `ran` → `docker lane <crate> :: <command> — ran`;
     `optout` → `docker lane <crate> :: <command> — skipped (GATES_LANES=all would run it)`;
     `crateskip` → `docker lane <crate> :: <command> — skipped (remove <crate> from GATES_SKIP to run it; set GATES_LANES=all if not already set)`;
     then, when `infra_skipped` is 0, the closing line
     `required infra: no docker lane skipped for touched crates`.
   - still inside the same block, when
     `"${GATES_REQUIRE_INFRA:-}" == "1"` and `infra_skipped > 0`: one stderr
     line per skipped entry — `optout` →
     `gates-local: GATES_REQUIRE_INFRA=1: docker lane skipped for <crate> :: <command> — run with GATES_LANES=all (Docker required)`;
     `crateskip` →
     `gates-local: GATES_REQUIRE_INFRA=1: docker lane skipped for <crate> :: <command> — remove <crate> from GATES_SKIP (then GATES_LANES=all if Docker lanes are still opt-in)`
     — then `exit 2`.
8. Leave the final `[[ ${#failed[@]} -eq 0 && ... ]]` exit line untouched.

**Tests:**
- The five cases authored in Task 1.1 turn green; nothing else changes.
- command: `bash scripts/gates-lanes-test.sh`
- expected: `55/55 cases green`, exit 0.

**Acceptance:**
- `bash scripts/gates-lanes-test.sh` prints `55/55 cases green`, exit 0.
- `bash -n scripts/gates-local.sh` exits 0 (syntax).
- `GATES_ONLY=lanes bash scripts/gates-local.sh` on this worktree exits 0
  with `GATES_REQUIRE_INFRA` unset and prints the exact line
  `required infra: no docker lane for touched crates — nothing skipped`
  (lane phase on, no crate mapped — this tree touches only scripts/ +
  AGENTS.md).
- shellcheck, ONLY if available: `command -v shellcheck >/dev/null` — then
  run it on both scripts AND on the `main` baselines
  (`git show main:scripts/gates-local.sh | shellcheck -s bash -`, same for
  gates-lanes-test.sh) and accept only findings that exist in both. When
  shellcheck is absent, record `shellcheck: skipped — unavailable` in the
  task report (intent otherwise covered by `bash -n` + the hermetic suite;
  never install tools from the network).

- [x] 1.2

### Task 1.3: AGENTS.md paragraph for GATES_REQUIRE_INFRA

**Files:**
- `AGENTS.md` (modified)

**Steps:**
1. In `## QUALITY GATES`, directly after the `**Local sweep**` paragraph
   (the paragraph whose final sentence ends with: `require exit 0.`) and
   before `## COMPONENT LANES`, insert exactly one paragraph, OUTSIDE both fenced code blocks (the
   QUALITY GATES fence is parsed verbatim by gates-local.sh; prose inside
   it fails every parse):

   `**Required infra**: \`GATES_REQUIRE_INFRA=1\` makes \`scripts/gates-local.sh\` exit 2 when the lane phase is disabled or when a \`docker\` lane of a touched crate was skipped instead of run (the report names each row and its remedy). Set it when a mission order requires the infra-backed suites of the touched components to have actually executed before parking; a machine without Docker must not set it. The park report must state the required-infra outcome.`

2. Verify the registry fence is unchanged: `git diff main -- AGENTS.md`
   must show the paragraph added between the **Local sweep** paragraph and
   `## COMPONENT LANES`, and zero changed lines inside either fence.

**Tests:**
- The hermetic suite re-run (case_49 reads the PRODUCTION AGENTS.md and
  parses its COMPONENT LANES fence; the lanes parser must still find the
  table).
- command: `bash scripts/gates-lanes-test.sh`
- expected: `55/55 cases green`, exit 0.

**Acceptance:**
- `git diff main -- AGENTS.md` touches no line inside a fenced block.
- `bash scripts/gates-lanes-test.sh` still prints `55/55 cases green`.
- Paragraph states the env var, when to set it, and the park-report
  requirement (the three contract points from the mission order).

- [x] 1.3
