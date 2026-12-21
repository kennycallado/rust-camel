# Tasks: prepare-machinery-extract

## camel-cli compile module

### Task 1.1: Extract prepare/substitution machinery from runtime.rs into prepare.rs (pure move + wiring)

**Files:**
- `crates/camel-cli/src/compile/prepare.rs` (new)
- `crates/camel-cli/src/compile/runtime.rs` (modified)
- `crates/camel-cli/src/compile/mod.rs` (modified)
- `crates/camel-cli/src/compile/store.rs` (modified)
- `crates/camel-cli/src/compile/trailer.rs` (modified)

**Steps:**
1. Create `crates/camel-cli/src/compile/prepare.rs` with `//!` module docs (ownership:
   registry population, path-safety enforcement, span rewriting, confined
   materialization request; plain code references only, no intra-doc links to private
   items), then the `use` block: `use std::collections::BTreeMap;`,
   `use std::fmt;`, `use std::path::PathBuf;`,
   `use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};`,
   `use super::CompileError;`, `use super::manifest;`,
   `use super::store::{StoreEntry, SubstitutionContext, SubstitutionEntry,
   SubstitutionSpan, VirtualDocumentStore};` — this seed list is exact (every name
   is used bare in the moved block; `Path` is NOT bare-referenced, hence PathBuf
   alone — clippy `-D warnings` is the referee [amendment post plan-bless
   d97d4647, worker clippy evidence]); do not add a `materialize` import (the block
   references `super::materialize::Materialization` fully-qualified, which resolves
   from prepare.rs unchanged).
2. Copy runtime.rs lines 364–884 from base (`git show
   dd8ef6c25:crates/camel-cli/src/compile/runtime.rs | sed -n '364,884p'`) verbatim
   into `prepare.rs` below the imports, in original order, then apply EXACTLY the
   seven `pub(super)` widenings: `URI_SITE_SET`,
   `enforce_substitution_path_safety`, `apply_span_rewrites`,
   `rewrite_store_entries`, both `embedded_ref` cfg variants,
   `prepare_embedded_assets`. Keep `pub(crate)` on `PrepareError`,
   `asset_diagnostic_path`, `prepare_embedded_assets_with_candidates`; keep
   `populate_asset_registry` and `push_replacement` private. No renames, no
   signature changes, no body edits.
3. In `runtime.rs`: delete lines 364–884 and replace the import block:
   - DELETE the entire `use super::store::{
    StoreEntry, SubstitutionContext, SubstitutionEntry, SubstitutionSpan, VirtualDocumentStore,
    };` line and the
     `use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};` line and the
     `use std::collections::BTreeMap;` line (all moved / no longer bare-named);
   - ADD exactly: `use super::prepare::prepare_embedded_assets;` and
     `#[cfg(test)] use super::store::{SubstitutionContext, SubstitutionEntry,
     SubstitutionSpan, VirtualDocumentStore};`, `#[cfg(test)] use
     percent_encoding::utf8_percent_encode;`, `#[cfg(test)] use super::prepare::
     {apply_span_rewrites, embedded_ref, enforce_substitution_path_safety,
     prepare_embedded_assets_with_candidates, rewrite_store_entries, PrepareError,
     URI_SITE_SET};`
   - FIX the line-5 module-doc link: `` [`VirtualDocumentStore`] `` → plain
     `` `VirtualDocumentStore` `` (the cfg(test) import no longer covers non-test
     rustdoc; plain text avoids the broken link);
   - Do NOT touch `mod tests` bodies (lines 1610+ pre-deletion) or the swap point
     (`match prepare_embedded_assets(&mut store, &manifest_json)` in
     `run_embedded_document_code`).
4. In `compile/mod.rs`: add `mod prepare;` next to `mod trust;` and one module-doc
   bullet in the "This module owns the pieces" list (plain code reference
   `compile/prepare.rs`, no intra-doc link).
