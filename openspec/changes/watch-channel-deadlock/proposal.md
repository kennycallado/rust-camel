# Proposal: watch-channel-deadlock

## Why

The hot-reload watcher's notify callback can stall route reload and SIGTERM
shutdown. `reload_watcher.rs` creates a 64-slot `mpsc` channel and the notify
callback delivers events with `blocking_send`. When more than 64 events queue
before the consumer loop starts (for example, more than 64 folders under a
watched root), the callback blocks the notify event-loop thread. notify's
`Watcher::watch` waits on that same thread for registration replies, so the
next `watch()` call never returns; the consumer loop that drains the channel
starts only after all registrations complete. The watcher task wedges, and
because the CLI cancels the watcher without joining it, the wedged task and
the blocked notify thread (which notify's `Drop` signals but does not join)
leak: the process hangs on exit.

User-reported (MQTT spike feedback, item 7) and code-confirmed. Bd: `rc-03kjn`.

## What Changes

- Replace the blocking callback send with a non-blocking send (`try_send`).
- On a full channel, set an atomic rescan flag and store a wake (via
  `tokio::sync::Notify`) instead of blocking: the consumer coalesces the
  overflow into one conservative recovery (full reload pass plus attempted
  dispatch for surviving routes with a registered template/proto reload
  target), so an overflow alone cannot skip a reload attempt. Memory stays
  bounded; the channel capacity is unchanged.
- Add deterministic tests: the callback send does not block on a full channel
  (receiver undrained, bounded wait independent of the sender); an overflow
  during registration stays responsive; a post-ready burst of more than 64
  events stays responsive; shutdown completes while the channel is full; both
  delayed-wake interleavings preserve in-flight batches.
- Add an ADD-only requirement to the `cli-dev-watch` spec: bounded,
  non-blocking event delivery under burst.

Explicitly excluded: unbounded channels or queues, changes to reload-pass
semantics, changes to debounce behavior, watcher target-derivation changes.

## Acceptance criteria

- The notify callback never waits for queue capacity or for the consumer to
  drain, at any queue depth.
- An overflow that occurs before a remaining registration completes does not
  block that registration; the ready barrier fires within a bounded timeout.
- A burst of more than 64 events after startup stays responsive: a later
  tracked edit is delivered within a bounded timeout.
- Stopping the watcher while the channel is full completes within a bounded
  timeout enforced by a watchdog that does not depend on the watcher
  (SIGTERM-hang regression test).
- A confirmed overflow triggers recovery that runs the full reload pass and
  attempts one dispatch per surviving registered-target route; recovery
  guarantees an attempt, not a commit (existing abort/failure/timeout
  semantics unchanged).
- All quality gates pass; `cli-dev-watch` gains the new requirement without
  modifying existing scenarios.

## Risk budget

Acceptable: conservative over-dispatch after an overflow (a full pass plus
attempted dispatches for surviving routes with a registered template/proto
reload target), since overflow is rare and a redundant reload is
semantically safe. Out of bounds: unbounded memory growth, blocking the
notify thread under any load, new load-time rejections, and behavior changes
outside the watcher's event-delivery path.

## Affected crates

`camel-core` (hot_reload vertical slice, `adapters/reload_watcher.rs`).
