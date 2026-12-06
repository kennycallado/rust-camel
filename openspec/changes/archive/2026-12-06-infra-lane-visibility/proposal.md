# Proposal: infra-lane-visibility

## Why

`scripts/gates-local.sh` declares every AGENTS.md docker lane but skips those
rows unless `GATES_LANES=all` (bd rc-f3145, the redisbodyonly incident). The
summary counts `lanes skipped: N`, but nothing ties a skipped docker row to
**the crates this change touched**. A mission can therefore park having
compiled an infra-backed suite (e.g. `cargo test -p camel-test --features
integration-tests --test redis_test`) and never executed it, with a green
sweep — the runtime verdict arrives from CI an hour later. The gate exists to
surface exactly this class of gap before parking; today it is silent.

## What Changes

- **Required-infra report** (gates-local.sh): after the lane phase, a new
  `──── required infra ────` section names every touched crate (same
  merge-base discovery the lane phase already uses) that owns at least one
  `docker` row, with one line per such row stating whether it ran or was
  skipped. When no docker row is declared for any touched crate, the section
  collapses to a single line.
- **`GATES_REQUIRE_INFRA=1`** (gates-local.sh): with this env var set, the
  sweep exits **2** if lane detection is disabled or any touched crate owns a
  docker row that was skipped; stderr names the disabling selector, or each
  skipped row's crate, command, and remedy. With strict mode off, existing
  exit semantics are unchanged and a machine without Docker still passes
  today's sweep.
- **Documentation**: one short paragraph in the AGENTS.md `## QUALITY GATES`
  section (outside the registry fence — the fence is parsed verbatim): the
  env var, when a mission order should set it, and that the park report must
  state the required-infra outcome. The registry itself is not rewritten.
- **Hermetic tests** (scripts/gates-lanes-test.sh): five new cases in the
  existing throwaway-tree style covering (a) default env reports the skipped
  row and exits 0; (b) `GATES_REQUIRE_INFRA=1` names the row and exits 2;
  (c) local-only rows → no docker line, exit 0; (d) no touched crates →
  clean single line, exit 0; (e) `GATES_LANES=all` executes the docker row
  (fails without Docker — existing behaviour) and the report says it ran.

Explicitly excluded: no change to which lanes are declared, no change to the
docker opt-in default, no change to existing exit codes without
`GATES_REQUIRE_INFRA`, no CI workflow edits, no Rust change, no
`.opencode/*` edits.

## Acceptance criteria

- Default sweep on a tooling-only tree prints the single-line required-infra
  line and exits 0 (today's green path preserved).
- Touched crate with a docker row: default env prints the skipped row line
  (crate + command) and exits 0; with `GATES_REQUIRE_INFRA=1` exits 2 —
  stderr names the disabling selector, or the skipped row's crate, command,
  and remedy (`GATES_LANES=all`, or removing the crate from `GATES_SKIP`).
- `GATES_LANES=all` runs the docker row; the report line says `ran`; a
  failing row still fails the sweep exactly as today.
- All five new hermetic cases pass alongside the existing 50; every case
  builds a throwaway git tree with the stub cargo (no Docker, no compilation).
- `openspec validate infra-lane-visibility --type change --json` is clean
  (`skip_specs: true` — gate behaviour is tooling; the AGENTS.md paragraph is
  the contract).

## Risk budget

Low. The touched files are two repo-local bash scripts and one prose
paragraph in AGENTS.md; no crate source, no CI, no spec deltas. The main
risk — a regression that makes a Dockerless machine fail the default sweep —
is pinned by the hermetic suite (cases a, c, d must all exit 0 under default
env) and by running the real sweep on this very tree. Commands may contain
tabs (case_21 pins byte-exactness), so the new per-row transport splits on
the first two tabs only and carries the command as the unsplit remainder,
the same discipline the lanes parser already uses.

Bd: rc-f3145 (p2). Affected: scripts/gates-local.sh,
scripts/gates-lanes-test.sh, AGENTS.md (docs). No crates.
