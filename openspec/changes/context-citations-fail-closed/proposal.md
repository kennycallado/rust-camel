# Proposal: context-citations-fail-closed

## Why

`cargo xtask lint-context-citations` is fail-open where it builds its Rust
symbol table. `parse_crate_items` (scripts/xtask/src/lint_context_citations.rs
~:115) silently skips any `src/*.rs` file whose `read_to_string` or
`syn::parse_file` fails, and `collect_crate_src_dirs` (~:1034) silently drops
`walkdir` errors. The documented rationale ("best-effort cross-reference")
hides a real false green: when the crate that defines `Type` is unreadable or
unparseable, a stale `` `Type::method` `` citation falls into the
external-type SKIP at ~:377 and the gate prints OK. The workspace always
compiles, so a parse failure means the toolchain's `syn` is behind — a
condition that must surface, not vanish.

e_opus ruling 2026-12-25 (`.opencode/fleet/inbox/reference/
ruling-eopus-owner-decisions-2026-12-25.md` §5, owner decision on rc-7a0wj):
FAIL CLOSED for both functions.

## What Changes

- `parse_crate_items` returns `Result<Vec<syn::Item>, String>` and walks
  through `crate::walk::propagate_walk_errors` (the shared fail-closed walker
  from rc-9fji0, already used by the context-file discovery loop in the same
  module). Read and parse errors become hard errors naming the file.
- `collect_crate_src_dirs` returns `Result<Vec<PathBuf>, String>` through the
  same walker; walk errors propagate instead of vanishing.
- The best-effort doc comment (~:110-114) is rewritten to describe the
  fail-closed contract; stale "best-effort" claims for these two functions
  are removed.
- The external-type SKIP itself is unchanged: a type genuinely absent from
  cleanly-parsed workspace source is still skipped (e.g. prost's
  `DynamicMessage`), per the ruling and the existing spec scenario.
- Tempdir regression tests: unparseable `src/*.rs` fails the lint naming the
  file; unreadable file (mode 000, skipped when running as root) fails; a
  clean workspace still passes; the stale-`Type::method`-with-unparseable-
  defining-crate false green is proven fixed; both walk-error shapes
  (scan-root and src-tree) fail the lint end-to-end naming the affected
  path. Because the end-to-end path
  cannot isolate the collectors (the earlier discovery walk fails first on
  the same input), the collector-level cases assert the collectors
  directly: `parse_crate_items` and `collect_crate_src_dirs` each return
  `Err` naming the affected path — including for unstatable scan roots and
  candidate `src/` directories (e.g. a `src` symlink through an unreadable
  ancestor), where `exists()`/`is_dir()` probes previously collapsed the
  permission error into a silent skip. Four legacy fixtures counted as
  symbol-resolution coverage are repaired in the same pass (three gain the
  cited type declaration, one gains a maskable backtick symbol).

Out of scope: any other lint module, any behavior change of the four
citation rules on cleanly-parseable workspaces, scripts outside `scripts/
xtask/`, `docs/**`, `.github/**`, ADRs, other crates.

## Acceptance criteria

- `lint_context_citations` returns `Err` naming the offending file when any
  crate `src/` walk, read, or parse fails; `main.rs` already maps `Err` to
  exit 1 (no wiring change).
- The three tempdir tests above pass; the false-green regression test fails
  on pre-fix code and passes after.
- `cargo test -p xtask` green; `cargo xtask lint-context-citations` on the
  real repo reports no new failures; clippy/fmt green on xtask.

## Risk budget

Low. Single private file, no public API change (`lint_context_citations`
already returns `Result<Vec<Violation>, String>`; `main.rs` already handles
`Err` → exit 1). Risk accepted: a transitory unreadable file (e.g. mid-write)
now fails the gate instead of being skipped — that is the requested
fail-closed contract. A `syn` parse failure on workspace code is treated as
tooling-behind and must be fixed by upgrading `syn`, never by skipping.

Affected crate: `xtask` only. bd: rc-7a0wj.
