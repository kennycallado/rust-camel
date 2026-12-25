# Tasks: wit-full-source-sync

<!--
Single-phase change (design.md has no `## Phases` section). No `## Phase N`
headings. Task 1.1 is RED-by-design until 1.2 fixes the document: the two
tasks MUST be implemented in order and NOT reordered, and no CI run may sit
on the 1.1 commit alone.
-->

## crates/camel-wit — WitPrinter parity test (RED first)

### Task 1.1: Add the WitPrinter parity test with wit-parser/wit-component dev-dependencies, demonstrated RED against the stale camel-all.wit

**Files:**
- `crates/camel-wit/Cargo.toml` (modified)
- `crates/camel-wit/src/lib.rs` (modified)

**Steps:**
1. In `crates/camel-wit/Cargo.toml`, add a `[dev-dependencies]` section with exactly two
   entries: `wit-parser = "0.263.0"` and
   `wit-component = { version = "0.263.0", default-features = false }` (both are already in
   the workspace `Cargo.lock` at 0.263.0; do NOT add anything under `[dependencies]` — the
   crate has no such section and must keep zero runtime dependencies).
2. In the `#[cfg(test)] mod tests` of `crates/camel-wit/src/lib.rs`, add a helper
   `fn strip_tool_comments(source: &str) -> String`: walk `source.lines()`; when a line's
   trimmed text starts with `// TODO(WIT-001)`, skip it and every immediately following line
   whose trimmed text starts with `// ` (two slashes plus a space); keep every other line
   unchanged and rejoin with `"\n"`. `///` doc comments do not start with `// ` and are
   preserved. Reason (verified in the probe): `wit-parser` lexes `//` and `/* */` comments as
   `Token::Comment` (`ast/lex.rs:259-281`) and `parse_docs` (`ast.rs:1411-1437`) attaches
   every comment run before a declaration to that declaration's `Docs`, so `WitPrinter`
   prints the `// TODO(WIT-001)` header as `///` docs on each split file's first declaration
   and on camel-all's `interface types`; filtering only these tool-comment lines leaves all
   `.wit` files untouched, so host copies stay verified by `test_host_wit_matches_canonical`
   and the example copies stay byte-equal.
3. Add a helper
   `fn load_package(files: &[(&str, &str)]) -> (wit_parser::Resolve, wit_parser::PackageId)`:
   `let mut map = wit_parser::SourceMap::default();` then for each `(path, contents)` call
   `map.push_str(path, strip_tool_comments(contents))` (`SourceMap::push_str(&mut self,
   path: &str, contents: impl Into<String>)` returns `()`, verified
   `wit-parser-0.263.0/src/ast.rs:1894`); then
   `let group = map.parse().map_err(|(map, e)| e.render(&map)).expect("parse wit package");`
   (`SourceMap::parse(self) -> Result<UnresolvedPackageGroup, (Self, ParseError)>`, `ast.rs:1931`);
   `let mut resolve = wit_parser::Resolve::default();`
   `let pkg = resolve.push_group(group).expect("resolve wit package");`
   (`Resolve::push_group` returns `ResolveResult<PackageId>`, `resolve/mod.rs:383`); return
   `(resolve, pkg)`.
4. Add a helper
   `fn print_wit(resolve: &wit_parser::Resolve, pkg: wit_parser::PackageId) -> String`:
   `let mut printer = wit_component::WitPrinter::new(wit_component::OutputToString::default());`
   `printer.emit_docs(true);`
   `printer.print(resolve, pkg, &[]).expect("print wit package");`
   `printer.output.to_string()` (verified `wit-component-0.263.0/src/printing.rs`:
   `WitPrinter::new` line 30, `emit_docs` line 57, `print` line 42,
   `Display for OutputToString` line 1555).
