# jms Specification

## Purpose
The camel-jms component and its bridge. It pins reconnect defaults, endpoint
URI validation, broker URL redaction, client-acknowledge bridge consumption,
durable reservation accounting and journaling, poison-message policy, producer
header allowlisting, and native-image `jms.*` options.
## Requirements
### Requirement: JMS reconnect defaults remain explicit

The JMS configuration unit suite SHALL pin every field overridden by `jms_reconnect_default`.

#### Scenario: Reconnect policy contains documented defaults

- **GIVEN** the component reconnect default
- **WHEN** `jms_reconnect_default()` is evaluated
- **THEN** `max_attempts` is 0, `initial_delay` is 5 seconds, `multiplier` is 2.0, `max_delay` is 30 seconds, and `jitter_factor` is 0.0; `multiplier` and `max_delay` are also recorded as equivalent to their `NetworkRetryPolicy::default()` values

### Requirement: JMS endpoint URI validation rejects ambiguous input

The JMS configuration unit suite SHALL verify endpoint URI scheme, destination-name, shorthand, and boundary validation.

#### Scenario: Unsupported scheme is rejected

- **GIVEN** a URI without the `jms`, `activemq`, or `artemis` scheme
- **WHEN** `JmsEndpointConfig::from_uri` parses it
- **THEN** parsing fails with the expected scheme error

#### Scenario: Empty destination name is rejected

- **GIVEN** `jms:queue:`, `jms:topic:`, or bare `jms:` with no destination name
- **WHEN** `JmsEndpointConfig::from_uri` parses it
- **THEN** parsing fails with the destination-format error rather than the `jms:` shorthand ambiguity error

#### Scenario: JMS shorthand is rejected as ambiguous

- **GIVEN** a non-empty `jms:<name>` URI
- **WHEN** `JmsEndpointConfig::from_uri` parses it
- **THEN** parsing fails with guidance to use an explicit queue or topic prefix

#### Scenario: Validation boundary has the documented polarity

- **GIVEN** a priority query value of 9 or 10
- **WHEN** `JmsEndpointConfig::from_uri` parses them
- **THEN** priority 9 is accepted and priority 10 is rejected

### Requirement: JMS bridge cache default remains concrete

The JMS configuration unit suite SHALL verify that `default_bridge_cache_dir` delegates to the concrete bridge download cache default.

#### Scenario: Bridge cache default is not an empty path

- **GIVEN** the process environment used by the bridge cache helper
- **WHEN** `default_bridge_cache_dir()` is evaluated
- **THEN** it equals the concrete helper result and differs from `PathBuf::default()`

### Requirement: Broker URL redaction keeps benign query keys and masks credential-shaped values

The camel-jms broker URL redaction path (`redact_broker_url`, backed by
the canonical `camel_api::redact` query-allowlist variant) SHALL mask
userinfo in every authority window, SHALL redact any query pair whose
key — single-pass percent-decoded (`%HH`, hex case-insensitive) and
lowercased — contains a sensitive substring (`password`, `passwd`,
`secret`, `credential`, `token`, `username`, `user`) as
`key=<redacted>` (the rendered key keeps its original encoded bytes,
except under the key-position credential-shape exception below),
and SHALL keep all other pairs visible — ActiveMQ failover URIs encode
non-secret transport policy in query parameters, the sole diagnostic
value of the broker URL in Debug output (documented exception to
whole-query drop). The fragment SHALL never echo: everything from the
first `#` is dropped and replaced with the `#[redacted]` sentinel. The
result SHALL cap at 256 bytes on a UTF-8 character boundary with the
sentinel budget reserved before the cap.

A kept (benign-keyed) pair SHALL render as `<redacted>` when its
single-pass minimal decode — `%40` to `@`, `%3a` to `:`, `%2f` to `/`,
case-insensitive, applied to the whole pair — contains `@` AND (`:` OR
`//`). This closes percent-encoded credential smuggling under benign
keys (bd rc-r7v8s). A value whose decode carries `@` but neither `:` nor
`//` — an email address such as `contact=admin%40corp.example` — SHALL
stay visible; over-masking a `user@host:port`-shaped value is accepted
(ADR-0051: over-masking is safe, under-masking is not).

A redacted (denylist-matched) pair whose raw key's single-pass minimal
decode — `%40` to `@`, `%3a` to `:`, `%2f` to `/`, case-insensitive —
contains `@` AND (`:` OR `//`) SHALL render as a bare `<redacted>`:
the key never echoes, because the key bytes may themselves embed the
credential (`user%3Asecret%40host` decodes to `user:secret@host`).
Otherwise the denylist-matched pair renders as `{raw_key}=<redacted>`
— well-known JMS/ActiveMQ parameter names never decode to the
credential shape, so the transport-policy diagnostic value of the
broker URL survives intact (ADR-0076 appendix, key-position
credential-shape symmetry, e_opus ruling OPTION B; bd rc-tfugr).

#### Scenario: percent-encoded credentials under a benign key are masked

- **GIVEN** `tcp://h:61616?redirect=http%3A%2F%2Fuser%3Asecret%40host`
  and its fully-lowercase variant
  `tcp://h:61616?redirect=http%3a%2f%2fuser%3asecret%40host`
- **WHEN** each passes through the broker URL redaction path
- **THEN** neither `secret` nor `user%3Asecret%40` renders — the
  `redirect` pair renders as `<redacted>`, and the broker host and port
  stay visible for failover diagnosis

#### Scenario: literal credential shapes under a benign key are masked

- **GIVEN** `tcp://h:61616?next=%2F%2Fuser:pass@host` (encoded slashes,
  literal `@`) and `tcp://h:61616?next=user:pass@host` (fully literal)
- **WHEN** each passes through the broker URL redaction path
- **THEN** neither `pass` nor `user:pass` renders — each `next` pair
  renders as `<redacted>`

#### Scenario: lone percent-encoded email value stays visible

- **GIVEN** `tcp://h:61616?contact=admin%40corp.example`
- **WHEN** it passes through the broker URL redaction path
- **THEN** the pair stays visible — `@` without `:` or `//` is not
  credential-shaped

#### Scenario: sensitive keys redact regardless of value shape

- **GIVEN** `tcp://host:61616?password=p&user=u&keepAlive=true` and
  `tcp://host:61616?pass%77ord=shortsecret` (percent-encoded key that
  decodes to `password`)
- **WHEN** each passes through the broker URL redaction path
- **THEN** the first output carries `password=<redacted>` and
  `user=<redacted>` while `keepAlive=true` stays visible; the second
  output carries `pass%77ord=<redacted>` — the decoded key matches, the
  secret value never renders

#### Scenario: credential-shaped kept value is masked

- **GIVEN** `tcp://h:61616?next=user%40host%3Aport` — a benign key
  whose value decodes to `user@host:port` (`@` plus `:`)
- **WHEN** it passes through the broker URL redaction path
- **THEN** the pair renders as `<redacted>` — over-masking is accepted
  per ADR-0051 (over-masking is safe, under-masking is not)

#### Scenario: fragment never echoes and the cap holds

- **GIVEN** a broker URL with a fragment and a kept query longer than
  256 bytes combined
- **WHEN** it passes through the broker URL redaction path
- **THEN** the output carries `#[redacted]` (never fragment bytes), is
  at most 256 bytes, cuts on a UTF-8 character boundary, and the
  sentinel renders complete

#### Scenario: credential-shaped key never echoes

- **GIVEN** `tcp://h:61616?user%3Asecret%40host=1`, its
  fully-lowercase variant `tcp://h:61616?user%3asecret%40host=1`, and
  the literal form `tcp://h:61616?user:pass@host=1`
- **WHEN** each passes through the broker URL redaction path
- **THEN** each renders as a bare `<redacted>` — neither `secret`,
  `user%3Asecret%40`, nor `user:pass` echoes in any position

#### Scenario: non-shaped sensitive keys keep their key names

- **GIVEN** `tcp://h:61616?password=p&jms.userName=admin&user=u&keepAlive=true`,
  `tcp://h:61616?user@host=1` (denylist-matched key with a lone `@`),
  and `tcp://h:61616?pass%77ord=p`
- **WHEN** each passes through the broker URL redaction path
- **THEN** the first renders
  `password=<redacted>&jms.userName=<redacted>&user=<redacted>&keepAlive=true`,
  the second renders `user@host=<redacted>`, and the third renders
  `pass%77ord=<redacted>` — keys that are not credential-shaped keep
  their authored bytes

### Requirement: JMS bridge consumer settles each delivery after route completion

The JMS bridge consumer SHALL open the session with `CLIENT_ACKNOWLEDGE` and
SHALL hold at most one unacknowledged delivery per consumer session. It SHALL
attach a unique reservation token and a subscription generation to each
forwarded delivery. The Rust consumer SHALL submit the route with
`send_and_wait` rather than fire-and-forget `send`. A unary `Complete` RPC SHALL
validate the subscription, the generation, and the token, and SHALL hand the
decision to the owner thread, which is the only thread that touches the
session. A stop SHALL wake the owner thread.

Settlement SHALL linearize at the owner thread's terminal decision for the
current reservation. A validated `COMMIT` SHALL mark the reservation committed
and acknowledge exactly once. A validated `ROLLBACK` SHALL recover the session.
A stop, a cancel, or a disconnect observed before the decision SHALL prevent
any acknowledgement or recovery. A stop, a cancel, or a disconnect observed
after the decision SHALL NOT undo it; the session closes and an executed
acknowledgement stands. Settlement SHALL be idempotent and terminal per
reservation: a duplicate or late completion SHALL never produce a second
acknowledgement. When a `COMMIT` executes and its response is lost, the
acknowledgement SHALL stand; the Rust consumer SHALL NOT retry the completion
and SHALL NOT produce a speculative acknowledgement. The Rust consumer SHALL
drop the stream when a completion fails or is uncertain.

On the Rust side, `send_and_wait` SHALL map `Ok` to `COMMIT`. It SHALL map
`Err`, including `ChannelClosed`, to `ROLLBACK` or a stream drop, and SHALL
never map an error to `COMMIT`. The `b-prime:jms:consumer-send` metric and the
`outside-contract` log annotation SHALL stay in place.

A message conversion failure SHALL count as a reservation failure. The owner
thread SHALL recover the session before it receives another message, and SHALL
NOT receive another message until recover completes. If recover fails, the
owner thread SHALL close the session without acknowledging. `Completed`,
`Stopped`, and a handled error SHALL all count as success (ADR-0024). There
SHALL be no completion deadline. Teardown SHALL trigger only on cancel,
disconnect, stop, or shutdown.

