## ADDED Requirements

### Requirement: primary-sensitive hooks classify a cleanup carry on its primary

Every runtime hook that inspects a `CamelError` to decide redelivery,
disposition, or a client-visible projection SHALL decide on a cleanup-context
carry's primary (`CamelError::WithCleanup.primary`), and SHALL NOT match the
outer `WithCleanup` shape. When a hook stops on a carry, the **original error
SHALL be returned with the carry intact** — replacing it with a synthesised
error drops both the real failure and the cleanup context.

Two carry-only differences from the bare error are deliberate and are the
whole scope of this rule; every other behaviour is identical to the bare
primary's:

- a carried `ConsumerStopping` is final and SHALL NOT be redelivered, while a
  bare `ConsumerStopping` keeps its pre-existing retry-hook path unchanged;
- under a cancelled dispatch, a non-stop carry SHALL be returned intact and
  SHALL reach the route's error handler (the disposition/DLC path), whereas a
  bare non-stop error SHALL keep returning the bare `ConsumerStopping`.

In the declarative retry hook this means:

- a carry whose primary is a graceful stop (`ConsumerStopping`) SHALL NOT be
  redelivered — whether it is the incoming error or the result of a retry
  attempt — and SHALL be returned with its primary, cleanup uncertainty and
  outcome intact;
- a carry whose primary is a business failure SHALL follow the existing
  business rule (no declarative redelivery) and SHALL be returned intact;
- a dispatch-cancelled hook SHALL preserve an incoming carry instead of
  returning a freshly constructed `ConsumerStopping`; a bare error SHALL still
  yield the bare stop.

#### Scenario: a carried graceful stop is never redelivered

- **GIVEN** a retry hook invoked with a `CamelError::WithCleanup` whose primary
  is `ConsumerStopping`, a matched retry policy with a backoff, and no live
  dispatch-cancel marker
- **WHEN** the retry decision is evaluated
- **THEN** the step is invoked zero times and the outcome is exhausted with
  the **original** carry (primary `ConsumerStopping`, the same cleanup
  uncertainty and outcome fields) and the incoming policy identifier

#### Scenario: a carried graceful stop from an attempt is not redelivered

- **GIVEN** a retry hook whose first attempt returns a
  `CamelError::WithCleanup` whose primary is `ConsumerStopping`, with attempts
  remaining and no live dispatch-cancel marker
- **WHEN** the attempt result is inspected
- **THEN** the loop stops, the step is invoked exactly once, and the outcome
  is exhausted with that attempt's carry intact

#### Scenario: a carried business error keeps the business rule

- **GIVEN** a retry hook invoked with a `CamelError::WithCleanup` whose primary
  is `Business { code, kind, .. }` and a matched retry policy with a backoff
- **WHEN** the retry decision is evaluated
- **THEN** the business rule applies unchanged (zero declarative redeliveries),
  the original carry is returned with `code`/`kind` intact, and the new
  graceful-stop rule does not swallow it

#### Scenario: a dispatch-cancelled hook preserves the carry

- **GIVEN** a retry hook whose step reports a cancelled dispatch and whose
  incoming error is a cleanup carry whose primary is **not** a graceful stop
- **WHEN** the hook fires before, between, or after an attempt
- **THEN** the outcome is exhausted with the **original** carry, not a freshly
  constructed `ConsumerStopping`, so the cleanup context remains observable;
  because the error is not a graceful stop, the route's error-handler
  exhaustion branch passes it to the disposition handler exactly as it would
  for a bare non-stop error with no matching retry policy

#### Scenario: a classification helper sees a carried endpoint-creation failure

- **GIVEN** an endpoint-creation failure wrapped in a cleanup carry
  (`CamelError::WithCleanup`)
- **WHEN** a structural classification helper evaluates it
- **THEN** it classifies exactly as the bare primary does (for example, a
  direct/SEDA consumer-startup race stays a startup race and a typed marker in
  the primary's source chain still wins), without reading the outer wrapper

#### Scenario: a bare error keeps its existing hook behaviour

- **GIVEN** a retry hook whose step reports a cancelled dispatch and whose
  incoming error is a bare non-graceful error
- **WHEN** the hook fires
- **THEN** the outcome is exhausted with a bare `ConsumerStopping`, exactly as
  before this rule
