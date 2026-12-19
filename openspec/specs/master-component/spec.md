# master-component Specification

## Purpose
The camel-master component. It emits leadership transition and delegate
lifecycle metrics, exports a leadership state gauge, reconciles delegates
epoch-idempotently under an exact acquisition budget, and documents
split-brain fencing.
## Requirements
### Requirement: Master component emits leadership transition metrics for observed state edges

The master component SHALL emit the counter
`master_leadership_transitions_total` through the configured
`MetricsCollector` exactly once for each observed leadership-state
transition — `event` = `acquired` when the observed leading state
changes from not-leading to leading, `event` = `lost` when it changes
from leading to not-leading — with labels `lock` (the lock name) and
`route_id`. The initial leadership-watch snapshot establishes the
first state; a snapshot already leading SHALL be counted as one
`acquired` transition. Emission SHALL occur immediately before
`reconcile_event` processes the transitioning event. Repeated
identical watch deliveries and synthetic `StartedLeading`
re-dispatches produced by the delegate retry loop SHALL NOT emit.
Emission SHALL NOT be suppressed when subsequent delegate
construction fails.

#### Scenario: leadership acquired

- **GIVEN** a master consumer whose leadership watch snapshot or delivery changes the observed state to leading for lock `my-lock` on route `route-1`
- **WHEN** the supervision loop observes the not-leading → leading edge
- **THEN** the collector records `master_leadership_transitions_total` = 1 with labels `[("lock", "my-lock"), ("route_id", "route-1"), ("event", "acquired")]` before `reconcile_event` runs

#### Scenario: leadership lost

- **GIVEN** a master consumer that is leading whose leadership watch delivers a `StoppedLeading` event for lock `my-lock`
- **WHEN** the supervision loop observes the leading → not-leading edge
- **THEN** the collector records `master_leadership_transitions_total` = 1 with labels including `[("event", "lost")]` before `reconcile_event` runs

#### Scenario: repeated identical delivery does not re-emit

- **GIVEN** a master consumer that is not leading whose leadership watch delivers a `StoppedLeading` event
- **WHEN** the supervision loop observes the event with no leading-state change
- **THEN** no `master_leadership_transitions_total` observation is recorded

#### Scenario: synthetic retry re-dispatch does not emit

- **GIVEN** a master consumer that is leading whose delegate construction failed transiently, causing the retry tick to re-dispatch a synthetic `StartedLeading`
- **WHEN** the retry tick dispatches `reconcile_event` again
- **THEN** no additional `master_leadership_transitions_total` observation is recorded for the re-dispatch

#### Scenario: transition counted despite delegate construction failure

- **GIVEN** an observed not-leading → leading edge whose delegate endpoint construction returns a permanent error
- **WHEN** `reconcile_event` processes the event and propagates the error
- **THEN** the `acquired` transition was already recorded exactly once

### Requirement: Master component emits delegate lifecycle metrics with a uniform label schema

The master component SHALL emit the counter
`master_delegate_lifecycle_total` through the configured
`MetricsCollector` where every observation carries exactly the labels
`lock`, `route_id`, `event`, and `reason`. The component SHALL emit
`event` = `started` with `reason` = `none` when a delegate consumer is
spawned and the state becomes `Active`; `event` = `stopped` with
`reason` = `none` when teardown is attempted on an `Active`
delegate — the drain completing, or the drain timing out and the
delegate being aborted;
`event` = `create_error` with `reason` = `transient` or `permanent`
when delegate endpoint or consumer construction fails, matching the
existing retry classification, once per failed attempt;
`event` = `start_error` with `reason` = `transient` or `permanent`
once per delegate task that ends with an error while the consumer is not
stopping, matching the same classification. Stopping an
already `Inactive` delegate SHALL NOT emit.

#### Scenario: delegate started

- **GIVEN** a `StartedLeading` reconciliation whose delegate endpoint and consumer construct successfully
- **WHEN** the delegate consumer is spawned and the state transitions to `Active`
- **THEN** the collector records `master_delegate_lifecycle_total` = 1 with labels `[("lock", lock), ("route_id", route), ("event", "started"), ("reason", "none")]`

#### Scenario: delegate stopped after active

- **GIVEN** a master consumer in `DelegateState::Active`
- **WHEN** `stop_delegate` performs teardown on the active delegate (the drain completing, or the drain timing out and aborting the delegate)
- **THEN** the collector records `master_delegate_lifecycle_total` = 1 with labels including `[("event", "stopped"), ("reason", "none")]`

#### Scenario: inactive stop emits nothing

