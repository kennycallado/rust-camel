## ADDED Requirements

### Requirement: Consumer request task owns the inflight permit

The HTTP dispatcher SHALL move the `maxInflightRequests` semaphore permit
into the `RequestEnvelope` that carries the request to the consumer. The
per-request consumer task SHALL hold that permit until the task ends, not
the Axum handler. A timeout or client disconnect that drops the handler
SHALL NOT release the permit while the per-request task is alive. The
per-request task SHALL stop on `reply_tx.closed()` before admission:
during boundary authentication and during pipeline channel admission it
SHALL select on the closed reply receiver first and return without
sending an envelope. Admission is a successful enqueue into the pipeline
channel. The biased select gives an observable reply closure priority; it
does not make closure and enqueue atomic. When closure wins the race, no
envelope is enqueued. When enqueue wins the race, the permit stays held
until the task ends and the enqueue is not revoked, even if closure is
observed after admission. After admission the pipeline owns the exchange,
and the permit stays held until the task ends. The permit belongs to the
shared listener's semaphore, which all routes on that listener share. The
503 guarantee applies only to requests that reach the permit check: a
matched API or REST consumer route whose request passes earlier handler
checks. An oversized declared body returns HTTP 413 before the permit
check, and a co-hosted static mount bypasses that check. The permit is
distinct from the runtime `InFlightClaim`, which tracks
acceptance-to-completion bookkeeping and is not a concurrency bound.
While a stalled route holds the only permit, a new request that reaches
the permit check SHALL fail admission with HTTP 503.

#### Scenario: dropped reply receiver keeps the permit until the task ends

- **GIVEN** a dispatcher inflight semaphore with `maxInflightRequests=1`,
  a per-request task admitted to a pipeline that holds its envelope and
  never replies, and a live dispatch handler awaiting the reply
- **WHEN** the dispatch handler future is dropped
- **THEN** a second request that reaches the permit check gets HTTP 503,
  the permit stays held while the task waits, and admission succeeds
  again only after the pipeline replies and the task ends

#### Scenario: closed reply during authentication sends no envelope

- **GIVEN** a per-request task whose boundary authentication is pending
  and whose client reply receiver is dropped
- **WHEN** the task observes the closed receiver
- **THEN** the task returns without sending an `ExchangeEnvelope` to the
  pipeline channel

#### Scenario: closed reply on a full pipeline channel sends no envelope

- **GIVEN** a pipeline channel at full capacity and a per-request task
  blocked at channel admission with its client reply receiver still open
- **WHEN** the client reply receiver closes
- **THEN** the task completes within the bound without the channel
  draining, only the pre-existing envelope remains in the channel, and no
  new envelope is enqueued

#### Scenario: closed reply before admission sends no envelope

- **GIVEN** a per-request task whose client reply receiver is already
  dropped
- **WHEN** the task reaches admission
- **THEN** no `ExchangeEnvelope` is sent to the pipeline channel and the
  task returns

#### Scenario: stalled route turns new requests into 503

- **GIVEN** the only listener permit is held by a stalled per-request
  task after its dispatcher timed out
- **WHEN** a new matched API or REST request reaches the dispatcher on
  that listener and reaches the permit check
- **THEN** admission fails with HTTP 503 and no new task starts
