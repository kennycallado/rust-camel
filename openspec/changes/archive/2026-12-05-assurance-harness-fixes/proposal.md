# Proposal: assurance-harness-fixes

## Why

Two independent defects make the monthly assurance pipeline lie or lose data (bd rc-tb4yn, rc-adxy9; GitHub run 47502439950):

1. **rc-tb4yn — phantom survivors.** The rotating mutants run executed `cargo test --package=camel-dsl` with **no `--features`**. `camel-dsl` has no default feature, so `schema` stayed off, the mutated `#[cfg(feature = "schema")]` functions compiled out, and cargo-mutants reported feature-gated no-ops as *missed*. The month's report listed 12 survivors in `route_ast.rs`: 10 are feature-gated artifacts, 2 are equivalent (`BTreeMap::default()` **is** `BTreeMap::new()`).
2. **rc-adxy9 — baseline killed from outside.** The `mutants-baseline` job (145619241787) was torn down at ~66 min (step exit 143/SIGTERM to the worker — not the 330-min step timeout; OOM would be 137/SIGKILL). No `outcomes.json` was written, the report failed with `MISSING OUTCOMES`, and the month's baseline diff is untrustworthy.

## What Changes

- **xtask mutants wrapper** (`scripts/xtask/src/mutants.rs`, `scripts/xtask/src/main.rs`): add a `--features <list>` passthrough (`MutantsArgs.features`, `mutants_argv` emits `--features <list>`), reject an empty value loudly, compose with `--file`/`--diff` (probed: `--features` is a top-level cargo-mutants 27.1.0 option). In `--json` mode, stream the child's stderr live instead of buffering it until exit, so a step that dies mid-run leaves a live diagnostic in the CI log. Specified as a **delta to `openspec/specs/assurance-tooling/spec.md`** (the canonical spec pins the wrapper synopsis and its unit-test obligations; ADR-0077). No new dependency.
- **`.github/assurance-monthly.json`** *(scope extension, ruled on at bless)*: add `"mutants_rotating_features": "schema"`. The window's features belong in the versioned rotation config (rotation = edit that file; 3 of 4 `next_candidates` are camel-dsl files).
- **`.github/workflows/assurance-monthly.yml`**:
  - rotating step reads `mutants_rotating_features` and appends `--features <v>` only when non-empty (never a bare or silently dropped flag);
  - baseline split into a **dynamic matrix** over `.cargo/mutants.toml` `examine_globs` (a setup job parses the toml with python3 `tomllib` and emits `fromJSON` matrix JSON — no duplicated glob list) with **`strategy.fail-fast: false`** so one dead leg cannot cancel its siblings;
  - per-leg: run `--file <glob>` (toml carries no other config, so behavior is identical), record the run's exit code to `target-mutants/exit-code` (uploaded with the leg), capture stderr to `stderr.log`, and an `if: always()` summary step (runner memory, dmesg OOM/kill traces, stderr tail, attempt/exit record);
  - per-leg artifact `art-mutants-baseline-<slug>`; cache keys unchanged and shared across legs;
  - **no automatic retry**: the observed incident was a worker teardown — both `if: always()` follower steps of that job were skipped, so an in-step retry loop cannot fire, and a cargo-mutants-level signal surfaces as wrapper exit 1, not 143. Retry is descoped to a follow-up bd (a job-level retry needs a second gated matrix job); the per-file split + per-file `INFRA_MISSING` already contain the damage.
- **`scripts/assurance-report-body.sh` + `scripts/tests/assurance-report-body-test.sh`** *(scope extension, ruled on at bless)*: resolve ALL baseline leg artifacts, merge outcomes keeping exactly one Baseline entry, report per-file presence — `MISSING baseline leg: <file>` for absence, `PARTIAL baseline leg: <file> (run did not complete)` when outcomes ship without a `0` exit-code record — and fire `INFRA_MISSING` (coarse token `baseline`, pinned grammar unchanged) for both. Without this the matrix split defeats the report (`art-mutants-baseline` would never resolve).
- **`scripts/tests/assurance-workflow-shape-test.sh`** + one ci.yml `quality` job step *(scope extension, ruled on at bless)*: shape lint — rotating step passes the configured feature, baseline is a `fail-fast: false` matrix from the toml, cache keys reference no `matrix` value, retry-free run steps and summary steps exist.

Explicitly excluded: no test for `:357` (genuine gap, own follow-up) or the equivalent mutants; no `schemas/ts` or crate source; no rotating-job retry/summary (same follow-up bd); no mutation-score threshold (anti-obstruction policy holds).

## Acceptance criteria

- `cargo test -p xtask` green, including: features passthrough emits `--features schema`, flag omitted when unset, empty value rejected, composition with `--file` pinned, and the `--json` child-stdout relay helper (in-memory sink; complete lines, unterminated final line, invalid UTF-8) preserves bytes via `String::from_utf8_lossy`.
- `bash scripts/tests/assurance-report-body-test.sh` green with the extended fixtures: all-present 3-leg (byte-identical markers + exact counts line, one Baseline entry), one-leg-missing (`MISSING` + `INFRA_MISSING` contains `baseline`), present-but-incomplete (`PARTIAL` + `INFRA_MISSING=baseline`).
- **Selector evidence on a scratch worktree**: `cargo xtask mutants --file crates/camel-dsl/src/route_ast.rs --features schema --json` → **caught = 5 of 12, still missed = 7** — `:829`×4 and `:837` caught (killed by `schema_set_body_data_restricts_literal_branch`); `:833`×4 missed (schema_id is only a schemars uid — no test by design); `:357` missed (genuine gap, its own follow-up); `:111`/`:118` missed (equivalent). *Deviation from the mission order's "10 of 12": that figure conflates the 10 non-equivalent survivors with killable ones; 5/12 is the maximum reachable without writing the tests the order forbids.*
- Workflow shape test green; YAML parse check on the edited workflow (actionlint unavailable locally).
- `openspec validate` clean **with** the `assurance-tooling` delta (skip_specs dropped — the canonical spec pins the wrapper surface).
- Mission gate table green (fmt, clippy registry, `cargo build --workspace`, `cargo test --workspace --lib`, hexagonal boundaries, `cargo xtask schema --check`, `gates-local.sh` under transient systemd unit).

## Risk budget

- Highest risk: the report-body contract change (baseline survivor markers must stay byte-identical in format for next month's diff) — mitigated by an all-present byte-identity fixture in its offline test, extended before the script changes.
- Acceptable: baseline legs run `--no-config --file` instead of config-scope filtering (equivalent for literal single-file globs; toml has no other keys); retry descoped with the teardown evidence recorded.
- Out of bounds: crate source, schemas/ts, thresholds, expanding the baseline scope beyond the 3 toml globs, automatic job-level retry in this change.
