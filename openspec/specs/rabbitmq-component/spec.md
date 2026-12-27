# rabbitmq-component Specification

## Purpose
TBD - created by archiving change rabbitmq-canon-envelope. Update Purpose after archive.
## Requirements
### Requirement: URI scheme and broker resolution

The component SHALL register scheme `rabbitmq:` with URI shape
`rabbitmq:<exchange>?queue=<queue>&routingKey=<key>`, where exchange
`default` (or empty) means the broker's default exchange. Brokers SHALL
be declared in `[components.rabbitmq.brokers]` in Camel.toml and
resolved by the jms rules: explicit `?broker=` must exist; omitted with
exactly one declared broker selects it; omitted with several declared
brokers is an error naming the `?broker=` option; omitted with none is
an error naming the Camel.toml section. The `amqp:` scheme SHALL remain
unregistered (reserved for a future AMQP 1.0 component).

#### Scenario: default exchange publish target

- **GIVEN** URI `rabbitmq:default?queue=orders`
- **WHEN** the endpoint resolves
- **THEN** the target exchange is the empty-string default exchange and
  the routing key is `orders`

#### Scenario: single broker resolves implicitly

- **GIVEN** one broker `main` declared in `[components.rabbitmq.brokers]`
  and URI `rabbitmq:orders?queue=q1`
- **WHEN** the endpoint resolves
- **THEN** broker `main` is selected without an explicit `?broker=`

#### Scenario: ambiguous broker selection errors

- **GIVEN** two declared brokers and URI without `?broker=`
- **WHEN** the endpoint resolves
- **THEN** resolution fails with an error that names `?broker=` and the
  number of declared brokers

### Requirement: Connection management

The component SHALL maintain one `RabbitConnectionManager` per resolved
broker owning a lapin `Connection` created with
`default-features = false` plus exactly the lapin features `tokio`,
`rustls--aws_lc_rs`, and `rustls-native-certs`, so the rustls provider
that the component selects resolves to aws-lc-rs, the workspace's single
provider (ADR-0106). A process-level `CryptoProvider::install_default`
installed by an embedding process takes precedence over the component's
own selection. lapin's built-in recovery SHALL stay
disabled: reconnection is driven by the project `NetworkRetryPolicy`
(unlimited attempts, 5 s initial delay, x2 multiplier, 30 s cap). Each
connection SHALL carry a monotonically increasing generation counter
used for stale delivery-tag suppression.

#### Scenario: retry policy owns reconnect

- **GIVEN** a started consumer whose broker connection drops
- **WHEN** the manager detects the failure
- **THEN** reconnection follows the configured `NetworkRetryPolicy`
  delays and a new generation counter is issued

#### Scenario: component selects the workspace TLS provider

- **GIVEN** the workspace with the component's dependency line
- **WHEN** `cargo tree -p camel-component-rabbitmq -e features -i lapin`
  runs
- **THEN** lapin is selected with exactly the features `tokio`,
  `rustls--aws_lc_rs`, and `rustls-native-certs`, so the component's own
  TLS selection resolves to the aws-lc-rs provider (ADR-0106), while a
  provider installed by the embedding process at
  `CryptoProvider::install_default` takes precedence

### Requirement: TLS transport (amqps://)

The broker URL scheme alone SHALL select the transport: an `amqps://`
broker never falls back to plaintext, and an `amqp://` URL never
performs TLS. With no `tls` section the component SHALL verify the
broker against the system native root store. The optional broker
section `[components.rabbitmq.brokers.<name>.tls]` SHALL accept only
`ca_cert`, a PEM file path whose certificates are added additively to
the system roots; any `tls` section, even an empty one, SHALL require
an `amqps://` URL (checked after the `server_name` rejection, which
takes precedence). The bundle SHALL be validated at bundle boot for
every configured broker, re-loaded at manager construction, and reused
from memory on every reconnect. The CA reload at manager construction
fails only when loading or validating the bundle fails (a vanished,
unreadable, or invalid file), while a replaced valid bundle is
accepted; invalid TLS settings are rejected by the boot-time broker
validation before that broker's CA bundle is read. TLS SNI and
certificate verification SHALL use the broker URL host with no
override, and `tls.server_name` SHALL be rejected at boot with the
message `rabbitmq broker '<name>': tls.server_name is unsupported by
lapin 4.12.0; TLS SNI and certificate verification use the broker URL
host; remove tls.server_name.`. Boot validation SHALL cover every
configured broker, used or not, fail closed, name the broker, and never
echo the URL, credentials, or PEM contents. TLS provides server
authentication only: no mTLS, no client certificates, and the client
identity stays unset. Captured TLS settings SHALL survive every
reconnect.