`acknowledgementMode` and `transactionMode` SHALL NOT change the bridge-managed
settlement. The bridge SHALL always use `CLIENT_ACKNOWLEDGE` with completion
settlement. `transactionMode=Session` SHALL keep a startup warning that names
the bridge-managed settlement as the effective behavior.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: route success is S3, the bridge acknowledgement is S4, and no completion deadline exists.

#### Scenario: Successful route commits exactly once

- **GIVEN** a route that completes or stops successfully
- **WHEN** the Rust consumer reports `COMMIT` for the current token and generation
- **THEN** the bridge SHALL acknowledge the message exactly once
- **AND** a duplicate completion for the same reservation SHALL NOT acknowledge again

#### Scenario: Propagated route error rolls back

- **GIVEN** a route that returns a propagated error
- **WHEN** the Rust consumer reports `ROLLBACK` for the current reservation
- **THEN** the bridge SHALL recover the session
- **AND** the message SHALL NOT be acknowledged
- **AND** the message SHALL be redelivered by the broker or provider

#### Scenario: ChannelClosed never commits

- **GIVEN** a `send_and_wait` that returns `Err(ChannelClosed)`
- **WHEN** the Rust consumer classifies the result
- **THEN** it SHALL report `ROLLBACK` or drop the stream
- **AND** it SHALL NOT report `COMMIT`

#### Scenario: Handled error and Stop commit

- **GIVEN** a route where an error handler absorbs a failure, or a Stop step halts the route
- **WHEN** the pipeline result reaches the Rust consumer
- **THEN** the result SHALL be a success
- **AND** the bridge SHALL acknowledge the message

#### Scenario: Cancel before the decision prevents acknowledgement

- **GIVEN** a delivered reservation with no terminal decision yet
- **WHEN** a stop, cancel, or disconnect reaches the owner thread
- **THEN** the bridge SHALL close the session without acknowledging or recovering
- **AND** the broker SHALL redeliver the message

#### Scenario: Cancel after the decision does not undo it

- **GIVEN** an owner thread that already decided `COMMIT` and acknowledged
- **WHEN** a stop, cancel, or disconnect follows
- **THEN** the acknowledgement SHALL stand
- **AND** the session SHALL close without a second acknowledgement

#### Scenario: Lost commit response still stands

- **GIVEN** a `COMMIT` that the owner thread executed successfully
- **WHEN** the completion response is lost and the Rust consumer sees an error
- **THEN** the acknowledgement SHALL stand
- **AND** the Rust consumer SHALL NOT retry the completion and SHALL NOT speculate a second acknowledgement

#### Scenario: Conversion failure recovers before the next receive

- **GIVEN** a message that fails conversion
- **WHEN** the owner thread counts the reservation failure
- **THEN** it SHALL recover the session before receiving another message
- **AND** it SHALL NOT receive another message until recover completes
- **AND** if recover fails it SHALL close the session without acknowledging

#### Scenario: Bridge-managed settlement ignores endpoint options

- **GIVEN** an endpoint with `acknowledgementMode=Auto` or `transactionMode=Session`
- **WHEN** the consumer starts
- **THEN** the bridge SHALL use `CLIENT_ACKNOWLEDGE` with completion settlement
- **AND** `transactionMode=Session` SHALL warn that bridge-managed settlement is effective

#### Scenario: A slow healthy route stays pending

- **GIVEN** a delivered message and a route that takes a long time to finish
- **WHEN** the stream stays healthy and no cancel, disconnect, stop, or shutdown occurs
- **THEN** the bridge SHALL keep the reservation pending
- **AND** it SHALL NOT apply a completion deadline

### Requirement: Durable reservation accounting scope and identity

The bridge SHALL account each delivery as a durable reservation, not as a
completed handoff. A reservation SHALL be recorded before the message leaves
the bridge and SHALL include conversion failures and crashes between the record
and the handoff. The accounting domain SHALL be stable across reconnects and
SHALL be scoped to the broker and the destination. The bridge SHALL key a
reservation by the provider `JMSMessageID` and SHALL NOT key it by an exchange
header or an ephemeral subscription identifier.

Rust SHALL derive the broker key in one place as a stable hash of the broker
name, the broker type, and the redacted broker URL. Rust SHALL be the single
source of the default resolution of the journal directory, verified by a
repository source scan: `$XDG_STATE_HOME/rust-camel/jms-bridge` when
`XDG_STATE_HOME` is set, else `$HOME/.local/state/rust-camel/jms-bridge`. When
neither variable resolves, Rust SHALL fail at startup. Rust SHALL pass the
resolved directory (`JMS_ATTEMPT_JOURNAL_DIR`) and the broker key
(`JMS_BRIDGE_BROKER_KEY`) to the bridge through named environment variables on
the initial launch and on every restart launch. Java SHALL NOT re-derive the
default. Neither a raw broker URL nor a raw message ID SHALL be used as a file
path. The journal path SHALL be
`<JMS_ATTEMPT_JOURNAL_DIR>/<broker-key>/<destination-key>.journal`.

The journal domain SHALL be the tuple (`JMS_ATTEMPT_JOURNAL_DIR`, broker key,
destination key) with exactly one live owner at a time. Budgets SHALL be shared
concurrently only within the owning bridge process. A sequential owner that
acquires the domain through lock handoff SHALL inherit the retained counts. A
reservation SHALL be one durable delivery-attempt record; the
`JMS_ATTEMPT_JOURNAL_*` variables and `JMS_MAX_DELIVERY_ATTEMPTS` SHALL count
reservations. Cross-process or cross-host duplicates SHALL be documented as
bounded at N times `JMS_MAX_DELIVERY_ATTEMPTS`, where N SHALL be the number of
distinct journal domains — `(directory, broker key, destination key)` tuples —
consuming the queue within one retention window.

Topic delivery attempts that are NOT durable subscriptions SHALL keep the
subscription-scoped volatile counter, and SHALL document that the topic poison
cap is not crash-stable. Durable topic subscriptions (both `clientId` and
`subscriptionName` configured) SHALL be broker-side durable subscriptions:
their redelivery across reconnects is owned by the broker, and their attempts
SHALL NOT be recorded in the attempt journal or take its lock.

The directory and its files SHALL be owner-private (mode 0700 and 0600 on
POSIX). Producer-only bridges and topic consumption SHALL NOT touch the journal
or take its lock. When `JMS_ATTEMPT_JOURNAL_DIR` is unset or
`JMS_BRIDGE_BROKER_KEY` is unset, the bridge SHALL report readiness and SHALL
serve producers and topic consumption; a queue subscribe SHALL then fail with
gRPC `FAILED_PRECONDITION` naming `JMS_ATTEMPT_JOURNAL_DIR` or
`JMS_BRIDGE_BROKER_KEY`. When either variable is set but invalid
(non-resolvable, not owner-private, or a symlink escape), the bridge SHALL treat
it as a startup permanent failure.

#### Scenario: Consumers of one bridge process share one budget

- **GIVEN** two consumers on one queue served by one bridge process
- **WHEN** one message is redelivered between them
- **THEN** the reservation count SHALL be shared
- **AND** the cap SHALL apply to the queue domain

#### Scenario: Cross-process duplicates are bounded

- **GIVEN** two bridge processes with distinct journal directories consuming one queue
- **WHEN** the same message is redelivered
- **THEN** each directory SHALL keep an independent budget
- **AND** the total SHALL be bounded at N times the configured maximum, where N is the number of distinct journal domains (directory, broker key, destination key) consuming the queue within one retention window

#### Scenario: Unset env defers the failure to queue subscribe

- **GIVEN** a bridge started with `JMS_ATTEMPT_JOURNAL_DIR` unset or `JMS_BRIDGE_BROKER_KEY` unset
- **WHEN** it starts and a producer or topic path runs
- **THEN** readiness SHALL succeed and those paths SHALL work
- **AND** a queue subscribe SHALL fail with `FAILED_PRECONDITION` naming the missing variable

#### Scenario: Invalid env is a startup permanent failure

- **GIVEN** a journal directory that is non-resolvable, not owner-private, or a symlink escape
- **WHEN** the bridge starts
- **THEN** it SHALL signal a startup permanent failure
- **AND** it SHALL NOT report readiness

#### Scenario: Sequential owners inherit counts

- **GIVEN** one journal domain released by a previous owner
- **WHEN** a new owner acquires the domain through lock handoff
- **THEN** it SHALL inherit the retained reservation counts

#### Scenario: Rust owns the key and the default directory

- **GIVEN** a broker name, type, and redacted URL
- **WHEN** Rust launches the bridge
- **THEN** Rust SHALL pass the derived broker key and the resolved directory as environment variables
- **AND** Java SHALL NOT derive a default directory

#### Scenario: Broker and destination namespaces stay separate

- **GIVEN** two brokers and two queues
- **WHEN** each records a reservation
- **THEN** each SHALL use its own broker and destination namespace

#### Scenario: No raw identifiers in paths

- **GIVEN** a credential-bearing broker URL and a raw message ID
- **WHEN** the bridge derives the journal path
- **THEN** neither value SHALL appear in a file path

#### Scenario: Producer and topic paths never lock

- **GIVEN** a producer-only bridge or a topic subscription
- **WHEN** it runs
- **THEN** it SHALL NOT create, lock, or replay a queue journal

#### Scenario: Topic scope is explicit

- **GIVEN** a topic destination
- **WHEN** the bridge consumes it
- **THEN** a non-durable subscription SHALL use a subscription-scoped volatile counter
- **AND** it SHALL document that the cap is not crash-stable
- **AND** a durable subscription SHALL NOT record attempts in the attempt journal (broker-owned redelivery)

### Requirement: Lazy per-destination journal ownership

The bridge SHALL acquire journal ownership lazily, per queue destination
journal, at the first subscribe for that domain and before the first receive.
It SHALL hold the lock while the process has an active subscription to that
domain and SHALL release it after the last subscription to that domain ends,
including on stream cancellation, disconnect, stop, and shutdown. The bridge
SHALL never replace the lock file. When the journal directory variable is set,
readiness SHALL validate only that directory: resolvable, owner-private, and not
a symlink escape. When it is unset, readiness SHALL still succeed and the
queue-subscribe `FAILED_PRECONDITION` SHALL apply. It SHALL NOT open, lock, or
replay a journal before a subscribe. The lock SHALL be an OS file lock that the
kernel releases at process exit. On the orphan path, where the client process is
killed, the bridge SHALL release the lock when the gRPC stream ends.

