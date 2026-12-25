# Design: context-citations-fail-closed

## Approach

Both fail-open functions in `scripts/xtask/src/lint_context_citations.rs`
move onto the shared fail-closed walker (`crate::walk::propagate_walk_errors`,
landed by rc-9fji0, already used by this module's context-file discovery
loop at ~:933) and return `Result`:

- `parse_crate_items(src_dir: &Path) -> Result<Vec<syn::Item>, String>` —
  walk errors propagate via `?` (`cannot walk <path>: <err>`, message shape
  owned by the shared helper); `read_to_string` failure →
  `Err("Cannot read <path>: <e>")`; `syn::parse_file` failure →
  `Err("Cannot parse <path>: <e>")`. Message shapes follow the module's
  existing `Cannot read {}: {e}` convention (~:977) so the lint speaks one
  error dialect. Metadata checks are fallible: the top `!src_dir.is_dir()`
  guard becomes a `src_dir.metadata()` match (`Err(NotFound)` →
  `Ok(vec![])`, other `Err` → hard error naming the path, non-dir →
  `Ok(vec![])`). The per-entry `path.is_file()` check is replaced by a
  check ordered extension-FIRST — the `.rs` extension filter runs before
  any stat, so a self-looping `unrelated.txt` keeps passing the lint
  instead of aborting with `ELOOP` (plan-gate-verified) — then
  symlink-preserving (plan-gate-verified: the pre-fix binary resolves types
  defined through symlinked src files, so a dirent-only check would change
  happy-path
  behavior): non-`.rs` extension → skip stat-free; dirent regular file →
  proceed stat-free; dirent symlink →
  fallible `path.metadata()` (`Ok(is_file)` → proceed, `Ok(non-file)` →
  skip, `Err(NotFound)` → skip — a dangling symlink skips exactly as
  today's `is_file()`, other `Err` → hard error naming the path); other
  dirents → skip. Directory symlinks stay unfollowed
  (`follow_links(false)` unchanged).
- `collect_crate_src_dirs(workspace_root: &Path) -> Result<Vec<PathBuf>,
  String>` — same walker; the `filter_entry(!is_excluded_dir(...))` filter
  is unchanged. Fallible metadata policy: the `!scan_root.exists() →
  continue` guard becomes a `scan_root.metadata()` match (`Err(NotFound)` →
  skip, other `Err` → hard error naming the path, non-dir → skip) and the
  `src.is_dir()` candidate check becomes `src.metadata()` with the same
  three-way match (a `src/` reachable only through an unreadable ancestor is
  a hard error, not a silent drop). `entry.file_type().is_dir()` already
  uses the dirent and stays.
- The only caller (the symbol-table build, ~:962-966) threads both `?` into
  the existing `Result<Vec<Violation>, String>` return of
  `lint_context_citations`. `main.rs` already maps `Err` to
  `eprintln!("lint-context-citations error: {e}")` + exit 1 — no wiring
  change, no new exit-code policy.

The external-type SKIP at ~:377 is intentionally NOT removed: after this
change it is only reachable when the workspace scan succeeded — every crate
`src/` directory collected, every `src/*.rs` file read and parsed — and the
type is absent from the citation's existing lookup scope (own crate for a
per-crate CONTEXT.md, all workspace `src/` for CONTEXT-MAP.md). Its
remaining false-negative surface (misspelled workspace type vs. genuinely
external type) is the accepted risk already recorded in the canonical spec.
The doc comment at ~:110-114 is rewritten to state the fail-closed contract;
the "best-effort" claim disappears.

