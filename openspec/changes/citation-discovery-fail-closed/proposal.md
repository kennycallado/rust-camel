# Proposal: citation-discovery-fail-closed

## Why

Mission 832's holistic review found a residual fail-open in the discovery phase of
`lint-context-citations` (`scripts/xtask/src/lint_context_citations.rs`, the root-probe
sites at ~:934 `ctx_map.is_file()` and ~:940 `!dir.exists() -> continue`). `Path::is_file()`
and `Path::exists()` collapse *every* stat error — including `PermissionDenied` — to
`false`, so a root `CONTEXT-MAP.md` or a scan root that cannot be stat'ed is silently
treated as absent by discovery. This is the same false-green class rc-7a0wj closed for
the symbol-table build (`parse_crate_items`, `collect_crate_src_dirs`), deliberately not
amended into that blessed change. A probe (see design.md) reproduced the window on this
machine: with the root `CONTEXT-MAP.md` as a symlink into a `0o000` directory and all
scan roots statable, `ctx_map.is_file()` returns `false` while `crates` stats cleanly —
the lint passes with 0 violations despite the root context map being present but
unstatable. Discovery skips both probe errors identically, but only the root map is a
live silent-green window: unstatable scan roots are backstopped because
`collect_crate_src_dirs` re-stats identical paths fail-closed and aborts, while nothing
ever re-checks the root map.

A gate that reports green when it could not see the inputs is worse than one that fails:
CI treats it as evidence. The lint must fail closed, naming the offending path.

## What Changes

- `scripts/xtask/src/lint_context_citations.rs` (primary crate: `xtask`), discovery phase
  only: the root `CONTEXT-MAP.md` probe and the per-scan-root probe are replaced by
  fail-closed `metadata()` matches following the rc-7a0wj three-way pattern —
  `NotFound` keeps existing absence semantics, any other I/O error is a hard error naming
  the path, and the `Ok` arms preserve current push/skip behavior.
- New tempdir tests: unstatable root `CONTEXT-MAP.md` fails naming the path; unstatable
  scan root fails naming the path; absent roots and a clean workspace still pass;
  symlink-following discovery is preserved.
- Delta spec under `openspec/changes/citation-discovery-fail-closed/specs/lint-context-citations/`.

Explicitly excluded: the archived rc-7a0wj work (not amended), the walk-entry
`is_file()` re-stat inside the scan walk (~:952, recorded as a non-goal in design.md),
link-resolution probes (`check_md_link` path candidates), any other lint, `docs/**`,
`.github/*`, new dependencies.

## Acceptance criteria

- `cargo test -p xtask` green, including the new discovery fail-closed tests.
- `cargo xtask lint-context-citations` on the real repo: no new failures.
- `openspec validate citation-discovery-fail-closed --type change --json` passes.
- Stat errors on the root context map or a scan root surface as `Err` naming the path;
  `ErrorKind::NotFound` still means absence.

## Risk budget

Acceptable: permission-denied tests skip gracefully when run as root or on a
mode-insensitive filesystem (rc-7a0wj test pattern). Out of bounds: behavior changes to
other lint rules, walk-semantics changes beyond the two discovery probes, new
dependencies.

Bd: rc-ad6xk.
