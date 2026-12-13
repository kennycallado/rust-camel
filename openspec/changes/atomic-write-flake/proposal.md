# Proposal: atomic-write-flake

## Why

Mission 702's workspace `--lib` sweep (2026-12-11, `TMPDIR=/home/shared/tmp` on ntfs3)
failed exit 101: the two `durable=true` atomic_write lib tests panicked at the `.unwrap()`
on `atomic_write`'s own `Result` (`atomic_write.rs:241`, `:651`). Isolated re-runs pass;
the crate was untouched by that branch (bd **rc-3680l**, filed from mission 702 as a
pre-existing-failure exemption). Every workspace sweep that points `TMPDIR` at
`/home/shared` inherits this flake.

The mandatory probe (design.md § Probe) could not reproduce the failure live, but its
best-supported explanation is **environmental** (kernel ntfs3 documented defects —
spurious `EINVAL` from `fsync` on healthy files via the unlocked `ni_write_parents`
race, D5, still unfixed in linux-next as of 2026-10-29, and 45 s+ volume-wide write
stalls, D1 family — which trip the helper's write_timeout wrappers) — defects
ext4/tmpfs have not exhibited in any run to date; this is a narrow-mitigation-grade
classification, not a confirmed match. The durability contract itself is correct and
unchanged.

## What Changes

- `camel-component-file` (test code only): the two `durable=true` lib tests gain a
  test-side precondition. When the resolved temp dir sits on ntfs3 (statfs magic
  `0x7366746e`), the test skips **printing a named reason** (mechanism + rc-3680l).
  On every supported filesystem the full assertions run unchanged — content equality,
  temp cleanup, sweep interplay, mtime. No `#[ignore]`, no assertion removal.
- `crates/components/camel-file/CONTEXT.md`: a documented test-environment
  precondition row next to the durability contract.
- bd rc-3680l description updated with the mechanism (ordered by the mission).
- Explicitly excluded: any change to `atomic_write` production code, any change to the
  durability contract's strength, other crates' tests, AGENTS.md lane edits (the
  precondition is self-enforcing; no lane change is needed).

## Acceptance criteria

- The two durable tests still prove content persistence on ext4/tmpfs with every
  prior assertion intact.
- With `TMPDIR` on ntfs3, the crate's lib suite exits 0 and the skip reason is
  printed, naming ntfs3 and rc-3680l.
- Gates pass: `cargo test -p camel-component-file`, `cargo clippy -p
  camel-component-file --all-targets -- -D warnings`, `cargo fmt --check --all`,
  `cargo xtask lint-test-sleep`, `cargo xtask lint-unwrap`,
  `cargo xtask lint-context-citations`, `openspec validate atomic-write-flake`.

## Risk budget

Small, test-only change in one crate. Main risk is an overbroad skip — accepted scope
is only the two durable tests, gated on the ntfs3 magic value only. The production
durability path is untouched. If a future probe shows the same signature on another
filesystem, the precondition widens with evidence, not by default.
