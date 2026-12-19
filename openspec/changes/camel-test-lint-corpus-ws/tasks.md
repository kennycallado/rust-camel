# Tasks: camel-test-lint-corpus-ws

Single-phase change (design.md has no `## Phases` section). All work is in
`camel-cli`'s test tree. The corpus fixture
`crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml` already exists in
the worktree (design-time probe artifact, committed with the blessed spec) —
Task 1.1 verifies it rather than recreating it.

## camel-cli (lint corpus gate)

### Task 1.1: Verify the plain-ws corpus fixture

**Files:**
- `crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml` (modified — verify/adjust header comment only if it deviates from the content below)

**Steps:**
1. Read `crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml` and confirm it contains exactly: an English `#` header comment citing rc-32bti and rc-zjdqk and stating the zero-diagnostics expectation; a `routes:` list with one route `- id: ws-plain-uri`, `from: "ws://localhost:8080/path"` (NO query options), and steps `- log: "ready"`. If any part deviates, fix it to match.
2. Confirm the fixture file sits in the corpus glob root (`crates/**/tests/fixtures/**`): `test -f crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml`. NOTE: this and step 3 are behavioral corroboration only — `run_corpus` records diagnostics, so a clean fixture proves nothing about discovery by itself. The AUTHORITATIVE membership proof is the `ws_plain_uri_fixture_is_discovered` assertion against `discover_corpus()` added by Task 1.2.
3. Run the corpus gate: `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-lint-corpus-ws/target cargo test -p camel-cli --test lint_corpus corpus_zero_false_positives`. It must pass WITHOUT any baseline change (the fixture must contribute zero diagnostics — a FALSE-POSITIVE naming `ws-plain-uri.yaml` is a defect: investigate, do not baseline).

**Tests:**
- (existing) `corpus_zero_false_positives`: setup — ws-plain-uri.yaml present in fixtures dir → action — run corpus gate → assert pass with no FALSE-POSITIVE / MISSING-REGRESSION mentioning `ws-plain-uri.yaml`.
- (existing) `corpus_gate_detects_false_positive`, `build_artifact_paths_are_excluded`, `corpus_contains_no_build_artifacts`: must stay green.

**Acceptance:**
- `cargo test -p camel-cli --test lint_corpus corpus_zero_false_positives` exits 0.
- `git diff --stat crates/camel-cli/tests/fixtures/lint-corpus-baseline.ron` is empty (no baseline edit).
- Fixture header comment is English and cites rc-32bti / rc-zjdqk.

- [x] 1.1

### Task 1.2: Add the explicit zero-diagnostics lock test

**Files:**
- `crates/camel-cli/tests/lint_corpus.rs` (modified — append two tests after `corpus_contains_no_build_artifacts`: `ws_plain_uri_emits_no_diagnostics` (`#[tokio::test]`) and `ws_plain_uri_fixture_is_discovered` (`#[test]`))

**Steps:**
1. Add test fn `ws_plain_uri_emits_no_diagnostics` (async, `#[tokio::test]`, same imports the file already has: `production_engine`, `DiagnosticCode`, `is_stagec_exempt_path`, `workspace_root` — no new dependencies, no new imports beyond what exists):
   - Resolve the fixture path via `workspace_root().join("crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml")` and read it to a String (panic with the path in the message if unreadable).
   - Build the engine once with `production_engine().await.expect("production engine builds for ws lock test")`.
   - Act A (the lock): lint the fixture source, assert the emitted diagnostic list is **empty** (`assert!(diags.is_empty(), "plain ws:// route must emit no diagnostics after rc-zjdqk; got: {diags:?}")`). Assert on the RAW engine output (no R-MOCK filtering) — strictest form: zero diagnostics at all.
   - Act B (non-vacuity control): lint the in-memory source
     `routes:\n  - id: ws-control\n    from: "ws://localhost:8080/path?unknownopt=1"\n    steps:\n      - log: "ready"\n`
     and assert it emits at least one diagnostic whose `code.to_string()` equals `"R-URI-known:unknown-option"` — proving engine + ws metadata registration is live, so Act A cannot pass vacuously through a silently-broken catalog.