Because the context-file discovery walk earlier in the same entry function
fails first on the same broken input, the end-to-end lint cannot isolate a
collector failure; the regression suite therefore asserts the collectors
DIRECTLY (tempdir fixtures): `collect_crate_src_dirs` returns `Err` naming
the path when a directory under `crates/` is unreadable (mode 000, skipped
as root) — and also when the scan root itself or a candidate `src/` (symlink
through an unreadable ancestor) is unstatable (the stat-error test locks an
ANCESTOR of `crates/`, since mode 000 on the target directory does not block
`stat` of it — plan-gate-verified), the plan-gate reproduced
false green; `parse_crate_items` returns `Err` (its `cannot walk` message)
when a directory inside a `src/` tree is unreadable, plus `Err` naming the
file for `read_to_string` and `syn::parse_file` failures. End-to-end tests
cover the remaining cases (unparseable file aborts the lint naming the file;
stale `AlphaWidget::render` citation with an unparseable defining crate
aborts before citation evaluation instead of passing as external; both
walk-error shapes abort end-to-end naming the affected path; clean
workspace still passes). Legacy fixtures counted as coverage for
symbol-resolution scenarios are repaired in the same pass: the trait-impl,
generic-trait-impl, and direct-impl resolve tests gain the cited type
declaration (without it the external-type skip made them pass vacuously),
and the fenced-code fixture gains a backtick-quoted symbol (without it the
symbol rule never had anything to mask).

Behavior on a clean workspace is byte-identical: same walks, same parse
set, same violation output. Only the error paths change.

## Probe evidence (run against the pre-fix binary)

- Binary: `target/debug/xtask` built from the worktree at main `807d0e5a6`
  (pre-fix), run via `scripts` probe workspace: tempdir with `[workspace]`
  Cargo.toml + `bridges/` marker (how `find_workspace_root_from` locates the
  root), `CONTEXT-MAP.md` citing `` `AlphaWidget::render` ``,
  `crates/alpha/src/lib.rs` defining `AlphaWidget` + `impl AlphaWidget`
  with `fn render`.
- Control (parseable lib.rs), observed:
  `lint-context-citations: OK (0 violations)`, exit 0 — citation resolves.
- False-green (same lib.rs + trailing garbage → whole file unparseable),
  observed:
  `lint-context-citations: OK (0 violations)`, exit 0 — the defining crate
  silently vanished from the symbol table and the citation was skipped as
  "external". Reproduced the ruling's false green end-to-end on the real
  binary (probe script preserved at
  `/home/shared/tmp/context-citations-fail-closed/probe.sh`).
- Post-fix expectation for the same input: `lint-context-citations error:
  Cannot parse <path>/crates/alpha/src/lib.rs: ...`, exit 1.

## Affected crates

- `xtask`: `scripts/xtask/src/lint_context_citations.rs` only (two private
  functions + one caller + tests). No manifest change; `syn` (full, visit)
  and `walkdir`/`tempfile` are already dependencies. No `tests/` surface —
  the lane `cargo test -p xtask` runs the in-file unit tests.

## Architecture boundaries

Tooling-only change inside the `xtask` quality-gate crate. No runtime, DSL,
component, service, language, or function boundary is touched; no public API
of any workspace crate changes. `lint-context-citations` remains a
registered gate in `AGENTS.md ## QUALITY GATES` and CI (unchanged
requirement).

## Alternatives considered

- Also failing closed on genuinely-external types (drop the SKIP): rejected —
  out of the ruling's scope and would flood the gate with false positives on
  prost/prost-types, http, and tower citations (the existing spec scenario
  `DynamicMessage::decode` documents them as legitimate).
- Parsing per-item with recovery (`syn` error recovery / `parse_file` per
  module decl): rejected — hides the tooling-behind condition the ruling
  wants surfaced; fail-hard is the requested contract.
- A new fail-closed walker local to this module: rejected — rc-9fji0 already
  provides `crate::walk::propagate_walk_errors` with tests; reuse, do not
  duplicate walker policy.
- Seeded injected-IO-error trait for the read path (like lint-unwrap's
  harness): rejected as over-engineering for one call site; the tempdir
  mode-000 test (root-skip pattern from `walk.rs` tests) covers the
  unreadable path portably.