#### Scenario: amqps never falls back to plaintext

- **GIVEN** a broker URL with scheme `amqps` and no `tls` section
- **WHEN** the connection manager connects
- **THEN** the transport is TLS verified against the system native
  roots

#### Scenario: server_name is rejected at boot

- **GIVEN** a broker config with `tls.server_name` set to any value,
  including empty or the URL host
- **WHEN** the bundle boots
- **THEN** boot fails with the verbatim unsupported-`server_name`
  message before any network activity

#### Scenario: tls on an amqp URL is rejected

- **GIVEN** a `tls.ca_cert` configured on a broker whose URL scheme is
  `amqp`
- **WHEN** the bundle boots
- **THEN** boot fails with an error naming the broker and the
  `amqps://` requirement

#### Scenario: ca_cert load failure fails closed

- **GIVEN** a `tls.ca_cert` path that is missing, unreadable, holds no
  PEM certificate, or is malformed
- **WHEN** the bundle validates its brokers at boot, or a connection
  manager is constructed for the broker
- **THEN** the operation fails with an error naming the broker and the
  configured path, without PEM contents, credentials, or URL

#### Scenario: custom CA trust is additive and survives reconnect

- **GIVEN** an `amqps://` broker with `tls.ca_cert` whose certificate
  chains to the custom CA
- **WHEN** the client connects and then reconnects
- **THEN** both handshakes succeed against the system roots plus the
  custom CA, using the same captured TLS configuration

#### Scenario: unknown tls key is rejected

- **GIVEN** an unknown key such as `skip_verify` under a broker `tls`
  section
- **WHEN** the bundle boots
- **THEN** boot fails with an error naming the unknown key

### Requirement: Consumer start readiness and failure

At consumer start the component SHALL first establish the broker
connection under the `NetworkRetryPolicy`; the initial connection
attempt must succeed within a 60 s cap and expiry fails start with a
component error. The component SHALL NOT report the consumer ready
until the connection is established, the topology check has passed, and
the subscription is registered; the
route stays not-ready while initial connect retries. Once connected,
the topology check governs (topology requirement). A producer whose
broker connection is down SHALL fail the exchange with a bounded error
when the broker does not reconnect within the producer's reconnect-wait
cap (never an unbounded hang).

#### Scenario: consumer not ready until connected

- **GIVEN** a broker that is unreachable at consumer start
- **WHEN** the consumer starts and the route readiness is queried
- **THEN** readiness is not-ready and no route processing begins; when
  the connection attempt succeeds within the 60 s start cap and the
  topology check passes and every subscription registers, the consumer
  becomes ready, while a connection that does not succeed before the
  cap expires or a failing topology check fails the start

#### Scenario: publish while disconnected fails bounded

- **GIVEN** a started producer whose broker connection is down and does
  not reconnect within the producer's reconnect-wait cap
- **WHEN** an exchange is sent
- **THEN** the send fails with an error within the bounded
  reconnect-wait cap instead of hanging

### Requirement: Producer publish mapping

The producer SHALL map the exchange body to a byte payload and set
delivery mode 2 (persistent) when `persistent=true` (the default) and 1
otherwise, plus `contentType` when configured or present as a header.
Publish SHALL target the endpoint's exchange with the routing key (the
queue name when the routing key is absent).

#### Scenario: persistent default publish

- **GIVEN** a route sending through `rabbitmq:orders?queue=q1` with
  default options
- **WHEN** the producer publishes
- **THEN** the message carries delivery mode 2 and routing key `q1`

### Requirement: Header and property mapping

Inbound deliveries SHALL map AMQP basic properties to camel headers —
`contentType`, `contentEncoding`, `priority`, `messageId`,
`correlationId`, `replyTo`, `expiration`, `timestamp` — plus the broker
redelivery flag as `rabbitmq.redelivered`. Outbound publishes SHALL map
camel headers back onto the same basic-property set, and free-form
headers with valid AMQP header names and no reserved property meaning
SHALL travel as free-form AMQP headers written as `LongString`: strings
keep their text and other JSON values are serialized as JSON text, so a
boolean does not round-trip as a boolean. The delivery-envelope headers
(`rabbitmq.redelivered`, `rabbitmq.exchange`, `rabbitmq.routingKey`)
are excepted: outbound drops them (see Delivery envelope headers).
Malformed
reserved values are dropped without panicking. Reserved-property
precedence cannot be bypassed through the free-form path.

