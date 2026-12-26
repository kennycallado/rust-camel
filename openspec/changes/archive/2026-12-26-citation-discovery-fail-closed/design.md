# Design: citation-discovery-fail-closed

## Approach

Replace the two fail-open stat probes in the discovery phase of
`lint_context_citations` with the rc-7a0wj three-way `metadata()` match. No signature
changes: the function already returns `Result<Vec<Violation>, String>`, and the caller
(`scripts/xtask/src/main.rs:581`) turns `Err` into a stderr line plus `exit(1)`, so a
hard discovery error fails the gate.

Site 1 — root context map (currently `if ctx_map.is_file() { push }`):

```rust
let ctx_map = workspace_root.join("CONTEXT-MAP.md");
match ctx_map.metadata() {
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
    Err(e) => return Err(format!("Cannot stat {}: {e}", ctx_map.display())),
    Ok(md) if md.is_file() => context_files.push(ctx_map),
    Ok(_) => {}
}
```

Site 2 — scan roots (currently `if !dir.exists() { continue; }`). The skip arm stays
exactly `NotFound` and must `continue` — falling through to the walker would turn a
missing root into the walker's `cannot walk` error (WalkDir reports a missing root as
a walk error; see the `walk.rs` `injected_walk_error_surfaces_as_err` probe), breaking
absence semantics. Every *successful* stat enters the unchanged walk (the old
`exists()` guard never inspected the file type, and a non-directory named like a scan
root was harmlessly walked and matched nothing); any other stat error is a hard error:

```rust
for dir_name in SCAN_DIRS {
    let dir = workspace_root.join(dir_name);
    match dir.metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
        Err(e) => return Err(format!("Cannot stat {}: {e}", dir.display())),
        Ok(_) => {}
    }
    // unchanged WalkDir loop follows
```

Probe (executed): in a workspace with no `CONTEXT-MAP.md` and no scan roots, the
`continue` variant returns `Ok` with zero discovered files (absence semantics kept);
the fall-through `{}` variant returns `Err(cannot walk …/crates: No such file or
directory …)` because WalkDir reports a missing root as a walk error — hence
`continue` is required, matching the old `!dir.exists() -> continue`.

`metadata()` (follows symlinks) is used, not `symlink_metadata()`, to preserve the exact
`is_file()`/`exists()` semantics for symlinked roots — the probe below confirms the
error path. Message shape `Cannot stat <path>: <error>` matches the blessed rc-7a0wj
sites, so tests can assert uniformly.

## Probe evidence (run on this machine, uid 1000, ntfs3 enforcing mode bits)

Tempdir workspace: `crates/alpha/src/lib.rs` present and clean; `vault/map.md` real;
`vault/` chmod `0o000`; root `CONTEXT-MAP.md` → symlink to `vault/map.md`.

```
ctx_map.is_file()          = false            <- fail-open: root map omitted silently
ctx_map.metadata()         = Err("Permission denied (os error 13)")
crates.exists()            = true
crates.metadata().is_dir() = Ok(true)
new ctx_map  -> HARD ERR: Cannot stat .../CONTEXT-MAP.md: Permission denied (os error 13)
new crates   -> walk
```

Old behavior end-to-end (code-path reading): discovery omits the unstatable map, the
scan walk finds nothing named `CONTEXT.md`/`CONTEXT-MAP.md`, the symbol table builds
cleanly, zero violations ⇒ `Ok(vec![])` — the lint prints OK while the root context map
is present but unstatable. This is the bd-noted silent-green window: scan roots are
practically backstopped because `collect_crate_src_dirs` re-stats identical paths
fail-closed and aborts, but nothing re-checks the root map. New behavior: hard error
naming the path.

## Test strategy

New tests live in the file's existing `tests` module, named:

- `discovery_unstatable_root_context_map_fails_naming_path` — the bd-noted window.
- `discovery_unstatable_scan_root_fails_naming_path` — the phase discriminator below.
- `discovery_absent_roots_still_pass` — `NotFound` = absence.
- `discovery_symlinked_root_context_map_to_readable_file_is_discovered` — symlink
  resolution preserved.
- `discovery_clean_workspace_still_passes` — clean tempdir stays green.

Per-file ACL denial is not portable in unit tests; a symlink whose target sits under a
`0o000` directory produces exactly the bd-noted selective denial (parent of the symlink
stays fully statable, so scan roots stat cleanly). Tests reuse the existing
`tmp_workspace` helper and the rc-7a0wj root/mode-insensitive skip guard: probe the
denial first; if the probe stat unexpectedly succeeds, restore permissions, `eprintln!`
a skip line, and return. All permission restore paths run on every exit from the
denied region.