2. Add test fn `ws_plain_uri_fixture_is_discovered` (sync `#[test]`): call `discover_corpus()` and assert its list of relative paths contains exactly `"crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml"` — the corpus-membership proof (`run_corpus` cannot prove membership for a zero-diagnostic fixture, and the gate would silently lose the witness if discovery ever skipped this file).
3. Keep the doc comments on both tests referencing rc-32bti and rc-zjdqk (why the lock exists and what regression it catches: reverting the `default = ""` on camel-ws `subprotocols` makes the metadata required again and `R-URI-known:missing-required-option` fires on the plain URI).
4. Do NOT modify `run_corpus`, `compare`, `load_baseline`, or any existing test.

**Tests:**
- `ws_plain_uri_emits_no_diagnostics`: setup — fixture file exists, engine builds → action — lint fixture source and lint the in-memory `?unknownopt=1` control variant → assert fixture yields zero diagnostics AND control yields ≥1 `R-URI-known:unknown-option`.
- `ws_plain_uri_fixture_is_discovered`: setup — none (pure discovery walk) → action — call `discover_corpus()` → assert the returned relative paths contain `crates/camel-cli/tests/fixtures/lint-corpus/ws-plain-uri.yaml`.
- (existing) all four tests in the file stay green.

**Acceptance:**
- `cargo test -p camel-cli --test lint_corpus` exits 0 (all 6 tests).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- Neither test reads or mutates `lint-corpus-baseline.ron`.

- [x] 1.2

### Task 1.3: Run the mission test gates and record pre-existing failures

**Files:**
- none (verification-only task; report is the deliverable)

**Environment note:** wrap every command in `nix develop -c ...` when `$IN_NIX_SHELL` is unset (AGENTS.md DEV ENVIRONMENT); the `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-lint-corpus-ws/target` prefix stays.

**Steps:**
1. `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-lint-corpus-ws/target cargo test -p camel-cli --test lint_corpus` — expect 6 passed, 0 failed.
2. `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-lint-corpus-ws/target cargo test -p camel-cli --lib commands::test` — expect all green (`commands::test` must be unaffected by this change).
3. `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-lint-corpus-ws/target cargo test -p camel-cli --lib` — the mission's unfiltered full-lib gate. EXPECTED: `commands::test` green; `commands::job` MAY fail with the documented pre-existing "camel binary not built" environment errors (26 tests, pre-existing on `main`, unrelated to this change) — record the exact count and error text. The job harness can also find a binary from an earlier run (`commands/job/tests.rs` locates a built `camel` binary), in which case the suite is green and zero failures is the correct outcome. ANY other failing module or a different error kind is a defect to investigate before advancing.
4. `cargo clippy -p camel-cli --all-targets -- -D warnings` — exits 0.
5. `cargo fmt --check --all` — exits 0.
6. `cargo xtask lint-unwrap` — exits 0.
7. `openspec validate camel-test-lint-corpus-ws --type change --json` — exit 0, `valid: true` (skip_specs INFO is acceptable).
8. Report each gate with its exit status; do not fix or touch any file outside the two already owned by Tasks 1.1/1.2. `bash scripts/gates-local.sh` is NOT run by this task — it is conductor-owned at park per the mission order (transient unit polled in-turn).

**Tests:**
- No new tests; this task verifies Task 1.2's two new tests (`ws_plain_uri_emits_no_diagnostics`, `ws_plain_uri_fixture_is_discovered`) plus the existing suites per the commands above.

**Acceptance:**
- lint_corpus: 6 passed / 0 failed.
- `commands::test`: green.
- Full-lib run (`--lib` unfiltered): `commands::test` green; only acceptable failures are the documented pre-existing `commands::job` "camel binary not built" set (record count + error text) — a green job suite (binary found) is equally acceptable; any other failure is a defect.
- clippy, fmt, lint-unwrap: exit 0 each; `openspec validate` valid.

- [x] 1.3