#### Scenario: redelivered flag maps to header

- **GIVEN** a queue where a message was delivered before and nacked with
  requeue
- **WHEN** it is consumed again
- **THEN** the exchange carries header `rabbitmq.redelivered=true`

#### Scenario: free-form header round trips

- **GIVEN** a producer message with header `x-custom=abc`
- **WHEN** it is published and consumed through a queue
- **THEN** the consumed exchange carries header `x-custom=abc`

### Requirement: Delivery envelope headers

Every inbound consumer delivery SHALL carry the delivery envelope as
camel headers: `rabbitmq.redelivered` (the broker redelivery flag as a
boolean), `rabbitmq.exchange` (the exchange the delivery was published
to; the default exchange surfaces as the empty string), and
`rabbitmq.routingKey` (the routing key the delivery was published with;
for a topic exchange it is the original publish key, not the binding
pattern). The envelope SHALL be written after the free-form header
pass, so a free-form AMQP header published under an envelope name can
never spoof the broker-provided values. Envelope names are delivery
fields, not basic properties: they are not part of the reserved
property set. Outbound publishes, on the producer path and on the
direct reply-to reply path (they share the mapping), SHALL drop all
three envelope names so no publish republishes them, and the producer
target SHALL come only from the endpoint URI. A route-set value under
an exact envelope name is dropped as well, because outbound cannot
distinguish it from the consumer-written value. Reserved basic-property
mapping is untouched by the envelope rules. Route consumers stamp all
three fields. Requester-side reply receipt uses the basic-property and
free-form mapper and stamps only the broker redelivery flag; it does
not stamp exchange or routing key. Both publish paths (the producer and
the direct reply-to replier) drop all three names.

#### Scenario: envelope written last is spoof-proof

- **GIVEN** a queued delivery whose AMQP headers carry free-form
  entries under `rabbitmq.redelivered`, `rabbitmq.exchange`, and
  `rabbitmq.routingKey`, set by the publisher
- **WHEN** the consumer maps the delivery
- **THEN** the three headers carry the broker values (the flag as a
  boolean, the real exchange and routing key), not the publisher
  values

#### Scenario: default exchange surfaces the empty string

- **GIVEN** a delivery published to the default exchange with routing
  key `orders`
- **WHEN** it is consumed
- **THEN** `rabbitmq.exchange` is the empty string and
  `rabbitmq.routingKey` is `orders`

#### Scenario: routing key is the publish key, not the binding pattern

- **GIVEN** a delivery published through a topic mapping whose publish
  key is `dev.t-01.evento`, the key RabbitMQ's MQTT plugin derives from
  the topic `dev/t-01/evento`
- **WHEN** it is consumed
- **THEN** `rabbitmq.routingKey` is `dev.t-01.evento`, not the binding
  pattern

#### Scenario: forwarded publish drops the envelope

- **GIVEN** a consumed exchange whose headers carry the envelope and a
  free-form header, forwarded into a producer route
- **WHEN** the producer publishes
- **THEN** no envelope name appears in the AMQP headers or basic
  properties of the new publish, a route-set value under an exact
  envelope name is dropped too, the free-form header travels, and the
  publish target is the endpoint's exchange with its routing key (the
  queue name when absent)

#### Scenario: reply publish drops the envelope

- **GIVEN** a replier route answering an InOut request whose headers
  carry the envelope
- **WHEN** the reply is published through direct reply-to
- **THEN** the reply carries no envelope name on the wire, and the
  reserved request/reply mapping is unchanged

#### Scenario: envelope is rebuilt from the new delivery

- **GIVEN** a consumed exchange forwarded through a producer to another
  queue
- **WHEN** the next consumer receives it
- **THEN** the envelope headers describe the new delivery (broker
  redelivery flag, new exchange, new routing key), and free-form
  headers still traveled

### Requirement: Consumer acknowledges only after route completion

The consumer SHALL deliver each message into the route pipeline and
`basic_ack` the delivery tag only after the route completes successfully
(kafka/mqtt contract). Prefetch (`prefetch`, default 10) SHALL bound
in-flight deliveries per channel and `concurrentConsumers` (default 1)
SHALL run that many channel+consumer loops with explicit readiness
before route activation.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: route success is S3 and an applied `basic_ack` is S4; a dropped stale tag or an abandoned delivery records no settlement.

#### Scenario: ack follows route completion