5. Add a helper
   `fn split_blocks(text: &str) -> (String, std::collections::BTreeMap<String, String>)`:
   iterate `text.lines()`; accumulate lines preceding a declaration in `pending` (`///` docs,
   `@since(...)` lines); when a line starts with `interface ` or `world ` (top-level lines
   start at column 0 in `WitPrinter` output), set the key to that line with the trailing `{`
   and whitespace trimmed (e.g. `interface source-host`, `world bean`), start the block with
   `pending` plus this line, and end the block on a line equal to `}` (nested closing braces
   are indented); store the block with leading and trailing blank lines trimmed. Lines
   starting with `package ` go to the header (also trimmed); ignore blank lines outside
   blocks. This mirrors the working `blocks()` helper in
   `/home/shared/rust-camel-worktrees-probes/wit-full/printer-probe/src/main.rs`.
6. Add a helper `fn collect_differences(left: &wit_parser::Resolve, left_pkg:
   wit_parser::PackageId, right: &wit_parser::Resolve, right_pkg:
   wit_parser::PackageId) -> Vec<String>` where `left` is the merged package and `right` is
   the split union: print both via `print_wit`, split both via `split_blocks`; if the headers
   differ push `DIFF package header:` followed by differing header lines prefixed `- ` (left
   only) and `+ ` (right only). For every key in the sorted union of block keys: if only
   left, push `DIFF <key>: only in camel-all.wit` plus each block line prefixed `- `; if only
   right, push `DIFF <key>: missing from camel-all.wit` plus each block line prefixed `+ `;
   if both, push `DIFF <key>:` plus each left line not present in right prefixed `- ` and
   each right line not present in left prefixed `+ `; when the blocks differ only by line
   order (same lines, same count), push `DIFF <key>: lines reordered`. Block equality is
   exact string equality on the trimmed block string, so member order stays significant and
   top-level order is irrelevant because keys are looked up by kind+name.
7. Add `#[test] fn test_full_wit_structurally_matches_split_files`: call
   `load_package(&[("camel-all.wit", FULL_WIT)])` and
   `load_package(&[("camel-plugin.wit", PLUGIN_WIT), ("camel-bean.wit", BEAN_WIT),
   ("camel-source.wit", SOURCE_WIT)])`; call `collect_differences`; when the result is
   non-empty `panic!("camel-all.wit differs from split files:\n{}", diffs.join("\n"))` (ONE
   panic listing ALL differing blocks).
