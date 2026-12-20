# Tasks: compile-default-profile-semantics

Tests-only change (decision B, blessed spec): lock the `--profile default` semantics of `camel compile` in `camel-cli`. No production-logic edits anywhere; every diff hunk must live inside `#[cfg(test)]` code or a `tests/` file.

## crates/camel-cli (integration tests)

### Task 1.1: Lock `--profile default` self-selection end to end

**Files:**
- `crates/camel-cli/tests/compile_command_test.rs` (modified)

**Steps:**
0. Record the task-start baseline: `BASELINE=$(git -C <wt> rev-parse HEAD)` and `git -C <wt> status --short` (crate paths must be clean; untracked `openspec/changes/<change>/` bookkeeping may exist and is excluded from every acceptance check below).
1. In `tests/compile_command_test.rs`, immediately after the existing `compile_repeated_profile_flag_is_deduplicated` test (the profile-fragment section of the file), add the two test functions below with doc comments citing bd `rc-qn1ku` and blessed decision (B) (tests-only lock; runtime accepts `CAMEL_PROFILE=default` as a selection no-op — camel-config `apply_profile` :3537-3553 → camel-dsl `select_profile_sections` :100-122).
2. Reuse the existing harness only: `ArtifactScratch`, `ROUTE_DOC`, `compile_full`, `decode_v2`, `stderr_of`. Reference `toml` and `camel_dsl` by fully-qualified paths (both are already linked into this package's tests — `config_compile_parity.rs` uses them). Do not add new `use` imports for them; do not touch any helper or production file.
3. Run the suite: `CARGO_TARGET_DIR=/home/shared/tmp/compile-default-profile-semantics/target TMPDIR=/home/shared/tmp cargo test -p camel-cli --test compile_command_test` from the worktree root.
4. Run `cargo fmt --check --all` and `cargo clippy -p camel-cli --all-targets -- -D warnings` with the same env; fix any findings in the new test code only.

Test A — `compile_default_profile_self_selection_is_locked`:
- setup: `ArtifactScratch` dir `root`; write `Camel.toml` with content `CONFIG`:
  `[default]\nlog_level = "info"\ntimeout_ms = 30000\n[prod]\nlog_level = "warn"\n`;
  write `app.yaml` with `ROUTE_DOC`.
- act: `compile_full(root, "app.yaml", "app.bin", None, Some("Camel.toml"), &["default"])`.
- assert, in order:
  a. exit code `Some(0)` (failure context: `stderr_of(&output)`);
  b. read `app.bin`, `decode_v2` → store;
  c. profile-kind entries: filter `store.index.entries` by `e.kind.as_str() == "profile"` → exactly `vec!["default.profile.toml"]`;
  d. `store.read_text("default.profile.toml")` is `Some` (returns `Option<&str>` — camel-dsl embedded_store.rs:801); its first line is exactly `[default]`;
  e. parse the fragment bytes with `toml::from_str::<toml::Value>` → it equals a `toml::Value::Table` mapping exactly one key `"default"` to the parsed `CONFIG`'s `["default"]` table (parse `CONFIG` with `toml::from_str::<toml::Value>`, take `value["default"].clone()`, build the wrapper) — content duplication locked, source formatting irrelevant;
  f. `store.index.config_references` contains exactly one occurrence of `"default.profile.toml"`.

Test B — `compile_default_profile_resolves_like_no_profile`:
- setup: fresh `ArtifactScratch`; same `CONFIG` in `Camel.toml`; `ROUTE_DOC` in `app.yaml`.
- act: compile `with.bin` via `compile_full(root, "app.yaml", "with.bin", None, Some("Camel.toml"), &["default"])` and `without.bin` via `compile_full(root, "app.yaml", "without.bin", None, Some("Camel.toml"), &[])`; both must exit `Some(0)`.
- assert: decode both stores; run `camel_dsl::discover_virtual_store(&store, &|_: &str| -> Option<String> { None }).expect("runtime discovery")` on each (the `config_compile_parity.rs` seam); the two resulting `config` TOML values are EQUAL (`assert_eq!` on the values) — the resolved root IS the `[default]` content, no `default` wrapper key (`select_profile_sections` sets `*value = base`; see golden `no_profiles_resolved.toml`); both retain at the ROOT `config["log_level"] == toml::Value::String("info".into())` (known `[default]`-carried fixture value survives both resolutions). Equal resolved configuration — NOT equal artifact bytes (`with.bin` additionally embeds the fragment). Negatively: `without.bin` has ZERO profile-kind entries and its `config_references` contain NO `"default.profile.toml"` (locks design.md:14 — the compiler must not embed the fragment without the flag).

**Tests:** (executable spec)
- `compile_default_profile_self_selection_is_locked`: as Test A above → asserts a–f.
- `compile_default_profile_resolves_like_no_profile`: as Test B above → equal resolved configs + retained `log_level = "info"`.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/compile-default-profile-semantics/target TMPDIR=/home/shared/tmp cargo test -p camel-cli --test compile_command_test compile_default_profile -- --nocapture` (worktree root). MUST report EXACTLY `2 passed` and `0 failed` — exit 0 alone is insufficient (a filter matching nothing also exits 0).
- expected: BOTH PASS on first run — these are characterization tests of already-shipped behavior (decision B = no production change). If an assertion FAILS against the real compiler (observed behavior mismatch): STOP and report `probe-contradiction: <failed assertion>` — do NOT change production code to make them pass, do NOT weaken the assertion. Build or infrastructure failures are ordinary engineering problems, not probe contradictions.

**Acceptance:**
- The focused run `CARGO_TARGET_DIR=/home/shared/tmp/compile-default-profile-semantics/target TMPDIR=/home/shared/tmp cargo test -p camel-cli --test compile_command_test compile_default_profile` reports EXACTLY `2 passed` and `0 failed` (exit 0 alone is insufficient — a filter that matches nothing also exits 0).
- `cargo test -p camel-cli --test compile_command_test` exits 0 (full suite — including `compile_repeated_profile_flag_is_deduplicated` — stays green).
- `cargo test -p camel-cli --test config_compile_parity` exits 0 (locks the promised regressions: `--profile production`/`qa` compile goldens, include-only rejection, empty-profiles guard).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- Relative to the step-0 baseline: `git -C <wt> status --short` (repo-wide, untracked included) differs from the baseline listing ONLY by `M crates/camel-cli/tests/compile_command_test.rs` (plus the explicitly-excluded untracked `openspec/changes/<change>/` bookkeeping) — no staged, unstaged, or untracked changes anywhere else. Hunk check uses the recorded commit: `git -C <wt> diff "$BASELINE" --stat` shows exactly that one file.

- [x] 1.1

## crates/camel-cli (unit test)

### Task 1.2: Lock `validate_profile_name` accepts `default`

**Files:**
- `crates/camel-cli/src/compile/sources.rs` (modified — `#[cfg(test)]` module only)

**Steps:**
0. Record the task-start baseline: `BASELINE=$(git -C <wt> rev-parse HEAD)` and `git -C <wt> status --short` (crate paths must be clean — task 1.1's diff is committed by the conductor before this task starts; untracked `openspec/changes/<change>/` bookkeeping may exist and is excluded from the acceptance checks).
1. In the `#[cfg(test)] mod tests` of `crates/camel-cli/src/compile/sources.rs`, directly after `validate_profile_name_rejects_path_shapes`, add:
   ```rust
   /// rc-qn1ku (decision B): "default" is a valid profile name — the
   /// self-referential selection stays accepted. Reserving it (option A)
   /// was rejected: camel-config `apply_profile` accepts CAMEL_PROFILE=default
   /// (selection no-op), so a CLI-only reservation would break parity.
   #[test]
   fn validate_profile_name_accepts_default() {
       assert_eq!(validate_profile_name("default"), Ok(()));
   }
   ```
2. Run: `CARGO_TARGET_DIR=/home/shared/tmp/compile-default-profile-semantics/target cargo test -p camel-cli --lib compile::` from the worktree root.
3. Run `cargo fmt --check --all` and `cargo clippy -p camel-cli --all-targets -- -D warnings` with the same env; fix findings in the new test only.

**Tests:** (executable spec)
- `validate_profile_name_accepts_default`: no setup → call `validate_profile_name("default")` → assert `Ok(())`.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/compile-default-profile-semantics/target cargo test -p camel-cli --lib validate_profile_name_accepts_default` (bare-name filter — matches the real path `compile::sources::tests::validate_profile_name_accepts_default`; a module-path filter like `compile::tests::` would match nothing and exit 0 vacuously). MUST report EXACTLY `1 passed` and `0 failed` — exit 0 alone is insufficient.
- expected: PASS on first run (characterization test of existing validator behavior). If the assertion FAILS against the real validator (observed behavior mismatch): STOP and report `probe-contradiction: <failed assertion>` — do NOT edit `validate_profile_name` or any production code, do NOT weaken the assertion. Build or infrastructure failures are ordinary engineering problems, not probe contradictions.

**Acceptance:**
- `cargo test -p camel-cli --lib compile::` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- Relative to the step-0 baseline: `git -C <wt> status --short` (repo-wide, untracked included) differs from the baseline listing ONLY by `M crates/camel-cli/src/compile/sources.rs` (plus excluded `openspec/changes/<change>/` bookkeeping), and `git -C <wt> diff "$BASELINE" -- crates/camel-cli/src/compile/sources.rs` (the RECORDED commit — covers staged, unstaged, and any intermediate commits, so a later commit cannot hide changes) touches ONLY the `#[cfg(test)] mod tests` block (no changes to `validate_profile_name` or any other fn).

- [x] 1.2
