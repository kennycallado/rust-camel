# Tasks: bridge-suite-selector-unset

Single phase (design.md §Phases). All tasks land in `crates/camel-test` + this change dir. Worker contract per task: run the task's Acceptance commands inside the worktree with `CARGO_TARGET_DIR=/home/shared/tmp/bridge-suite-selector-unset/target`; fix everything they surface.

## camel-test decision core

### Task 1.1: Pure gating decision module in the library

**Files:**
- `crates/camel-test/src/bridge_gating.rs` (new)
- `crates/camel-test/src/lib.rs` (modified)

**Steps:**
1. Create `crates/camel-test/src/bridge_gating.rs`, std-only, no feature gate, every public item documented (rustdoc, no placeholder docs): `pub enum SelectorState { Set, Unset }`, `pub enum NativePresence { Present, Absent }`, `pub enum GateDecision { Run, Skip }` (all `#[derive(Debug, Clone, Copy, PartialEq, Eq)]`), and `#[must_use] pub fn suite_gate_decision(selector: SelectorState, native: NativePresence) -> GateDecision` (`#[must_use]` per ADR-0091 — dropping the decision is a bug) returning `Run` iff `selector == SelectorState::Set || native == NativePresence::Present`, else `Skip`. Add a doc comment on the module stating the contract: pure, no env/filesystem access, one rule for all six gated bridge suites, and cite the blessed spec requirement "Uniform suite gate decision" of the `camel-test-bridge-suite-gating` capability (delta at `specs/camel-test-bridge-suite-gating/` before archive, `openspec/specs/camel-test-bridge-suite-gating/` after).
2. Register `pub mod bridge_gating;` in `crates/camel-test/src/lib.rs` next to the other public modules, with a one-line doc comment.
3. Add `#[cfg(test)] mod tests` inside `bridge_gating.rs` with the four decision-table tests below plus `decision_is_copy_and_eq`: a `#[test]` that moves a `GateDecision` into a closure and asserts the moved copy still compares `==` to the original (compile-time proof of `Copy` + runtime proof of `Eq`).

**Tests:**
- `set_present_runs`: `suite_gate_decision(SelectorState::Set, NativePresence::Present)` → assert `== GateDecision::Run`.
- `set_absent_runs`: `suite_gate_decision(SelectorState::Set, NativePresence::Absent)` → assert `== GateDecision::Run`.
- `unset_present_runs`: `suite_gate_decision(SelectorState::Unset, NativePresence::Present)` → assert `== GateDecision::Run`.
- `unset_absent_skips`: `suite_gate_decision(SelectorState::Unset, NativePresence::Absent)` → assert `== GateDecision::Skip`.
- `decision_is_copy_and_eq`: move a `GateDecision` through a closure → assert the moved value still `==` the original.
- command: `cargo test -p camel-test --lib bridge_gating`
- expected: compile failure before Task 1.1 (module missing), all five tests green after.

**Acceptance:**
- `cargo test -p camel-test --lib` exits 0.
- `cargo clippy -p camel-test --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-test` exits 0.
- `RUSTFLAGS='--warn missing_docs' cargo check -p camel-test --message-format=json` emits zero `missing_docs` diagnostics located in `crates/camel-test/src/bridge_gating.rs` (single-invocation RUSTFLAGS, per AGENTS.md; `lint-missing-docs-ratchet` has no camel-test baseline and would not scan this file).
- `cargo xtask lint-unwrap` exits 0 (Task 1.1 is the only task adding a `src/` file, which is what that lint scans).

- [x] 1.1

## camel-test support helpers

### Task 2.1: Worktree-native fallback and root-injectable inner variants in `xml_bridge.rs`

**Files:**
- `crates/camel-test/tests/support/xml_bridge.rs` (modified)

**Steps:**
1. Add three `pub` inner variants (the file already carries `#![allow(dead_code)]`; keep signatures exactly as below — later tasks and the dedicated test target call them by these names):
   - `pub fn resolve_xml_bridge_binary_from_root(root: Option<&std::path::Path>) -> Option<PathBuf>`
   - `pub fn require_xml_bridge_binary_from_root(root: Option<&std::path::Path>) -> PathBuf`
   - `pub fn require_worktree_native_bridge_from_root(root: Option<&std::path::Path>) -> PathBuf`
   Each derives `native` as `root.map(|r| r.join("bridges/xml/build/native/xml-bridge"))`.
