# Proposal: file-watch-reload-loop

## Why

`camel run --watch` with more than 64 route folders reloads continuously
(~260 passes/s, ~107 % CPU) on v0.74.0 with no user edits (bd **rc-95r90**).
The startup hang was fixed by rc-03kjn (try_send + overflow flag + recovery
pass); the loop is a regression-shaped side effect of that recovery contract.

Probe evidence (real fs, worktree, 2026-12-23):

- 65 folders: 583 passes in 5 s (~117/s here), every one logged
  `event overflow — recovery pass`; 0 passes are event-driven.
- 30 folders: 0 passes. The threshold is the 64-slot event channel.
- Mechanism: notify's recursive watch registration opens every watched
  subdirectory (one `Access(Open)` event per folder), and every reload pass's
  discovery closure reads all 65 route YAMLs (one `Access(Open)` event per
  read). Those events reach the 64-slot channel, overflow it while the
  consumer is busy running the pass, arm the overflow flag, and the next
  loop iteration runs another recovery pass — which reads the files again.
  Self-sustaining. `Access` events can never classify (`is_reload_kind`
  rejects them), so the loop burns a full discovery diff every iteration.

## What Changes

- `crates/camel-core` `reload_watcher.rs` only:
  1. `forward_watch_event` drops events no reload classification can accept
     (kinds outside Create/Modify/Remove) at the source, before the bounded
     channel. Kernel rescan notices (`Event::need_rescan`, notify's
     IN_Q_OVERFLOW mapping, kind `Other`) are converted into the overflow
     flag + wake instead of being forwarded, because they mean "events were
     dropped".
  2. `run_reload_loop` rate-limits sustained overflow recovery: recoveries
     with no classified batch between them are counted; from the 6th on,
     each next recovery defers by max(debounce, 50 ms) (flag stays armed,
     recovery never dropped, deadline not restarted by new notices), with
     one warning at the threshold. A classified batch resets the counter.
- Tests: real-fs regression for >64 folders settling, one-pass-per-edit,
  recovery-runs-once; delta spec MODIFY of `cli-dev-watch` "Bounded watcher
  event delivery".
- No `camel-cli` changes, no docs, no other crates.

## Acceptance criteria

- 65-folder repro: zero reload passes over a two-second quiet observation
  window that starts only after all prior edit and recovery work has
  drained (no create/modify/remove event, no overflow/rescan notice, no
  armed or deferred recovery); before the fix it sustains >100 passes/s.
- A real route-file edit still triggers exactly one reload pass and then the
  loop settles.
- Overflow recovery still runs for real saturation (synthetic + real-fs
  burst) and runs once, not in a loop.
- `openspec validate file-watch-reload-loop --type change --json` passes.

## Risk budget

- Low risk: the callback filter is provably equivalent to the existing
  classification gate (`is_reload_kind` is classify's first check), so no
  legitimate reload trigger changes lanes.
- The backoff changes recovery timing only for sustained
  overflow-with-no-classified-batch, which is unreachable for fs-generated
  noise after the filter; recovery itself is never dropped — from the
  sixth consecutive recovery on, sustained pressure recovers at most once
  per max(debounce, 50 ms) interval instead of hot-spinning.
- Out of bounds: changing debounce semantics, dev-target derivation, or the
  rc-03kjn recovery contract for finite bursts.