The scan-root test also pins *which phase* failed: besides the unstatable first scan
root (`crates` → symlink into a `0o000` vault), the fixture adds a second scan root
`examples/` containing an unreadable `0o000` subdirectory `examples/blocked`, which is
statable but not walkable. The skip guard must check BOTH denials —
`crates.metadata()` fails with `PermissionDenied` AND
`std::fs::read_dir(examples/blocked)` fails with `PermissionDenied` — because a
readable `blocked` sentinel would let the unchanged binary produce the same
`Cannot stat`-shaped diagnostic and the test would no longer discriminate phases. The
fixed binary must report `Cannot stat …/crates` — discovery errors before any walk
starts (`crates` precedes `examples` in `SCAN_DIRS`). The unchanged binary instead
reports `cannot walk …/examples/blocked` (discovery skips the unstatable root, walks
`examples`, and trips the walker on `blocked`), so the assertion distinguishes the
discovery probe from the pre-existing `collect_crate_src_dirs` backstop.

Lint-level error assertions use `Result::expect_err` — `Violation` implements `Debug`,
so it compiles under every feature unification (the file's `parse_err` match helper
exists only because `syn::Item`'s `Debug` is feature-gated, which does not apply here).

`TMPDIR` on this host enforces mode bits (probe above), so tempdir-based denial tests
are meaningful here and self-skip where they are not.

## Affected crates

- `xtask` (`scripts/xtask/src/lint_context_citations.rs` only): two discovery probes
  become fail-closed; new tests in the same file's `tests` module.

## Architecture boundaries

Tooling-only change. No runtime/DSL/component/service/language/function surface is
touched; no crate outside `scripts/xtask` changes; no new dependencies (tempfile,
walkdir, syn already in the test/dev surface of the file).

## Callers and old predicates (checked)

- Caller: `main.rs:581` matches `Result` — no boolean predicate to migrate.
- Tests: no existing test asserts discovery's `is_file()`/`exists()` behavior;
  `lint_context_citations_discovers_context_files` exercises the clean discovery path
  and keeps passing. `collect_crate_src_dirs_inaccessible_scan_root_is_err` (rc-7a0wj)
  already covers the collector's scan-root stat. The new lint-level scan-root test
  distinguishes the phases by message shape (see Test strategy): discovery must report
  `Cannot stat <scan root>`, while the unchanged binary reports the walker's
  `cannot walk <unreadable subdir>`.

## Non-goals

- Walk-entry `is_file()` re-stat at ~:952 inside the scan walk: operates on paths
  already yielded by the walker inside a validated directory — a distinct, narrower
  class; left unchanged here (candidate for a follow-up bd if review wants it closed).
- Link-resolution `exists()` probes in `check_md_link` (~:763): a stat error there
  yields a false *positive* (violation), not a false green.
- Any amendment to the archived rc-7a0wj change.

## Alternatives considered

- `symlink_metadata()`: would treat a dangling root-map symlink via the "not a file"
  arm instead of `NotFound`; outcome-equivalent, but `metadata()` is the smaller
  semantic delta from `is_file()`/`exists()`. Rejected in favor of `metadata()`.
- Hard-fail on `Ok`-but-not-a-file (e.g. a *directory* named `CONTEXT-MAP.md`):
  rejected — current behavior silently ignores it and that is absence semantics, not a
  stat failure.
- Fixing discovery by routing the root map through the walker: rejected — the root map
  sits outside `SCAN_DIRS` and a dedicated probe is the blessed pattern.

Single phase. Bd: rc-ad6xk.

## Implementation evidence

- Real-repo lint (`cargo xtask lint-context-citations`, worktree root, exit 0):
  `lint-context-citations: OK (0 violations)`
- Serial test suite (`cargo test -p xtask -- --test-threads=1`, exit 0), under
  `Running unittests src/main.rs`:
  `test result: ok. 824 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.97s`
- Pre-edit validation (`openspec validate citation-discovery-fail-closed --type change --json`):
  `valid: true`.
- Skip guard scope: only tests 1 and 2 (`discovery_unstatable_root_context_map_fails_naming_path`,
  `discovery_unstatable_scan_root_fails_naming_path`) self-skip under root/mode-insensitive
  filesystems via the guarded probe; tests 3-5 have no skip path. This machine ran both
  denial fixtures with the denial ACTIVE (no skip lines in the suite output).
- Holistic-review minor resolution: added portable pin test discovery_root_context_map_directory_is_skipped for the root-map non-file Ok arm (spec SHALL success-branch); the scan-root non-directory Ok arm pin is filed as bd follow-up rc-unjre.