- **GIVEN** a master consumer in `DelegateState::Inactive`
- **WHEN** `stop_delegate` runs
- **THEN** no `master_delegate_lifecycle_total` observation is recorded

#### Scenario: endpoint construction fails transiently

- **GIVEN** a `StartedLeading` reconciliation whose delegate endpoint construction fails with a transient error
- **WHEN** the failure is classified by `is_retryable_camel_error` and swallowed for retry
- **THEN** the collector records `master_delegate_lifecycle_total` = 1 with labels including `[("event", "create_error"), ("reason", "transient")]`

#### Scenario: endpoint construction fails permanently

- **GIVEN** a `StartedLeading` reconciliation whose delegate endpoint construction fails with a permanent error
- **WHEN** the failure is classified and propagated for fail-fast
- **THEN** the collector records `master_delegate_lifecycle_total` = 1 with labels including `[("event", "create_error"), ("reason", "permanent")]`

#### Scenario: consumer construction fails transiently

- **GIVEN** a `StartedLeading` reconciliation whose endpoint constructs successfully but consumer construction fails with a transient error
- **WHEN** the failure is classified and swallowed for retry
- **THEN** the collector records `master_delegate_lifecycle_total` = 1 with labels including `[("event", "create_error"), ("reason", "transient")]`

#### Scenario: consumer construction fails permanently

- **GIVEN** a `StartedLeading` reconciliation whose endpoint constructs successfully but consumer construction fails with a permanent error
- **WHEN** the failure is classified and propagated for fail-fast
- **THEN** the collector records `master_delegate_lifecycle_total` = 1 with labels including `[("event", "create_error"), ("reason", "permanent")]`

#### Scenario: retry accumulation stays honest

- **GIVEN** one observed not-leading → leading transition followed by three failed construction attempts that the retry loop re-dispatches
- **WHEN** all attempts have been processed
- **THEN** exactly one `master_leadership_transitions_total` observation with `event` = `acquired` and exactly three `create_error` observations are recorded

### Requirement: Delegate reconciliation is epoch-idempotent

The Master component SHALL skip delegate recreation when a
`StartedLeading` delivery arrives while the delegate is Active and the
delegate's recorded leader epoch equals the currently published leader
epoch, and SHALL re-reconcile (drain, recreate, restamp the epoch bridge)
when the epochs differ, subject to the acquisition budget (see
"Delegate acquisition budget is exact" for the refused case). Stale-stamp
detection SHALL also be tick-driven: while leading with an Active
delegate whose stamp differs from the published epoch, the supervision
retry tick SHALL dispatch a reconciliation so the delegate is restamped
even when no watch delivery arrives.

#### Scenario: same-term duplicate delivery is a no-op

- **GIVEN** the delegate is Active at epoch E and the published leader
  epoch is still E
- **WHEN** a duplicate `StartedLeading` delivery is dispatched (watch
  re-delivery without a lease takeover)
- **THEN** the Active delegate is not stopped or recreated
  (`create_consumer_calls` stays 1) and no `stopped`+`started` lifecycle
  metric pair is emitted

#### Scenario: term bump while Active forces re-reconciliation

- **GIVEN** the delegate is Active at epoch E
- **WHEN** the published leader epoch becomes E' > E (coalesced flap across
  a takeover) and a `StartedLeading` delivery is dispatched
- **THEN** the delegate is drained and recreated exactly once and the new
  epoch-stamping bridge carries E'

#### Scenario: renewal-path epoch advance restamps on the next tick

- **GIVEN** the delegate is Active at epoch E and the published leader
  epoch advances to E' > E with no watch delivery (renewal-path clamp
  adoption of an out-of-band lease term)
- **WHEN** the supervision retry tick fires while the stamp is stale
- **THEN** a reconciliation is dispatched and the delegate is drained,
  recreated exactly once, and restamped at E'

#### Scenario: dead delegate with stale stamp resets instead of stopping

- **GIVEN** a bounded budget exhausted by the current acquisition epoch,
  an Active delegate at epoch E whose task has finished, and a published
  epoch E' > E with no watch delivery
- **WHEN** the supervision retry tick fires
- **THEN** the stale-stamp reconciliation runs before finished-handle
  teardown — the term bump resets the budget, the dead delegate is
  drained, and a new delegate is created stamped at E' (the consumer does
  not stop on the stale exhausted budget)

#### Scenario: real leadership edges still reconcile exactly once

- **GIVEN** the delegate is Inactive after leadership loss
- **WHEN** a genuine not-leading → leading edge is observed
- **THEN** the delegate is created exactly once regardless of the guard

