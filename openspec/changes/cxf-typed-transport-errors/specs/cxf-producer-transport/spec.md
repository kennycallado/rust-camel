## ADDED Requirements

### Requirement: Producer invoke recovery uses typed evidence and never replays a failed send

The producer SHALL use typed signals on the `tonic::Status` as the only
recovery evidence for slot bookkeeping: the `Unavailable` code, or an
`Internal` code whose `std::error::Error::source()` chain is present
(client-side transport failure). Remote or synthesized status message text
SHALL NOT participate in the decision: an `Internal` status without a
source chain is insufficient recovery evidence — whether it arrived over
the wire or was synthesized locally — and SHALL NOT drive slot recovery,
whatever its message contains. `Unknown` (including the locally
synthesized missing-grpc-status-trailer truncation signal) and every other
code SHALL NOT drive slot recovery. These signals are recovery evidence
only and are NEVER replay evidence: NO failed `Invoke` — of any
classification — SHALL be automatically re-invoked in the same `process()`
call. A recovery-classified failure SHALL be observable through the typed
error shape (`ProcessorErrorWithSource` carrying `CxfError::Transport`
with the status preserved as `source` and the endpoint redacted); a
non-recovery failure SHALL surface without that shape.

#### Scenario: Unavailable drives recovery and the send is not replayed

- **GIVEN** a mock bridge whose first `Invoke` fails with `Unavailable` and
  whose next scripted outcome is a success
- **WHEN** the producer sends one message
- **THEN** the bridge recorded exactly one invocation, the send fails
  through the typed transport shape, and the queued success stays
  unconsumed

#### Scenario: Internal with transport-like text is not recovery evidence

- **GIVEN** a mock bridge whose first `Invoke` fails with an `Internal`
  status whose message contains `connection` and whose next scripted
  outcome is a success
- **WHEN** the producer sends one message
- **THEN** the bridge recorded exactly one invocation, the send fails
  WITHOUT the transport shape and without any recovery request, and the
  queued success stays unconsumed

#### Scenario: Bridge-reported downstream connect failure is not recovery evidence

- **GIVEN** a mock bridge failing with a remote `Internal` status whose
  message mirrors the bridge's catch-all (`java.net.ConnectException`:
  text), followed by a scripted success
- **WHEN** the producer sends one message
- **THEN** the bridge recorded exactly one invocation, the send fails
  without the transport shape and without any recovery request, and the
  queued success stays unconsumed

#### Scenario: Bridge-reported downstream TLS failure is not recovery evidence

- **GIVEN** a mock bridge failing with a remote `Internal` status whose
  message mirrors the bridge's catch-all (`javax.net.ssl.SSLHandshakeException`:
  text), followed by a scripted success
- **WHEN** the producer sends one message
- **THEN** the bridge recorded exactly one invocation, the send fails
  without the transport shape and without any recovery request, and the
  queued success stays unconsumed

#### Scenario: Internal with a local source chain is recovery evidence

- **GIVEN** an `Internal` status constructed with a present
  `std::error::Error::source()` chain (client-side h2 transport break)
- **WHEN** the producer classifies the failure
- **THEN** it is recovery-classified and the send is not replayed

#### Scenario: Other codes are not recovery evidence

- **GIVEN** `DeadlineExceeded`, `Cancelled`, or `InvalidArgument` statuses
- **WHEN** the producer classifies the failures
- **THEN** none drives slot recovery, and none is replayed

#### Scenario: A client-side connect failure surfaces the typed transport shape exactly once

- **GIVEN** a producer whose channel uses `connect_with_connector_lazy`
  with a counting connector that fails deterministically (connection
  refused)
- **WHEN** the producer sends one message
- **THEN** the connector was invoked exactly once, the returned error chain
  contains `CxfError::Transport` with the original status as `source` and a
  redacted endpoint, and exactly one error is returned with no replay

#### Scenario: Every failed invoke stays exactly one invocation

- **GIVEN** a mock bridge scripted to fail with `DeadlineExceeded` followed
  by a success
- **WHEN** the producer sends one message
- **THEN** the bridge recorded exactly one invocation and the queued
  success stays unconsumed

#### Scenario: Recovery requests are zero, one, or restart-only-on-refresh-failure

- **GIVEN** the pure recovery-request decision over (classification,
  refresh outcome)
- **WHEN** a non-qualifying failure, a qualifying failure, or a qualifying
  failure whose refresh fails is evaluated
- **THEN** the decisions are respectively no recovery request, exactly one
  refresh request, and a restart request only in the refresh-failure case;
  the executor applies a restart request as an observable `Restarting`
  slot-state transition