5. In `store.rs` line 66 and `trailer.rs` lines 514–515: change
   `super::runtime::asset_diagnostic_path(` → `super::prepare::asset_diagnostic_path(`
   (path-only; nothing else on those lines changes).
6. Run the executable move check from design.md "Byte-identical move evidence" and
   capture its output to
   `/home/shared/tmp/prepare-machinery-extract/move-check.txt`
   (`mkdir -p /home/shared/tmp/prepare-machinery-extract` first).

**Tests:** (executable spec — commands with expected outcomes; the change adds NO new
tests — the existing suites are the contract)
- `move_check`: setup = blessed base block sha `55442b3de4082c6707af3eb86f6d7e7f1fff6b87c7aba3042dea46f3ddc23632`
  (lines 364–884 @ dd8ef6c25); action = run the design.md check verbatim (7-sed
  allowlist, `rustfmt --edition 2024` both sides, `cmp`); assert = prints `MOVE-OK`,
  exit 0. Command: the design.md snippet. Expected: fails (no prepare.rs) before
  step 1, passes after step 2.
- `compile_unit_default`: setup = worktree at task head; action = run
  `cargo test -p camel-cli --lib compile::`; assert = exit 0, zero failed.
  Expected: red if wiring is wrong (missing re-import), green when task done.
- `compile_unit_flavor_slim`: action = run
  `cargo test -p camel-cli --lib --no-default-features --features flavor-slim compile::`;
  assert = exit 0 (proves the non-grpc `embedded_ref` fallback compiles + passes).
  Expected: GREEN at base (the non-grpc variant exists there), red only mid-task
  (prepare.rs exists before runtime.rs re-imports are complete), green after.

**Acceptance:**
- Move check prints `MOVE-OK` (output saved to
  `/home/shared/tmp/prepare-machinery-extract/move-check.txt`).
- `cargo test -p camel-cli --lib compile::` exit 0.
- `cargo test -p camel-cli --lib --no-default-features --features flavor-slim compile::`
  exit 0.
- `cargo test -p camel-cli --no-default-features --features flavor-regular,exec
  --test compiled_asset_roundtrip_test --test compile_asset_test` exit 0
  (proposal-mandated compile suites, registry feature set).
- `cargo fmt --check --all` exit 0.
- `cargo clippy -p camel-cli -- -D warnings` exit 0 AND
  `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec
  --all-targets -- -D warnings` exit 0 (AGENTS.md registry rows).
- `mod_tests_untouched`: setup = worktree with task 1.1 changes applied (staged or
  not); action = extract the `mod tests`-to-EOF region from the WORKING TREE
  runtime.rs and from `git show dd8ef6c25:crates/camel-cli/src/compile/runtime.rs`
  (`awk '/^mod tests/{f=1} f' <file>` on both — anchored on the `mod tests`
  declaration because the new `#[cfg(test)]` import lines sit above it and would
  hijack a naive first-`#[cfg(test)]` anchor) and `cmp` them; assert =
  byte-identical, exit 0. (Working-tree comparison — a base..HEAD git diff would
  miss uncommitted edits.) [Amendment post plan-bless d97d4647: anchor corrected
  from the originally prescribed `#[cfg(test)]`-match, which the task-1.1 worker
  proved defective; deliverable contract unchanged.]
- `git diff dd8ef6c25..HEAD -- crates/camel-cli/src/compile/runtime.rs` contains no
  `mod tests` body edits (belt-and-suspenders once committed; the awk/cmp check
  above is the authoritative gate).
- The camel-cli lane row (`cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --no-fail-fast`) is NOT run in this task: it is an explicit
  pre-completion gate of Task 1.2 (behavior.md lanes rule) and runs again at STAGE 4.

- [x] 1.1

### Task 1.2: Repoint prepare-engine doc references (policy.rs prose, CONTEXT.md ownership, runtime.rs module docs)

**Prerequisite:** Task 1.1 complete (policy.rs repoints name the module prepare.rs
creates).