- **GIVEN** a docker-backed broker, a queue with one message, and a
  route that blocks until released
- **WHEN** the consumer processes the message and the route has not yet
  returned
- **THEN** the message remains unacknowledged on the broker; when the
  route returns Ok the message is acked

#### Scenario: concurrent consumers register on the queue

- **GIVEN** a consumer endpoint with `concurrentConsumers=3` and
  `prefetch=5`
- **WHEN** the consumer starts against a docker-backed broker
- **THEN** the queue reports three consumers and each channel holds at
  most five unacked deliveries

### Requirement: Failure disposition defaults to reject without requeue

On route failure the consumer SHALL `basic_nack` with requeue=false
(the Camel `rejectAndDontRequeue` parity; a DLX takes poison messages).
`requeueOnFailure=true` SHALL opt into requeue=true, and its
documentation SHALL warn about hot requeue loops without a broker-side
delivery limit.

#### Scenario: failed route rejects to DLX

- **GIVEN** a queue with a dead-letter exchange and a route that always
  fails, default options
- **WHEN** one message is consumed
- **THEN** the message is nacked without requeue and appears on the
  dead-letter queue

#### Scenario: requeue opt-in

- **GIVEN** the same setup with `requeueOnFailure=true`
- **WHEN** one message is consumed and the route fails
- **THEN** the message is redelivered with `rabbitmq.redelivered=true`

#### Scenario: redelivery after mid-flight stop

- **GIVEN** a consumed message whose route is still running when the
  consumer stops without acking
- **WHEN** the consumer restarts
- **THEN** the broker redelivers the message and it is processed again

### Requirement: Reconnect safety for delivery tags

Ack/nack operations SHALL be applied only to delivery tags whose
connection generation matches the current channel generation; stale tags
(pre-reconnect) SHALL be dropped without error. Dropping a stale tag
means the broker redelivers that message after reconnect — the
component is at-least-once and consumers SHALL tolerate duplicates.

#### Scenario: stale tag after broker restart is dropped

- **GIVEN** an in-flight message when the broker connection drops and
  reconnects
- **WHEN** the route later completes for the pre-restart delivery
- **THEN** no ack/nack is sent on the new channel for the stale tag and
  no protocol error closes the channel

### Requirement: Topology checks at consumer start

Consumer start SHALL run one topology check on a dedicated short-lived
channel before any consume channel is created. When `autoDeclare=false`
(the default — documented divergence from the Camel spring-rabbitmq
consumer default), the check passively declares (queue-passive check)
the configured queue and fails fast when it does not exist; with
`autoDeclare=true` the check actively declares exchange, queue, and
binding instead, using `exchangeType` (default direct),
`durableQueue` (default true), and `queueArguments` (x-args map). The
active exchange declare SHALL always be durable (`durableQueue` governs
the queue only), and for the default exchange (empty path) the exchange
declare and the bind SHALL be skipped, because the reserved default
exchange cannot be declared or bound. A 406 PRECONDITION_FAILED from a
conflicting active declare SHALL fail route start with the broker's
message.

#### Scenario: missing queue fails fast

- **GIVEN** a broker without queue `nope` and default options
- **WHEN** the consumer starts
- **THEN** start fails with an error naming the missing queue

#### Scenario: conflicting declare fails route start

- **GIVEN** queue `q` existing as non-durable and `autoDeclare=true`
  with `durableQueue=true`
- **WHEN** the consumer starts
- **THEN** start fails carrying the broker's 406 precondition error

#### Scenario: autoDeclare creates topology

- **GIVEN** a broker without queue `fresh` and `autoDeclare=true` with
  defaults
- **WHEN** the consumer starts
- **THEN** durable queue `fresh` exists, bound to the endpoint exchange
  by the routing key, and consumption begins

#### Scenario: default exchange declare and bind are skipped

- **GIVEN** `autoDeclare=true` on an endpoint whose exchange path is
  empty (the default exchange)
- **WHEN** the consumer starts
- **THEN** the exchange declare and the bind are skipped, the queue is
  declared for consumption, and start succeeds

### Requirement: Publisher confirms are always enabled

The producer SHALL enable publisher confirms on its channel; every
publish SHALL wait for the broker confirm bounded by `confirmTimeout`
(default 5 s). A confirm not received within the bound, or a nack from
the broker, SHALL fail the exchange. With `mandatory=true` (default
false), an unroutable message returned via basic.return SHALL fail the
exchange with an error naming the exchange and routing key.

