# Design: atomic-write-flake

## Probe (Phase A — mandatory, before any code change)

All probe logs: `/home/shared/tmp/atomic-write-flake/probe-logs/` (deleted at park).
Target dirs: `/home/shared/tmp/atomic-write-flake/{target,load-target,load-target-b,sweep-target}`
(all ntfs3; deleted at park). `TMPDIR` per run stated inline.

### What the tests assert, and where they panicked

- `atomic_write_durable_true_succeeds_and_persists_content`: panic at
  `atomic_write.rs:241` = `.unwrap()` on `atomic_write`'s `Result` — the helper
  returned `Err`. The target-existence, content, and filtered `out.bin` count
  assertions (:243–252) were never reached.
- `atomic_write_durable_still_persists_content_after_the_migration`: panic at
  `:651` = same shape — `.unwrap()` on the `Result` (:656–674 unreached).
- Both are the only tests exercising the `durable=true` deltas over `durable=false`:
  `temp_file.sync_all()` (:96) and `fsync_parent_dir` open+`sync_all` (:124/:151).
  Every step is wrapped in a `tokio::time::timeout(write_timeout, …)`; the tests pass
  a 5 s `write_timeout` fixture value — it is not a production constant.
- The same sweep's `durable=false` test passed — the fsync-durability path is the
  code delta between the failing and the passing tests, so it is consistent with the
  failures, though the original error itself is unknown.

### Probe matrix

| run | TMPDIR | load | result |
|---|---|---|---|
| R0 ×3 (+1 unlogged) | `/home/shared/tmp` (ntfs3) | idle | green ×3 (1 earlier exit-101 before logging was in place; immediately green after — noted as anomaly, no panic text) |
| L1 ×5 | `/home/shared/tmp` | workspace `--lib` compile (ntfs3 target dir) | green |
| L2 ×5 | `/home/shared/tmp` | compile + second lane (ntfs3 target dir) | green |
| P4 ×36 | `/home/shared/tmp` | 12 concurrent test binaries × 3 rounds | green |
| P6 ×30 | `/home/shared/tmp` | double workspace compile + 6 concurrent copies × 5 | green |
| P5 ×1 | `/home/shared/tmp` for cargo+rustc+tests (mission-702 invocation shape) | full workspace `--lib` sweep | **aborted at camel-cli** (26 job tests need a pre-built `camel` binary — emulation harness artifact; camel-component-file never ran) |
| P5b ×1 | `/home/shared/tmp` for cargo+rustc+tests, camel binary pre-built, `--no-fail-fast` | full workspace `--lib` sweep, exact mission-702 shape | **green, EXIT=0** — flake not reproduced (probe log `p5b-sweep.log`) |
| P7 | both | 8 dd writers + timed fsync loop | p50 3.7 ms ntfs3 / 8.9 ms ext4; max 44.5 ms; 0 over 5 s |

P0 syscall probe (idle, python3): ntfs3 `fsync(file)` OK 9.6 ms, `fsync(dir)` OK
1.9 ms, `rename` OK; ext4 all OK, faster. No deterministic EINVAL at idle.

### Classification: (a) environment — best-supported explanation

Kernel ntfs3 (6.18.67) has documented defects consistent with the observed shape —
plausible mechanisms; the original error is unknown:

1. **Spurious EINVAL from fsync on a healthy file** — `ni_write_parents()` walks the
   MFT record without `ni_lock`; a concurrent rearrangement (heavy parallel
   create/rename/delete churn on the same volume) makes fsync return `EINVAL` and mark
   the inode bad until eviction (ntfs3-deadlock-lab, D5, still in linux-next
   next-20261029). The Dec 2025 Paragon patch ("fsync files by syncing parent inodes")
   made every file fsync walk parent inodes — widening this race to plain
   `temp_file.sync_all()` and to our `fsync_parent_dir`.
2. **45 s+ volume-wide write stalls** — resident-file races (D1 family) hang
   writers/writeback for 45–46 s with a "whole system freezes" spread; any such stall
   trips the helper's 5 s `tokio::time::timeout` → `Err` → the unwrap panics at :241/:651.

Mission 702's exact panic text is unrecoverable (worktree deleted; bd names tests and
line numbers only), so the errno is stated from the kernel record, not from a captured
log. 79 logged targeted runs (3+5+5+36+30 per the matrix — three of them idle R0)
plus one exact-shape full sweep (P5b, EXIT=0 — both tests passed) did not reproduce:
the failure class consistent with these defects is probabilistic under MFT churn,
not deterministic at probe load levels; mission 702's original error is unknown.

Eliminations, limited to what the evidence rules out: **(b)** silent content
corruption as the cause of these two failures — both panics are on the helper's
`Result` unwrap before any content check ran, and error propagation on fsync failure
is the documented contract; no content assertion has ever failed, and the
`durable=false` path (identical minus the fsync operations) passed in the same sweep.
Other hypothetical orderings are not exhaustively excluded — no content-loss evidence
exists anywhere, though. **(c)** shared-fixture collisions — `tempfile::tempdir()` is
unique per call and temp names carry a random infix, so path collisions are ruled out
by source inspection; broader harness effects cannot be fully excluded by evidence,
and none is known (no process-globals exist in the module).

## Approach (Phase B(a) — environmental)

Test-side precondition in the two durable tests: after `tempfile::tempdir()`, gated
`#[cfg(target_os = "linux")]`, statfs the dir (libc `statfs`,
`NTFS3_SUPER_MAGIC = 0x7366746e`). The
skip fires ONLY when detection succeeds and the magic matches; on a non-match or a
detection failure the test runs its full original assertion set. On skip, print the
named reason to stderr (filesystem, both kernel mechanisms, rc-3680l, what the test
would assert) and return. No `#[ignore]`; the skip is conditional, self-enforcing
(no lane or AGENTS.md edit), and prints why. stderr on successful tests is visible
via `cargo test -- --show-output`; the full-suite exit-0 check stays a separate gate
command. A small `#[cfg(target_os = "linux")]` helper with a SAFETY-commented
`libc::statfs` call serves both tests.

Plus: CONTEXT.md test-environment row; bd rc-3680l description update (mechanism).

## Affected crates

- `camel-component-file`: `src/atomic_write.rs` test module only + CONTEXT.md row.

## Architecture boundaries

Components layer, test code only. No api/model surface, no public types, no
production behavior change. The durability contract (temp fsync → rename → parent-dir
fsync, errors propagate) is untouched per mission constraint.

## Alternatives considered

1. **Retry EINVAL in `atomic_write`** — rejected: changes production durability
   behavior (contract: errors propagate), kernel-bug whack-a-mole in production code,
   forbidden by the mission constraint.
2. **`#[ignore]` the tests** — rejected by the mission order (silent skips banned).
3. **Lane edit: `TMPDIR=/tmp` in the AGENTS.md row** — allowed by the order but
   rejected: hides the mechanism in AGENTS.md and needs every future sweep author's
   cooperation; the statfs precondition is self-enforcing and prints its reason.
4. **Explicit override env var for the temp dir** — rejected: requires sweep authors
   to set it; auto-detection needs nothing and cannot be forgotten.
5. **Larger test timeout (5 s → 120 s)** — rejected: a 46 s write stall SHOULD fail
   the helper (timeout contract); hiding it would misrepresent production ntfs3
   behavior rather than fix the test environment.