When the destination lock is busy, the bridge SHALL wait a bounded,
configurable time (`JMS_ATTEMPT_JOURNAL_LOCK_WAIT_MS`, default 30000) and then
fail the subscribe with gRPC `FAILED_PRECONDITION` naming
`JMS_ATTEMPT_JOURNAL_DIR`. `JMS_ATTEMPT_JOURNAL_MAX_BYTES` (default 4 MiB) SHALL
be per destination journal. Concurrent bridge processes consuming one queue
SHALL use distinct journal domains, and a journal domain SHALL have one live
owner. Within one bridge process, multiple consumers of a destination SHALL
share that domain and its reservation count; they SHALL NOT require distinct
domains. When two processes resolve the same journal domain, the contender
SHALL wait the bounded `JMS_ATTEMPT_JOURNAL_LOCK_WAIT_MS` and SHALL fail closed
only when that wait expires.

#### Scenario: Lock is acquired at first subscribe

- **GIVEN** a bridge that has not yet subscribed
- **WHEN** the first subscribe for a queue domain arrives
- **THEN** the bridge SHALL acquire that destination journal before the first receive
- **AND** producer-only bridges SHALL NOT acquire it

#### Scenario: Lock is released when the last subscription ends

- **GIVEN** an active queue subscription holding the journal lock
- **WHEN** the stream is cancelled, disconnects, stops, or the bridge shuts down
- **THEN** the bridge SHALL release the destination lock
- **AND** a later subscriber SHALL acquire it and observe the recorded count

#### Scenario: Busy lock fails after a bounded wait

- **GIVEN** a destination journal locked by another process
- **WHEN** a subscribe waits longer than `JMS_ATTEMPT_JOURNAL_LOCK_WAIT_MS`
- **THEN** the subscribe SHALL fail with `FAILED_PRECONDITION`
- **AND** the message SHALL name `JMS_ATTEMPT_JOURNAL_DIR`

#### Scenario: Readiness validates only the directory

- **GIVEN** a start with a resolvable, owner-private directory
- **WHEN** the bridge reports readiness
- **THEN** it SHALL NOT have opened, locked, or replayed a journal
- **AND** a symlinked or non-resolvable directory SHALL fail closed
- **AND** an unset directory SHALL still report readiness

#### Scenario: Same journal domain forces one owner

- **GIVEN** two processes that resolve the same journal domain (same directory, broker key, and destination key)
- **WHEN** both subscribe
- **THEN** one SHALL hold the lock
- **AND** the other SHALL wait the bounded lock time and SHALL fail closed only when it expires

#### Scenario: Kernel releases the lock at process exit

- **GIVEN** a bridge holding a destination OS file lock
- **WHEN** the bridge process exits
- **THEN** the kernel SHALL release the lock
- **AND** a later owner SHALL acquire the domain

#### Scenario: Orphan bridge releases on stream end

- **GIVEN** an orphaned bridge whose client was killed
- **WHEN** the gRPC stream ends
- **THEN** the bridge SHALL release the destination lock

### Requirement: Journal durability, retention, and storage bounds

The bridge SHALL provide one process-wide serialized journal service that owns
every journal write. The service SHALL write framed, versioned records. On
startup of a journal it SHALL replay records and SHALL treat an incomplete
trailing frame as a torn tail: it SHALL discard only that partial frame and
SHALL keep every previously confirmed count. Replay SHALL NOT reset a confirmed
count.

The service SHALL make an update durable before the message leaves the bridge:
it SHALL append the reservation record and fsync. Compaction SHALL run when a
journal opens and before any fail-closed decision at the ceiling. Compaction
SHALL write a fsynced temporary snapshot, atomically replace the journal, and
fsync the parent directory. The service SHALL reserve append and removal space
before it writes. The byte ceiling SHALL include temporary snapshots, and the
snapshot peak SHALL be bounded so the service cannot fill the ceiling and get
stuck full.

The bridge SHALL validate its configuration at startup and SHALL treat an
out-of-range value as a startup permanent failure:
`JMS_ATTEMPT_JOURNAL_RETENTION_MS` SHALL be in `[60000, 31536000000]` (default
86400000); `JMS_ATTEMPT_JOURNAL_LOCK_WAIT_MS` SHALL be in `[100, 300000]`
(default 30000); `JMS_ATTEMPT_JOURNAL_MAX_BYTES` SHALL be in `[65536, 268435456]`
(default 4194304); `JMS_MAX_DELIVERY_ATTEMPTS` SHALL be in `[1, 100]` (default
6).

A reservation SHALL carry a last-touched time that each new receipt refreshes.
During compaction the service SHALL retire entries untouched longer than a
validated retention window (`JMS_ATTEMPT_JOURNAL_RETENTION_MS`, default
86400000). Retirement is distinct from live eviction. Retirement SHALL NOT
apply to the reservation of the message currently being processed. A message
absent longer than the window SHALL restart its reservation budget, and the
documentation SHALL state that the cap is not an absolute forever cap. The
bridge SHALL fail closed only when the ceiling is reached by unretirable
entries. The bridge SHALL NOT evict a live reservation to admit another.

#### Scenario: Torn tail keeps confirmed counts

- **GIVEN** a journal whose last frame is incomplete
- **WHEN** the service replays it
- **THEN** it SHALL discard only the partial frame
- **AND** every earlier confirmed count SHALL remain

#### Scenario: Snapshot replacement is atomic and durable

- **GIVEN** a compaction
- **WHEN** the snapshot replaces the journal
- **THEN** the snapshot SHALL be fsynced, the replacement SHALL be atomic, and the parent directory SHALL be fsynced

#### Scenario: Space is reserved and the ceiling includes snapshots

- **GIVEN** a journal near its per-destination ceiling
- **WHEN** an append or a compaction must run
- **THEN** the service SHALL reserve the needed space first
- **AND** the ceiling SHALL count the temporary snapshot peak

#### Scenario: Stale entries retire at compaction

- **GIVEN** an entry untouched longer than `JMS_ATTEMPT_JOURNAL_RETENTION_MS`
- **WHEN** compaction runs
- **THEN** the service SHALL retire the entry
- **AND** a later receipt of that message SHALL restart its budget

#### Scenario: The current reservation is never retired

- **GIVEN** an in-flight reservation older than the retention window
- **WHEN** compaction runs
- **THEN** the service SHALL keep it

#### Scenario: No live eviction

- **GIVEN** a full journal of unretirable entries
- **WHEN** a new reservation must be recorded
- **THEN** the bridge SHALL fail closed
- **AND** it SHALL NOT evict a live reservation

#### Scenario: Compaction runs at open and before the ceiling decision

- **GIVEN** a journal opened by the service
- **WHEN** the service opens it or reaches the ceiling decision
- **THEN** compaction SHALL run before the decision
- **AND** retirement SHALL be attempted before any fail-closed outcome

#### Scenario: Out-of-range configuration is a startup permanent failure

- **GIVEN** a value outside the validated range for a journal or cap variable
- **WHEN** the bridge starts
- **THEN** it SHALL signal a startup permanent failure
- **AND** it SHALL NOT report readiness

#### Scenario: The cap is not absolute forever

- **GIVEN** a message absent longer than the retention window
- **WHEN** it is received again
- **THEN** its reservation budget SHALL restart
- **AND** the documentation SHALL state this bound

### Requirement: Reservation threshold and reject-then-log poison policy

The bridge SHALL permit at most `JMS_MAX_DELIVERY_ATTEMPTS` durable
reservations per `JMSMessageID` (a validated configurable maximum, default 6).
On a receipt whose reservation count would exceed the maximum, the bridge SHALL
apply the terminal policy without a handoff. The terminal policy SHALL be
reject-then-log: acknowledge the message once and log at `error!` with the
message ID and reservation count only, never the body or headers. The bridge
SHALL NOT forward to a dead-letter destination in 0.8.0.

The bridge cap is the documented terminal only where it fires before any
provider or broker native redelivery or expiry limit. The documentation SHALL
name the broker-native limit as taking precedence where it fires first. A
redelivery SHALL NOT be promised to land on the source queue; the bridge SHALL
assert only that the message is not acknowledged and is made available again
per broker or provider semantics. The discard SHALL be an explicit, documented
terminal exception to at-least-once, applied to every message type, and
recorded in `docs/src/components/jms.md`, `bridges/jms/README.md`, and the
ADR-0067 policy note. Repeated crashes before handoff can exhaust the
reservation budget before any route runs; the bridge SHALL document that
consequence.

#### Scenario: Six reservations then terminal

- **GIVEN** a message rolled back on every reservation
- **WHEN** the bridge receives it a seventh time
- **THEN** it SHALL NOT hand it off again
- **AND** it SHALL apply reject-then-log

#### Scenario: Terminal is acknowledge plus one error log

- **GIVEN** a message that reaches the maximum
- **WHEN** the bridge applies the terminal policy
- **THEN** it SHALL acknowledge exactly once
- **AND** it SHALL log the message ID and reservation count at `error!`
- **AND** the log SHALL contain no body bytes and no header names or values

#### Scenario: Bridge cap precedence is explicit

- **GIVEN** a broker-native redelivery or expiry limit that fires before six reservations
- **WHEN** the message is disposed
- **THEN** the documentation SHALL name the native limit as taking precedence
- **AND** the bridge SHALL NOT claim its terminal policy ran

#### Scenario: Redelivery destination is not guaranteed

- **GIVEN** a rolled-back message
- **WHEN** the broker redelivers it
- **THEN** the bridge SHALL assert only that it was not acknowledged and was made available again
- **AND** it SHALL NOT assert the source queue as the destination

#### Scenario: Behavior is verified with both brokers

- **GIVEN** a Dockerized ActiveMQ Classic or Artemis broker
- **WHEN** phase 5 runs the threshold and disposition tests
- **THEN** each observed terminal disposition SHALL be recorded
- **AND** a mismatch with the documented precedence SHALL be reported, not passed

### Requirement: Permanent failures park the slot or fail only the route

The bridge SHALL distinguish permanent failures from transient transport
failures. A startup journal-directory failure SHALL be permanent. The bridge
SHALL signal a startup permanent failure with a reserved, distinguishable
signal: a ready-protocol line `{"status":"permanent-failure",...}` and a
reserved non-zero exit code. The Rust pool SHALL map that signal to a new
terminal `Parked` state and SHALL never route it through `Restarting`. Slot
park SHALL apply only to startup and directory failures. The parked slot SHALL
stay parked until an explicit operator repair or restart. `Parked` SHALL be
terminal for every waiter: `await_ready_channel`, the consumer pre-flight probe,
and producer sends SHALL fail fast with an error naming the operator repair, and
`get_or_create_slot` and the health monitor SHALL NOT respawn a `Parked` slot.

Subscribe-time and consumption-time permanent failures (lock, replay, capacity,
or unkeyable `JMSMessageID`) SHALL fail only the affected route through gRPC
`FAILED_PRECONDITION`; the slot SHALL stay `Ready`. The bridge SHALL preserve
the unacknowledged broker message, SHALL NOT manufacture an empty or shared
message ID, and SHALL NOT acknowledge an unkeyable delivery.

