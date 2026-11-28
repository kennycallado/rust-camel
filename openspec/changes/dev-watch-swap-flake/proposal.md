# Proposal: dev-watch-swap-flake

## Why

`crates/camel-test/tests/dev_watch_script_test.rs`
(`script_edit_swaps_route_and_restored_content_skips`, bd `rc-5aiam`) fails
intermittently under heavy machine load. It failed inside the `gates-local.sh`
sweeps of missions 628 and 638, and it has been observed failing on a busy
standalone run. The failure is always the same assertion:

```
identical restored content must not swap the route,
got pass outcomes: [([dev-watch-script-swap-restore], []), (...)]
```

The test writes `SCRIPT_V2` then `SCRIPT_V1` back-to-back and assumes both
writes land inside one watcher debounce window. Nothing enforces that
assumption. The debounce window is wall-clock (`DEBOUNCE`, 300 ms) and is
anchored when the watcher receives the first classified event. If the restore
lands late — a descheduled test thread, or a blocked open/write before the
truncate — the window closes while `SCRIPT_V2` is still on disk, and the watcher
legitimately commits it (one rebuild) followed by the restore (a second
rebuild). The test then reads one or both rebuild outcomes, exactly the recorded
failure texts. A stall *after* the truncate instead exposes an empty file, and
that pass aborts without publishing (observed; see design.md).

The canonical spec (`openspec/specs/cli-dev-watch/spec.md`, "Script source
change handling") conditions the no-swap guarantee:

> **WHEN** the script file is edited and restored to its previous content
> before one debounce window closes, **without an intervening reload commit**
> **THEN** the reload pass skips the route because the folded source hash,
> compared against the currently committed generation, is unchanged

The contract is therefore not wrong; the test's precondition is unenforced.
The fix belongs in the test.

## What Changes

- **Test-only**, one file: `crates/camel-test/tests/dev_watch_script_test.rs`.
- Both script mutations move from `fs::write` (in-place truncate + write) to an
  atomic same-directory replacement: write a sibling temp file and `rename` it
  over the script path. A rename is one directory mutation, so a reader either
  observes the old inode or the new one; for the restore case both carry
  byte-identical content, so *every* pass triggered by the event is guaranteed
  to compute the committed hash, no matter how the batch splits.
- The expectation becomes order-independent: **no** pass published after the
  restore offset may report the route as rebuilt or removed. A split batch can
  no longer produce a legitimate rebuild, because no intermediate content ever
  becomes visible.
- Add the single allowed helper `read_publish_log_since` to snapshot the
  publish log from a stable offset under one lock acquisition.
- Part (a) — a genuine script edit swaps the route — is kept unchanged in
  intent and also uses the atomic replacement, so a pass can never observe a
  half-written or truncated script.

Explicitly excluded: no production code, no new dependency, no timeout change,
no `#[ignore]`, no retry loop, no sleep, no loosened assertion.

## Acceptance criteria

- The mechanism is established with captured evidence (poller timestamps,
  discovery contents, pass boundaries) before any edit, in `design.md`.
- `script_edit_swaps_route_and_restored_content_skips` still proves: a pass
  that observes identical script content does not swap the route, and a real
  edit still swaps it.
- 30 consecutive standalone runs green and 30 consecutive runs under
  synthetic CPU/IO load green.
- `cargo xtask lint-test-sleep` and `cargo xtask lint-unbounded-wait` green.
- No behaviour change; `skip_specs: true`.

## Risk budget

The only production-observable surface touched is the test's filesystem
strategy. Acceptable: the test becomes slightly slower (one extra file per
mutation) and relies on the watcher's directory subscription (production
already depends on it). Out of bounds: changing the watcher, the debounce, the
hash fold, or the spec; weakening the assertion to "eventually consistent".