On a confirm timeout the producer SHALL first apply the channel cleanup that the
delivery-completion-semantics capability requires: it invalidates the cached
channel, or it uses the dedicated mandatory channel, and it makes a best-effort
channel close bounded by 1 s. Only then does it return the confirm-timeout
error. The total time to failure is therefore at most `confirmTimeout` plus
1 s. The two bounds are separate.

The completion stages for this requirement are defined by the delivery-completion-semantics capability: confirmed success is S1, a broker basic.return or nack is an explicit negative verdict, and a confirm timeout after basic_publish leaves delivery unknown.

#### Scenario: confirm timeout fails the exchange

- **GIVEN** a producer whose confirm wait is bounded by
  `confirmTimeout=1000` against a broker that stalls confirms
- **WHEN** a publish awaits its confirm
- **THEN** the exchange fails with a confirm-timeout error no earlier
  than the 1000 ms confirm bound and no later than that bound plus the
  separate 1 s best-effort channel-close bound

#### Scenario: unroutable mandatory publish fails

- **GIVEN** a mandatory publish to a routing key with no bound queue
- **WHEN** the broker returns the message
- **THEN** the producer exchange fails with an error naming the
  exchange and routing key

### Requirement: Request/reply over direct reply-to

InOut producer exchanges SHALL publish with reply-to
`amq.rabbitmq.reply-to` over one shared confirm-enabled channel that
carries both the request publishes and the reply consumer (replies are
not sent under publisher confirms). The request publish SHALL wait for
its broker confirm bounded by `confirmTimeout`; the reply wait is then
bounded by `replyTimeout` (default 30 s), which bounds the post-confirm
wait, not the whole exchange. The component SHALL match replies by
`correlationId` through a correlation table with one-shot senders.
Late replies after timeout or
cancellation SHALL be dropped and the table entry removed. On the
consumer side, a replier route needs the original request to carry both
`replyTo` and `correlationId`; after the route completes successfully
it selects the OUT message when present, otherwise the IN message, and
publishes that selection's body and headers to the inbound `replyTo`
with the inbound `correlationId`; when the selection's body cannot be
converted it sends no reply. A failed route SHALL send no reply. The
reply publish is
transient (delivery mode 1) and best effort: a lost reply surfaces as a
requester timeout, and a failed reply publish records the
`b-prime:rabbitmq:reply-publish` signal, warns, and leaves the route's
disposition unchanged.

#### Scenario: reply round trip

- **GIVEN** a request route and a replier route over the same broker
- **WHEN** an InOut exchange is sent with `rabbitmq:`
- **THEN** the producer resolves with the replier's body

#### Scenario: reply timeout fails within the bound

- **GIVEN** a replier that never answers and `replyTimeout=2000`
- **WHEN** an InOut exchange is sent and its publish confirm succeeds
- **THEN** the producer exchange fails with a reply-timeout error
  within the post-confirm bound

#### Scenario: late reply is dropped

- **GIVEN** a pending request whose replyTimeout expires
- **WHEN** the reply arrives afterwards
- **THEN** the correlation entry no longer exists, the reply is
  dropped, and no handler leaks

#### Scenario: failed route sends no reply

- **GIVEN** a replier route whose processing fails
- **WHEN** the route fails
- **THEN** no message is published to the inbound `replyTo`

### Requirement: Credential redaction

Broker passwords and URLs containing credentials SHALL NOT appear in
`Debug` output, logs, or error messages; broker config types follow
ADR-0051 redaction at diagnostic boundaries.

#### Scenario: password never traverses Debug

- **GIVEN** a resolved broker config holding a password
- **WHEN** the config is formatted with `{:?}`
- **THEN** the output contains a redaction marker, not the password

### Requirement: Health check

The component SHALL expose an async health check probing the broker
connection with a bounded timeout (5 s) and reporting Unhealthy
(`CheckResult::unhealthy`, kafka health shape) when the probe fails or
times out.

#### Scenario: broker down reports Unhealthy

- **GIVEN** a configured broker that is unreachable
- **WHEN** the health check runs
- **THEN** it returns an Unhealthy result within the probe timeout

### Requirement: Metrics emission

The component SHALL emit `camel_component_operations_total{component,
operation, outcome}` per the component-metrics-emission spec:
`operation="publish"` (success/failure) from the producer and
`operation="consume"` (success/failure) from the consumer, with the
standard component label set.

#### Scenario: publish outcome counted

- **GIVEN** a producer that published one message successfully and one
  that failed at the broker (for example a publish to a missing
  exchange, which closes the channel with a 404)