Any consumer task exit other than a requested cancellation SHALL cancel its
sibling tasks and SHALL surface as `Err` through the supervised background-task
handle, so route supervision records the failure (ADR-0007). The exit trigger
SHALL include a permanent failure, a panic, and reconnect exhaustion. A
transient error that reconnects inside the task SHALL NOT count as an exit. A
requested cancellation SHALL be normal and SHALL NOT surface as `Err`. A
supervision restart against a still-broken journal SHALL fail start again
without a hot loop, via the pre-flight slot probe or a subscribe-time
`FAILED_PRECONDITION`. Transient transport reconnect SHALL stay unchanged. The
operator recovery action SHALL be documented: stop the route, repair or remove
the corrupt journal or the unkeyable source, then restart the context.

#### Scenario: Startup permanent failure parks the slot

- **GIVEN** a bridge that reports `{"status":"permanent-failure"}` and a reserved exit code
- **WHEN** the pool starts the slot
- **THEN** the slot SHALL become `Parked`
- **AND** it SHALL never enter `Restarting`
- **AND** the bridge SHALL NOT acknowledge

#### Scenario: Waiter on a Parked slot fails fast

- **GIVEN** a `Parked` slot
- **WHEN** `await_ready_channel`, the consumer pre-flight probe, or a producer send waits on it
- **THEN** each SHALL return `Err` within a bounded time
- **AND** the error SHALL name the operator repair
- **AND** the pool and monitor SHALL NOT respawn the slot

#### Scenario: Destination permanent failure fails only the route

- **GIVEN** a subscription whose lock, replay, or capacity failure is permanent
- **WHEN** it fails
- **THEN** that route SHALL fail with `FAILED_PRECONDITION`
- **AND** the broker slot SHALL stay `Ready`
- **AND** other routes and producers on that slot SHALL keep working

#### Scenario: Any consumer task failure cancels siblings

- **GIVEN** concurrent consumer tasks on one route
- **WHEN** one task exits for a permanent failure, a panic, or reconnect exhaustion
- **THEN** it SHALL cancel its siblings
- **AND** the supervised handle SHALL return `Err` so supervision records the failure

#### Scenario: Requested cancellation is normal

- **GIVEN** concurrent consumer tasks on one route
- **WHEN** the route requests cancellation
- **THEN** the tasks SHALL stop
- **AND** the supervised handle SHALL NOT surface `Err`

#### Scenario: Restart against a broken journal does not hot-loop

- **GIVEN** a still-broken journal
- **WHEN** supervision restarts the route
- **THEN** the start SHALL fail again through the pre-flight probe or a subscribe-time `FAILED_PRECONDITION`
- **AND** it SHALL NOT loop without bound

#### Scenario: Unkeyable ID preserves the message

- **GIVEN** a broker message with no usable `JMSMessageID`
- **WHEN** the bridge would reserve it
- **THEN** it SHALL terminate the subscription without acknowledging
- **AND** it SHALL preserve the message for the broker to redeliver
- **AND** it SHALL NOT manufacture an ID and SHALL NOT force a discard

#### Scenario: Transient transport failures still reconnect

- **GIVEN** a transient transport failure
- **WHEN** the consumer reconnects
- **THEN** the existing bounded reconnect behavior SHALL apply

#### Scenario: Operator recovery is documented

- **GIVEN** a parked slot
- **WHEN** a reader consults the documentation
- **THEN** it SHALL state the repair or removal step and the required restart

### Requirement: JMS bridge crash before route completion preserves the message

A crash of the Rust consumer process before route completion SHALL leave the
message unacknowledged, and the broker SHALL redeliver it. The proof contract
is: `jms_bridge_crash_before_completion_redelivers_activemq` and
`jms_bridge_crash_before_completion_redelivers_artemis` run against a dedicated,
non-shared broker. An isolated crash-probe child process consumes one message
with a route that writes a handoff marker as its first step and then blocks.
The test SHALL wait for the marker, send `SIGKILL` to the probe, and then
assert that a surviving consumer receives the same message with an unchanged
`JMSMessageID`, body bytes, and user headers, an increased reservation count,
and no observed `COMMIT`. The survivor SHALL acquire the destination journal
and observe the recorded reservation count. The killed probe's bridge session
SHALL close — under the watchdog supervision topology the bridge process exits
when the probe dies — and the message SHALL remain unacknowledged across that
death: the kernel SHALL release the destination lock at bridge process exit.

The crash probe SHALL publish the bridge process id it owns
(`BridgeProcess::child_pid`) in a handoff artifact before it writes the
handoff marker, and the test SHALL identify the exact owner bridge by that
published pid — validated live, executable-canonical, supervisor-group
cross-checked, and equal to the destination lock owner — never by scanning the
probe's process group. The probe's death SHALL take the bridge down through
the liveness-pipe watchdog: the test SHALL prove the exact bridge pid exited,
the supervisor process group is empty, and the destination lock was released;
the proof SHALL be capable of FAILING if the watchdog fails to kill the
bridge. Parent-death binding between the probe process and the bridge it owns
is the watchdog mechanism; bridge-side release-on-stream-end semantics for a
bridge whose guard is absent are unchanged.

#### Scenario: Kill at the handoff barrier redelivers the message

- **GIVEN** an isolated probe that has written the handoff marker for one message
- **WHEN** the test sends `SIGKILL` to the probe before route completion
- **THEN** a surviving consumer SHALL receive the same message
- **AND** its `JMSMessageID`, body bytes, and user headers SHALL be unchanged
- **AND** no `COMMIT` SHALL have been observed

#### Scenario: Survivor acquires the journal and sees the count

- **GIVEN** the killed probe held the destination journal
- **WHEN** the survivor subscribes
- **THEN** it SHALL acquire the journal
- **AND** it SHALL observe the reservation count recorded before the handoff

#### Scenario: The probe publishes an authoritative bridge pid

- **GIVEN** a probe that has accepted an exchange and written its handoff marker
- **WHEN** the test reads the handoff artifact the probe published
- **THEN** the published pid SHALL be alive, SHALL run the expected bridge
  binary, SHALL belong to the supervisor process group and not the probe's,
  and SHALL equal the destination lock owner
- **AND** a missing or stale artifact (publisher pid different from the
  spawned probe) SHALL fail the test with a diagnostic naming the probe group
  and the supervisor group

#### Scenario: Probe death takes the bridge down with it

- **GIVEN** a crash test that sent `SIGKILL` to the probe only
- **WHEN** the watchdog observes the liveness-pipe EOF
- **THEN** the exact bridge pid SHALL exit and the supervisor process group
  SHALL become empty
- **AND** the destination lock SHALL be released without any stream-end
  notification being required
- **AND** if the bridge survives the probe, the test SHALL FAIL

#### Scenario: The harness reaps the orphan bridge

- **GIVEN** a crash test that killed the probe
- **WHEN** the test finishes its assertions
- **THEN** the watchdog SHALL have reaped the probe's bridge with it
- **AND** it SHALL leave no process holding the destination lock

#### Scenario: Classic and Artemis coverage

- **GIVEN** the crash scenario
- **WHEN** the suite runs it on ActiveMQ Classic and on Artemis
- **THEN** both runs SHALL record the observed redelivery disposition
- **AND** a gap in broker semantics SHALL be reported, not passed

### Requirement: JMS producer forwards only allowlisted non-reserved headers

The Rust JMS producer SHALL forward an exchange header only when the endpoint
`jmsHeaderAllowlist` (alias `jms_header_allowlist`) contains its normalized
name. Normalization SHALL casefold and remove `-`, `_`, and `.`. The allowlist
SHALL default to empty. Before the allowlist check the producer SHALL deny, in
normalized form, a reserved JMS name, the `jms` provider-control namespace
(`JMS`, `JMSX`, and `JMS_`), a framework-internal name in the `camel` or
`xcamel` namespace, and any name that contains a credential substring. The
credential substring set SHALL reuse the existing
`BROKER_SENSITIVE_KEY_SUBSTRINGS` constant and SHALL add `apikey`,
`authorization`, `bearer`, and `principal`. Denial SHALL match
case-insensitively and SHALL catch separator variants such as `api-key`,
`api_key`, and `API_KEY`. Producer QoS headers SHALL remain set after header
extraction, so the allowlist does not regress them. `Content-Type` SHALL remain
a dedicated protocol field and inbound mapping SHALL stay unchanged. No denied
header SHALL appear in the IPC send payload or as a JMS property. The Java
bridge SHALL apply the same normalized rules in a `HeaderPolicy` helper,
verified by a parity test.

When the broker or its JMS client rejects the write of a forwarded, non-denied
property, the Java bridge SHALL fail the send with a typed
`InvalidPropertyException` whose message names every offending property name
and carries no property value, no credential material, and no host or
connection detail. The bridge SHALL NOT sanitize, rename, or drop the
offending property, SHALL NOT downgrade the failure to a log entry, and SHALL
attempt the write of every remaining non-denied property so that legal-name
forwarding does not depend on position in the header map. The
`JmsBridgeService.send` handler SHALL map `InvalidPropertyException` to gRPC
`INVALID_ARGUMENT`, keeping the generic `INTERNAL` mapping for all other send
failures. The rejection SHALL NOT change broker-health state, restart
semantics, or the durable-subscriber contract. Legal-name forwarding SHALL
remain byte-identical to the pre-change behaviour. The legality set of
property names is broker-dependent (the JMS identifier rule excludes `-`;
Classic tolerates hyphenated names and Artemis rejects them) and the bridge
SHALL document this difference instead of encoding it.

#### Scenario: Empty allowlist forwards no user headers

- **GIVEN** no `jmsHeaderAllowlist` is configured
- **WHEN** a route sends an exchange with user headers
- **THEN** the IPC send payload SHALL carry no user header
- **AND** the bridge SHALL set no JMS property for them

#### Scenario: A listed business header is forwarded

- **GIVEN** `jmsHeaderAllowlist=customerId,region`
- **WHEN** a route sends `customerId=42` and `region=eu`
- **THEN** both headers SHALL reach the bridge and become JMS properties

#### Scenario: Reserved and framework-internal names are denied even when listed

- **GIVEN** `jmsHeaderAllowlist=JMSMessageID,JMSXDeliveryCount,CamelStop,x-camel-leader-epoch`
- **WHEN** a route sends headers with those names
- **THEN** the IPC payload SHALL omit all of them
- **AND** the bridge SHALL set no JMS property for them

#### Scenario: Credential variants are denied

