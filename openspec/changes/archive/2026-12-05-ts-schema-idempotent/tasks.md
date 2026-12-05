# Tasks: ts-schema-idempotent

Global environment note for every command below:
`export CARGO_TARGET_DIR=/home/shared/tmp/ts-schema-idempotent/target`.
Never hand-edit any file under `schemas/ts/` — the only writes there come
from `cargo xtask schema`.

## scripts/xtask

### Task 1.1: Add the dangling-TS-import guard test (red on the pre-change tree)

**Files:**
- `scripts/xtask/tests/generated_ts_imports_resolve.rs` (new)

**Steps:**
1. Create `scripts/xtask/tests/generated_ts_imports_resolve.rs` containing
   one `#[test] fn generated_ts_imports_all_resolve`:
   - Resolve the workspace root:
     `let ws_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();`
     then `let ts_dir = ws_root.join("schemas/ts");`.
   - Recursively walk `ts_dir` with `std::fs::read_dir` (a small `fn
     walk(dir: &Path, out: &mut Vec<PathBuf>)` recursing into
     subdirectories — the tree contains `schemas/ts/serde_json/`). Collect
     every `*.ts` file.
   - First assert the walk found at least one `.ts` file (guards against a
     moved `schemas/ts/` passing vacuously):
     `assert!(!files.is_empty(), "no .ts files found under schemas/ts/")`.
   - For each file, read it to a `String` and scan **line by line** (keep
     the line number): find every occurrence of `from "` or `from '`, take
     the text up to the matching closing quote as `target`, and skip
     targets not starting with `./`.
   - For each kept target, resolve
     `<importing file's parent dir>.join(format!("{target}.ts"))` and, if
     that path does not exist, push a failure string
     `format!("{}:{} -> {}", file.display(), line_no, target)`.
   - After the walk, one final assert listing every failure:
     `assert!(failures.is_empty(), "dangling TS type imports in schemas/ts:\n{}", failures.join("\n"));`
2. Use only `std` (`std::fs`, `std::path`). Do NOT add any dependency to
   `scripts/xtask/Cargo.toml` (no regex, no walkdir in this test).
3. Run the test and record the failure output verbatim for the report.

**Tests:**
- `generated_ts_imports_all_resolve`: setup = the repo tree as committed
  (schemas/ts/ has 7 dangling edges, all in `RouteDslStep.ts`) → action =
  walk + scan → assert = test FAILS naming exactly these 7 edges:
  `RouteDslStep.ts:10 -> ./ClaimCheckStep`,
  `:18 -> ./IdempotentConsumerStep`, `:27 -> ./RemoveHeaderStep`,
  `:28 -> ./ResequenceStep`, `:30 -> ./SamplingStep`,
  `:31 -> ./ScatterGatherStep`, `:36 -> ./SortStep`. The `<file>:<line> ->
  ./Target` suffixes must match exactly; the file path prefix may vary
  with how the walk roots paths (absolute vs ts_dir-relative).
- command: `cargo test -p xtask --test generated_ts_imports_resolve`
- expected BEFORE Task 1.2 exists: FAIL (red) with the 7 edges above.
  The `./serde_json/JsonValue` imports (10 files, e.g. `MarshalStep.ts:2`)
  must NOT be flagged — the parent-dir join resolves them to the existing
  `schemas/ts/serde_json/JsonValue.ts`.

**Acceptance:**
- `cargo test -p xtask --test generated_ts_imports_resolve` exits non-zero
  and its output names exactly the 7 edges above (no false positives).
- `git diff --stat scripts/xtask/Cargo.toml` is empty (no new dependency).
- `cargo fmt --check --all` exits 0.

- [x] 1.1

### Task 1.2: Export the 20 missing route_ast types and regenerate schemas/ts

**Files:**
- `scripts/xtask/src/main.rs` (modified)
- `schemas/ts/{ClaimCheckBody,ClaimCheckStep,IdempotentConsumerBody,IdempotentConsumerStep,RemoveHeaderData,RemoveHeaderStep,ResequenceBatchYaml,ResequenceCompletionYaml,ResequenceData,ResequenceStep,ResequenceStreamYaml,SamplingBody,SamplingConfig,SamplingStep,ScatterGatherData,ScatterGatherStep,SortBody,SortStep,StreamCapacityPolicyYaml,StreamGapPolicyYaml}.ts` (new, generator-written)

