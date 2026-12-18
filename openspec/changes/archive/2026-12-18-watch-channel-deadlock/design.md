# Design: watch-channel-deadlock

## Audit (bd rc-03kjn deliverable 1)

**Producer.** `reload_watcher.rs:199` creates `mpsc::channel::<notify::Result<Event>>(64)`.
The notify callback (`:201-206`, `RecommendedWatcher::new(move |res| tx.blocking_send(res))`)
is the only producer. notify 8.2.1 invokes it synchronously on the notify
event-loop thread while that thread drains inotify events.

**Consumers.** `run_reload_loop` (`:649`) is the only drainer: first-event recv
(`:681/:684`), then debounce-window drain (`:710/:713`).

**Registration sites that block on the notify thread.** notify's inotify
backend answers `Watcher::watch`/`unwatch` from the same event-loop thread
that runs the callback; each call sends a command and blocks awaiting the
reply. Sites: the initial recursive-watch loop (`:215-220`) and the initial
dev-target reconciliation (`:227` via `reconcile_subscriptions`, `:442` watch,
`:459` unwatch). These are the ONLY watcher calls before the consumer starts.
In steady state, subscription reconciliation runs as the second future of the
same `tokio::try_join!` as the reload loop (`:370-389`) and performs further
watch/unwatch calls concurrently with event delivery.

**Deadlock chain.** Once the first recursive watch is registered, events
flow. The 65th undrained event blocks the notify thread in `blocking_send`.
Any subsequent `watch()`/`unwatch()` — during initial registration or in the
steady-state reconciliation task — then blocks forever awaiting a reply the
blocked thread never sends. During initial registration the consumer has not
started, so nothing drains the channel; during steady state a burst arriving
while a reload pass is in flight can wedge the reconciliation task the same
way.

**Shutdown path.** Both tasks honor the `CancellationToken`. notify 8.2.1 runs
its inotify loop on a DETACHED thread: `INotifyWatcher::run` spawns it with
`thread::Builder::spawn`, and `Drop` only sends `EventLoopMsg::Shutdown` and
wakes the loop (`inotify.rs`: `run`/`Drop`) — it does not join. The CLI
cancels the watcher token and does not join the spawned watcher task
(`run.rs:532-578,648`). Under the old code the wedged notify thread never
processes the Shutdown message and the wedged watcher future never
completes, so the process leaks a blocked thread and hangs on exit. The fix
guarantee is therefore: bounded completion of the Camel watcher task WITHOUT
draining the queue, at any queue depth. Completion of the Camel task does not
by itself prove notify-thread exit; non-blocking delivery is what lets the
detached loop process Shutdown promptly.

**What each event triggers** (`classify_event`, `:990`): `RouteFile` or
`ScriptSource` → one full reload pass (discovery + source-hash diff; script
edits intentionally ride the full pass); `DevTarget` → per-route
`ReloadTemplates` dispatch resolved from `dev_map.routes_for(path)`;
otherwise ignored. Consequence: a *dropped* `DevTarget` event leaves a
surviving route stale even after a full pass (the pass only rebuilds routes
whose definitions changed). Coalescing must therefore cover both triggers.

## Approach (deliverable 2)

**Producer side — never block.** Extract a sync helper
`forward_watch_event(tx, res, overflow_flag: &AtomicBool, overflow_wake: &Notify)`:
on `Err(_)` from `tx.try_send(res)` (both `Full` and `Closed`; `Closed` is
benign), `overflow_flag.store(true, Ordering::Release)` then
`overflow_wake.notify_one()`. No allocation, no blocking, capacity unchanged
at 64 (bounded). The callback closure holds `Arc<AtomicBool>` + `Arc<Notify>`
shared with `run_reload_loop`.

**Wake primitive — why Notify and not checks alone.** Checking the flag at
loop sites is necessary but NOT sufficient: the consumer can drain every
queued event inside the first-event loop (`:673-698`, all classified `None`)
or the drain window and park with an empty channel before the producer's
flag store lands (store-after-Full is unbounded in time on a preempted
producer thread). `tokio::sync::Notify::notify_one` closes this race: with
no waiter it stores one permit inside the `Notify`, so the next
`notified()` completes immediately; with a waiter it wakes it. Store-then-
notify ordering means a delivered permit implies the flag is already set.

**Stale-wake rule (producer paused after the store).** A permit can also
arrive LATE: the producer may pause between `store(true)` and
`notify_one()`, while the consumer clears the flag, finishes recovery, and
starts batching a later edit. A wake with no pending overflow therefore
MUST NOT discard in-flight work:

