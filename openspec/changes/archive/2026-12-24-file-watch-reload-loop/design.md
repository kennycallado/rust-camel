# Design: file-watch-reload-loop

## Approach

Two coordinated fixes in the watcher, sized by the probe evidence.

### Probe evidence (bd rc-95r90)

Real-fs repro in this worktree, `camel run --watch` binary built from
`a65c13318`:

- 65 subdirs × 1 route yaml: **583 passes in 5 s**, each logged
  `event overflow — recovery pass`; `file change detected` fires **0** times
  (no pass is event-driven; every pass is overflow recovery).
- 30 subdirs: **0 passes**. The boundary is the 64-slot channel.
- Instrumented event dump: startup delivers exactly one
  `Access(Open(Any))` event per watched subdirectory — notify's recursive
  registration walk opens each dir — 65 events into a 64-slot channel.
- Every pass's discovery reads all 65 route files; each `fs::read` emits
  `Access(Open)` (the file's parent dir is watched recursively). 65 new
  events per pass, consumer busy → `try_send` fails → flag → next recovery.
- The per-pass "applying 65 reload action(s)" entries are all `Skip`
  actions (hashes converge); cosmetic noise, not the loop driver.

### Fix 1 — source-side drop of unusable events (`forward_watch_event`)

`classify_event`'s first gate is `is_reload_kind` (Create/Modify/Remove
only). Everything else — every `Access(Open)` from discovery reads,
template-reload reads, and watch registration — can never classify, yet it
occupies channel slots. The callback now applies the same gate **before**
`try_send`, so unusable events never create queue pressure. This is
observationally identical for the consumer: an event the loop would have
ignored is now never delivered; every classified trigger keeps its lane.

Kernel rescan notices: notify maps inotify `IN_Q_OVERFLOW` to
`Event::new(EventKind::Other).set_flag(Flag::Rescan)`
(notify-8.2.1 `src/inotify.rs:212`). The filter must not silently discard
that signal: `event.need_rescan()` arms the existing overflow flag + wake
(events were dropped by the OS — exactly what recovery handles) instead of
forwarding an event that would classify `None` anyway.

### Fix 2 — backoff between sustained recoveries (`run_reload_loop`)

Defense in depth against any pass that generates its own channel pressure.
A counter of consecutive recoveries with no classified batch between them
is reset whenever a classified batch is processed. Once the counter reaches
5, the loop warns once (WARN level, then debug for further hits) and
**defers the next recovery by one debounce interval** (cancellation-biased
wait); the pending-rescan flag stays armed and is observed again at the
loop top after the backoff, so recovery is rate-limited — never dropped
and never permanently deferred. Under sustained pressure the worst case is
one recovery pass per debounce interval (~3/s at the 300 ms default)
instead of an unbounded loop; when the pressure stops, the loop settles
because the flag is no longer re-armed. A rescan notice arriving during
the backoff does not restart the interval: the deadline is set when the
recovery is deferred.

Scope of the rate bound: the counter and backoff apply to **consecutive**
recoveries — recoveries with no classified batch processed between them.
Any classified batch (route-file pass or dev-target dispatch) resets the
counter; an interleaved legitimate batch represents real work, not loop
fuel — the defect scenario has no classified batches at all. The
effective backoff is `max(debounce, 50 ms floor)` so direct
`watch_and_reload` callers passing `Duration::ZERO` still rate-limit.
Recovery semantics for finite bursts are unchanged: any single overflow
(or any burst of ≤5 consecutive recoveries) behaves exactly as rc-03kjn
specified, and a real edit hidden behind sustained overflow is picked up
by the next post-backoff rescan while pressure continues, whose full pass
diffs every route file. Ordering inside the callback: the rescan-flag
check happens BEFORE the kind filter, and kind-rejected events are dropped
WITHOUT arming the overflow flag.

After Fix 1 the backoff path is unreachable for fs-generated noise; it
exists so no future event source inside a pass can hot-spin recovery at
unbounded CPU.

### Behavior preserved

- Real edits: Create/Modify/Remove events still forward, classify, batch,
  debounce, and run one pass per settled edit (unchanged code path).
- rc-03kjn recovery: finite bursts (the synthetic saturation e2e injects
  `Modify` events; the real-fs burst test creates files → Create events)
  still forward, overflow, and recover. The backoff engages only at 5
  consecutive recoveries with no classified batch between them; both tests
  use 1–2 consecutive recoveries and interleave classified batches.
- Startup: registration `Access(Open)` events are dropped, so the startup
  recovery pass no longer fires for >64 folders — the recovery contract
  stays reserved for genuine saturation.

## Affected crates

- `camel-core`: `src/hot_reload/adapters/reload_watcher.rs`
  (`forward_watch_event`, `run_reload_loop`, inline regression tests). No
  signature changes; `camel-cli` untouched (its watch wiring is a pure
  consumer of the unchanged `watch_and_reload` API).

## Architecture boundaries

Runtime layer only (camel-core hot-reload adapter). No DSL, component,
service, language, or function changes; no port/adapter surface moves.

## Phases

Single-phase: filter + cap + regression tests land as one slice; they are
one defect (self-sustaining recovery) with one mechanism.