### Requirement: Delegate acquisition budget is exact

Every delegate acquisition dispatch — the initial-snapshot reconciliation,
the observed-edge reconciliation, each retry-tick re-dispatch, and any
duplicate `StartedLeading` delivery that arrives while the delegate is
Inactive — SHALL count against the configured `max_attempts`, and within
the same acquisition epoch a consulted-exhausted budget SHALL perform no
create attempt. An acquisition epoch begins at an observed
not-leading → leading edge, at the initial snapshot, or at a term bump
detected by the epoch-idempotence guard — each resets the budget
unconditionally, while recreation after a reset remains subject to the
budget consult. An enabled bounded policy
SHALL perform at most N create attempts per acquisition epoch at
`max_attempts = N`, and exactly N under persistent transient failure
before further creates are refused; at `max_attempts = 0` (default)
retries SHALL remain unlimited; a disabled policy SHALL perform no create
attempt.

#### Scenario: transient failure at max_attempts = 1 attempts once

- **GIVEN** `max_attempts = 1` and a `StartedLeading` reconciliation whose
  delegate construction fails with a transient error
- **WHEN** the failure is classified and the budget is consulted
- **THEN** exactly one `create_error` observation with reason `transient`
  is recorded and the consumer stops with the budget-exhausted warning —
  no second attempt

#### Scenario: exhausted budget refuses a duplicate delivery

- **GIVEN** `max_attempts = 1`, one transient create failure already
  counted, and the delegate Inactive
- **WHEN** a duplicate `StartedLeading` watch delivery arrives before the
  retry tick stops the consumer
- **THEN** the delivery counts but performs no create attempt — no
  additional `create_error` observation is recorded

#### Scenario: term bump at exhausted budget re-acquires fresh

- **GIVEN** `max_attempts = 1` and a delegate that acquired successfully on
  its only attempt (budget exhausted) and runs Active at epoch E
- **WHEN** the published leader epoch becomes E' > E and the duplicate
  `StartedLeading` delivery reaches the guard
- **THEN** the term bump resets the budget, the delegate is drained and
  recreated, and the new bridge is stamped at E'

#### Scenario: persistent transient failure at max_attempts = 2 attempts exactly twice

- **GIVEN** `max_attempts = 2` and a `StartedLeading` reconciliation whose
  delegate construction keeps failing with a transient error
- **WHEN** the failure persists past the budget
- **THEN** exactly two `create_error` observations with reason
  `transient` are recorded and the consumer stops with the
  budget-exhausted warning

#### Scenario: disabled policy performs no create

- **GIVEN** a reconnect policy with `enabled = false`
- **WHEN** a not-leading → leading edge is observed
- **THEN** no create attempt is performed, no lifecycle `started`
  observation is recorded, and the consumer stops at the first retry tick

#### Scenario: unlimited default keeps retrying

- **GIVEN** `max_attempts = 0` (unlimited default) and a `StartedLeading`
  reconciliation whose delegate construction fails transiently
- **WHEN** retry ticks fire
- **THEN** re-dispatch continues without budget exhaustion

### Requirement: Master coordination documentation

The camel-master README SHALL document (i) that delegate drain runs after
leadership is already lost, so it can overlap a successor's lease, and
that the `x-camel-leader-epoch` fencing token enables split-brain safety
when a sink opts into rejecting stale epochs — enforcement is opt-in per
sink (ADR-0035) — rather than drain-before-takeover ordering providing
it; and (ii) how two `master:X:` routes in one process coordinate, per
backend: on Kubernetes they share one cached elector per lock name —
mutual exclusion is per-process, so when this process leads, both routes'
delegates run and only one process holds the lease; the default Noop
platform reports every route as leader and provides no cross-route or
cross-process exclusion. The documented
`delegate_retry_max_attempts` default SHALL be `0` (unlimited).

#### Scenario: operator reads the drain-and-fencing docs

- **GIVEN** the camel-master README
- **WHEN** an operator reads the "How It Works" section
- **THEN** it states the drain/lease overlap possibility, states that the
  epoch token enables split-brain safety when a sink opts into rejecting
  stale epochs (ADR-0035), and the options table shows
  `delegate_retry_max_attempts` default `0` = unlimited

#### Scenario: operator reads the lock-sharing docs

- **GIVEN** the camel-master README
- **WHEN** an operator runs two `master:X:` routes in one process
- **THEN** the README has told them that on Kubernetes the routes share
  one cached elector (exclusion is per-process; both delegates run while
  this process leads; one process holds the lease) and that the default
  Noop platform reports every route as leader with no exclusion

