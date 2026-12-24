# Delta: cli-dev-watch

## MODIFIED Requirements

### Requirement: Bounded watcher event delivery

Ordinary template-only, script-only, and mixed-batch handling (including
debounce coalescing and the single-pass rule for combined script and
route-file edits) is unchanged by this requirement's event-delivery
contract.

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

The notify callback SHALL apply the reload classification gate at the
source: an event whose kind no reload classification can accept (any kind
outside create, modify, and remove) SHALL NOT enter the channel and SHALL
NOT arm the pending-rescan flag, so reads of watched files (route
discovery, template reloads) and watch registration of a directory tree
cannot by themselves overflow the channel. The rescan check SHALL precede
the kind filter: a producer rescan notice (an event flagged as a
missed-events/rescan signal, e.g. notify's mapping of a kernel queue
overflow) SHALL arm the pending-rescan flag and wake instead of being
delivered as a classifiable event, because it reports dropped events.
Recovery SHALL remain unconditional: recovery passes with no classified
batch processed between them SHALL be counted, and from the sixth
consecutive recovery on, each next recovery SHALL be deferred by at least
one debounce interval — and never less than a positive floor, so a
zero-debounce configuration still rate-limits — while the pending-rescan
flag stays armed, so sustained overflow recovers at a bounded rate instead
of hot-spinning and recovery is never permanently deferred; a notice
arriving during the backoff SHALL NOT restart that recovery's interval;
the watcher SHALL warn once when the threshold is first reached, and a
classified batch SHALL reset the
counter. A ready watcher with more than 64 watched folders, a reload pass
that reads every route file, and neither a create/modify/remove event nor
a producer rescan/overflow notice in a two-second quiet observation
window that begins only after all prior edit and recovery work has
drained — no queued or debouncing edit events, no armed pending-rescan
flag, and no recovery deferred by the backoff — SHALL run zero reload
passes in that window.

#### Scenario: callback send never blocks on a full channel

- **GIVEN** the event channel is filled to capacity with delivery-eligible
  events (create, modify, or remove kinds) and its receiver is not drained
- **WHEN** the producer-side send helper is invoked for additional
  delivery-eligible events, with the invocation bounded by a timeout
  independent of the sender
- **THEN** every invocation returns without blocking, sets the pending-rescan
  flag, stores a wake that survives the drain-and-park race, and the queued
  events remain readable in order

#### Scenario: overflow during registration stays responsive

- **GIVEN** a starting watcher whose event channel is driven to capacity by
  callback deliveries that occur BEFORE a remaining `watch()` registration
  call completes
- **WHEN** that registration call runs against a full channel and one more
  delivery-eligible event is delivered with the receiver still held (its
  send fails and arms the flag) before the receiver is released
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

#### Scenario: a single overflow runs recovery exactly once

- **GIVEN** a ready watcher whose receiver is held so the channel can fill
- **WHEN** delivery-eligible events fill the channel to capacity, one more
  delivery-eligible event is sent (its send fails and arms the flag), and
  the receiver is then released
- **THEN** exactly one recovery pass runs for that overflow (observable as
  exactly one reload pass with no classified batch in between), the
  pending-rescan flag does not re-arm afterwards, and the watcher settles
  with no further recovery passes

#### Scenario: reload passes that read more than 64 watched route files settle

- **GIVEN** a ready watcher watching more than 64 folders of route files
  whose reload pass reads every route file, with all prior edit and
  recovery work drained at window start — no queued or debouncing edit
  events, no armed pending-rescan flag, and no recovery deferred by the
  backoff
- **WHEN** neither a create/modify/remove event nor a producer rescan/
  overflow notice occurs over a two-second quiet observation window
- **THEN** the watcher runs zero reload passes in that window (the read-
  generated events never reach the channel) instead of sustaining a
  recovery loop

#### Scenario: classification-rejected events never enter the channel nor arm overflow

- **GIVEN** a watcher whose watched tree is read by discovery or template
  reloads and whose tree has just been registered recursively
- **WHEN** the notify callback receives the resulting access-kind events
- **THEN** none of them are delivered to the channel, the pending-rescan
  flag stays unset, and no recovery pass is triggered by them

#### Scenario: a rescan notice arms recovery instead of entering the channel

- **GIVEN** the producer reports a missed-events/rescan signal (for example
  a kernel queue overflow mapped by notify)
- **WHEN** the callback receives that notice
- **THEN** the pending-rescan flag and wake are set (one conservative
  recovery pass follows) and the notice itself is not queued as a
  classifiable event

#### Scenario: sustained overflow recovers at a bounded rate while pressure continues

- **GIVEN** overflow arming repeatedly while no classified batch is
  processed between recoveries, past the five-recovery threshold, with
  notices still arriving
- **WHEN** the sixth consecutive overflow arms the flag
- **THEN** the watcher warns once at the threshold, the sixth recovery runs
  once its defer interval (one debounce interval, floored positive) has
  expired while notices are still arriving, notices arriving during that
  interval do not restart it, and that recovery picks up an edit whose
  event was dropped during the pressure (its full pass diffs every route
  file); when the pressure eventually stops, the next armed recovery still
  runs and the watcher settles

#### Scenario: one pass per settled edit with more than 64 folders

- **GIVEN** a settled watcher watching more than 64 folders of route files
- **WHEN** exactly one route file is edited and no further edits occur
- **THEN** exactly one reload pass runs and the loop settles with no
  further passes