- **GIVEN** `jmsHeaderAllowlist=api-key,API_KEY,api_key,Password,Authorization`
- **WHEN** a route sends headers with those names
- **THEN** the IPC payload SHALL omit all of them
- **AND** the credential set SHALL reuse `BROKER_SENSITIVE_KEY_SUBSTRINGS`

#### Scenario: Credentials never reach the wire

- **GIVEN** a route that sets `password`, `Authorization`, `api-key`, and a benign `traceId`, with a non-empty allowlist that names them
- **WHEN** the exchange is sent
- **THEN** a positive test SHALL find `traceId` on the wire
- **AND** a negative test SHALL find no credential name or value in the IPC payload or in the broker JMS properties

#### Scenario: Java applies the same rules

- **GIVEN** a shared corpus of header names
- **WHEN** the Rust producer and the Java `HeaderPolicy` classify them
- **THEN** both SHALL deny the same names and allow the same names

#### Scenario: A rejected property write fails the send with a name-only typed error

- **GIVEN** a non-empty allowlist that names `x-crash-proof` and `traceId`
- **WHEN** the broker client rejects the `x-crash-proof` property write while accepting `traceId`
- **THEN** the send SHALL fail with `InvalidPropertyException`
- **AND** the error message SHALL contain `x-crash-proof`
- **AND** the error message SHALL NOT contain the property value, any credential material, or any host or connection detail

#### Scenario: Multiple offending names are reported in one send

- **GIVEN** a non-empty allowlist that names two broker-rejected properties and one legal property
- **WHEN** the send is attempted
- **THEN** the error message SHALL name both rejected properties
- **AND** the legal property write SHALL still have been attempted

#### Scenario: A rejected property write is classified as a sender error, not a broker failure

- **GIVEN** a send whose property write the broker client rejects
- **WHEN** the `JmsBridgeService.send` handler observes the `InvalidPropertyException`
- **THEN** the gRPC status SHALL be `INVALID_ARGUMENT`
- **AND** the bridge SHALL NOT record a broker-health regression, restart the bridge, or attach a `BrokerFailureClass` to the rejection

#### Scenario: Legal-name forwarding is byte-identical

- **GIVEN** an allowlist of legal names such as `traceId` and `orderId`
- **WHEN** the message is sent to any broker
- **THEN** the broker-visible properties for those names SHALL be identical to the pre-change behaviour
- **AND** the send SHALL report success with the JMS message id

#### Scenario: An illegal name on Artemis dead-letters with a name-only error

- **GIVEN** the containerized Artemis fixture and an allowlist that names `x-crash-proof`
- **WHEN** a route sends an exchange carrying `x-crash-proof`
- **THEN** the send SHALL fail and the route error SHALL name `x-crash-proof`
- **AND** the error SHALL carry no property value
- **AND** a control route carrying a legal name SHALL deliver the message with that property intact

### Requirement: JMS bridge applies ActiveMQ jms.* URI options in native images

The native JMS bridge SHALL apply ActiveMQ Classic broker-URL options in the
`jms.*` namespace, including `jms.connectionIDPrefix`. The native-image
configuration SHALL register `org.apache.activemq.ActiveMQConnectionFactory` at
class level with invocation-capable public methods (`allPublicMethods` or an
explicit invocable setter set), not a query-only registration.

`JmsClientFactory` SHALL honor an explicit `jms.connectionIDPrefix` as the
effective connection-ID prefix base and SHALL append a per-process token so
connection IDs stay unique across processes. When no explicit prefix is set it
SHALL apply a random per-process token alone. The native proof SHALL observe the
effective connection identity from a live broker connection, not echoed input
configuration. Existing cross-process unique-ID regressions SHALL remain. No
package-level entry and no transport option outside `jms.*` SHALL be added.
Bridge-owned registration of ActiveMQ transport factories (the `ssl` transport
factory and its service entry) SHALL be permitted as code-level registration
and native-image configuration; this does not relax the prohibition on URL
transport options outside `jms.*`.

#### Scenario: Invocation-capable class-level registration

- **GIVEN** the native-image `reflect-config.json`
- **WHEN** a reviewer inspects the ActiveMQ entry
- **THEN** `org.apache.activemq.ActiveMQConnectionFactory` SHALL be registered at class level
- **AND** its public methods SHALL be invocation-capable, not query-only
- **AND** no package-level ActiveMQ entry SHALL be added

#### Scenario: Explicit prefix survives with uniqueness

- **GIVEN** a broker URL carrying `jms.connectionIDPrefix=<sentinel>`
- **WHEN** `JmsClientFactory` builds the factory
- **THEN** the effective connection-ID prefix SHALL contain `<sentinel>`
- **AND** it SHALL carry a per-process unique token

#### Scenario: Live-broker connection observes the sentinel

- **GIVEN** a live ActiveMQ Classic broker and the 0.8.0 native bridge
- **WHEN** the proof runs two bridge processes
- **THEN** the health response SHALL report a connected broker
- **AND** each effective broker connection ID SHALL contain the sentinel
- **AND** the two connection IDs SHALL differ
- **AND** no option-application or reflection failure SHALL appear

#### Scenario: The native build still succeeds

- **GIVEN** the new reflection entry
- **WHEN** the native image builds
- **THEN** the build SHALL succeed and `cargo xtask lint-ignore` SHALL pass

#### Scenario: Bridge-owned ssl transport registration

- **GIVEN** the native bridge and a `ssl://` broker URL
- **WHEN** the transport factory for scheme `ssl` is resolved
- **THEN** the bridge-owned registered factory is used
- **AND** no URL transport option outside `jms.*` is applied

### Requirement: JMS automatic recovery depends only on consecutive liveness failures

The engine SHALL treat any successful health RPC response as live, independent of `healthy` and `brokerConnected`. It SHALL restart through the existing recovery path only after `health_failure_threshold` consecutive failed liveness probes. A failed probe is an RPC error or expiration of `health_timeout_ms`. Successful responses SHALL reset the counter. Counters SHALL be local to the slot and reset for a replacement bridge. Shutdown and terminal-state guards SHALL continue to prevent respawn.

Transport-error restart requests from producers or consumers SHALL request liveness verification rather than bypass this threshold. Business/broker failures SHALL NOT count as liveness failures. Initial launch failure recovery remains separate from restarting a running process.

#### Scenario: T1 broker failure is not process failure

- **GIVEN** a ready bridge with an attached consumer
- **WHEN** successful health RPCs report `healthy=false` and `brokerConnected=false`
- **THEN** no restart SHALL occur, the consumer SHALL remain attached, and a credential-safe broker-status signal SHALL be emitted
- **AND** the broker fields SHALL NOT move the lifecycle state into its restart-triggering state

#### Scenario: T2 threshold and recovery reset

- **GIVEN** a configured threshold N greater than one
- **WHEN** one liveness probe times out
- **THEN** the engine SHALL NOT restart
- **WHEN** a successful response follows and then N consecutive probes fail
- **THEN** the earlier failure SHALL NOT contribute and recovery SHALL begin only on the Nth consecutive failure

#### Scenario: T3 configured deadline

- **GIVEN** a fake health server with a controlled response delay and a configured timeout
- **WHEN** the delay exceeds that timeout
- **THEN** the probe SHALL count as a liveness failure
- **WHEN** the response completes within that timeout
- **THEN** it SHALL reset the liveness failure count regardless of broker status

#### Scenario: A genuinely dead bridge still recovers

- **GIVEN** a bridge whose health RPC cannot complete successfully
- **WHEN** the configured number of consecutive probes fails
- **THEN** the existing bounded restart path SHALL replace that bridge unless shutdown or a terminal guard forbids it

#### Scenario: A transport restart request cannot bypass liveness policy

- **GIVEN** a live bridge whose producer channel refresh failed
- **WHEN** a caller requests a slot restart
- **THEN** the request SHALL NOT restart the process before the configured consecutive liveness-failure threshold is met
- **AND** a successful health response SHALL preserve that bridge

### Requirement: JMS health RPC does not wait for broker connectivity

The Java bridge SHALL return a cached broker-status snapshot without waiting for broker connect, start, inspection, or close. current() SHALL only read the cache and SHALL NOT initiate broker probes. An owned scheduler SHALL request refresh at startup and every REFRESH_AFTER_MS independently of reads or sends. The refresh mechanism SHALL retain one probe worker, at most one in-flight refresh, no accumulating refresh queue, generation-fenced publication, and bounded shutdown. Skip mode SHALL perform no broker I/O. Scheduler teardown SHALL prevent further admissions after close.

HealthResponse SHALL add an explicit status (UNSPECIFIED=0, UP, STALE, UNKNOWN, SKIPPED, DOWN) and numeric age_ms while preserving existing field numbers and boolean meanings. STALE SHALL report its age; other statuses SHALL report zero age. UP SHALL have healthy=true and broker_connected=true; DOWN SHALL have healthy=false and broker_connected=false. UNKNOWN, SKIPPED, and STALE SHALL retain healthy=true and broker_connected=false for wire compatibility, but an updated engine SHALL NOT interpret those booleans as fresh disconnection evidence.

The engine readiness adapter and monitor SHALL retain the last verified broker state on explicit STALE, UNKNOWN, SKIPPED, or unknown future status values. UP and DOWN SHALL update verification. Before any verification readiness SHALL be Degraded (200); after UP an unverified observation SHALL remain Healthy (200); after DOWN it SHALL remain Unhealthy (503). Retained verification SHALL reset for an absent/not-ready slot or replacement Ready channel. RPC errors and timeouts SHALL remain Unhealthy and SHALL NOT create broker verification. UNSPECIFIED responses SHALL retain the previous boolean mapping for older bridges. Readiness SHALL NOT request a process restart. Monitor logging SHALL report numeric stale age at most once per status transition and SHALL NOT report an unverified observation as newly disconnected. Logs SHALL exclude provider messages and credentials.

<!-- openspec-scenario-ops
dropped: Unknown and skipped do not make a live bridge NotReady | superseded: an explicit unverified status no longer degrades a live bridge, it retains the last verified state (Unverified observations retain verification)
-->

#### Scenario: Long poll interval without traffic

- **GIVEN** a deterministic clock and scheduler, a successful fake probe, and no producer traffic
- **WHEN** the cache is read at t=0, scheduled refreshes run through t=60 seconds, and it is read again without intermediate reads
- **THEN** the second read SHALL be UP with broker_connected=true
- **AND** the scheduler SHALL have refreshed independently of current()

#### Scenario: Unverified observations retain verification

- **GIVEN** an engine that has observed UP or DOWN from a bridge instance
- **WHEN** STALE, UNKNOWN, or SKIPPED follows
- **THEN** readiness and reported broker connectivity SHALL retain that verification
- **AND** repeated STALE observations with increasing ages SHALL emit only one stale transition