- drain-window `notified()` fires: reload the flag (`load`, Acquire).
  True → stop draining and fall through to batch processing; the outer-top
  swap then sees the flag and runs recovery (the in-flight batch keeps its
  own semantics AND recovery covers the overflow). False → stale permit
  from an already-recovered overflow: keep the current batch and its
  original deadline, keep draining.
- first-event `notified()` fires: true → exit batch building with no batch
  and return to the outer top (recovery fires with no queued event).
  False → resume waiting for an event (the stale permit is consumed).
- outer-top `swap(false, AcqRel)` remains the single recovery trigger.

Deterministic tests must cover both delayed interleavings: a wake stored
during recovery arriving during a later batch (batch preserved), and a
dropped dev-target edit behind ignored events followed by a distinct later
edit.

**Re-overflow during recovery.** The flag stays raised across a rescan if a
NEW overflow lands during it (`swap` clears only the value read at pass
start; a later store re-raises for the next pass). Cancel semantics are
untouched: the existing shutdown branches keep their `biased;` priority,
and `notified()` never preempts cancellation inside `select!`.

**Non-blocking scope.** "Never blocks" means the callback never waits for
queue capacity or for the consumer to drain: `try_send` is immediate, and
the `Notify::notify_one` path at worst takes Notify's internal lock, which
is bounded and never held across a wait.

**Rescan semantics — mirror the ordinary pass exactly.** On confirmed
overflow the consumer runs, once:

1. `reload_pass()`. On `Ok(outcome)`: if `!outcome.aborted`, publish
   `publish_script_sources(&outcome.rebuilt, &outcome.removed)` BEFORE
   refreshing the map; an aborted pass publishes nothing (`:743-758`
   semantics).
2. `dev_map = dev_provider()`; `publish_parents(&parents_tx, &dev_map, ..)`.
3. Dispatch set: surviving routes WITH A REGISTERED TEMPLATE/PROTO RELOAD
   TARGET (`dev_map.has_targets_for(route_id)` — the registered
   `ReloadTemplates` target check; script-only routes ride the full pass,
   not per-route dispatch) that were NOT successfully rebuilt by the pass
   (`:768-770` semantics), each dispatched once through the existing bounded
   `dispatch_reload`; after each SUCCESSFUL dispatch, re-derive `dev_map`
   and `publish_parents` (`:772-783` semantics). Failed/timed-out
   dispatches keep existing behavior (WARN log, no commit).

**Guarantee.** A confirmed overflow alone cannot skip a reload attempt:
recovery runs the full pass and attempts one dispatch per surviving route
with a registered template/proto reload target even when every dropped
event's path identity was lost. Recovery guarantees an attempt, not a
commit: existing failure, abort, and timeout semantics apply unchanged.

**Test seam for deterministic saturation.** `watch_and_reload_inner` gains a
watcher-factory parameter (generic `Fn(event_closure) -> Result<W>`,
`W: Watcher + Send`, crate-internal); production callers pass a
`RecommendedWatcher` factory, so public signatures are unchanged. Tests
inject a fake `Watcher` whose first `watch()` fires the production callback
closure more than 64 times before returning, which deterministically
establishes a full channel (and dropped overflow) while a later
registration is still in flight — impossible to prove with folder counts or
post-ready bursts on inotify (existing content emits no events).

## Affected crates

- `camel-core`: `hot_reload/adapters/reload_watcher.rs` only (vertical-slice
  internal; no port, model, or component-exec changes).

## Architecture boundaries

Change stays inside the hot_reload vertical slice (ADR-0045 slice rule); no
runtime-bus, DSL, component, or language surface changes. ADR-0004 atomic
swap semantics untouched. Public API unchanged.

## Alternatives considered

- **Checks-only (no wake primitive)** — rejected: drain-then-park race loses
  the wake (expert round 1, finding 1).
- **Second capacity-1 `mpsc` wake channel** — equivalent guarantee, more
  plumbing (a second receiver in every select) for the same permit semantics
  `Notify` already provides. Rejected.
- **Unbounded channel**: removes the deadlock but admits unbounded memory
  growth under sustained bursts — rejected by the mission constraints.
- **Bounded path-set mailbox** (mutex-protected coalescing set + tick):
  preserves partial path identity below a cap, but adds a shared mutex and a
  second data structure for marginal precision gain over the flag; the
  conservative rescan already covers the lost paths. Rejected as complexity.
- **Larger capacity**: only delays the threshold; the blocking call remains.
  Rejected.

## Phases

Single phase: fix, tests, spec delta, gates.

## Deliverable 5 (docs)

No doc describes the watcher's channel capacity or event-delivery limits
(checked `docs/**`, README); ADRs are out of scope per mission constraints.
No doc changes.