2. `resolve_xml_bridge_binary_from_root`: read the selector with `std::env::var(ENV_CAMEL)`; `Ok(v)` → build `PathBuf`; if not an existing file panic naming `ENV_CAMEL` and the offending value (same style as `support/cxf.rs::selector_file`; no fallback) — this retires the old silent-`None`-on-invalid contract so `None` uniquely means unset-and-absent; `Err(NotPresent)` → return `Some(native)` when `native` is an existing file, else `None`; `Err(NotUnicode(_))` → panic naming `ENV_CAMEL` and stating the value is non-Unicode. Never consult `ENV_ALIAS`.
3. `require_xml_bridge_binary_from_root`: same selector order; `Ok(v)` → existing-file assert (panic naming selector + value on failure) then the path; `NotPresent` → return `native` when it is an existing file, else the existing provisioning panic (names `ENV_CAMEL`, `cargo xtask build-xml-bridge`, the export command); `NotUnicode` → panic naming the variable and the non-Unicode value (never "is not set").
4. `require_worktree_native_bridge_from_root`: `root: None` → the existing "cannot locate the workspace root" panic (unchanged public behavior). With a root: evaluate the selector FIRST (per design.md §Approach, helper changes: "a set selector is evaluated before the native-absent check"; spec requirement "Set selector is authoritative") — `Ok(v)`: non-existing → panic naming selector + value; existing → `std::fs::canonicalize` both the override and `native`, assert equal (panic naming `ENV_CAMEL` and both paths) then return `native`; `NotPresent` → if `native` is an existing file return it (new fallback), else the native-absent panic with the build hint; `NotUnicode` → panic naming the variable and the non-Unicode value.
5. Rewrite the public wrappers as thin delegates: `resolve_xml_bridge_binary()` → `_from_root(find_workspace_root().as_deref())`; `require_xml_bridge_binary()` likewise; `require_worktree_native_bridge()` keeps its root-not-found `unwrap_or_else` panic then delegates with `Some(root)`. Public signatures unchanged.
6. Rewrite the module-level doc and the per-fn docs: selector authoritative (invalid = hard failure naming the value, never skip, never fallback), worktree-native fallback in the unset branch, dependency on the `camel-bridge` resolution order (env override → workspace build → cache → download, canon `bridge-binary-resolution`), the stale-binary trade-off of the unset-state fallback, and that 528's "hard failure without SKIP" outcome is superseded (rc-h23d0). Fix the four stale panic-message tails: the "(or unset it to skip…)" tails in the require paths at `xml_bridge.rs:49` and `:58` (wrong in states where unsetting does not skip) and the "Re-run with … set" hints at `:133` and `:162`; the `xml_bridge_binary_or_skip` tails at `:81` and `:97` (mtls per-case skip) are correct and stay unchanged.
7. Message contract for all new/rewritten panics (pinned for Task 4.1's assertions): every invalid-selector message names the exact variable name and renders the offending value with `{value:?}` (debug-escaped, quoted — an invalid-UTF-8 value appears losslessly); the non-Unicode messages contain the substring `non-Unicode`; the native-absent panics of both require helpers name `ENV_CAMEL`, `cargo xtask build-xml-bridge`, and the export instruction (spec requirement "Worktree-native fallback in the unset branch", scenario "Unset and native-absent keeps the provisioning panic").

**Tests:**
- `support_helpers_still_compile`: command `cargo test -p camel-test --features integration-tests --no-run`; expected: green before (pure refactor point) and after; behavioral pinning is Task 4.1's executable specs (listed there in full).
- `xslt_suite_unset_skips`: setup — selectors `CAMEL_XML_BRIDGE_BINARY_PATH` and `XML_BRIDGE_PATH` unset (`env -u`), no `bridges/xml/build/native/xml-bridge` in the worktree → action — `cargo test -p camel-test --features integration-tests --test xml_bridge_xslt_test` → assert exit code 0 and stderr contains exactly one `SKIP xml_bridge_xslt_test:` line; expected: green before and after (regression guard on gate wiring).

**Acceptance:**
- `cargo test -p camel-test --features integration-tests --no-run` exits 0.
- `cargo clippy -p camel-test --features integration-tests --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-test` exits 0.
- `grep -nE '\.unwrap\(\)' crates/camel-test/tests/support/xml_bridge.rs` prints nothing (`lint-unwrap` scans `src/` files only and is blind to `tests/support/`).

- [x] 2.1

### Task 3.1: Gate delegation, skip-line text, and doc drift

**Files:**
- `crates/camel-test/tests/support/bridge_skip.rs` (modified)
- `crates/camel-test/tests/xml_bridge_xj_test.rs` (modified)
- `crates/camel-test/tests/xml_bridge_xslt_test.rs` (modified)
- `crates/camel-test/tests/xml_bridge_validator_test.rs` (modified)
- `crates/camel-test/README.md` (modified)

**Steps:**
1. In `bridge_skip.rs`: both gate fns map their env reads onto `SelectorState`/`NativePresence` (cxf: either selector set → `SelectorState::Set`) and return `camel_test::bridge_gating::suite_gate_decision(selector, native) == GateDecision::Run`, replacing the hand-rolled `if` chains; keep the one-line `SKIP` diagnostics. Rewrite the SKIP text: name the selector variable(s), the family's provisioning command (`cargo xtask build-xml-bridge`, resp. `cargo xtask build-cxf-bridge`), the export instruction, and drop the wrong "(unset it to skip)" tail (unsetting does not skip when a native build exists) — replace with "the suite skips only while no worktree-native build exists". Update the module doc and both fn docs to the uniform rule (run on selector set OR native present; skip only when both absent; set-but-invalid selector reaches the require helpers and fails hard).
2. Suite header docs in `xml_bridge_xj_test.rs`, `xml_bridge_xslt_test.rs`, `xml_bridge_validator_test.rs`: remove the dead `XML_BRIDGE_PATH` alias mentions, replace the stale `cd bridges/xml && ./build-native.sh` provisioning hint (`xml_bridge_xslt_test.rs:5` and siblings) with `cargo xtask build-xml-bridge`, and add one line documenting the unset-state auto-resolution: with the selector unset, the suite runs against `bridges/xml/build/native/xml-bridge` when present (built by `cargo xtask build-xml-bridge`) and skips with one line when absent.
3. Update the stale inline comment at `xml_bridge_validator_test.rs:322-323` ("Requires CAMEL_XML_BRIDGE_BINARY_PATH (set by the test runner)…") to state the new contract: the selector is honored first when set; when unset and the worktree-native build exists, the component resolves that build via the `camel-bridge` order (env → workspace build → cache → download).
4. README.md: rewrite the "Semantics of `CAMEL_XML_BRIDGE_BINARY_PATH`" section — BOTH the prose (lines ~103-106 still say the xj/xslt suites "fail loudly when it is unset — unsetting the variable is not a general skip switch", which contradicts the new table) AND the outcome table (~110-113, which has no `mtls_bridge_test` row) — replacing them with the qualified four-state table from proposal.md (row 1 carrying the charset probe / xerces same-file qualification); keep the mtls per-case env-only skip behavior unchanged but reword the "Only `mtls_bridge_test`'s two tests …" sentence (the "Only" contradicts the new table's SKIP rows, which now cover all six suites when unprovisioned), and state that the xml helpers honor no `XML_BRIDGE_PATH` alias while cxf keeps its alias.

**Tests:**
- `skip_line_names_provisioning`: setup — selectors unset, no native build → action — `cargo test -p camel-test --features integration-tests --test xml_bridge_xslt_test` → assert exit 0, exactly one `SKIP` line, the line contains `cargo xtask build-xml-bridge`, the `export CAMEL_XML_BRIDGE_BINARY_PATH=` instruction, and does NOT contain "(unset it to skip)"; expected: fails before (old tail present), green after.
- `gate_delegation_compiles`: command `cargo test -p camel-test --features integration-tests --no-run`; expected: green after (the gates now consume the Task 1.1 core).

**Acceptance:**
- `cargo test -p camel-test --features integration-tests --no-run` exits 0.
- `cargo clippy -p camel-test --features integration-tests --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-test` exits 0.

- [x] 3.1

## camel-test decision test target

### Task 4.1: Dedicated wrapper test target `bridge_gating_support_test`

**Files:**
- `crates/camel-test/tests/bridge_gating_support_test.rs` (new)

**Steps:**
1. Create the target starting with `#![cfg(feature = "integration-tests")]` and `mod support;` (required: `support::xml_bridge` is feature-gated at `tests/support/mod.rs:149`). Do NOT invent a local env guard: use the canonical `camel_component_api::test_support::EnvGuard` (already a dependency: `camel-test/Cargo.toml:19` enables `test-support`; edition 2024 makes raw `set_var` unsafe and the guard owns the SAFETY) — `EnvGuard::remove(support::xml_bridge::ENV_CAMEL)` for unset-state tests, `EnvGuard::set(key, value)` for set-state, `EnvGuard::acquire()` + `and_set` for the non-Unicode case via `std::os::unix::ffi::OsStrExt::from_bytes`. EVERY test that reads env — including the two gate tests, whose `*_suite_may_run` internals do `var_os` — is covered by the process-wide lock, held through exactly ONE holder per test: a test that sets or removes the selector uses an `EnvGuard` (`EnvGuard::remove` / `set` / `acquire`), which owns the lock for its lifetime — NEVER also call `env_lock()` in that test: the lock is non-reentrant (`env.rs:22-26`) and a second acquisition on the same thread deadlocks forever (libtest has no timeout). Bare `let _lock = camel_component_api::test_support::env_lock();` (returns the `MutexGuard` directly; poisoning is resumed internally, it cannot fail) is only for a test that reads env without mutating. This serializes mutating and reading tests on parallel harness threads. This keeps `cargo xtask lint-no-env-mutation-unguarded` green with no ledger entry.
2. Tempdir fixture: each test builds a fake workspace root with `tempfile::TempDir`; each test that needs the native file creates `bridges/xml/build/native/xml-bridge` as a regular file inside it (never touch real repo paths); pass `Some(root.path())` / `None` into the `*_from_root` variants from Task 2.1.
3. Panic-message assertions: `#[should_panic(expected = …)]` only where a plain substring suffices; for value-containment and NEGATIVE assertions (e.g. "does NOT contain `is not set`") wrap the call in `std::panic::catch_unwind`, downcast the payload to `&str`/`String`, and assert the exact substrings named below (per Task 2.1 step 7's message contract, values are debug-escaped/quoted).
4. Keep the whole target free of Docker, network, and real bridge binaries.

**Tests:**
- `resolve_unset_falls_back_to_native`: setup — tempdir root with fake native file, selector unset via `EnvGuard::remove` → action — `support::xml_bridge::resolve_xml_bridge_binary_from_root(Some(root.path()))` → assert `Some(path)` and `path == root.path().join("bridges/xml/build/native/xml-bridge")`.
- `require_unset_falls_back_to_native`: same setup → `require_xml_bridge_binary_from_root(Some(root.path()))` → assert returns exactly the fake native path.
- `require_native_unset_falls_back_to_native` (I-1, the bd fix itself): tempdir root WITH the fake native file, selector unset via `EnvGuard::remove` → `require_worktree_native_bridge_from_root(Some(root.path()))` → assert returns exactly `root.path().join("bridges/xml/build/native/xml-bridge")`.
- `require_set_to_native_returns_native` (M-7, positive same-file cell): selector set via `EnvGuard::set` to the fake native path itself → `require_worktree_native_bridge_from_root(Some(root.path()))` → assert returns that same path without panicking.
- `require_unset_native_absent_panics_naming_selector` (M-1): selector unset, tempdir root WITHOUT the native file → `catch_unwind` of `require_xml_bridge_binary_from_root(Some(root.path()))` → payload contains `CAMEL_XML_BRIDGE_BINARY_PATH` and `cargo xtask build-xml-bridge`.
- `resolve_set_invalid_panics_naming_value`: selector `EnvGuard::set` to `/nonexistent/xml-bridge` → `catch_unwind(|| resolve_xml_bridge_binary_from_root(Some(root.path())))` → payload contains `CAMEL_XML_BRIDGE_BINARY_PATH` and the quoted value `"/nonexistent/xml-bridge"`.
- `require_set_invalid_panics_even_when_native_absent` (selector-first clause of design.md §Approach / spec "Set selector is authoritative"): selector set to a nonexistent path via guard, tempdir root WITHOUT the native file → `catch_unwind` of `require_worktree_native_bridge_from_root(Some(root.path()))` → payload contains `CAMEL_XML_BRIDGE_BINARY_PATH` and the quoted offending value (selector evaluated before the native-absent check).
- `require_unset_native_absent_panics_with_build_hint`: selector unset via guard, tempdir root WITHOUT the native file → `catch_unwind` of `require_worktree_native_bridge_from_root(Some(root.path()))` → payload contains `bridges/xml/build/native/xml-bridge`, `cargo xtask build-xml-bridge`, and `CAMEL_XML_BRIDGE_BINARY_PATH` (`catch_unwind` only — the two cannot combine: the inner `catch_unwind` swallows the panic before it reaches the harness, so a `#[should_panic]` attribute would fail the test with "did not panic").
- `require_rejects_non_native_selector`: selector set to an existing tempdir file that is NOT the fake native → `catch_unwind` of `require_worktree_native_bridge_from_root(Some(root.path()))` → payload contains `CAMEL_XML_BRIDGE_BINARY_PATH` and BOTH path strings (override and native).
- `require_reports_non_unicode_selector`: tempdir root WITH the fake native file, selector set via `EnvGuard::acquire()` + `and_set(ENV_CAMEL, OsStr::from_bytes(&[0xFF]))` → `catch_unwind` of `require_xml_bridge_binary_from_root(Some(root.path()))` → payload contains `non-Unicode`, `CAMEL_XML_BRIDGE_BINARY_PATH`, and the rendered value `\xFF`, and does NOT contain `is not set`.
- `resolve_reports_non_unicode_selector`: same input and mechanism on `resolve_xml_bridge_binary_from_root(Some(root.path()))` → payload contains `non-Unicode`, `CAMEL_XML_BRIDGE_BINARY_PATH`, and `\xFF` (no silent `None`, no "is not set").
- `require_native_reports_non_unicode_selector` (I-2 — the helper that misreports today at `xml_bridge.rs:159-167`): tempdir root WITH the fake native file (a misrouted `NotUnicode` would then silently return the native path instead of panicking), selector via `EnvGuard::acquire()` + `and_set(ENV_CAMEL, OsStr::from_bytes(&[0xFF]))` → `catch_unwind` of `require_worktree_native_bridge_from_root(Some(root.path()))` → payload contains `non-Unicode`, `CAMEL_XML_BRIDGE_BINARY_PATH`, and `\xFF`; does NOT contain `is not set`.
- `resolve_unset_native_absent_is_none`: selector unset, `root: None` → `resolve_xml_bridge_binary_from_root(None)` → assert `== None`.
- `gate_runs_on_set_selector`: selector set to the fake native path via `EnvGuard::set` (the guard holds the process-wide lock) → `support::bridge_skip::xml_bridge_suite_may_run("bridge_gating_support_test")` → assert `true`. Traceability note (per spec Req 1 "wrapper mapping"): the unset+native-present→`Run` gate cell has no repeatable in-target test because the gates read the real worktree root via `find_workspace_root()`; that cell is pinned once by Task 5.1 step 3 and always by the lib decision table (Task 1.1).
- `cxf_gate_runs_on_alias_only`: ONE guard — `let mut g = EnvGuard::acquire(); g.and_remove(support::cxf::ENV_CAMEL).and_set(support::cxf::ENV_ALIAS, fake_native_path.as_os_str());` where `fake_native_path` is the tempdir-rooted fake native file path, (ENV_LOCK is non-reentrant: two live guards on one thread deadlock, and env.rs forbids a second guard — use the chained mutators) → `support::bridge_skip::cxf_bridge_suite_may_run("bridge_gating_support_test")` → assert `true`.
- command: `cargo test -p camel-test --features integration-tests --test bridge_gating_support_test`
- expected: compile failure before Task 4.1, all listed tests green after.

**Acceptance:**
- The command above exits 0.
- `cargo xtask lint-no-env-mutation-unguarded` exits 0.
- `cargo clippy -p camel-test --features integration-tests --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-test` exits 0.

- [x] 4.1

## Evidence and validation

### Task 5.1: Suite-level evidence capture and spec validation

**Files:**
- `openspec/changes/bridge-suite-selector-unset/evidence.md` (new)

**Steps:**
1. Run with ALL FOUR selectors forced unset — prefix every evidence command with `env -u CAMEL_XML_BRIDGE_BINARY_PATH -u XML_BRIDGE_PATH -u CAMEL_CXF_BRIDGE_BINARY_PATH -u CXF_BRIDGE_PATH` (the cxf gate reads the two cxf variables; unsetting only the xml pair relies on ambient luck): first assert the setup preconditions `[ ! -e bridges/xml/build/native/xml-bridge ]` and `[ ! -e bridges/cxf/build/native/cxf-bridge ]`; then run `cargo test -p camel-test --features integration-tests --test xml_bridge_xj_test` and `--test xml_bridge_xslt_test` and `--test xml_bridge_validator_test` and `--test xml_bridge_charset_probe_test` and `--test xml_bridge_xerces_diagnostics_test` and `--test cxf_test` → record exit code 0, exactly one `SKIP <suite>:` line per suite on stderr, and zero cases executed, asserted as the ABSENCE of libtest output: `grep -cE '^(test |running [0-9]+ tests|test result:)'` prints 0 for every suite transcript (each gate runs in a pre-main `#[ctor]` and calls `std::process::exit(0)`, so libtest prints no banner and `running 0 tests` never appears) (evidence: unset + native-absent state across all five xml suites + cxf).
2. Run `--test xml_bridge_xslt_test` with the same unset prefix except `CAMEL_XML_BRIDGE_BINARY_PATH=/nonexistent/xml-bridge` exported → record exit code non-zero, NO `SKIP` line in output, panic text naming the variable and the offending value (evidence: set-but-invalid never degrades into a skip).
3. Fake-binary plumbing proof: `mkdir -p bridges/xml/build/native bridges/cxf/build/native && : > bridges/xml/build/native/xml-bridge && : > bridges/cxf/build/native/cxf-bridge` (both paths are gitignored), all four selectors unset per the prefix, run `--test xml_bridge_xslt_test` and `--test xml_bridge_validator_test` and `--test xml_bridge_charset_probe_test` and `--test cxf_test` → record: NO `SKIP` line and NO `CAMEL_XML_BRIDGE_BINARY_PATH is not set` panic in any output — including the charset-probe suite, whose MODIFIED spec scenario this run evidences, and cxf_test with a native build present (spec "Provisioned worktree never skips") (cases proceeding to spawn failures against the empty fake files are the expected boundary for a fake binary); then `rm bridges/xml/build/native/xml-bridge bridges/cxf/build/native/cxf-bridge` and verify `[ ! -e bridges/xml/build/native/xml-bridge ]` and `[ ! -e bridges/cxf/build/native/cxf-bridge ]` (the paths are gitignored, so `git status --short` cannot see them).
4. `cargo test -p camel-test --features integration-tests --no-run` → record exit 0 (AGENTS.md lane for camel-test).
5. Write `evidence.md` in the change dir: one section per step with the exact command, exit code, and the decisive output lines; end with the environment facts (no real native binaries in this worktree, so full-green suite runs are N/A and covered by Tasks 1.1/4.1 decision tests + step 3 plumbing proof).

**Tests:**
- `evidence_complete`: `grep -c "^## " evidence.md` → assert ≥ 4 sections (unset-skip, invalid-selector, fake-binary, lane no-run); `grep -ciE "exit code" evidence.md` → assert ≥ 4; each section contains its decisive output lines.
- `openspec_validate`: command `openspec validate bridge-suite-selector-unset --type change --json` → assert exit 0 and `summary.totals.failed == 0`.

**Acceptance:**
- All four evidence sections present with real captured output (not placeholders).
- `[ ! -e bridges/xml/build/native/xml-bridge ]` holds at the end of step 3 (fake binary removed; the tree is gitignored so `git status --short` cannot verify it).
- `openspec validate bridge-suite-selector-unset --type change --json` exits 0.

- [x] 5.1