#### Scenario: Startup and replacement have no inherited verification

- **GIVEN** an unverified bridge or a replacement of a previously UP bridge
- **WHEN** an explicit unverified response arrives
- **THEN** readiness SHALL be Degraded (200) until fresh verification

#### Scenario: Genuine probe failure remains down

- **GIVEN** a fake probe that fails after successful verification
- **WHEN** a scheduled refresh completes
- **THEN** the Java response SHALL be DOWN with healthy=false and broker_connected=false
- **AND** engine readiness SHALL become Unhealthy (503), without a liveness restart

#### Scenario: Legacy responses retain compatibility

- **GIVEN** a bridge omitting the new fields
- **WHEN** the engine receives UNSPECIFIED status
- **THEN** true/true SHALL be Healthy, true/false SHALL be Degraded, and healthy=false SHALL be Unhealthy

#### Scenario: Blocked refresh and teardown stay bounded

- **GIVEN** a verified cache with an indefinitely blocked fake probe
- **WHEN** repeated scheduled ticks, current(), invalidation, and close occur
- **THEN** reads SHALL return promptly, refresh admission SHALL remain single-flight, late old-generation results SHALL not publish, and close SHALL retain its existing fixed bound

#### Scenario: Other RPCs are not blocked

- **GIVEN** a broker check blocked behind a deterministic test latch
- **WHEN** another health RPC and an unrelated RPC execute
- **THEN** both SHALL complete without waiting for the broker check
- **AND** repeated calls SHALL NOT add workers or queue probes

#### Scenario: A hung refresh cannot preserve a false fresh status

- **GIVEN** a previously verified-up broker and a refresh blocked indefinitely
- **WHEN** the snapshot or refresh age exceeds 10000 ms
- **THEN** health SHALL promptly return stale/unverified with its age, not a fresh ok result
- **AND** no additional refresh worker SHALL be created

#### Scenario: A late send cannot resurrect old broker status

- **GIVEN** a send initiated in a generation that reset or shutdown invalidates
- **WHEN** the send completes successfully
- **THEN** its health update SHALL NOT overwrite the current generation's snapshot

#### Scenario: T5 slow probe does not hold RPCs hostage

- **GIVEN** a broker check blocked behind a deterministic test latch
- **WHEN** another health RPC and an unrelated RPC execute before the latch is released
- **THEN** both SHALL complete without waiting for that broker check
- **AND** repeated health calls SHALL NOT spawn additional workers or queue repeated refreshes

#### Scenario: T6 delayed broker remains live

- **GIVEN** paired contract tests, not a live-broker or native-image soak
- **WHEN** the Java real health handler uses a blocked fake broker factory for at least three configured probe periods
- **THEN** health calls SHALL complete within health_timeout_ms while connection opens remain flat
- **AND** live-broker/native verification SHALL remain deferred to CI

### Requirement: JMS broker probes reuse resources or skip broker I/O

In `reuse` mode the bridge SHALL reuse a retained live diagnostic connection across health refreshes, including provider-native initialization safeguards. It SHALL NOT open a fresh broker connection for every check. After connection failure it MAY replace that connection no more frequently than the cache refresh cadence and under the single-flight guard. In `skip` mode health probing SHALL perform no broker I/O and open no broker connection. Probe failures SHALL NOT tear down consumer connections or reset the producer pool.

#### Scenario: T4 repeated health checks keep broker opens flat

- **GIVEN** a fake connection factory that counts connection opens in `reuse` mode
- **WHEN** consecutive health refreshes run after the first successful connection, including cache-expired checks
- **THEN** each refresh SHALL use the same retained connection and the open count SHALL remain one

#### Scenario: Skip mode opens no diagnostic connection

- **GIVEN** `health_broker_probe_mode=skip`
- **WHEN** repeated health calls and refresh opportunities occur
- **THEN** the health subsystem SHALL open zero connections and report connectivity as unverified

#### Scenario: Teardown cannot publish stale results

- **GIVEN** an in-flight broker refresh
- **WHEN** bridge reset or shutdown invalidates its generation
- **THEN** a late result SHALL NOT replace the current status or retain a new connection
- **AND** owned connections and the refresh worker SHALL receive bounded cleanup without closing active consumer resources on an ordinary probe failure

### Requirement: JMS pool health settings have explicit defaults and validation

Per-pool configuration SHALL expose `health_timeout_ms` with default 3000 and positive values, `health_failure_threshold` with default 3 and positive values, and `health_broker_probe_mode` with default `reuse` and allowed values `reuse` and `skip`. Existing `health_check_interval_ms` semantics SHALL remain unchanged. Probe mode SHALL reach Java as `JMS_HEALTH_BROKER_PROBE_MODE` on initial and replacement launches. Rust and Java SHALL reject unsupported probe modes.

The repository SHALL provide a scoped JSON Schema at `schemas/jms-pool-health-config.json` for these health settings, including the existing interval, and executable checks for agreement with runtime defaults and constraints. It SHALL permit other pool properties and explicitly state that runtime validation still covers them. Operator docs SHALL describe stale/unknown status, timeout-versus-interval semantics, threshold recovery, and engine/bridge version compatibility. A new ADR SHALL record the liveness-versus-connectivity decision. The bridge version SHALL remain unchanged in this change.

#### Scenario: Existing configuration receives safe defaults

- **GIVEN** a pool configuration omitting all three new keys
- **WHEN** configuration is loaded and a bridge is launched
- **THEN** the timeout SHALL be 3000 ms, the threshold SHALL be 3, and the mode SHALL be `reuse`
- **AND** a replacement launch SHALL receive the same mode

#### Scenario: Invalid settings fail before launch

- **GIVEN** a zero timeout, zero failure threshold, or unknown probe mode
- **WHEN** runtime configuration or the scoped schema validates that setting
- **THEN** validation SHALL reject it with the relevant property identified

#### Scenario: Compatibility does not hide the old blocking handler

- **GIVEN** an older bridge binary with a blocking health handler
- **WHEN** operators read the new health configuration documentation
- **THEN** the documentation SHALL state that the broker-latency isolation guarantee requires the updated bridge handler, although no protobuf change is needed

### Requirement: JMS producer pool idle knobs are configurable, validated, and wired to the bridge

The JMS producer pool SHALL expose `pool_idle_timeout_ms` and
`pool_expiration_check_ms` on `JmsPoolConfig` with a default of 30000 each,
SHALL reject values below 1000 or above 86400000 at config validation with an
actionable message naming the field and the accepted range, and SHALL pass the
configured values to the bridge process as `JMS_POOL_IDLE_TIMEOUT_MS` and
`JMS_POOL_EXPIRATION_CHECK_MS` environment variables. The Java bridge SHALL
apply the received values to the producer pool before start on both broker
branches, and the JMS documentation SHALL state the defaults, the knob
semantics, and the trade-offs.

#### Scenario: Defaults reach the bridge spawn

- **GIVEN** a `JmsPoolConfig` with no explicit pool knobs
- **WHEN** the component builds the bridge process config
- **THEN** the spawn environment contains `JMS_POOL_IDLE_TIMEOUT_MS=30000` and
  `JMS_POOL_EXPIRATION_CHECK_MS=30000`

#### Scenario: Configured values reach the bridge spawn verbatim

- **GIVEN** a `JmsPoolConfig` with `pool_idle_timeout_ms` 60000 and
  `pool_expiration_check_ms` 5000
- **WHEN** the component builds the bridge process config
- **THEN** the spawn environment contains `JMS_POOL_IDLE_TIMEOUT_MS=60000` and
  `JMS_POOL_EXPIRATION_CHECK_MS=5000`

#### Scenario: Rust validation bounds are enforced per field

- **GIVEN** a `JmsPoolConfig` where `pool_idle_timeout_ms` or
  `pool_expiration_check_ms` is set to 0, 999, or 86400001
- **WHEN** `validate()` runs
- **THEN** it rejects each out-of-range value with a config error naming the
  field and the accepted range, and it accepts both inclusive endpoints 1000
  and 86400000 for each field

#### Scenario: Java bridge applies the values to both pool branches

- **GIVEN** bridge config values `poolIdleTimeoutMs` 60000 and
  `poolExpirationCheckMs` 5000
- **WHEN** `JmsClientFactory.createFactory()` builds the pool for the activemq
  branch and for the artemis branch
- **THEN** the activemq pool reports idleTimeout 60000 and expiration-check
  interval 5000, and the artemis pool reports connection-idle-timeout 60000 and
  connection-check interval 5000

#### Scenario: Java bridge bounds mirror the Rust bounds

- **GIVEN** either pool environment variable is non-numeric or outside
  [1000, 86400000]
- **WHEN** `BridgeConfig` parses it
- **THEN** it rejects the value with an error naming the variable and the
  accepted range; an unset or blank variable selects the documented default
  30000, and both inclusive endpoints are accepted

#### Scenario: Documentation states defaults and trade-offs

- **GIVEN** the JMS component guide
- **WHEN** a reader looks up the producer pool knobs
- **THEN** the guide states the 30000/30000 defaults, what each knob controls,
  the reconnect-churn versus idle-connection trade-off, the camel-112
  measurements, and that values apply when the bridge process starts; the guide
  also states that the pinned library sweep default was -1 (disabled), that the
  explicit 30000 ms default deliberately enables periodic eviction, and that
  applying these knobs requires the updated Java bridge while older binaries
  ignore them

### Requirement: JMS broker TLS table validates fail-closed at startup

The JMS component SHALL accept an optional provider-neutral `tls` table on
each broker entry with keys `ca_cert_path`, `client_cert_path`,
`client_key_path`, and `server_name`, rejecting unknown keys. Validation at
startup SHALL enforce: a `tls` table requires every URL member (composite
members included) to use `ssl://`; `client_cert_path` and `client_key_path`
are required together; `server_name` is a non-empty syntactically valid DNS
hostname (never an IP literal) allowed only on TLS URLs; configured paths
exist, are readable, and contain no `placeholder-` marker; a `tls` table on an
`artemis` broker is rejected; `ws://`/`wss://` URLs are rejected for
`activemq` brokers while `nio://`/`nio+ssl://` remain rejected; a broker URL
carrying `jms.clientID` is rejected; on any `ssl` URL member member query
options outside the `jms.*` namespace are rejected; and on composite URLs
outer options are restricted to `jms.*` plus `maxReconnectAttempts` and
`startupMaxReconnectAttempts`, with the `nested.` prefix rejected. Broker
URLs in errors
SHALL pass through redaction, and no TLS key or file content SHALL appear in
Debug or error output. The bridge process SHALL receive the material only
through spawn environment variables `BRIDGE_BROKER_TLS_CA_CERT_PATH`,
`BRIDGE_BROKER_TLS_CLIENT_CERT_PATH`, `BRIDGE_BROKER_TLS_CLIENT_KEY_PATH`,
and `BRIDGE_BROKER_TLS_SERVER_NAME`, emitted per broker; because the child
inherits the parent environment, the spawn SHALL remove all four variables
before injecting the broker's values, so a stale operator export cannot reach
a broker without a `tls` table. The legacy Artemis keystore environment
contract SHALL remain untouched.