**Steps:**
1. In `export_ts_types` in `scripts/xtask/src/main.rs`, immediately after
   the line `ts_export!(ts_config, camel_dsl::route_ast::WireTapStep);` and
   before the existing `// Step data types` comment, insert exactly this
   block (blank line, comment, 20 alphabetical `ts_export!` lines; no
   existing line moves):
   ```rust
    // rc-5cq9h: ts-rs 12.0.1 `TS::export` writes no dependencies —
    // without these 20 lines RouteDslStep.ts imports modules that are
    // never generated while `xtask schema --check` stays green. The
    // list is the full closure of the steps RouteDslStep.ts imports.
    ts_export!(ts_config, camel_dsl::route_ast::ClaimCheckBody);
    ts_export!(ts_config, camel_dsl::route_ast::ClaimCheckStep);
    ts_export!(ts_config, camel_dsl::route_ast::IdempotentConsumerBody);
    ts_export!(ts_config, camel_dsl::route_ast::IdempotentConsumerStep);
    ts_export!(ts_config, camel_dsl::route_ast::RemoveHeaderData);
    ts_export!(ts_config, camel_dsl::route_ast::RemoveHeaderStep);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceBatchYaml);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceCompletionYaml);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceData);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceStep);
    ts_export!(ts_config, camel_dsl::route_ast::ResequenceStreamYaml);
    ts_export!(ts_config, camel_dsl::route_ast::SamplingBody);
    ts_export!(ts_config, camel_dsl::route_ast::SamplingConfig);
    ts_export!(ts_config, camel_dsl::route_ast::SamplingStep);
    ts_export!(ts_config, camel_dsl::route_ast::ScatterGatherData);
    ts_export!(ts_config, camel_dsl::route_ast::ScatterGatherStep);
    ts_export!(ts_config, camel_dsl::route_ast::SortBody);
    ts_export!(ts_config, camel_dsl::route_ast::SortStep);
    ts_export!(ts_config, camel_dsl::route_ast::StreamCapacityPolicyYaml);
    ts_export!(ts_config, camel_dsl::route_ast::StreamGapPolicyYaml);
   ```
   Do NOT add a line for `ContentNegotiationStep` — it is lowering-internal
   behind a `ts(skip)` arm and deliberately unexported.
2. Regenerate: `cargo xtask schema` (mutating mode). Expect the 4
   `Generated:` lines for the 3 JSON artifacts + the camel-lint schema
   sync — TS files are copied in bulk with no per-file line. Verify the 20
   new TS files exist via `git status --short schemas/ts/` (step 3).
3. Confirm `git status --short schemas/ts/` lists EXACTLY the 20 new files
   (status `??`) and nothing else changed under `schemas/ts/`; confirm
   `git diff --stat schemas/ts/RouteDslStep.ts` is empty.
4. Run the guard: `cargo test -p xtask --test
   generated_ts_imports_resolve` — now green.

**Tests:**
- `generated_ts_imports_all_resolve`: setup = tree after regeneration →
  action = walk + scan → assert = 0 failures; command: `cargo test -p xtask
  --test generated_ts_imports_resolve`; expected AFTER this task: PASS.
- The test must still skip nothing: the 171 pre-change relative imports
  plus the new files' own imports all resolve.

**Acceptance:**
- `cargo test -p xtask --test generated_ts_imports_resolve` exits 0.
- `cargo xtask schema --check` exits 0.
- `git status --short schemas/ts/` shows exactly the 20 new files; no
  modified generated file.
- `git diff schemas/ts/RouteDslStep.ts` is empty.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Drift-gate spot check and suite verification

**Files:**
- none (verification-only task; `schemas/ts/SortStep.ts` is temporarily
  deleted and restored by the generator, never hand-edited)

**Steps:**
1. Spot-check the drift gate: delete
   `schemas/ts/SortStep.ts` (generator output, safe), run
   `cargo xtask schema --check`, and record that it exits non-zero with a
   drift message naming the missing file.
2. Restore by running `cargo xtask schema` (mutating) and confirm
   `git status --short schemas/ts/` again shows only the 20 new files as
   untracked.
3. Run the existing suites and record exit codes:
   `cargo test -p xtask` and `cargo test -p camel-dsl`.
4. Run `cargo clippy -p xtask --all-targets -- -D warnings` and
   `cargo fmt --check --all`.

**Tests:**
- `cargo xtask schema --check` with `schemas/ts/SortStep.ts` deleted:
  setup = missing generated file → action = check mode → assert = non-zero
  exit and drift message naming `SortStep.ts` (prescribed test #2 spot
  check; report the exit code).
- command: `cargo test -p xtask` → expected: all green (includes the new
  guard).
- command: `cargo test -p camel-dsl` → expected: all green (prescribed
  test #3).

**Acceptance:**
- `cargo xtask schema --check` exits non-zero with SortStep.ts deleted,
  exits 0 after regeneration.
- `cargo test -p xtask` exits 0.
- `cargo test -p camel-dsl` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- Final `git status --short` shows only the 20 untracked generated files
  plus the intended modifications (`scripts/xtask/src/main.rs`,
  `scripts/xtask/tests/generated_ts_imports_resolve.rs`) and conductor
  bookkeeping under `openspec/changes/ts-schema-idempotent/`
  (`tasks.md`, and `.bless.json` as ` M` until the plan-bless commit
  lands; `.review.json` appears at close).

- [x] 1.3
