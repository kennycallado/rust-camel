## MODIFIED Requirements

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

## ADDED Requirements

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