#### Scenario: Client cert without key is rejected

- **GIVEN** a `tls` table with `client_cert_path` but no `client_key_path`
- **WHEN** the Rust pool config validates
- **THEN** validation fails with a config-class error naming the incomplete
  client identity pair

#### Scenario: server_name must be a DNS hostname

- **GIVEN** a `tls` table whose `server_name` is an IP literal or empty
- **WHEN** the Rust pool config validates
- **THEN** validation fails naming the `server_name` rule

#### Scenario: tls table on a plaintext URL is rejected

- **GIVEN** `broker_url = "tcp://broker:61616"` and a `tls` table
- **WHEN** the Rust pool config validates
- **THEN** validation fails naming the URL scheme and the `tls` table

#### Scenario: Placeholder material path aborts

- **GIVEN** a `tls` table whose `ca_cert_path` value contains the
  `placeholder-` marker or names a missing file
- **WHEN** the Rust pool config validates
- **THEN** startup validation fails naming the unusable path

#### Scenario: Artemis broker with tls table is rejected

- **GIVEN** `broker_type = "artemis"` and a `tls` table
- **WHEN** the Rust pool config validates
- **THEN** validation fails naming the Artemis TLS follow-up

#### Scenario: ws scheme rejected for Classic

- **GIVEN** an `activemq` broker entry whose URL uses `ws://` or `wss://`
- **WHEN** the Rust pool config validates
- **THEN** validation fails naming the unsupported transport

#### Scenario: jms.clientID in broker URL is rejected

- **GIVEN** an `activemq` broker URL containing a `jms.clientID` query option
- **WHEN** the Rust pool config validates
- **THEN** validation fails naming client identity as endpoint-scoped

#### Scenario: TLS material reaches the bridge through env only

- **GIVEN** a valid `tls` table on a Classic broker
- **WHEN** the bridge process is spawned
- **THEN** the four `BRIDGE_BROKER_TLS_*` variables carry the configured
  paths and server name, and no TLS material appears in any log, proto
  message, or Debug output

#### Scenario: Stale TLS env cannot leak into a broker without a tls table

- **GIVEN** a parent environment that exports `BRIDGE_BROKER_TLS_CA_CERT_PATH`
  and a Classic broker entry with no `tls` table
- **WHEN** the bridge process is spawned
- **THEN** the child environment contains none of the four
  `BRIDGE_BROKER_TLS_*` variables

### Requirement: JMS bridge classifies broker failures without echoing remote text

