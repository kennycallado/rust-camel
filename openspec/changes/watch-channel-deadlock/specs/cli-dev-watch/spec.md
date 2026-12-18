## ADDED Requirements

### Requirement: Bounded watcher event delivery

This requirement is ADD-only: it adds overflow behavior and does not modify
any existing `cli-dev-watch` requirement or scenario. Ordinary template-only,
script-only, and mixed-batch handling (including debounce coalescing and the
single-pass rule for combined script and route-file edits) is unchanged by
this requirement.

The watcher's event channel SHALL be bounded, and the notify callback SHALL
deliver events without waiting for queue capacity or for the consumer to
drain: when the channel is full, the callback SHALL coalesce the overflow
into a pending-rescan flag plus a stored wake that survives the consumer
draining the channel and parking, and the consumer SHALL observe the flag
after finishing its current batch or on its next wake, whichever comes
first. A wake with no pending overflow SHALL NOT discard in-flight work: the
current batch and its deadline survive it. A confirmed overflow SHALL
independently trigger one conservative recovery pass, even when no queued
event starts a batch. The recovery SHALL run the full reload pass and SHALL
attempt one reload dispatch for every surviving route with a registered
template/proto reload target that the pass did not rebuild, so an overflow
alone cannot skip a reload attempt; recovery guarantees an attempt, not a
commit, and existing pass-abort, dispatch-failure, and timeout behavior
applies unchanged. Watching, unwatching, reload, and shutdown SHALL stay
responsive at any queue depth.

#### Scenario: callback send never blocks on a full channel

- **GIVEN** the event channel is filled to capacity and its receiver is not
  drained
- **WHEN** the producer-side send helper is invoked for additional events,
  with the invocation bounded by a timeout independent of the sender
- **THEN** every invocation returns without blocking, sets the pending-rescan
  flag, stores a wake that survives the drain-and-park race, and the queued
  events remain readable in order

#### Scenario: overflow during registration stays responsive

- **GIVEN** a starting watcher whose event channel is driven to capacity by
  callback deliveries that occur BEFORE a remaining `watch()` registration
  call completes
- **WHEN** that registration call runs against a full channel
- **THEN** the registration completes without blocking, the ready barrier
  fires within a bounded timeout, the overflow is coalesced into recovery,
  and a distinct later tracked edit triggers its reload within a bounded
  timeout

#### Scenario: post-ready burst stays responsive

- **GIVEN** a ready watcher watching more than 64 folders whose contents
  change in a burst
- **WHEN** the burst is delivered and a tracked file is edited afterwards
- **THEN** the later edit triggers its reload within a bounded timeout

#### Scenario: shutdown completes while the channel is full

- **GIVEN** a watcher whose event channel is full of undelivered events at
  the moment shutdown is requested
- **WHEN** shutdown is requested and the watcher is dropped or stopped,
  bounded by a watchdog that does not depend on the watcher itself
- **THEN** the watcher task completes within the bound without draining the
  queue instead of hanging

#### Scenario: a wake with no pending overflow preserves the in-flight batch

- **GIVEN** the consumer has already recovered from one overflow, and a
  stored wake from that overflow arrives only after the consumer has started
  batching a later edit
- **WHEN** the wake fires during the later batch
- **THEN** the pending overflow flag is absent, the later batch is kept with
  its original deadline, and its edit triggers its own reload normally

#### Scenario: dropped dev-target edit behind ignored events is recovered

- **GIVEN** an overflow whose per-route path identity is dropped, followed
  by a dev-target edit for a surviving route that arrives behind
  events the consumer ignores
- **WHEN** the consumer processes the batch and then observes the pending-
  rescan flag
- **THEN** it runs one full reload pass and attempts one reload dispatch for
  that route, and a distinct later edit still triggers its own reload
