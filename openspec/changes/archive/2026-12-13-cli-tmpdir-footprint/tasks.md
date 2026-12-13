# Tasks: cli-tmpdir-footprint

Single-phase change per the e_opus ruling (`.opencode/fleet/inbox/reference/ruling-eopus-721-2026-12-13.md`): one shared `ArtifactScratch` type, its adoption by the four culprit suites, one roomiest-fit line in `roundtrip`, two doc notes, and the park-evidence checklist. All work is in `crates/camel-cli/tests/**` plus `AGENTS.md` and `crates/camel-cli/CONTEXT.md`. Spec: `openspec/changes/cli-tmpdir-footprint/specs/camel-cli-test-harness/spec.md` (R1–R5).

**Migration invariant (applies to Tasks 1.2–1.4): ONE `ArtifactScratch` per test body, alive for the whole body.** A test with multiple compile cases uses one inner scope per case, each owning its own scratch (`{ let dir = ArtifactScratch::new(); ... }`) so the previous scratch drops before the next is created — two live scratches in one thread deadlock on the static mutex. The migration idiom is `let dir = ArtifactScratch::new();` — the variable keeps the name `dir`, so every existing `dir.path()` call resolves to the type's inherent accessor and every `dir.join(...)`/`dir.exists()` call resolves through `Deref<Target = Path>`; downstream code is unchanged except (a) the two `current_dir(&dir)` sites in compile_asset_test.rs (line 594 area) become `current_dir(dir.path())` because `Command::current_dir` is generic over `AsRef<Path>` (no deref coercion through generics), and (b) helpers typed `&tempfile::TempDir` change to `&Path` (coercion from `&dir` to `&Path` works at plain `&Path` parameter positions, not through `&TempDir`).

### Task 1.1: Add ArtifactScratch type, dead-PID sweep, and structural tests to the shared harness module

- **Files:**
  - `crates/camel-cli/tests/common/mod.rs` (modified)
  - `crates/camel-cli/tests/compile_command_test.rs` (modified — `mod common;` added here so the structural tests have a run target; the file has no `mod common;` today)
- **Steps:**
  1. In `common/mod.rs`, add `pub fn scratch_mutex() -> &'static Mutex<()>` backed by a `OnceLock::new()` static, mirroring the existing `artifact_spawn_lock()` shape in the same file. (`std::process::Command` and `std::sync` imports are already present or added as needed.)
  2. Add the type with `dir` declared FIRST so Rust drops it before the guard:
     ```rust
     pub struct ArtifactScratch {
         dir: tempfile::TempDir,
         _guard: MutexGuard<'static, ()>,
     }
     ```
     Fields stay private. Expose `pub fn path(&self) -> &Path` returning `self.dir.path()`, and `impl std::ops::Deref for ArtifactScratch { type Target = std::path::Path; fn deref(&self) -> &Path { self.dir.path() } }` so migrated tests keep their existing `dir.path()` / `dir.join(...)` call syntax with `dir` bound to the scratch value.
  3. Implement `ArtifactScratch::new()`:
     - call `sweep_dead_scratches_once()` (step 5),
     - take the guard: `let _guard = scratch_mutex().lock().unwrap_or_else(std::sync::PoisonError::into_inner);`
     - create the directory: `tempfile::Builder::new().prefix(&format!("camel-cli-scratch-{}-", std::process::id())).tempdir()`, `.expect("create camel-cli-scratch dir")`,
     - return `Self { dir, _guard: guard }`.
  4. Add `fn sweep_dead_scratches_once()` guarded by a `static SWEEP: OnceLock<()>`, factoring the scan body into a directly callable `fn sweep_dead_scratches()`: iterate `std::env::temp_dir()` entries; for names starting with `camel-cli-scratch-`, strip the prefix, parse the leading PID up to the next `-` with `u32::from_str`, call `libc::kill(pid as i32, 0)`; when it returns `-1` and `std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)`, `let _ = std::fs::remove_dir_all(path)`. All other outcomes (alive, EPERM, unparsable, non-matching names like `.tmpXXXXXX`) are kept and never deleted. Ignore `read_dir` errors.
  5. In `compile_command_test.rs`, add `mod common;` to the module declarations (top of file, matching the style of `compiled_artifact_test.rs` which already includes it).
  6. Add the two structural tests below in a `#[cfg(test)] mod artifact_scratch_tests` inside `common/mod.rs`. They run in every suite binary that includes `common` (16 after Task 1.1 — acknowledged fan-out; both tests are structural and cheap). They are deliberately SEQUENTIAL within one test fn so no assertion depends on libtest thread scheduling.
