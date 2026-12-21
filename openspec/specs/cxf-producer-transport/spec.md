# cxf-producer-transport Specification

## Purpose
Transport TLS for the CXF producer conduit. The producer takes a nested
`[profiles.security.tls]` keystore/truststore configuration, all-or-nothing,
and retains hostname verification with no option to disable it.
## Requirements
### Requirement: Producer transport TLS is a nested, all-or-nothing profile config

The producer dispatch conduit SHALL take transport TLS from a nested
`[profiles.security.tls]` table with these keys:
`keystore_path`, `keystore_password`, `keystore_type`, `truststore_path`,
`truststore_password`, `truststore_type`. `*_type` SHALL be an enum of `JKS` or
`PKCS12` with default `PKCS12`. The block SHALL be serialized as
`CXF_PROFILE_<NAME>_TLS_*` environment variables and applied to the CXF
`HTTPConduit` via `TLSClientParameters`. For each of keystore and truststore,
`*_path` and `*_password` SHALL be supplied together; a truststore password
SHALL be required whenever a truststore path is supplied. A wrong store password
SHALL fail Java startup before the gRPC listener becomes ready. Credentials
SHALL be redacted from Debug/log output (ADR-0051). A profile's TLS material
SHALL NOT be applied to another profile.

#### Scenario: Configured client certificate is presented

- **GIVEN** a profile with `tls.keystore_path`/`tls.keystore_password` (and type)
  and `tls.truststore_path`/`tls.truststore_password`, and a server requiring
  mutual TLS
- **WHEN** a SOAP operation is invoked through that profile
- **THEN** the handshake completes with the configured client certificate

#### Scenario: Store type defaults to PKCS12

- **GIVEN** a profile with a `tls.keystore_path`/`tls.keystore_password` pair and
  no `tls.keystore_type`
- **WHEN** the conduit builds key managers
- **THEN** the store is read as PKCS12

#### Scenario: Absent tls block uses JVM defaults

- **GIVEN** a profile with no `[profiles.security.tls]` block
- **WHEN** a SOAP operation is invoked
- **THEN** the dispatch uses the JVM default SSL context and installs no
  explicit `TLSClientParameters`

#### Scenario: Truststore-only enables server authentication without a client cert

- **GIVEN** a profile with only `tls.truststore_path` and
  `tls.truststore_password`
- **WHEN** the dispatch connects to a TLS server
- **THEN** the server certificate is validated and no client certificate is sent

#### Scenario: Incomplete store pair fails startup

- **GIVEN** a profile with `tls.keystore_path` set and `tls.keystore_password`
  unset (or a truststore path without a password)
- **WHEN** the pool config is validated at startup
- **THEN** startup fails with an actionable error naming the missing pair member

#### Scenario: Wrong store password fails Java startup

- **GIVEN** a profile whose `tls.keystore_password` does not open the keystore
- **WHEN** the bridge starts
- **THEN** startup fails before the gRPC listener becomes ready

#### Scenario: Cross-profile isolation

- **GIVEN** profile `baleares` configured with TLS material and profile `cyl`
  without
- **WHEN** both invoke against a mutual-TLS server
- **THEN** only `baleares` presents a certificate; `cyl` fails the handshake

### Requirement: Hostname verification is retained on the producer conduit

The producer transport TLS configuration SHALL retain hostname verification;
the component SHALL NOT expose an option that disables it.

#### Scenario: Wrong-SAN host is rejected

- **GIVEN** a profile with valid key/trust material whose certificate SAN does
  not match the endpoint host
- **WHEN** the dispatch connects
- **THEN** the handshake fails with a hostname-verification error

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