The Java bridge SHALL classify broker connection and handshake failures into
the closed set `NETWORK`, `TLS_TRUST`, `TLS_HOSTNAME`, `TLS_CLIENT_AUTH`,
`TLS_PROTOCOL`, `TLS_PLAINTEXT_PEER`, `UNSUPPORTED_TRANSPORT`, `AUTH`,
`CLIENT_ID_IN_USE`, `OTHER` by inspecting the exception cause chain by type
first, falling back to message matching only for JDK-authored texts (alert
strings and the JDK's fixed hostname-mismatch text family: `No name matching
… found`, `No subject alternative names matching IP address … found`,
`No subject alternative DNS name matching … found`, `No subject alternative
names present`); remote broker text is
never matched or echoed. The classifier SHALL report the class in the health
response; Java SHALL log exception details locally without key material and
SHALL NOT place remote error text on the wire. Rust SHALL render a local,
actionable message per class and never echo
remote text; the `TLS_HOSTNAME` message SHALL name the expected identity
(`server_name` or URL host), the redacted connected host, and both
remediations (use an address the certificate names, or set
`brokers.<name>.tls.server_name`). At startup the bridge SHALL resolve every
scheme in the configured broker URL, composite members included, against the
registered transport factories, and SHALL abort with `UNSUPPORTED_TRANSPORT`
before any connect attempt when a scheme is unresolvable. The native-image
configuration SHALL register the bridge-owned `ssl` transport factory so
`scheme NOT recognized` cannot occur for `ssl`.

#### Scenario: Hostname mismatch renders both remediations

- **GIVEN** a handshake that fails because the certificate does not match the
  expected identity
- **WHEN** the failure reaches the Rust consumer diagnostics
- **THEN** the rendered message carries class `TLS_HOSTNAME`, the expected
  name, the redacted host, and both remediations, and no remote exception
  text

#### Scenario: Classification is by exception type

- **GIVEN** an exception chain rooted in a certification-path validation
  error
- **WHEN** the classifier runs
- **THEN** the class is `TLS_TRUST`, derived from the cause-chain types
  without depending on broker-specific message text

#### Scenario: Hostname failure is distinguished from other certificate failures

- **GIVEN** two exception chains, one rooted in a JDK hostname-mismatch
  `CertificateException` and one in a certification-path validation error
- **WHEN** the classifier runs on each
- **THEN** the first classifies `TLS_HOSTNAME` and the second `TLS_TRUST`,
  using type plus the JDK's fixed hostname texts only

#### Scenario: Unresolvable scheme aborts before connecting

- **GIVEN** a configured URL whose member scheme has no registered transport
  factory
- **WHEN** the bridge starts
- **THEN** startup aborts with class `UNSUPPORTED_TRANSPORT` naming the
  scheme, and no connect attempt is made

#### Scenario: Health carries class and capability

- **GIVEN** a bridge built from this change
- **WHEN** the health RPC responds
- **THEN** the response carries the `broker-tls-v1` capability and a
  `BrokerFailureClass` value, with additive field numbering over the existing
  health fields

### Requirement: JMS message selector reaches the broker subscription

The system SHALL pass a configured `messageSelector` endpoint option end to end: the Rust
consumer SHALL include it as the `message_selector` field of the gRPC `SubscribeRequest` (both
proto copies byte-identical), the Java bridge SHALL create the JMS consumer with the selector
overload (`session.createConsumer(destination, selector)`), and the producer path SHALL NOT
carry or gate a selector. A subscribe request without a configured selector SHALL be
byte-compatible with the pre-change request (field absent/empty).

#### Scenario: selector configured reaches the subscribe request

- **GIVEN** a route with `jms:queue:orders?message_selector=priority%20%3E%205`
- **WHEN** the consumer subscribes against the in-process bridge mock
- **THEN** the captured `SubscribeRequest` carries `message_selector = "priority > 5"`
  with `destination` and `subscription_id` unchanged

#### Scenario: no selector leaves the request unchanged

- **GIVEN** a route with no `messageSelector` option
- **WHEN** the consumer subscribes
- **THEN** the captured `SubscribeRequest` has an empty `message_selector` field and the
  destination/subscription_id values of the pre-change request

#### Scenario: absent selector means no selector

- **GIVEN** a route with no `messageSelector` option
- **WHEN** the endpoint URI is parsed
- **THEN** `message_selector` is `None` and the subscription proceeds with no selector

#### Scenario: empty option value means no selector

- **GIVEN** a route with `message_selector=` (empty after percent-decoding)
- **WHEN** the endpoint URI is parsed
- **THEN** `message_selector` is `None` (preserved pre-change behavior) and the subscribe
  request carries an empty selector field

#### Scenario: whitespace-only selector is rejected at URI validation

- **GIVEN** a route with `message_selector=%20%20` (whitespace-only after percent-decoding)
- **WHEN** the endpoint URI is parsed
- **THEN** validation fails with an error naming `messageSelector` (no silent fallback to
  no-selector, no empty selector sent on the wire)

#### Scenario: Java consumer uses the selector overload

- **GIVEN** a `SubscribeRequest` carrying a non-empty `message_selector`
- **WHEN** the Java `JmsConsumer` creates its JMS consumer
- **THEN** `session.createConsumer(destination, selector)` is invoked with the request's
  selector, not the one-argument overload

### Requirement: JMS selector support fails closed against bridges without the capability

The bridge SHALL advertise `message-selector-v1` in the `capabilities` of its Health response.
When a selector is configured and the connected bridge's Health evidence does not advertise that
capability, the system SHALL fail closed: the slot SHALL be parked permanently at startup with an
error naming the missing capability, the required bridge version (jms bridge >= 0.11.0), and the
pinned bridge version the component was built for, and zero Subscribe calls SHALL be sent.
Runtime capability loss (bridge replaced by an older build) SHALL park permanently and stop
resubscription, following the `broker-tls-v1` gate pattern. Health statuses
`STALE`/`UNKNOWN`/`SKIPPED`/`UNSPECIFIED` SHALL neither bypass nor weaken the gate; a
never-completing Health RPC follows the existing bounded startup-failure policy.

#### Scenario: startup fail-closed with no silent start

- **GIVEN** a selector-configured consumer and a bridge whose Health response reports an empty
  capabilities list
- **WHEN** the slot starts up
- **THEN** the slot parks permanently with an error containing `message-selector-v1` and the
  required bridge version, and the bridge mock records zero Subscribe calls

#### Scenario: selector-configured consumer on a capable bridge subscribes

- **GIVEN** a selector-configured consumer and a bridge advertising `message-selector-v1`
- **WHEN** the slot starts up
- **THEN** the startup gate passes and the Subscribe call carries the selector

#### Scenario: no-selector consumer on an old bridge is unaffected

- **GIVEN** a consumer with no selector and a bridge without `message-selector-v1`
- **WHEN** the slot starts up
- **THEN** the gate passes trivially and the subscription proceeds

#### Scenario: runtime capability loss parks permanently

- **GIVEN** a running selector-configured consumer whose bridge advertised
  `message-selector-v1` at startup
- **WHEN** a later Health response from the replaced bridge lacks the capability
- **THEN** the slot parks permanently with the missing-capability error and does not resubscribe

#### Scenario: capability evidence is authoritative regardless of health status

- **GIVEN** a selector-configured consumer and a bridge whose Health response reports broker
  status `STALE` (or `UNKNOWN`/`SKIPPED`) but advertises `message-selector-v1`
- **WHEN** the startup gate evaluates
- **THEN** the gate passes on the capability alone (broker health status neither bypasses nor
  weakens the capability check)

#### Scenario: replacement bridge cannot inherit previous evidence

- **GIVEN** a daemon restart (or slot replacement) where the previous bridge instance advertised
  `message-selector-v1` but the new instance does not
- **WHEN** the startup gate evaluates for the replacement
- **THEN** capability evidence re-collected from the current instance governs and the gate
  fails closed (previous-instance evidence does not authorize the replacement)

### Requirement: JMS selector values are broker-validated, not parsed locally

The system SHALL NOT implement a selector-expression parser. Validation is limited to shape
(non-blank after trim). Selector semantics (matching, syntax errors such as an invalid SQL-92
expression) SHALL be owned by the broker; a broker-rejected selector surfaces through the
existing failure classification.

#### Scenario: invalid selector syntax is a broker-owned failure

- **GIVEN** a configured selector the broker rejects (invalid expression)
- **WHEN** the bridge subscribes
- **THEN** the resulting error is classified by the existing broker-failure classifier and no
  Rust-side selector parsing or rewriting occurs

### Requirement: JMS selector documentation states broker-side filtering and bridge requirement

The endpoint option table and the JMS guide SHALL state that the selector is applied at the
broker (non-matching messages are withheld before delivery), that selector syntax is
provider-specific, that jms bridge >= 0.11.0 advertising `message-selector-v1` is required, and
what the startup error looks like when the bridge does not support it. The docs SHALL state that
JVM unit tests prove plumbing only and selector semantics are verified by the CI-owned
live-broker suite.

#### Scenario: docs name the version and the error shape

- **GIVEN** the README option table and the JMS guide
- **WHEN** a reader looks up `messageSelector`
- **THEN** the docs state broker-side filtering, required bridge version 0.11.0, and the
  missing-capability startup error text naming `message-selector-v1`

### Requirement: JMS selector filtering is verified against a live broker in CI

Selector semantics (a matching message is delivered, a non-matching message is withheld) SHALL
be verified by a CI-owned container/live-broker test marked as requiring broker infrastructure.
JVM and Rust unit tests SHALL be documented as proving plumbing only.

#### Scenario: live broker withholds non-matching messages

- **GIVEN** a route with a selector consuming from a queue (and, covered by the same suite, a
  topic) against a live broker in the CI-owned container suite
- **WHEN** one matching and one non-matching message are published
- **THEN** the route receives the matching message and the non-matching message is withheld by
  the broker within the test's bounded wait

### Requirement: JMS pool evictor lifecycle is verified inside the native image by CI

CI SHALL execute a pool-evictor verification as code running inside a native
image (`--no-fallback`, neutral args from the single-source env file) on the
existing JMS-bridge native build path, and the verification SHALL cover both
broker branches — ActiveMQ Classic (`PooledConnectionFactory`) and Artemis
(`JmsPoolConnectionFactory`) — asserting per branch: (a) the evictor thread
starts, (b) idle eviction fires no earlier than the configured idle floor —
proven by event-correlated physical-close timestamps against each connection's
check-in origin — and within the configured interval plus scheduling
tolerance, and (c) `stop()` shuts the evictor down with no pooled connections
left, validating the observed retained baseline rather than an assumed count. The verification SHALL
use the same knob setters as the production builders (mirrored; the wiring
itself stays pinned by the existing knob tests), a short knob profile inside
the validated range, and stub delegates without a broker, Mockito, or any new
dependency. Every blocking step SHALL be deadline-bounded, a watchdog SHALL
guarantee unconditional process termination (`Runtime.halt`, immune to blocked
shutdown hooks, with lock-free diagnostics that never call pool getters), and
every breach SHALL fail the run with a captured diagnostic (pool state, stub
state, thread dump). The
verification SHALL contain no skip, assume, or disable path, and the CI step
running it SHALL fail the job on a non-zero exit or a missing branch PASS
line.

#### Scenario: Native-image leg proves evictor start, interval eviction, and clean shutdown

- **GIVEN** the existing JMS-bridge native tests job has built the bridge
  native image with the pinned GraalVM and the single-source native build args
- **WHEN** the evictor verification native image is built with `--no-fallback`
  and executed for the activemq branch and the artemis branch
- **THEN** each branch reports the evictor thread present, its observed
  retained baseline evicted no earlier than the idle floor — proven by
  event-correlated physical-close timestamps — and within the interval
  window, and after `stop()` no evictor thread and no pooled connections
- **AND** exit code is 0 with both branch PASS lines; any breach, image-build
  failure, or missing PASS line turns the CI job red with the captured
  diagnostic in the job log

#### Scenario: JVM leg proves the same stubs and mirrored wiring drive eviction without a broker

- **GIVEN** the verifier configured with idle timeout 1000 ms and expiration
  check 1000 ms, applied through the same pool classes and setter sequence as
  the production builders, with stub delegates
- **WHEN** `evictorVerifyJvm` runs on this host
- **THEN** both branches pass the same START, RETAINED (observed baseline,
  ≥ 1 connection retained), EVICT, and SHUTDOWN proofs, demonstrating the
  behavior the native leg re-proves inside the image

#### Scenario: Failure is red with diagnostics, never silent

- **GIVEN** a branch where the evictor does not start, eviction fires outside
  the interval window, shutdown does not complete, or the verifier hangs
- **WHEN** the verification runs on any leg
- **THEN** the corresponding bounded step fails, the verifier prints the
  captured diagnostic (pool state, stub state, elapsed times, thread dump) and
  exits non-zero, and the containing CI job fails
- **AND** a watchdog halts the verifier process at its global budget even if a
  library call or shutdown hook blocks indefinitely, so the step can never
  hang

#### Scenario: Production pool behavior is unchanged

- **GIVEN** the diff for this change
- **WHEN** the pool knobs, their defaults (30000), their validated range
  ([1000, 86400000]), the production builders in `JmsClientFactory`, and every
  other production source file are compared against the prior commit
- **THEN** they are unchanged; the change touches only the test sourceset, the
  bridge's existing build script (additive gradle tasks), and one CI step

### Requirement: Artemis fixture exposes a broker-side disposition query

The dedicated Artemis test fixture (`ArtemisBroker`) SHALL expose a stable
broker-side queue-stat query that reads what the broker holds per queue:
`MESSAGE COUNT` and `MESSAGES ADDED`, for a caller-named queue. The query
SHALL run inside the broker container through `docker exec` using the
container's own instance CLI
(`/var/lib/artemis-instance/bin/artemis queue stat --queueName <queue>`),
with the fixture's credentials as CLI arguments. Each exec SHALL carry a
process deadline (poll, then kill and reap on expiry; an expired exec is an
error). The parser SHALL be a pure function over the pinned 2.36.0 table
output returning three distinguishable outcomes: a matching row with numeric
counts, a well-formed filtered table without the row (`Ok(None)`, documented
as unreachable for the poison scenario because the source queue, `DLQ`, and
`ExpiryQueue` all exist on the image-created broker), and malformed output
(malformed headers or non-numeric counts) as an error naming the mechanism.
During an observation, `Ok(None)` for one of the scenario's expected queues
SHALL fail the observation; absence SHALL NOT be read as zero counts or as an
acknowledged-removed outcome. A failed exec, an expired deadline, or an
unparsable table SHALL NOT be reported as any disposition.

#### Scenario: Query reads broker-held counts

- **GIVEN** a running dedicated Artemis container
- **WHEN** the fixture queries a queue that holds messages
- **WHEN** the fixture queries `DLQ` after a dead-letter delivery
- **THEN** the returned counts come from the broker's own management data
- **AND** no client-side delivery observation is involved

#### Scenario: Malformed output is an error

- **GIVEN** table output with malformed headers or non-numeric counts
- **WHEN** the parser runs
- **THEN** it SHALL return an error naming the mechanism
- **AND** it SHALL NOT return counts

#### Scenario: Absent expected queue fails the observation

- **GIVEN** a well-formed table without a row for an expected scenario queue
- **WHEN** the disposition observation reads that queue
- **THEN** the observation fails
- **AND** it SHALL NOT be read as zero counts or acknowledged-removal

#### Scenario: Query failure is an error, not a disposition

- **GIVEN** the exec fails or its deadline expires
- **WHEN** the fixture is asked for a queue stat
- **THEN** it SHALL return an error naming the mechanism
- **AND** it SHALL NOT return counts or an inferred disposition

### Requirement: Artemis poison disposition test asserts the broker-side outcome

The Artemis redelivery-disposition case SHALL read the broker-side state
through the fixture query and its assertion SHALL name the broker-side
outcome: acknowledged-and-removed (source `MESSAGE COUNT` 0 with zero
`MESSAGES ADDED` on `DLQ` and `ExpiryQueue`), or native dead-letter/expiry
evidence. Native-first precedence SHALL be reported only with numeric
broker-side evidence, never inferred from a missing bridge `COMMIT`. The case
SHALL fail when the query is removed, errors, or otherwise yields no broker
evidence. The six durable reservation/rollback assertions, the single
terminal `COMMIT`, and the native terminal-record assertions SHALL remain
unchanged; this evidence is additive.

#### Scenario: Broker-side outcome is asserted

- **GIVEN** the threshold scenario ran on the dedicated Artemis broker
- **WHEN** the disposition case reads the broker-side counts
- **THEN** the assertion names the observed outcome
- **AND** acknowledged-and-removed requires an empty source queue and zero
  `DLQ`/`ExpiryQueue` deliveries

#### Scenario: Query removal fails the case

- **GIVEN** the broker-side query is removed, errors, or reports unknown
- **WHEN** the disposition case runs
- **THEN** the case fails
- **AND** the durable and terminal assertions still run unchanged

### Requirement: Disposition query evidence limits are documented

The test-support documentation SHALL state which broker mechanism backs the
query, why it is stable for the verified
`apache/activemq-artemis:2.36.0-alpine` image pin (scoped to that pin, not
extrapolated to other Artemis 2.x versions), and what the query does not
prove: point-in-time management counts under the isolated
dedicated-container scenario only (not journal layout, not byte persistence,
not a universal proof against message loss), no crash-proofness claim, and
broker-lifetime accumulation of `MESSAGES ADDED` (exact because each case
owns a fresh dedicated container). The documentation SHALL keep the two
terminal kinds distinct: the bridge's terminal discard is an acknowledgement
(source drains, zero `DLQ` additions), while a broker-native dead-letter
moves the message to `DLQ` (non-zero `MESSAGES ADDED` there); with this
image's default addressing (`dead-letter-address=DLQ` under `match="#"`)
there is no silent-drop route, so the counts always distinguish
acknowledgement from dead-letter routing.

#### Scenario: Documentation names mechanism and limits

- **GIVEN** a reader of the Artemis fixture docs
- **WHEN** they consult the disposition-query documentation
- **THEN** the mechanism and its stability argument are stated
- **AND** the explicit non-proofs are stated