- **Tests:**
  - `scratch_exclusion_then_drop_frees_dir_and_lock` — setup: none; action: (a) `let a = ArtifactScratch::new();` then probe exclusivity from a SEPARATE thread (`std::thread::spawn(|| matches!(scratch_mutex().try_lock(), Err(TryLockError::WouldBlock)))` joined immediately — the closure returns a bool because the guarded result is not Send) and assert the joined bool is true — deterministic because `a` is held by this thread until its drop; (b) still holding `a`, write a probe file into `a.path()`; (c) drop `a` (end of an inner scope); (d) re-acquire the mutex with a BLOCKING `scratch_mutex().lock()` (poison-recovered) and drop the guard — the blocking acquisition is the release proof (it waits until every RAII-scoped holder releases at its test's end; no time bound is asserted); command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test common::artifact_scratch_tests::scratch_exclusion_then_drop_frees_dir_and_lock -- --exact`; expected: fails to compile before Task 1.1 (type does not exist), passes after.
  - `sweep_removes_dead_pid_keeps_live_and_legacy` — setup: a PRIVATE `tempfile::tempdir()` root (so no sibling test's startup sweep can race the fixture), inside it a `camel-cli-scratch-<deadpid>-probe` directory whose PID comes from a genuinely dead reaped child (`spawn()` + `child.id()` + `wait()`), a `camel-cli-scratch-<own>-probe` directory for the test's own (alive) PID, a bare `camel-cli-scratch-<deadpid>` directory with no `-suffix` part, a symlink named like a valid scratch entry pointing at a real directory, and a legacy `.tmpXXXXXX` directory; action: call `sweep_dead_scratches_in(private_root.path())` directly (the root-parameterized body function, bypassing the OnceLock wrapper); assert: the dead-PID suffixed directory is removed, the own-PID, bare-name, symlink (and its target), and legacy directories are all kept; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test common::artifact_scratch_tests::sweep_removes_dead_pid_keeps_live_and_legacy -- --exact`; expected: fails to compile before Task 1.1, passes after.
- **Acceptance:**
  - `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test common::` exits 0 with the two new tests passing.
  - `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` exits 0.
  - The `dir` field is declared before `_guard` in the struct (verifiable by reading the diff); fields are private; `path()` and `Deref` are the only accessors.
  - No `unwrap()` introduced (`cargo xtask lint-unwrap` exits 0).
- [x] 1.1

### Task 1.2: Migrate compile_command_test to ArtifactScratch (31 compile-spawning tests, 40 tempdir sites)

- **Files:**
  - `crates/camel-cli/tests/compile_command_test.rs` (modified)
- **Steps:**
  1. Add `use common::ArtifactScratch;` (or `common::ArtifactScratch` inline — match the file's import style; `mod common;` already landed in Task 1.1).
  2. Audit record (this IS the R2 audit for this suite; every one of the 31 tests spawns `camel compile` through the `compile()`/`compile_full()`/`compile_with()` helpers or inline `Command::new` — `CARGO_BIN_EXE_camel` sites classified post-migration: 44 = `compile_full` body (compile), 196 = inline compile in `compile_preserves_env_expression_not_value` (compile, writes under the shared scratch), 458 = source-job run (`camel job` on ingest.job.yaml — runs the source document, does not compile; inside a compile-spawning test), 1400 = inline `camel compile -o out.bin` non-UTF-8 rejection case (compile, rejection-path, scratch-bound), 1586 = `compile_with` body (compile)): compile_writes_executable_with_valid_trailer, compile_rejects_external_assets_before_output, compile_preserves_env_expression_not_value, compile_rejects_invalid_utf8_and_oversize_payload, compile_rejects_non_native_target, compile_rejects_job_with_external_dependencies, compile_job_ignores_config_route_patterns, compile_job_rejects_zero_route_files, compile_job_rejects_zero_route_files_from_root, compile_job_rejects_duplicate_declared_route_files, compile_job_multi_entry_plan_order, compile_job_multi_entry_deterministic_bytes, compile_allows_ordinary_key_fields, compile_rejects_forbidden_schemes_in_nested_uri_fields, compile_rejects_forbidden_schemes_in_scatter_gather_endpoints, compile_rejects_job_json_suffix_explicitly, compile_preserves_existing_output_on_failure, compile_embeds_ordered_routes_config_includes_and_profiles, compile_without_config_does_not_discover_ambient_config, compile_rejects_path_escape_duplicate_and_invalid_name, compile_embedded_bytes_enforce_aggregate_cap, compile_copies_executable_with_v2_trailer, compile_repeated_profile_flag_is_deduplicated, sign_emits_envelope_alongside_artifact, signed_manifest_records_fingerprint_only, unsigned_compile_stays_byte_identical, sign_input_validation_rejections, unsigned_recompile_removes_stale_envelope, sign_key_from_env, require_signature_flag_flows_to_manifest, envelope_write_failure_removes_artifact.
  3. Simple tests (single `let dir = tempfile::tempdir().expect("tempdir");` site): replace that one line with `let dir = ArtifactScratch::new();` — `dir` keeps the name and type changes from `TempDir` to `ArtifactScratch`; all existing `dir.path()`, `dir.join(...)` calls compile unchanged via the accessor and `Deref`. Rejection-path tests (expected exit 2) get the same treatment — no outcome classification.
  4. Multi-case tests with shadowed re-declarations of `dir` in one scope — `compile_rejects_external_assets_before_output` (sites ~135/151/164), `compile_rejects_invalid_utf8_and_oversize_payload` (~226/238), `compile_rejects_job_with_external_dependencies` (~278/305/331), `compile_rejects_forbidden_schemes_in_nested_uri_fields` (~914/934/955), `compile_rejects_forbidden_schemes_in_scatter_gather_endpoints` (~976/993/1014): wrap EACH case in its own inner block `{ let dir = ArtifactScratch::new(); <case body> }` so exactly one scratch is alive at a time (the previous scratch drops before the next `new()`; two live scratches in one thread deadlock on the static mutex). Preserve case order and assertions.
  5. `compile_rejects_path_escape_duplicate_and_invalid_name` (~1265): restructure to PER-CASE scoped scratches (holistic-review fix; the shared-scratch + routes-reset approach is dropped): each of the 6 cases lives in its own inner block `{ let dir = ArtifactScratch::new(); let proj = dir.path().join("proj"); std::fs::create_dir_all(&proj).expect("create proj dir"); <local fixture-setter>(&proj); reject(&proj, ...); }` — the local helpers (the `project`-style setter and `reject`) take `&Path` (was `&tempfile::TempDir`), the traversal/symlink fixtures they write next to the project (`proj.parent()`) land INSIDE the scratch and are RAII-cleaned, and no inter-case reset is needed (each case starts from a fresh scratch). The local `routes/` reset and its NotFound-only error handling are REMOVED. Assertions unchanged.
  6. `compile_without_config_does_not_discover_ambient_config` (~1220): its scratch binds as `let outer = ArtifactScratch::new();` (the test's own variable name), inner ambient-setup tempdirs that do NOT spawn compiles keep plain `tempfile::tempdir()` — only compile-spawning paths need the scratch; assert the same discovery-rejection behavior.
  7. Tests that run a compiled artifact after compiling (e.g. `compile_job_ignores_config_route_patterns` line ~437, site ~1366): the artifact lives inside the test's scratch for the whole body — no change beyond step 3.
  8. Do NOT change any assertion, expected exit code, stderr text, or helper `compile()`/`compile_full()`/`compile_with()` signatures (they already take `&Path`-coercible `dir: &Path` parameters — `&dir` coerces at those call sites).
- **Tests:**
  - `compile_writes_executable_with_valid_trailer` — setup: an `ArtifactScratch` bound as `dir`; action: run the existing test body unchanged; assert: existing assertions pass (exit 0, valid trailer); command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test compile_writes_executable_with_valid_trailer -- --exact`; expected: passes before and after (behavior-preserving migration).
  - `envelope_write_failure_removes_artifact` — setup: scratch dir with the `.sig` directory pre-created inside it; action: run the signed compile that expects exit 2; assert: existing assertions pass (exit 2, artifact removed, envelope temp cleaned); command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test envelope_write_failure_removes_artifact -- --exact`; expected: passes before and after.
  - `compile_rejects_external_assets_before_output` (a multi-case test) — setup: three inner-scoped scratches; action: existing three cases; assert: all three rejections still hold; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test compile_rejects_external_assets_before_output -- --exact`; expected: passes before and after.
  - Whole-suite regression — command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test`; expected: all 31 tests pass after the migration.
- **Acceptance:**
  - The whole-suite command exits 0.
  - `grep -c "ArtifactScratch::new" crates/camel-cli/tests/compile_command_test.rs` returns 31 (one binding per test; multi-case tests bind once per inner scope but the count is per `new()` call — record the actual count and justify any value >31 as the inner-scope pattern from step 4, with at most one scratch alive at a time per thread).
  - `grep -c "tempfile::tempdir()" crates/camel-cli/tests/compile_command_test.rs` returns 0.
  - `git -C <worktree> diff -- crates/camel-cli/tests/compile_command_test.rs` shows no changed assertion lines; permitted mechanical deltas are the scratch bindings, the inner-scope braces of steps 4–5, the `&Path` signature changes of step 5, and `mod common;`/import lines.
  - `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` exits 0.
- [x] 1.2

### Task 1.3: Migrate compile_asset_test to ArtifactScratch (18 compile-spawning tests)

- **Files:**
  - `crates/camel-cli/tests/compile_asset_test.rs` (modified)
- **Steps:**
  1. Add `mod common;` (not present today) and the `ArtifactScratch` import.
  2. Audit record (R2 audit for this suite): all 18 tests spawn `camel compile` through the `compile()` helper (line 48) or `compile_extra()` helper (line 61) or the inline `out4.bin` rejection compile (line ~593, inside `compile_rejects_beans_plugin_and_permissions_wasm_path` — rejection-path, scratch-bound like the rest): compile_embeds_tls_document_and_uri_param_assets, compile_pins_span_offsets_to_normalized_bytes, compile_collects_grpc_tls_uri_params, compile_collects_grpc_protofile_uri_param, compile_rejects_absolute_grpc_protofile, compile_collects_uri_scheme_and_sql_file_assets, compile_rejects_wasm_uri_operand, compile_rejects_beans_plugin_and_permissions_wasm_path, compile_registry_name_wasm_field_is_not_an_asset, compile_expands_static_dir_deterministically_and_fails_on_symlink, compile_nested_static_trees_dedupe_per_file, compile_rejects_asset_escape_missing_placeholder_and_secret, compile_dedupes_shared_asset_targets_with_alias_table, compile_mixed_context_declared_string_records_context_per_site, compile_max_payload_bytes_flag_moves_cap, compile_rejects_invalid_max_payload_bytes, artifact_mode_is_0700_with_secret_class_and_0755_without, compile_secret_embed_requires_opt_in_flag.
  3. Change the shared fixture factory: split `fn project() -> tempfile::TempDir` into `fn project_in(dir: &Path)` that `copy_tree`s `tests/fixtures/assets` into the GIVEN directory (same body, minus the tempdir creation), and delete `project()` (all 18 tests migrate; a dead helper would trip clippy `-D warnings`).
  4. Simple tests (one `let dir = project();` site): replace with
     ```rust
     let dir = ArtifactScratch::new();
     project_in(&dir);
     ```
     keeping `dir` semantics identical (`dir.path()` and deref calls unchanged).
  5. Multi-site note (corrected during review): the two `project()` sites at ~642 and ~728 belong to TWO different tests — compile_expands_static_dir_deterministically_and_fails_on_symlink (~642) and compile_nested_static_trees_dedupe_per_file (~728) — each with exactly ONE site, so both take the step-4 single-site pattern. The ONLY scoped migration in this suite is compile_rejects_asset_escape_missing_placeholder_and_secret (~778–863: six `project()` sites in one body): wrap EACH case in its own inner block `{ let dir = ArtifactScratch::new(); project_in(&dir); <case body> }` — one scratch alive at a time per thread (shadow-binding deadlock rule). Preserve case order and assertions.
  6. `compile_rejects_beans_plugin_and_permissions_wasm_path` calls `project()` at line ~534 and its inline `out4.bin` compile (~594) reuses the SAME `dir` — it gets ONE scratch via step 4's pattern (the inline compile's `current_dir(&dir)` site becomes `current_dir(dir.path())`). No second scratch.
  7. No assertion changes anywhere.
- **Tests:**
  - `compile_embeds_tls_document_and_uri_param_assets` — setup: scratch + `project_in`; action: existing body; assert: existing asset-entry assertions pass; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_asset_test compile_embeds_tls_document_and_uri_param_assets -- --exact`; expected: passes before and after.
  - `compile_rejects_beans_plugin_and_permissions_wasm_path` — setup: single scratch, fixtures copied in, rejection compile with `out4.bin` under it; action: existing body; assert: exit 2 + `!dir.path().join("out4.bin").exists()` still holds; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_asset_test compile_rejects_beans_plugin_and_permissions_wasm_path -- --exact`; expected: passes before and after.
  - `compile_rejects_asset_escape_missing_placeholder_and_secret` (a six-case test) — setup: six inner-scoped scratches; action: existing cases; assert: all six rejections hold; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_asset_test compile_rejects_asset_escape_missing_placeholder_and_secret -- --exact`; expected: passes before and after.
  - Whole-suite regression — command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_asset_test`; expected: all 18 pass.
- **Acceptance:**
  - The whole-suite command exits 0.
  - `grep -c "ArtifactScratch::new" crates/camel-cli/tests/compile_asset_test.rs` returns 18 or more (extra bindings only from the inner-scope pattern of step 5, one alive at a time); `grep -c "tempfile::tempdir()" crates/camel-cli/tests/compile_asset_test.rs` returns 0; `fn project(` no longer exists.
  - `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` exits 0.
- [x] 1.3

### Task 1.4: Migrate config_compile_parity and compiled_asset_manifest_test to ArtifactScratch (9 compile-spawning tests)

- **Files:**
  - `crates/camel-cli/tests/config_compile_parity.rs` (modified)
  - `crates/camel-cli/tests/compiled_asset_manifest_test.rs` (modified)
- **Steps:**
  1. In `config_compile_parity.rs`: add `mod common;` and the `ArtifactScratch` import.
  2. Audit record (R2 audit): the 8 compile-spawning tests spawn through `compile_with_profiles` (sole `CARGO_BIN_EXE_camel` site, line 91): compiled_artifact_resolved_config_production_golden, compiled_artifact_resolved_config_qa_golden, compile_partial_profile_absence_error_locked, compile_include_only_profile_rejected, compile_include_only_profile_defers_to_total_absence, compile_no_profiles_default_config_accepted, compile_mixed_profile_selection_accepted, compile_flat_config_include_profile_accepted. The other 7 tests in the file (`compile_rejects_root_known_scalar_beside_default`, `compile_rejects_root_known_table_beside_default`, `compile_accepts_root_routes_beside_default_unchanged`, `compile_rejects_near_miss_table_beside_selected_profile`, `compile_accepts_far_table_beside_selected_profile`, `compile_guard_needs_config_selection`, `parity_matrix_loader_vs_compile_same_disposition`) spawn no `camel` process and are NOT migrated; `guard_project()` (~line 347) KEEPS its `tempfile::tempdir()` (it serves those 7 non-spawning tests).
  3. In each of the 8 tests, replace `let dir = tempfile::tempdir().expect("tempdir");` with `let dir = ArtifactScratch::new();` (keeping `dir` as the artifact-output parent; `dir.path()` unchanged), no assertion changes. All 8 are single-scratch tests (no shadowed re-declarations).
  4. In `compiled_asset_manifest_test.rs`: add `mod common;` and the import; migrate the single test `artifact_manifest_prints_assets_without_boot` — it has TWO `tempfile::tempdir()` calls (`dir` for the compile workspace and `deploy` for the deploy copy): replace `dir` with one `ArtifactScratch` (`let dir = ArtifactScratch::new();`) and turn `deploy` into a subdirectory of it (`let deploy = dir.path().join("deploy"); std::fs::create_dir_all(&deploy).expect("create deploy dir");`), keeping every assertion identical (manifest JSON fields, boot-free exit 0, artifact bytes). The deploy copy lives inside the scratch so the whole-body footprint is scratch-bound.
- **Tests:**
  - `compiled_artifact_resolved_config_production_golden` — setup: scratch dir; action: compile with `--profile production`; assert: existing golden equality assertions pass; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test config_compile_parity compiled_artifact_resolved_config_production_golden -- --exact`; expected: passes before and after.
  - `artifact_manifest_prints_assets_without_boot` — setup: single scratch with compile workspace + deploy subdirectory; action: existing body; assert: manifest assertions and exit 0 hold; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_asset_manifest_test artifact_manifest_prints_assets_without_boot -- --exact`; expected: passes before and after.
  - Whole-suite regressions — commands: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test config_compile_parity` (all 15 pass: 8 migrated + 7 untouched) and `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_asset_manifest_test` (1 passes).
- **Acceptance:**
  - Both whole-suite commands exit 0.
  - `grep -c "ArtifactScratch::new" crates/camel-cli/tests/config_compile_parity.rs` returns 8; `grep -c "tempfile::tempdir()" crates/camel-cli/tests/config_compile_parity.rs` returns 1 (the `guard_project()` site, kept by design).
  - `grep -c "ArtifactScratch::new" crates/camel-cli/tests/compiled_asset_manifest_test.rs` returns 1; `grep -c "tempfile::tempdir()" crates/camel-cli/tests/compiled_asset_manifest_test.rs` returns 0.
  - `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` exits 0.
- [x] 1.4

### Task 1.5: Roundtrip fixture root switches to roomiest-fit

- **Files:**
  - `crates/camel-cli/tests/compiled_asset_roundtrip_test.rs` (modified)
- **Steps:**
  1. In `fixture_root()` (line 98), replace the first-qualifying-candidate loop with roomiest-above-requirement: iterate `candidates` (`std::env::temp_dir()`, workspace target — the existing list), keep candidates where `free_bytes(candidate) >= REQUIRED_ROOT_FREE`, and return the one with the maximum `free_bytes` value; earliest wins ties (strict `>` comparison while scanning). Keep the existing panic message text when nothing qualifies (`no fixture root has the required free space: need N bytes, candidates [list]` with the real requirement and candidate list).
  2. Change nothing else in the file (REQUIRED_ROOT_FREE stays `3 * 1024 * 1024 * 1024`; reaper, fixture, deploy logic untouched).
- **Tests:**
  - `fixture_root_roomiest_candidate` (new `#[cfg(test)]` test in the same file) — setup: none (pure logic over the pick); action: extract the candidate-scan into a small testable helper `fn pick_roomiest(candidates: &[PathBuf], required: u64, free_of: impl Fn(&Path) -> Option<u64>) -> Option<PathBuf>` and have `fixture_root()` call it; test it with an injected free-space function where the second candidate has more free space, then reversed; assert: roomier candidate wins in both orders, tie keeps the earliest, below-requirement candidates are skipped, and `None` is returned when nothing qualifies; command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_asset_roundtrip_test fixture_root_roomiest_candidate -- --exact`; expected: fails to compile before Task 1.5 (helper does not exist), passes after.
  - Whole-suite regression — command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_asset_roundtrip_test`; expected: all tests pass (behavior-preserving unless the roomier candidate actually differs, which is the intended change).
- **Acceptance:**
  - Both commands exit 0.
  - `git diff -- crates/camel-cli/tests/compiled_asset_roundtrip_test.rs` touches only `fixture_root()` + the new helper/test.
  - `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` exits 0.
- [x] 1.5

### Task 1.6: Document the scratch discipline and budgets

- **Files:**
  - `AGENTS.md` (modified — the `camel-cli` lane row comment inside `## COMPONENT LANES` only)
  - `crates/camel-cli/CONTEXT.md` (modified — harness section)
- **Steps:**
  1. In `AGENTS.md`, extend the existing `camel-cli` lane row comment (the `# --- camel-cli: declared deliberately (mission 601)...` block) by two lines: compile-spawning tests hold an `ArtifactScratch` (`camel-cli-scratch-<pid>-*` under TMPDIR, one writer per test binary, dead-PID sweep at first use) and the measured budgets (ext4 TMPDIR peak ≤ 1 GiB with a roomier target dir; ntfs3 total harness-owned ≤ 8 GiB).
  2. In `crates/camel-cli/CONTEXT.md`, add a short "Integration-test scratch discipline" paragraph to the existing test-harness section (or the end of the file if none): `ArtifactScratch` in `tests/common/mod.rs`, mutex-serialised per test binary, drop order (directory before guard), the `camel-cli-scratch-<pid>-*` prefix sweep (ESRCH-only), and that residue in an abandoned fresh TMPDIR is the TMPDIR owner's responsibility (documented, not engineered).
  3. Keep both notes under 15 lines total; no ADR, no `.github/`, no `.opencode/` edits.
- **Tests:**
  - None (docs-only). Verify with: `cargo xtask lint-context-citations` and `cargo xtask lint-doc-links`; expected: both exit 0 before and after.
- **Acceptance:**
  - Both lint commands exit 0.
  - `git diff -- AGENTS.md` is confined to the lane-row comment block; `git diff -- crates/camel-cli/CONTEXT.md` adds only the documented paragraph.
- [x] 1.6

### Task 1.7: Park evidence — lane runs, peaks, SIGKILL probe (conductor-executed)

- **Files:**
  - `/home/kenny/dev/rust-camel/.opencode/fleet/inbox/cli-tmpdir-footprint-parked.json` (modified — the mission park, outside the repo tree)
  - `/home/shared/tmp/cli-tmpdir-footprint/baseline-lane-1s.log`, `peak-1s.log`, `lane-ext4.log`, `peak-ext4.log`, `lane-ntfs3.log`, `peak-ntfs3.log`, `sigkill-probe.log` (new evidence files)
- **Steps (executed by the conductor after all implementation tasks are checked off, per design.md Measurement; no worker subagent):**
  1. Baseline (pre-change code): 1 s-sampler lane run with `TMPDIR=/home/shared/tmp/cli-tmpdir-footprint/tmp-baseline-1s` — already recorded in `baseline-lane-1s.log` / `peak-1s.log` (same du procedure, 1 s cadence, max-of-samples).
  2. Wait until missions 720 and 722 have cleared their gate sweeps (check fleet inbox parks / running `gates-*` units), then run the lane twice with the post-change code: `TMPDIR=/tmp` (ext4) and `TMPDIR=/home/shared/tmp` (ntfs3), each with its own fresh empty TMPDIR subdirectory, 1 s du sampler, `CARGO_TARGET_DIR=/home/shared/tmp/cli-tmpdir-footprint/target`, `SCCACHE_CACHE_SIZE=12G`; record exit codes and sampler maxima in `lane-ext4.log` / `peak-ext4.log` / `lane-ntfs3.log` / `peak-ntfs3.log`.
  3. SIGKILL probe: under a DEDICATED probe TMPDIR (used for both the killed run and the cleanup run, so du measures only this probe), start `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compile_command_test`; poll until a `camel-cli-scratch-*` directory exists there, then SIGKILL the running test binary; record `du -s` of the probe TMPDIR immediately before the run and after the kill+cleanup; run `compiled_asset_manifest_test` once under the SAME probe TMPDIR (a migrated suite whose `ArtifactScratch::new()` fires the startup sweep); assert no `camel-cli-scratch-<deadpid>-*` remains there and the probe TMPDIR du is within 100 MiB of its pre-run level; record everything in `sigkill-probe.log`.
  4. Update the park JSON with: before/after peaks, both lane exit codes, the SIGKILL probe transcript, the gate table, and the final artifact hash; then delete `/home/shared/tmp/cli-tmpdir-footprint/target` (mission Disk directive).
- **Tests:**
  - None (measurement evidence). Assertions are the budgets themselves: ext4 TMPDIR peak ≤ 1 GiB; ntfs3 lane green with total harness-owned bytes ≤ 8 GiB; SIGKILL residue absent and `du` within 100 MiB.
- **Acceptance:**
  - ext4 lane exit 0 with sampler max ≤ 1 GiB; ntfs3 lane exit 0 with harness-owned bytes ≤ 8 GiB; SIGKILL probe shows zero `camel-cli-scratch-<deadpid>-*` residue and `du` within 100 MiB; park JSON updated; target directory deleted.
- [x] 1.7
