# Design: dev-watch-swap-flake

## Mechanism evidence (established before the fix)

The failing assertion is bd `rc-5aiam` / `rc-698s3`, observed once as
`[([dev-watch-script-swap-restore], [])]` and once as two pass outcomes.

**Causal chain (code).** `fold_source_hash` hashes the document body plus the
referenced script *contents* only (`crates/camel-dsl/src/discovery.rs:703`), and
`route_source_hash_stable_when_script_content_identical` already proves an
identical rewrite keeps the hash. Equal hash yields `ReloadAction::Skip`
(`crates/camel-core/src/hot_reload/application/reload.rs:104`), and
`derive_rebuilt_route_ids` excludes `Skip` (`.../reload_watcher.rs:592`). A pass
that observes committed bytes therefore *cannot* report the route. So
`rebuilt = [route]` proves the pass observed different bytes. The only
`rebuilt`-eligible content in this window is `SCRIPT_V2`; a truncated read makes
discovery fail and the pass abort (published only when `!aborted`, line 735).

**That means the debounce window closed between the two writes.** The deadline is
`receive(first event) + debounce` (line 687), so its position is
scheduling-dependent — the watcher behaved correctly; the test's premise ("both
writes land before the debounce closes") is unenforced.

**Reproduction.** A throwaway probe (identical harness, log of
`(instant, pass outcome)` and of the bytes the injected `discover_fn` observed at
each pass) was run on the mission worktree.

| condition | iterations | result |
|---|---|---|
| baseline, no load | 5 | gap 15–18 µs, discovery `V1`, one pass `([],[])` |
| 128 CPU + 4 fsync burners, pinned CPU 0 | 400 | max gap 38 µs; 1 write blocked 402 ms; 1 truncated read; 0 rebuilds |
| same, longer | 1200 | max gap 46 µs; 15 writes blocked >300 ms (max **2.70 s**); 7 truncated reads (all aborted, no publish); 0 rebuilds |
| injected 400 ms gap | 7 | 5 failures: discovery `V2` at +302 ms → publish `([route],[])` |
| injected 700 ms gap | 10 | **10/10**: discovery `V2` at +301 ms → publish `([route],[])`; slice has one entry, exactly `rc-5aiam` |

The natural survey never sampled a stall *between* the two writes (the observed
stalls sit inside `write()`, leaving the file truncated), but it proves this
test's own write path blocks for up to 2.7 s on this filesystem under load, and
the injected-gap rows prove the pass then reads `V2`. The 400 ms row's 5/7 (vs
700 ms 10/10) is the window-start lag: the receipt time must also precede the
second write.

## Approach

Both script mutations become atomic same-directory replacements:

1. `fs::write("scripts/enrich.rhai.next", bytes)` — the sibling path is not in
   the dev-target map and is not a route-file extension, so its events are
   unclassified and start no window.
2. `fs::rename(".next", "enrich.rhai")` — one directory mutation. Every observer
   sees either the old inode or the new one; for the restore both carry
   byte-identical content, so *every* pass the rename triggers computes the
   committed hash and must skip.

The rename is observable because the watcher subscribes to the script's **parent
directory** non-recursively (`reconcile_subscriptions` →
`watcher.watch(dir, RecursiveMode::NonRecursive)`,
`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:428`) and
`classify_event` classifies any event whose path is the script path as
`ScriptSource` (`.../reload_watcher.rs:989–995`). The inode swap therefore
cannot break the watch, and the destination path is always carried by the rename
event.

The expectation is order-independent: no pass recorded at or after the offset
may report the route. A split batch (or a duplicated event) is harmless because
every pass sees identical bytes. `read_publish_log_since` snapshots the log from
a stable offset under one lock acquisition, so a later publish cannot tear the
slice. Part (a) uses the same replacement, so a pass cannot observe a truncated
script — that mode was observed naturally and would turn the expected swap into
a `WAIT_BOUND` timeout.

### Coverage of the spec scenario

The scenario is now proven in two parts, and this is deliberate:

- **In-window coalescing** (the "edited and restored before one debounce window
  closes" clause) stays proven deterministically with a paused clock by
  `debounce_coalesces_rapid_edits`
  (`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1787`) and
  `script_and_route_edit_in_one_batch_single_pass` (`.../reload_watcher.rs:2344`).
  Those are the only places a two-write batch can be asserted without relying on
  wall-clock scheduling.
- **Skip on an equal folded hash** (the operative guarantee) is proven by
  `route_source_hash_stable_when_script_content_identical`
  (`crates/camel-dsl/src/discovery.rs:3316`) and end to end by this integration
  test.

So this test exercises less than before — it no longer puts `SCRIPT_V2` on disk
during (b) — and the removed part is covered by the paused-clock unit tests
above, not dropped.

No production code, no new dependency, no timeout change, no retry, no sleep,
no `#[ignore]`; the only new helper is `read_publish_log_since`.

## Affected crates

- `camel-test`: one integration test file,
  `tests/dev_watch_script_test.rs` (test body and one log-reader helper).

## Architecture boundaries

Test-only. The test drives the production Runtime watcher
(`camel_core::hot_reload::adapters::reload_watcher`) with the production-shaped
`camel-dsl` script provider; no DSL, Runtime, Component, Service, Language or
Function code changes. `skip_specs: true`, no behaviour change.

## Alternatives considered

- **Raise `WAIT_BOUND` / `DEBOUNCE`** — the failure is a window straddle whose
  gap can be seconds; a longer debounce only lowers its probability and slows
  the test. Rejected.
- **Single in-place write of identical bytes** — `fs::write` truncates first;
  the 7/1200 truncated observations prove a preempted writer exposes an empty
  file, which aborts the pass. Rejected.
- **Wait for quiescence and accept either outcome** — loosens the assertion to
  "eventually anything"; forbidden.
- **Retry the edit/restore until one batch is observed** — a retry loop, and it
  hides the unsound premise. Rejected.
- **Add a Runtime seam that pins the debounce window** — production change from
  a test mission. Rejected.

## Phases

Omitted: single-phase change.