8. Add six tests on minimal inline packages through `load_package` (no repo `.wit` files —
   they run everywhere): four single-drift mutations, one block add/remove, and one
   top-level order control:
   - `test_parity_detects_record_doc_drift`: two single-file packages
     `package probe:parity@1.0.0;` each with
     `interface api { record shape { x: u32 } }`; the left record carries `/// Merged doc.`,
     the right `/// Split doc.`; assert `collect_differences` is non-empty and its joined
     output contains `interface api`, `Merged doc.`, and `Split doc.`.
   - `test_parity_detects_world_item_since_drift`: two single-file packages
     `package probe:parity@1.2.0;` each with `world api { export run: func(); }`; the right
     adds `@since(version = 1.2.0)` on the `export run` item (package version 1.2.0 satisfies
     wit-parser's `since <= package_version` check, `resolve/mod.rs:2042`); assert non-empty
     output containing `world api` and `@since(version = 1.2.0)`.
   - `test_parity_detects_world_use_retarget`: two single-file packages
     `package probe:parity@1.0.0;` each with
     `interface types { record wasm-exchange { x: u32 } record wasm-message { y: u32 } }` and
     `world source { import types; use types.{wasm-exchange}; export run: func(); }`, the
     right side declaring `use types.{wasm-message as wasm-exchange};`; assert non-empty
     output containing `world source`, `use types.{wasm-exchange}`, and
     `wasm-message as wasm-exchange`.
   - `test_parity_detects_removed_world_export`: two single-file packages
     `package probe:parity@1.0.0;` with
     `world api { export run: func(); export stop: func(); }` on the left and
     `world api { export run: func(); }` on the right; assert non-empty output containing
     `world api` and `export stop`.
   - `test_parity_detects_block_add_and_remove`: two single-file packages
     `package probe:parity@1.0.0;`; left declares `interface kept { a: func(); } interface
     extra { b: func(); }`, right declares `interface kept { a: func(); } interface gone { c:
     func(); }`; assert non-empty output containing `interface extra`, `only in
     camel-all.wit`, `interface gone`, and `missing from camel-all.wit`.
   - `test_parity_ignores_top_level_order`: two single-file packages
     `package probe:parity@1.0.0;` declaring the same interfaces and world in swapped order —
     left `interface a { f: func(); } interface b { g: func(); } world w { import a; }`, right
     `world w { import a; } interface b { g: func(); } interface a { f: func(); }`; assert
     `collect_differences` returns an empty vector.
9. Run `test_full_wit_structurally_matches_split_files` and capture the output — it MUST fail
   against the current `camel-all.wit`. Because the panic lists ALL differing blocks, the
   output MUST contain `interface host`, `interface source-host`, `world bean`, and
   `world plugin`; MUST contain the `interface source-host` differing lines for
   `body: list<u8>` (minus) and `body: stream-body-handle` (plus), and the changed
   `use types.{wasm-exchange, wasm-error, stream-body-handle};` line; and MUST NOT contain
   `interface types` (proof the TODO comment stripping worked — `interface types` differs
   only by its header comment today). Do NOT fix `camel-all.wit` in this task; leave the test
   red (Task 1.2 turns it green). The six inline-package tests MUST pass in this state.
10. Run `cargo fmt --check --all` and
    `cargo clippy -p camel-wit --all-targets -- -D warnings`; fix findings.

**Tests:**
- `test_full_wit_structurally_matches_split_files`: setup = current repo files (stale
  `camel-all.wit`); action = resolve and print both packages with `WitPrinter`
  (`emit_docs(true)`), split into header + blocks, compare via `collect_differences`, panic
  once with all differences; assert = FAILS with a single panic message listing the four
  blocks `interface host`, `interface source-host`, `world bean`, `world plugin` (and not
  `interface types`), with the `interface source-host` diff showing `body: list<u8>` and
  `body: stream-body-handle`.
  Command: `cargo test -p camel-wit test_full_wit_structurally_matches_split_files`.
- `test_parity_detects_record_doc_drift`: setup = two inline `package probe:parity@1.0.0;`
  packages differing only in `record shape`'s doc; action = `collect_differences`;
  assert = PASSES, diagnostics non-empty and containing `interface api`,
  `Merged doc.`, `Split doc.`. Command:
  `cargo test -p camel-wit test_parity_detects_record_doc_drift`.
- `test_parity_detects_world_item_since_drift`: setup = two inline
  `package probe:parity@1.2.0;` packages differing only in `@since(version = 1.2.0)` on
  `export run`; action = `collect_differences`; assert = PASSES, diagnostics containing
  `world api` and `@since(version = 1.2.0)`.
  Command: `cargo test -p camel-wit test_parity_detects_world_item_since_drift`.
- `test_parity_detects_world_use_retarget`: setup = two inline
  `package probe:parity@1.0.0;` packages whose `world source` differs only in
  `use types.{wasm-exchange};` vs `use types.{wasm-message as wasm-exchange};`; action =
  `collect_differences`; assert = PASSES, diagnostics containing `world source`,
  `use types.{wasm-exchange}`, `wasm-message as wasm-exchange`.
  Command: `cargo test -p camel-wit test_parity_detects_world_use_retarget`.
- `test_parity_detects_removed_world_export`: setup = two inline `package probe:parity@1.0.0;`
  packages differing only by `export stop: func();` present on the left; action =
  `collect_differences`; assert = PASSES, diagnostics containing `world api` and `export stop`.
  Command: `cargo test -p camel-wit test_parity_detects_removed_world_export`.
- `test_parity_detects_block_add_and_remove`: setup = inline `package probe:parity@1.0.0;`
  packages where left has `interface kept { a: func(); } interface extra { b: func(); }` and
  right has `interface kept { a: func(); } interface gone { c: func(); }`; action =
  `collect_differences`; assert = PASSES, diagnostics containing `interface extra`, `only in
  camel-all.wit`, `interface gone`, `missing from camel-all.wit`.
  Command: `cargo test -p camel-wit test_parity_detects_block_add_and_remove`.
- `test_parity_ignores_top_level_order`: setup = inline `package probe:parity@1.0.0;`
  packages with `interface a`, `interface b`, and `world w { import a; }` in swapped
  declaration order; action = `collect_differences`; assert = PASSES with an empty
  difference vector. Command:
  `cargo test -p camel-wit test_parity_ignores_top_level_order`.
- All pre-existing camel-wit tests stay green (parity test failure is the only red):
  Command: `cargo test -p camel-wit`; expected = 1 failure
  (`test_full_wit_structurally_matches_split_files`), all others pass (including
  `test_host_wit_matches_canonical`).

**Acceptance:**
- The parity test fails against the stale `camel-all.wit` with ONE panic listing all
  differing blocks, and that output contains `interface host`, `interface source-host`,
  `world bean`, `world plugin`, the `interface source-host` `body: list<u8>` line, the
  `use types.{wasm-exchange, wasm-error, stream-body-handle};` line, and does NOT contain
  `interface types` (spec: "Red against the pre-fix merged document").
- `crates/camel-wit/Cargo.toml` has `wit-parser` and `wit-component` ONLY under
  `[dev-dependencies]`, with `wit-component` `default-features = false`; no `[dependencies]`
  section exists (spec: "Runtime dependencies stay zero").
- The test has no `#[ignore]` and no `if !...exists { return; }` escape hatch.
- No `.wit` file is modified in this task; `test_host_wit_matches_canonical` is unchanged and
  passing (spec: "Host copies still verified").
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-wit --all-targets -- -D warnings`
  exits 0.
- The six inline-package tests (five mutations plus the top-level order control) pass BEFORE
  the document fix — they prove the comparator reports record doc drift, `@since` on a world
  item, world `use` retargeting, a removed world export, and an added/removed block, and
  ignores top-level declaration order, independent of repo files.
- The RED output is quoted verbatim in the task report for the reviewer.

- [x] 1.1

## crates/camel-wit — camel-all.wit document correction

### Task 1.2: Sync camel-all.wit to the split files (structure and docs), turning the parity test GREEN

**Files:**
- `crates/camel-wit/wit/camel-all.wit` (modified)

**Steps:**
1. In `camel-all.wit`, replace the whole `interface source-host` block (from its doc comment
   through the closing `}`) with the verbatim `interface source-host` block from
   `crates/camel-wit/wit/camel-source.wit`: this restores
   `use types.{wasm-exchange, wasm-error, stream-body-handle}`, changes
   `http-request.body` to `stream-body-handle`, and restores the `accept-http` doc text
   verbatim. Copy the text; do not retype.
2. Sync the doc-only drift from `camel-plugin.wit` into `camel-all.wit` (copy the doc lines
   verbatim): `interface host` header doc gains "(Phase 2)" back ("These are implemented by
   the host runtime (Phase 2) and allow"); `camel-call` doc gains the line "Returns the
   response body as a string (JSON-encoded for structured data)."; `host-store` doc gains
   "State is scoped per endpoint — different routes using the same plugin get independent
   state stores."; `world plugin`'s `process` and `init` exports gain their per-export doc
   comments ("Process an exchange. Called for each message passing through the route." /
   "Initialization hook. Called once when the WASM module is instantiated.").
3. Sync the `world bean` doc header from `camel-bean.wit`: replace the short "Guest bean
   plugin with multi-method dispatch." block with the full "Guest bean plugin with
   multi-method dispatch and init-time configuration." block including the `init(config)`/
   `invoke()` sentences.
4. Keep line 1 (`package camel:plugin@1.1.0;`) and the `// TODO(WIT-001)` header comment
   lines unchanged; touch nothing else (if the parity test still reports a difference, copy
   the reported block verbatim from its split file).