**Files:**
- `crates/camel-cli/src/compile/policy.rs` (modified)
- `crates/camel-cli/CONTEXT.md` (modified)
- `crates/camel-cli/src/compile/runtime.rs` (modified)

**Steps:**
1. In `compile/policy.rs`: replace ALL FIVE `[`super::runtime`]` intra-doc links and
   the `prepare_embedded_assets` prose with PLAIN code references (backticks, no
   link brackets — strict rustdoc rejects public-module links to the private
   `prepare` module), e.g. `` `compile/prepare.rs` `prepare_embedded_assets` ``.
   Occurrences at rg-verified lines 41, 134, 142, 150, 158 (the cited prose line of
   each two-line doc-comment span). No prose rewording beyond the module
   attribution.
2. In `crates/camel-cli/CONTEXT.md` lines 164–170: reword so `compile::runtime`
   retains the artifact boot seam and the materialization-guard lifetime, and the new
   `compile/prepare` owns registry population and substitution; keep the
   size-ceiling sentence consistent with the new line counts (runtime.rs shrinks by
   ~521 lines, prepare.rs ~540) and preserve the verification-extraction deferral
   sentence (rc-5u0jx item (c)) verbatim.
3. In `compile/runtime.rs` module docs: add one pointer line to the asset-resolution
   paragraph stating the prepare/substitution machinery lives in
   `compile/prepare.rs` (plain code reference).
4. Record the park diffstat: `git add -A && git diff --stat dd8ef6c25 >
   /home/shared/tmp/prepare-machinery-extract/diff-stat.txt` (staged-index vs base
   commit: covers uncommitted modifications AND the new untracked prepare.rs, which
   a `base..HEAD` diff would silently drop; run AFTER both tasks' changes are in
   the working tree so the stat covers the full change; `git add -A` respects
   .gitignore).

**Tests:**
- `doc_links`: action = run `cargo xtask lint-doc-links`; assert = exit 0.
- `rustdoc_links_rs`: action = run
  `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-cli --no-deps`; assert = exit 0
  (denies broken AND private intra-doc links in the .rs doc comments this task
  edits — `lint-doc-links` only scans docs/src/*.md, not Rust sources).
- `compile_unit_default`: action = run `cargo test -p camel-cli --lib compile::`;
  assert = exit 0 (doc comments cannot break code; proves the pointer line landed in
  the right paragraph).
- `compile_unit_flavor_slim`: action = run
  `cargo test -p camel-cli --lib --no-default-features --features flavor-slim compile::`;
  assert = exit 0 (design.md: flavor-slim proof runs in every acceptance sweep).
- `missing_docs_ratchet`: action = run `cargo xtask lint-missing-docs-ratchet`;
  assert = exit 0 (prepare.rs module docs satisfy the ratchet).

**Acceptance:**
- `cargo xtask lint-doc-links` exit 0.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-cli --no-deps` exit 0.
- `cargo xtask lint-missing-docs-ratchet` exit 0.
- `cargo test -p camel-cli --lib compile::` exit 0 AND
  `cargo test -p camel-cli --lib --no-default-features --features flavor-slim compile::`
  exit 0.
- Pre-completion lane gate (behavior.md:32): `cargo test -p camel-cli
  --no-default-features --features flavor-regular,exec --no-fail-fast` exit 0.
- `openspec validate prepare-machinery-extract --type change --json` passes
  (proposal acceptance criterion).
- `rg -n "super::runtime" crates/camel-cli/src/compile/policy.rs` returns no hits.
- `rg -n "registry population" crates/camel-cli/CONTEXT.md` shows `compile::prepare`
  as owner and `rc-5u0jx` still present in the file.
- `/home/shared/tmp/prepare-machinery-extract/diff-stat.txt` exists, is non-empty,
  names `compile/prepare.rs` and `compile/runtime.rs`, and was produced from the
  staged index vs base (Task 1.2 step 4).

- [x] 1.2