- **WHEN** metrics are scraped
- **THEN** `camel_component_operations_total{component="rabbitmq",
  operation="publish", outcome="success"}` is 1 and
  `outcome="failure"` is 1

#### Scenario: consume outcome counted

- **GIVEN** a consumer whose route succeeded for one message and failed
  for another
- **WHEN** metrics are scraped
- **THEN** `camel_component_operations_total{component="rabbitmq",
  operation="consume", outcome="success"}` is 1 and
  `outcome="failure"` is 1

### Requirement: Option-phase alignment

Every URI option exposed in the component metadata descriptor SHALL be
parsed AND behaviorally used by the code. The descriptor option set is
the frozen P4 parity set; the metadata parity test
(`metadata_parity_p4_frozen`) SHALL assert that the descriptor option
names equal the implemented set exactly, and each listed option SHALL
have at least one behavior test that fails when the option is ignored.

#### Scenario: metadata parity holds for the frozen P4 set

- **GIVEN** the component metadata descriptor
- **WHEN** the parity unit test runs
- **THEN** the descriptor's option names equal the frozen P4 parity set
  exactly — no extra parsed-but-unused options, no implemented options
  missing from metadata

### Requirement: Docker integration tier activation

The Docker-backed integration tier SHALL share one fixture that
runs `rabbitmq` under docker with a mapped AMQP port, probes readiness
with a real AMQP handshake, and tears the container down. Two binary
activation rules: with `RABBITMQ_ITEST` unset, broker-dependent tests
SHALL NOT run and SHALL print an explicit notice naming
`RABBITMQ_ITEST=1`; with `RABBITMQ_ITEST=1` and docker unavailable, the
tests SHALL panic with an `infra-unavailable` message naming the
requirement (no silent skip). The external TLS end-to-end tier is
separate from this fixture and activates only with `RABBITMQ_TLS_ITEST`.

#### Scenario: fixture round trip

- **GIVEN** `RABBITMQ_ITEST=1` and docker available
- **WHEN** the integration suite runs
- **THEN** the fixture broker is reachable, tests run against it, and
  the container is removed afterwards

#### Scenario: unset gate prints notice and does not run

- **GIVEN** `RABBITMQ_ITEST` unset
- **WHEN** the integration suite runs
- **THEN** broker-dependent tests do not execute and the output carries
  a notice naming `RABBITMQ_ITEST=1`

#### Scenario: gated tier without docker panics

- **GIVEN** `RABBITMQ_ITEST=1` and docker unavailable
- **WHEN** the integration suite runs
- **THEN** the broker-dependent tests panic with an infra-unavailable
  message naming docker

### Requirement: Stream queue consumption is not supported

The component SHALL NOT offer AMQP 0-9-1 stream-queue consumption as a
supported contract. Every route subscription — the initial start AND every
reopen (post-reconnect restart and channel-local reopen on a healthy
connection) — SHALL pass an empty consume-arguments table to
`basic_consume`, so no stream offset or group argument is ever carried; the
URI option set SHALL NOT contain a stream-offset option, and unknown stream
options SHALL fail closed. `queueArguments` SHALL feed `queue_declare` only,
so passing `x-queue-type: stream` through to a declaration whose durability
follows `durableQueue` (default `true`, `false` accepted by the parser) is
possible with `autoDeclare=true`; the declare RPC awaits the broker's
response and propagates rejection, but broker acceptance is not tested by
this component's local suite, and RabbitMQ stream queues must be durable.
The non-global prefetch (`basic_qos`) the
component already sets is unchanged. The direct reply-to consumer is not a
route subscription and is out of scope for this requirement.

#### Scenario: unknown stream offset URI option fails closed

- **GIVEN** the frozen rabbitmq URI option set
- **WHEN** an endpoint URI carries `x-stream-offset` (or any other unknown
  stream option)
- **THEN** parsing fails closed with `CamelError::InvalidUri` naming the
  offending parameter

#### Scenario: route subscription passes no consume arguments

- **GIVEN** the consume-arguments builder every route subscription call site
  uses (initial start and every reopen)
- **WHEN** the builder prepares the table passed to `basic_consume`
- **THEN** the prepared table is empty

#### Scenario: queue arguments map for declaration only

- **GIVEN** `queueArguments` containing `{"x-queue-type":"stream"}`
- **WHEN** the declare mapping builds the `FieldTable` for `queue_declare`
- **THEN** the table carries `x-queue-type` as a long-string `"stream"` entry