5. Run the parity test — it must now pass (no panic output). Run the full camel-wit suite.
6. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-wit --all-targets -- -D warnings`; fix findings.

**Tests:**
- `test_full_wit_structurally_matches_split_files`: setup = corrected `camel-all.wit`;
  action = resolve and print both packages, `collect_differences`; assert = PASSES (empty
  difference list). Command:
  `cargo test -p camel-wit test_full_wit_structurally_matches_split_files`.
- `test_host_wit_matches_canonical`: setup = unchanged host copies; action = compare with
  existing comment normalization; assert = still PASSES (host copies untouched).
  Command: `cargo test -p camel-wit test_host_wit_matches_canonical`.
- Package declaration unchanged: setup = the four canonical files; action =
  `grep -c '^package camel:plugin@1.1.0;' crates/camel-wit/wit/*.wit`; assert = exactly
  4 files with exactly one match each (spec: "Package id stable across the fix").

**Acceptance:**
- `cargo test -p camel-wit` fully green (parity test included) — spec scenarios "No
  structural difference in any interface or world", "Doc comments match", "The stale source
  contract pair is gone", and "Green after the fix and on CI".
- No `.wit` file outside `crates/camel-wit/wit/camel-all.wit` changed
  (`git status` shows only that file modified).
- Package line still `package camel:plugin@1.1.0;` (no version bump — spec: "WIT package
  version unchanged").
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-wit --all-targets -- -D warnings`
  exits 0.

- [x] 1.2

## docs, example-copy verification & script retirement

### Task 1.3: Example-copy test, README/CONTEXT compatibility notice, delete check-wit-sync.sh

**Files:**
- `crates/camel-wit/src/lib.rs` (modified)
- `crates/camel-wit/README.md` (modified)
- `crates/camel-wit/CONTEXT.md` (modified)
- `scripts/check-wit-sync.sh` (deleted)

**Steps:**
1. In `camel-wit/src/lib.rs` tests, add `#[test]
   fn test_example_wit_copies_match_canonical`: recursively walk
   `<CARGO_MANIFEST_DIR>/../../examples` with a small hand-written collector (no new
   dependencies), keep every `*.wit` file whose basename is one of `camel-plugin.wit`,
   `camel-bean.wit`, `camel-source.wit`, assert the found relative-path set EQUALS exactly
   these eight paths (fail-closed so a new example cannot silently skip verification):
   `security-wasm-policy/guest-init-check/wit/camel-plugin.wit`,
   `security-wasm-policy/guest/wit/camel-plugin.wit`,
   `wasm-bean-example/wit/camel-bean.wit`, `wasm-bean-example/wit/camel-plugin.wit`,
   `wasm-example/guest/wit/camel-plugin.wit`, `wasm-source-webhook/wit/camel-plugin.wit`,
   `wasm-source-webhook/wit/camel-source.wit`,
   `wasm-streaming-plugin/guest/wit/camel-plugin.wit`; then for each file
   `assert_eq!(read_to_string(file), canonical_const)` comparing BYTES against the matching
   `PLUGIN_WIT`/`BEAN_WIT`/`SOURCE_WIT` constant (no comment stripping — spec: "Example
   copies verified").
2. Fix the `FULL_WIT` rustdoc in `lib.rs` (line 19): from "Combined WIT package with both
   `plugin` and `bean` worlds in a single document." to "Combined WIT package containing
   every world in a single document." (it also carries `source` and
   `authorization-policy`).
3. In `crates/camel-wit/README.md`: replace the "canonical merged package (all worlds,
   single file)" phrasing in the WIT-files list so the three split files are identified as
   the canonical sources and `camel-all.wit` as the merged reference document kept in sync
   by the WitPrinter parity test; add a "## Compatibility notice" section stating: (a) the
   affected published range: `camel-wit` from 0.23.0 up to the release that ships this fix
   (every published release before the fix — do NOT write a fixed upper bound such as 0.74.0,
   so the notice stays true whether or not 0.75.0 or a later release is cut before the fix)
   shipped a `FULL_WIT` whose `source` world declared `http-request.body` as `list<u8>`;
   (b) components built against that stale contract fail instantiation against any rust-camel
   host with "component imports instance `camel:plugin/source-host@…`, but a matching
   implementation was not found in the linker"; (c) recovery: build `source` guests from the
   split files (`camel-source.wit` + `camel-plugin.wit` for the shared `types` interface), or
   from the corrected merged document; (d) `plugin`/`bean`/`authorization-policy` guests are
   unaffected.
4. In `crates/camel-wit/CONTEXT.md`: reword the `FULL_WIT` contract-surface row to name the
   split files as the canonical sources and `FULL_WIT` as the merged reference kept in sync
   by the parity test, and add one sentence pointing at the README compatibility notice
   (affected range: from 0.23.0 up to the release that ships the fix).
5. Delete `scripts/check-wit-sync.sh`.
6. Verify zero operational references with exit-code discrimination (grep exit 1 = no match
   = PASS; exit 2+ = grep error = investigate, never treated as success):
   ```sh
   grep -rn "check-wit-sync" .github docs scripts; s1=$?
   grep -rn --include=build.rs "check-wit-sync" crates; s2=$?
   test "$s1" -eq 1 -a "$s2" -eq 1
   ```
   `scripts` covers `scripts/xtask`; the `--include=build.rs` pass covers the eight crate
   build scripts under `crates/` (camel-bench, camel-fake-bridge, camel-component-grpc,
   camel-cxf, camel-jms, camel-validator, camel-xslt, camel-bridge) — the blessed spec's
   "crate build scripts" scope. OpenSpec artifacts under `openspec/` are exempt per the
   blessed spec.
7. Run `cargo fmt --check --all`, `cargo clippy -p camel-wit --all-targets -- -D warnings`,
   and the full camel-wit suite; fix findings.
8. Final verification: run `cargo check -p camel-wit` (exit 0) and
   `openspec validate wit-full-source-sync --type change --json` (summary shows
   `"passed": 1, "failed": 0`).

**Tests:**
- `test_example_wit_copies_match_canonical`: setup = the eight example copies (byte-equal
  to canonical today); action = walk examples/, compare set and bytes; assert = PASSES.
  Command: `cargo test -p camel-wit test_example_wit_copies_match_canonical`.
- Negative coverage for the set assertion: temporarily renaming one example `.wit` makes
  the test fail naming the missing path (verify locally, revert the rename).
  Command: `cargo test -p camel-wit test_example_wit_copies_match_canonical`; expected =
  FAILS while the rename exists, PASSES after revert.
- Script gone: setup = repo after deletion; action = the two greps with exit capture
  (`.github docs scripts` and `--include=build.rs` over `crates`); assert = both greps exit
  1 (no match — exit 2+ would be a grep error and must be investigated, not treated as
  success) and `scripts/check-wit-sync.sh` does not exist.
  Command: `grep -rn "check-wit-sync" .github docs scripts; s1=$?;
  grep -rn --include=build.rs "check-wit-sync" crates; s2=$?; test "$s1" -eq 1 -a "$s2" -eq 1;
  test ! -e scripts/check-wit-sync.sh`.

**Acceptance:**
- `cargo test -p camel-wit` fully green including the new example-copy test (spec: "Host
  copies still verified" — `test_host_wit_matches_canonical` untouched and passing — and
  "Example copies verified").
- README identifies the split files as canonical and carries the compatibility notice with
  the range ("from 0.23.0 up to the release that ships the fix", no fixed upper version),
  the stale declaration, the failure mode, and the recovery (spec: "README names the
  canonical sources", "Compatibility notice present").
- CONTEXT.md `FULL_WIT` row names the split files as canonical sources and references the
  notice with the same range wording.
- `scripts/check-wit-sync.sh` deleted; both retirement greps exit 1 (no match) — the
  `.github docs scripts` pass AND the `--include=build.rs` pass over `crates` (spec:
  "Script gone, no references", including crate build scripts); any grep exit ≥ 2 is a
  command error, never accepted as a pass.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-wit --all-targets -- -D warnings`
  exits 0.
- `cargo check -p camel-wit` exits 0 and
  `openspec validate wit-full-source-sync --type change --json` reports
  `"passed": 1, "failed": 0`.

- [x] 1.3