### Requirement: Master component exports leadership state gauge

The master component SHALL export the gauge `camel_master_is_leader{lock}`
through the configured `MetricsCollector` with value 1 while leadership is
held for `lock` and value 0 after leadership is lost. Emission SHALL occur
on the same observed leadership-state edges as
`master_leadership_transitions_total`, through the same code path (the
transition emission helper). The `lock` label value SHALL be the lock name,
identical to the leadership counters' `lock` label. The gauge provides
steady-state readability ("who leads lock X now"); the transition counters
retain their transition-only semantics and are not modified. The gauge
series appears on the first observed edge; no startup initialization is
required.

#### Scenario: gauge reads 1 while leadership is held

- **GIVEN** a master consumer whose leadership watch snapshot or delivery changes the observed state to leading for lock `my-lock`
- **WHEN** the acquire edge is emitted
- **THEN** the collector's `camel_master_is_leader` gauge for `lock="my-lock"` reads 1 for as long as leadership remains held

#### Scenario: gauge reads 0 after leadership is yielded

- **GIVEN** a master consumer that is leading for lock `my-lock`
- **WHEN** the leadership watch delivers a `StoppedLeading` event and the leading → not-leading edge is emitted
- **THEN** the collector's `camel_master_is_leader` gauge for `lock="my-lock"` reads 0

#### Scenario: gauge uses the uniform lock label

- **GIVEN** a master consumer configured with lock name `my-lock`
- **WHEN** any leadership-state edge is emitted
- **THEN** the gauge series carries exactly the label `lock="my-lock"`, the same label schema the `master_leadership_transitions_total` counter uses

### Requirement: Delegate task failures are classified

When a delegate task ends with an error and neither the stop token nor the parent consumer context is cancelled, the Master component SHALL classify the error with the same classification it applies to delegate construction errors — including the error that an internal teardown of `reconcile_event` (the term-bump re-acquisition drain and the leadership-loss teardown) surfaces from the delegate task — and SHALL record `master_delegate_lifecycle_total` with `event` = `start_error` exactly once per failed delegate task. For errors surfaced by an internal `reconcile_event` teardown, the classification decision is taken once, after that teardown, against the cancellation state at that moment: a cancellation that arrives after the decision cannot withdraw a `start_error` already recorded. That cancellation prevents the acquisition consult and any replacement create only while the stale-stamp retry check that follows the decision observes it; once that check has passed, the acquisition path proceeds without another token check. The classification decision stands in both cases. The finished-delegate-task path is unchanged: cancellation is checked before its teardown, so a task already cancelled at that check records no classification. A transient error observed on the retry tick — a finished delegate task, or the stale-stamp re-dispatch drain — SHALL leave the delegate `Inactive` and be retried by the acquisition branch under the configured reconnect policy and the acquisition budget. A transient error surfaced by watch-event or initial-snapshot reconciliation is not retried: the leadership task ends through the graceful tail with the original error. When the acquisition budget refuses a retry, the leadership task SHALL end through the graceful tail and return the last delegate error. A permanent error SHALL end the leadership task through the graceful tail, and the task SHALL return that error. The graceful tail SHALL run the delegate teardown and the lease `step_down` before the task returns, even when the teardown returns an error. The term-bump acquisition-budget reset SHALL run before the drain, and the acquisition consult SHALL stay after the drain. When the stale-stamp re-dispatch's teardown fails transiently, the leadership task SHALL, after that drain, check cancellation before consulting: a task whose cancellation is already observed at that check SHALL end through the graceful tail with no consult and no create — a `start_error` recorded at the post-teardown decision stands, and the task ends without the reconciliation error; otherwise it SHALL clear the tick's dispatched flag and hand the error to the same-tick acquisition consult, which admits the create on the reset budget or refuses it — a refusal ends the task through the graceful tail with that error.

#### Scenario: transient delegate failure is retried

- **GIVEN** a delegate whose `start()` fails with a transient error once and then succeeds
- **WHEN** the leadership task observes the finished delegate task on the retry tick
- **THEN** the Master consumer keeps running, the delegate is created a second time, and the collector records `start_error` with reason `transient` once and `started` twice

#### Scenario: permanent delegate failure ends the task with the error

- **GIVEN** a delegate whose `start()` fails with a permanent error
- **WHEN** the leadership task observes the finished delegate task
- **THEN** the lease `step_down` completes, the task returns the delegate error, and the collector records `start_error` with reason `permanent` once

#### Scenario: exhausted budget returns the last transient error

- **GIVEN** `max_attempts = 1` and a delegate whose `start()` fails with a transient error
- **WHEN** the leadership task observes the finished delegate task
- **THEN** no second create attempt happens, the leadership task ends, `stop()` returns that transient error, and the collector records `start_error` with reason `transient` once

#### Scenario: a delegate failing during shutdown is not classified

- **GIVEN** a stop request and a delegate whose task ends with a transient error because of that stop
- **WHEN** the graceful tail runs
- **THEN** no `start_error` observation is recorded and no new delegate is created

#### Scenario: stale-stamp drain transient failure re-acquires on the fresh budget

- **GIVEN** a leading consumer with an Active delegate whose stamp is stale, so the retry tick dispatches a synthetic `StartedLeading` whose term-bump drain fails with a transient error while the task is not cancelled
- **WHEN** the tick processes the failed dispatch after the budget reset that preceded the drain
- **THEN** the collector records `start_error` with reason `transient` exactly once, the tick's dispatched flag is cleared, the same-tick acquisition consult admits the create on the fresh budget, exactly one replacement delegate is created, and a subsequent exchange is received

#### Scenario: stale-stamp drain permanent failure ends the task through the tail

- **GIVEN** a leading consumer with an Active delegate whose stamp is stale, whose re-dispatch drain fails with a permanent error
- **WHEN** the retry tick processes the failed dispatch
- **THEN** the leadership task ends through the graceful tail, `stop()` returns that permanent error, and the collector records `start_error` with reason `permanent` exactly once

#### Scenario: watch teardown transient failure ends the task without retry

- **GIVEN** a leading consumer with an Active delegate whose task fails transiently, observed through the `StoppedLeading` teardown inside `reconcile_event`
- **WHEN** the leadership task processes the leadership-loss watch event
- **THEN** the collector records `start_error` with reason `transient` exactly once, no replacement delegate is created, and the task ends through the graceful tail returning the original error after the bounded `step_down`

#### Scenario: shutdown during the drain admits no replacement create

- **GIVEN** a delegate whose task blocks inside the drain until cancellation is observed, holding a stop request that arrives while the leadership task is draining
- **WHEN** the drain surfaces the shutdown-induced transient error with cancellation already observed at the classification decision
- **THEN** cancellation wins: no acquisition consult runs, no second delegate is created, no `start_error` observation is recorded, and the create count stays at exactly 1

### Requirement: Leadership task runs a bounded step down on reconciliation error exits

The leadership task SHALL route every `reconcile_event` error exit — the initial-snapshot dispatch, the watch-event dispatch, and both retry-tick re-dispatches — through the graceful tail: the delegate teardown runs and the lease `step_down` is invoked and awaited once under the drain-timeout bound. A reconciliation error that terminates the task SHALL be the task's result. The one exception is the transient stale-stamp retry path: a cancellation observed at its post-drain retry check SHALL end the task through the graceful tail without an error result. Every other reconciliation error exit — including a cancellation that interrupts a watch-event teardown and any permanent stale-stamp error — keeps the error as the task's result. A `stop()` call SHALL propagate the leadership task's error exactly when the leadership task is already finished at `stop()`'s sample point — the sample is taken after the stop request cancels the task — and SHALL NOT surface an error from a graceful tail that ends after that sample.

#### Scenario: initial snapshot reconcile error exits through the tail

- **GIVEN** a master whose initial leadership event dispatch fails reconciliation with a permanent error
- **WHEN** the leadership task ends through the graceful tail and a later `stop()` samples the finished task
- **THEN** `stop()` returns that error

#### Scenario: watch event reconcile error exits through the tail

- **GIVEN** a leading master whose watch-event dispatch fails reconciliation with a permanent error
- **WHEN** the leadership task processes the watch event
- **THEN** the task ends through the graceful tail with that error attributed to the failed construction

#### Scenario: tick re-dispatch reconcile error exits through the tail

- **GIVEN** a leading master whose stale-stamp or acquisition re-dispatch fails reconciliation with a permanent error
- **WHEN** the retry tick processes the failed dispatch
- **THEN** the task ends through the graceful tail with that error

#### Scenario: the tail is bounded by the drain timeout

- **GIVEN** a leadership task ending through any reconciliation error exit
- **WHEN** the graceful tail runs
- **THEN** the lease `step_down` is invoked and awaited once under the drain-timeout bound and its result is discarded in favor of the task's outcome — the terminating reconciliation error, or no error on the stale-stamp retry path's cancellation exit

