# integration-tier Specification

## Purpose
The integration and unit test tier. A pure content-derived tier function
splits unit and integration documents over one `.test.yaml` format, with
symmetric filters, layered hermetic environment resolution, ordered scenario
actions, partner-side proof, and a scripted partner and state assertion
vocabulary.
## Requirements
### Requirement: Pure tier derivation

The system SHALL derive each test document's tier by a pure total function of
its content, with no declaration field, and SHALL never grow the lean
component set {direct, log, mock, seda, timer}. The closure SHALL traverse
every parsed route source (`routeFiles`, `routeFilesFromRoot`, inline
`routes`) recursively through nested steps. Any non-lean literal scheme, any
placeholder in scheme position, or any dynamic-dispatch step SHALL derive
FULL. Only an exact `skipTo` replacement subtracts an intercepted endpoint
from the closure; `divertCopyTo` delivers a copy while the real send
continues, so it subtracts nothing.

#### Scenario: lean document stays lean

- **GIVEN** a document with `inputs` to `direct:` and `expects` on `mock:`
- **WHEN** the tier function runs
- **THEN** the document derives LEAN and boots the lean boot, byte-identical
  registry

#### Scenario: skipTo subtracts from the closure

- **GIVEN** a route referencing `kafka:orders` and an intercept action
  `skipTo: mock:orders`
- **WHEN** the tier function runs
- **THEN** the document derives LEAN because the replaced endpoint is
  removed from the closure

#### Scenario: divertCopyTo does not subtract

- **GIVEN** a route referencing `kafka:orders` with an intercept action
  `divertCopyTo: mock:mirror`
- **WHEN** the tier function runs
- **THEN** the document derives FULL because the real send continues and
  `kafka` stays in the closure

#### Scenario: placeholder in scheme forces full

- **GIVEN** a route with `to: "${env:TARGET_SCHEME}:host"` where the
  placeholder sits before the first colon
- **WHEN** the tier function runs
- **THEN** the document derives FULL

#### Scenario: dynamic dispatch forces full

- **GIVEN** a route containing `recipient_list`, `routingSlip`,
  `dynamic_router`, or a `toD`-style step
- **WHEN** the tier function runs
- **THEN** the document derives FULL regardless of the rest of the closure

#### Scenario: scenario section forces full

- **GIVEN** a document with a `scenario:` section targeting only `direct:` and
  `mock:`
- **WHEN** the tier function runs
- **THEN** the document derives FULL

#### Scenario: inline and root-anchored routes count as sources

- **GIVEN** a lean-closure document whose routes come from inline `routes`
  or `routeFilesFromRoot`
- **WHEN** the tier function runs
- **THEN** those sources participate in the closure identically to
  `routeFiles`

### Requirement: Unified document with vocabulary ban

The system SHALL keep the reserved test-document suffix (`.test.yaml`, with
`.test.yml` as an alias of the same format) as the only test document
format — no integration-specific suffix — and
SHALL reject at load any document mixing `scenario:` with `inputs`,
`expects`, or `intercepts`, reporting `doc-validation` and exit 2.

#### Scenario: mixed vocabulary rejected

- **GIVEN** a document declaring both `scenario:` and `inputs:`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` and exits 2 before any boot

### Requirement: Symmetric tier filters

The system SHALL provide `--unit` and `--integration` as symmetric filters
over the derived tier, SHALL exclude nonmatching documents found through
directory expansion, SHALL fail with `tier-filter-collision` and exit 2 for a
nonmatching document named explicitly, and SHALL treat both flags together as
misuse with exit 2.

#### Scenario: expanded nonmatching document is excluded

- **GIVEN** a directory holding lean and full documents
- **WHEN** `camel test --unit` runs over the directory
- **THEN** only lean documents run and no failure is reported for the excluded
  full documents

#### Scenario: explicit nonmatching document collides

- **GIVEN** a document that derives FULL
- **WHEN** it is named explicitly under `camel test --unit`
- **THEN** the run reports `tier-filter-collision` and exits 2

#### Scenario: both flags are misuse

- **GIVEN** any document set
- **WHEN** `camel test --unit --integration` runs
- **THEN** the run exits 2 without booting anything

### Requirement: Ordered scenario actions

Scenario actions SHALL execute in document order. A receive SHALL carry a mandatory deadline. A document MAY declare a top-level `sendDeadline` bounding every send action; when absent, the thirty-second default applies. An unparseable `sendDeadline` SHALL fail at load time with exit 2.

#### Scenario: document send deadline bounds every send

- **GIVEN** a document declaring `sendDeadline: 500ms` and a send action whose connection hangs
- **WHEN** the action runs
- **THEN** the send fails apparatus-class at the document deadline, naming the bound

#### Scenario: absent send deadline keeps the thirty-second default

- **GIVEN** a document without `sendDeadline` and a send that completes
- **WHEN** the actions run
- **THEN** send behavior is unchanged from the fixed default

#### Scenario: invalid send deadline is a load error

- **GIVEN** a document declaring `sendDeadline: soon`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming `sendDeadline`
#### Scenario: send then receive within deadline

- **GIVEN** a full-tier scenario that sends a body and receives on a partner
  endpoint with a deadline
- **WHEN** the partner returns the body inside the deadline
- **THEN** the scenario validates the body and passes

#### Scenario: missing deadline is a load error

- **GIVEN** a `receive` action without a deadline
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` and exits 2

#### Scenario: variable extraction flows forward

- **GIVEN** a `receive` action that extracts a header into a scenario variable
- **WHEN** a later `validate` references that variable
- **THEN** validation sees the extracted value

#### Scenario: explicit method overrides body inference

- **GIVEN** a `send` action with `method: PUT` and no body, targeting a
  harness partner endpoint whose scripted response matches only
  method `PUT` and serves a known body
- **WHEN** the scenario runs
- **THEN** the request carries method `PUT`, the scripted response matches,
  and the received body validates. Under the legacy inference the
  request would be `GET`, the scripted response would not match, and
  the unmatched status with an empty body would fail validation

#### Scenario: absent method keeps legacy inference

- **GIVEN** a `send` action without a `method` field
- **WHEN** the action carries a body, and again without a body
- **THEN** the requests carry `POST` and `GET` respectively, exactly as
  before the field existed

#### Scenario: invalid method token is a load error

- **GIVEN** a `send` action with `method: "P UT"` (a space is not a
  token character)
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the action index and
  exits 2, with the same behavior whether or not the `http` feature is
  compiled

#### Scenario: lowercase method normalizes to uppercase

- **GIVEN** a `send` action with `method: delete`
- **WHEN** the document loads
- **THEN** the resolved method on the typed action is `DELETE`

#### Scenario: partner-direct send reaches the bound address

- **GIVEN** a `send` whose endpoint reference declares `provisioning:
  harness` on a `:0` URI with `bindVar: PARTNER`, and a `partners:`
  entry keyed by that declared URI that scripts method `PUT` on path
  `/orders` with status 200 and a known body
- **WHEN** the scenario sends `method: PUT` and receives from the same
  reference
- **THEN** the request reaches the partner at its bound address, the
  scripted response validates, and no dial ever targets the declared
  `:0` URI

#### Scenario: extracted variable interpolates into a later send

- **GIVEN** a receive that extracts a response field into `orderId` and a
  later `send` with endpoint
  `http://${PARTNER}/orders/${orderId}` and `method: GET`
- **WHEN** the scenario runs
- **THEN** the second request path carries the extracted value and the
  partner matchers see it

#### Scenario: unset variable at send time fails naming the variable

- **GIVEN** a `send` whose endpoint string contains `${missing}`, and no
  boot-time `bindVar` or earlier extraction sets `missing`
- **WHEN** the send resolves
- **THEN** the run reports `scenario-var-unresolved` naming `missing` and
  exits 2: an unset variable is an authoring bug (apparatus class),
  not a product failure

#### Scenario: bindVar address is interpolable as a string

- **GIVEN** a harness endpoint reference with `bindVar: PARTNER` and a
  later `send` with endpoint `http://${PARTNER}/orders`
- **WHEN** the later send resolves
- **THEN** the endpoint carries the partner bound authority

#### Scenario: dollar dollar escapes a literal

- **GIVEN** a `send` with a body string leaf `$${not_a_var}`
- **WHEN** the send resolves
- **THEN** the wire body carries the literal `${not_a_var}` and no
  variable lookup happens

#### Scenario: a failed send does not remove a later send's lane entry

- **GIVEN** two sends on the same endpoint, the first parking its
  roundtrip receiver, the second replacing the lane entry
- **WHEN** the first send fails before receiving an HTTP response
- **THEN** its cleanup leaves the second entry intact and a following
  receive consumes the second send's roundtrip

### Requirement: Partner-side normative proof

The system SHALL place normative integration assertions at the partner side
of the transport: a harness-owned listener for outbound routes and a harness
client against a real consumer for inbound routes. Mock expectations and
route-internal interception SHALL NOT produce a green integration result.

#### Scenario: outbound wire validation

- **GIVEN** a route whose HTTP producer targets a harness listener bound on
  `127.0.0.1:0`
- **WHEN** the route sends a request with corrupted headers
- **THEN** the scenario fails on the wire validation at the partner, not on
  any in-route assertion

#### Scenario: inbound readiness is honest

- **GIVEN** a full boot with an HTTP consumer on an explicit loopback port
- **WHEN** the harness client connects after boot completes
- **THEN** the connection succeeds without fixed sleeps, because boot waits
  for the bind through the operator readiness signal

#### Scenario: inbound response validated on the wire

- **GIVEN** a full boot whose consumer route answers with a status, headers,
  and body
- **WHEN** the harness client receives the response within the receive
  deadline
- **THEN** the scenario validates status, headers, and body at the wire and
  reports a verdict failure for any mismatch

### Requirement: Layered hermetic environment

The system SHALL resolve placeholders in scenario documents through a layered
environment source passed explicitly to the loaders: document `env` first,
allowlisted ambient variables second, defaults third, otherwise unresolved.
Ambient inheritance SHALL be off by default, `CAMEL_PROFILE` SHALL be pinned
per document, and the harness SHALL NOT mutate the process environment.

#### Scenario: document value wins

- **GIVEN** a document `env` fixing `HTTP_PORT=18080` and an ambient
  `HTTP_PORT=8080` not in the allowlist
- **WHEN** a route URI references `${env:HTTP_PORT}`
- **THEN** resolution yields 18080

#### Scenario: unset and unallowlisted variable fails named

- **GIVEN** a route referencing `${env:NOPE}` with no document value and no
  allowlist entry
- **WHEN** the document loads
- **THEN** the failure names the variable and the document exits before boot

### Requirement: Failure taxonomy

Scenario runs SHALL keep the epistemic exit split: 0 = pass, 1 = verdict-class (system under test failed), 2 = apparatus-class (harness failure) and load/misuse errors. Harness-side queue overflow conditions SHALL surface as apparatus-class failures carrying their own name, never as verdict-class receive timeouts. A document-declared teardown failure SHALL surface as its own apparatus class `teardown-failure` after the recorded verdict, never masking it.

#### Scenario: arrival lane overflow is an apparatus failure

- **GIVEN** a partner path whose arrival lane dropped arrivals after filling
- **WHEN** a subsequent receive on that path times out
- **THEN** the run fails with exit 2 as an apparatus arrival-lane-overflow naming the dropped count, not as a verdict receive-timeout

#### Scenario: client lane FIFO overflow is an apparatus failure

- **GIVEN** more same-key in-flight sends than the client lane FIFO bound
- **WHEN** the overflowing send launches
- **THEN** the send fails apparatus-class naming the lane key and the bound
#### Scenario: receive timeout is a verdict failure

- **GIVEN** a `receive` with a deadline whose partner never sends
- **WHEN** the deadline elapses
- **THEN** the run reports `receive-timeout` and exits 1

#### Scenario: infra absence fails named, never hangs

- **GIVEN** a scenario requiring a broker that is absent
- **WHEN** the runner starts
- **THEN** the run reports `infra-unavailable` naming the requirement and
  exits 2 within its startup deadline

#### Scenario: shutdown failure does not mask the verdict

- **GIVEN** a scenario that passed its assertions
- **WHEN** teardown times out during shutdown
- **THEN** the verdict stays recorded and the run reports `shutdown-failure`
  with exit 2

#### Scenario: teardown failure does not mask the verdict

- **GIVEN** a scenario that passed its assertions and whose declared `finally:` item fails
- **WHEN** the teardown runs after the verdict is fixed
- **THEN** the verdict stays recorded, the run reports `teardown-failure` after it with
  exit 2, and a failed scenario's verdict-class failure is likewise never rewritten

### Requirement: Demand-gated activation and CI isolation

The system SHALL gate adapter activation behind Cargo features — `http`
for v1, `sql` for the sql state family, `surreal` for the surreal state
family, `redis` for the redis state family — SHALL reserve
`testcontainer` and `user-provided` partner provisioning values as
grammar that the v1 runner rejects as unsupported, and SHALL keep the
default test suite unchanged in runtime and composition. The
`integration-http` and `integration-sql` CI jobs SHALL run their
loopback scenarios on relevant pull request paths, an
`integration-surreal` CI job SHALL prove the surreal feature stands
alone (building `camel-cli` without `integration-http` and
`integration-sql`), and an `integration-redis` CI job SHALL run the
redis state battery against a provisioned Redis container; loopback
scenarios SHALL carry no `#[ignore]` marker.

#### Scenario: http scenarios isolated behind their feature

- **GIVEN** a workspace built without the `http` adapter feature
- **WHEN** the integration-tier tests compile
- **THEN** no HTTP partner code is compiled in and no http scenario
  runs

#### Scenario: surreal state isolated behind its feature

- **GIVEN** a workspace built without the `surreal` state feature
- **WHEN** the integration-tier tests compile
- **THEN** no surreal executor code is compiled in and no surreal
  scenario runs; a document declaring `surreal:` fails at load
  naming the `surreal` feature, and a surreal validate target that
  passes load fails at action time naming the `surreal` feature

#### Scenario: redis state isolated behind its feature

- **GIVEN** a workspace built without the `redis` state feature
- **WHEN** the integration-tier tests compile
- **THEN** no redis executor code is compiled in and no redis
  scenario runs; a redis validate target that passes load fails at
  action time naming the `redis` feature

#### Scenario: reserved provisioning value rejected

- **GIVEN** a scenario endpoint declaring the `testcontainer` or
  `user-provided` provisioning source
- **WHEN** the document loads in v1
- **THEN** the run reports the source as unsupported and exits 2

#### Scenario: default suite untouched

- **GIVEN** the default test suite before and after this change
- **WHEN** both run in CI
- **THEN** their runtime and executed set are identical, and only the
  opt-in `integration-http`, `integration-sql`, `integration-surreal`,
  and `integration-redis` jobs exercise scenario documents

### Requirement: Scripted partner declarations

A document MAY declare a top-level `partners:` section. It SHALL be a
map from the exact declared endpoint string, the `:0` URI as written in
the endpoint reference, to a sequence of script entries. Each entry
SHALL be a map with optional matchers `method` (case-insensitive) and
`path` (exact, query included), and SHALL carry exactly one of:

- `response`: a map with optional `status` (100-599, default 200),
  `headers`, and `body`.
- `fault: close`: drop the connection without an HTTP response.

An entry MAY also declare:

- `times: N` (integer >= 1, default 1): the entry serves its first N
  matching requests, then is spent.
- `times: unbounded`: the entry serves every matching request and is
  never spent; it stays in the script for the partner's whole lifetime.
  The rule applies to `fault: close` entries too: every matching
  request has its connection dropped, however many arrive.
- `delay: <humantime>` (default none): hold before serving the response
  or committing the fault.

Any other `times` value (a string other than `unbounded`, a float,
zero, or an out-of-range integer) is a load error naming the partner
key and `times`. An entry whose matchers are covered by an earlier
`unbounded` entry for the same requests is never served.

The `response.body` encoding SHALL mirror the client send path
(`value_to_wire` semantics): a JSON string serves its exact bytes
verbatim — no quoting, no escaping; `null` serves an empty body; any
other JSON value serves as compact JSON. An absent `body` serves an
empty body.

The listener SHALL serve the first unspent entry whose matchers match, in
declaration order; when no entry matches it SHALL serve the unmatched
status (500 with an empty body, or the permissive default). An
`unbounded` entry is never spent. Every request that reaches the wire
SHALL be recorded before any scripting decision.

#### Scenario: scripted response serves the matching request

- **GIVEN** a `partners:` entry scripting method `POST` on `/orders`
  with status 201 and a body
- **WHEN** the scenario sends `method: POST` to that path
- **THEN** the response carries status 201 and the scripted body, and
  the scenario validates both

#### Scenario: unmatched request serves the unmatched status

- **GIVEN** a `partners:` entry scripting only method `POST` on
  `/orders`
- **WHEN** the scenario sends `method: DELETE` to the same path
- **THEN** the response carries status 500 with an empty body, and
  validation of any scripted body fails

#### Scenario: absent partners section keeps permissive behavior

- **GIVEN** a scenario with a harness endpoint reference and no
  `partners:` section
- **WHEN** any request reaches the partner
- **THEN** the response is status 200 with an empty body, exactly as
  before this section existed

#### Scenario: unknown partner entry field is a load error

- **GIVEN** a `partners:` entry with a field `responsez`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the field and exits 2

#### Scenario: partners key with no matching declared ref is a load error

- **GIVEN** a declared harness reference `http://127.0.0.1:0/orders`
  and a `partners:` key `http://127.0.0.1:0/order` (a typo of the
  declared URI)
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the unmatched key
  and exits 2

#### Scenario: delay holds the response before serving

- **GIVEN** a partner entry with `delay: 500ms` and a 200 response
- **WHEN** the scenario sends to the partner
- **THEN** the send completes no sooner than the delay and observes 200

#### Scenario: fault close breaks the connection without a response

- **GIVEN** a partner entry with `fault: close`
- **WHEN** the scenario sends to the partner
- **THEN** the fault surfaces at the paired client-role receive: the send
  returns `Ok` at connect and parks the roundtrip, the receive fails with
  a transport-class error rather than an HTTP status, and the recorder
  still holds the request

#### Scenario: times serves N matching requests then spends the entry

- **GIVEN** a partner entry with `times: 2` and a fallback entry matching
  the same request
- **WHEN** the scenario sends the matching request three times
- **THEN** the first two sends observe the timed entry's response and the
  third observes the fallback's

#### Scenario: times below one is a load error

- **GIVEN** a partner entry with `times: 0`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the partner key and
  `times`, and exits 2

#### Scenario: times unbounded serves every matching request

- **GIVEN** a partner entry with `times: unbounded` scripting a 204
  response
- **WHEN** the scenario sends the matching request five times
- **THEN** all five sends observe 204, and none of them observes the
  unmatched status

#### Scenario: unbounded entry after a spent finite entry keeps serving

- **GIVEN** a partner entry with `times: 1` scripting a 201 response,
  followed by a `times: unbounded` entry matching the same request
- **WHEN** the scenario sends the matching request three times
- **THEN** the first send observes 201 and the second and third sends
  observe the unbounded entry's response

#### Scenario: times scalar that is neither integer nor unbounded is a load error

- **GIVEN** a partner entry with `times: unboundedx`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the partner key and
  `times`, and exits 2

#### Scenario: response and fault together is a load error

- **GIVEN** a partner entry declaring both `response` and `fault`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the partner key and
  both fields, and exits 2

#### Scenario: neither response nor fault is a load error

- **GIVEN** a partner entry declaring matchers but neither `response`
  nor `fault`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the partner key and
  the missing fields, and exits 2

#### Scenario: unknown fault name is a load error

- **GIVEN** a partner entry with `fault: reset`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the partner key and
  `fault`, and exits 2

#### Scenario: delay applies before a fault

- **GIVEN** a partner entry with `delay: 300ms` and `fault: close`
- **WHEN** the scenario sends to the partner
- **THEN** the fault surfaces at the paired client-role receive: the send
  returns `Ok` at connect and parks the roundtrip, and the receive fails
  with a transport-class error no sooner than the delay

#### Scenario: plain-string body is served verbatim

- **GIVEN** a partner script whose `response.body` is the JSON string
  `exact text` (not a JSON document)
- **WHEN** a client-role send hits the scripted entry and the response
  body is validated on the wire
- **THEN** the served bytes equal `exact text` exactly — no quotes, no
  escapes

#### Scenario: null body serves an empty body

- **GIVEN** a partner script whose `response.body` is `null`
- **WHEN** a client-role send hits the scripted entry
- **THEN** the served body is empty (zero bytes), not the literal `null`

#### Scenario: partner and client body encodings agree

- **GIVEN** the same JSON `Value` used as a partner script `body` and as
  a client send `body`
- **WHEN** both cross the wire
- **THEN** the wire bytes are identical for strings, `null`, and
  structured values alike

### Requirement: Partner request verification

A `validate` action MAY target a partner with
`target: {partner: <declared endpoint URI>}`. The URI MUST equal a
harness `http` endpoint ref declared by the scenario's own
`send`/`receive` actions, OR the reference MUST use the object form
with `provisioning: harness` on an `http` endpoint while a `partners:`
entry names the URI — in which case the validate action's own
reference declares the harness partner and SHALL wire it exactly as a
`send`/`receive` reference does: the driver binds the partner, fills
the reference's `bindVar` with the bound authority, and exposes it
through the harness-provisioned env fold. Any other partner URI is a
load error: the run SHALL report `doc-validation` naming the URI and
exit 2. The action SHALL assert on
the partner's recorded requests through an `expectation` map carrying
exactly one bound form — `count: n` (exact), `atLeast: n`, `atMost: n`,
or `atLeast` combined with `atMost` (a range, requiring
`atLeast <= atMost`) — plus optional filters:

- `method` (case-insensitive),
- one path filter at most: `path` (exact wire bytes, query included),
  `pathContains` (substring of the recorded path-and-query), or
  `pathMatches` (regular expression, compile-verified at load),
- `query`: a map of string keys to string values matched as a subset —
  every declared pair SHALL be present among the recorded query's
  percent-decoded pairs, order-independent and encoding-independent.

All filters compose by logical AND. Absence SHALL be expressed as
`atMost: 0`.

Alternatively the expectation map SHALL accept a `requests` list in
place of every bound form: per-request shape asserts, positional over
the FILTERED recorded sequence (the outer filters select the subject
sequence; the recorder's arrival order — body-completion order — is the
index order). `requests` SHALL be exclusive with `count`, `atLeast`,
and `atMost`; declaring it synthesizes the exact bound
`requests.len()`, and the existing exact-count poll machinery decides
the window. An empty `requests` list is a load error (`atMost: 0`
expresses absence). Each entry SHALL be a map restricted to:

- `method` (case-insensitive),
- one path filter at most: `path`, `pathContains`, or `pathMatches`
  (compile-verified at load),
- `query`: a string-to-string subset map,
- `body`: an expectation under the shared dual grammar (a bare value is
  a literal `equals`; an object with exactly one recognized matcher key
  is that matcher), evaluated over the recorded body read as a JSON
  value when the bytes parse as JSON, else as a lossy UTF-8 string.

An entry asserting nothing beyond position is a valid shape: the empty
map asserts only that an Nth filtered request exists.

A `validate` action MAY carry a `deadline` (humantime) when its target
is a partner or a sql target. Without a deadline the assertion SHALL
read one immediate snapshot of the recorder and decide on it, for every
bound. With a deadline, because arrivals only add (the filtered count
is monotone non-decreasing), the bounds decide as follows:

- `count` — poll until a snapshot's filtered count equals it or the
  deadline expires; a count above it never passes. On first-observed
  expiry, one final snapshot decides; the reported actual is that
  snapshot's filtered count.
- `atLeast(n)` — poll until the filtered count reaches `n` (early
  success: once reached, always reached); at expiry the final snapshot
  decides and fails below `n`.
- `atMost(n)` — an upper bound is an absence claim over the window:
  the action SHALL wait the full deadline (failing immediately on any
  snapshot above `n`) and decide on the final snapshot — `n` or below
  passes. Early success is invalid: a passing early snapshot cannot
  prove the count stays within bounds.
- range (`atLeast` + `atMost`) — fail immediately on any snapshot above
  the maximum; otherwise wait the full deadline and decide on the final
  snapshot — within `[minimum, maximum]` passes.

When `requests` is declared, the shapes SHALL be judged on the same
snapshots the count logic reads, against the filtered sequence of that
snapshot. The recorder is append-only, so a present filtered element
that mismatches its shape can never heal: any snapshot whose filtered
count is above `requests.len()`, or whose filtered sequence holds a
shape mismatch at a present index, fails immediately. Success settles
at equality with every present shape matching; deadline expiry decides
on the final snapshot.

A bound or filter mismatch, immediate or at deadline, SHALL be a verdict
failure of the existing `validation-mismatch` class naming the partner,
the bound (in its own grammar, e.g. `at least 3`), the filters (by kind),
and the expected and actual counts. A shape mismatch SHALL fail the same
class naming the partner, the 1-based index within the filtered
sequence, the failed aspect (`method`, `path`, `query`, or `body`), and
the expected versus observed values, each side rendered under the
redaction law (ADR-0051): for aspect `method`, both sides render the
method text (no secret surface); for aspect `path`, the expected side
renders exactly as the outer path-filter rule renders it (`Exact`
through the wire-path redactor, `Contains`/`Matches` by kind with the
payload elided) and the observed side renders the recorded wire path
through the redactor; for aspect `query`, the expected side renders
`key=value` pairs with secret-set keys redacted and the observed side
renders the redacted wire path; for aspect `body`, both sides render as
the message-validate path renders pattern and observed value today.
Request headers SHALL NOT render in diagnostics, on either side, for
any aspect. Recorded-path diagnostics SHALL
route through the redaction law (ADR-0051). Filter payloads SHALL NOT
render raw in diagnostics: declared `query` pairs render `key=value`
except keys in the harness secret set, which render redacted;
`pathContains` and `pathMatches` payloads render by kind only. A
`deadline` on a target that is neither partner nor sql, a missing
bound, `count` mixed with `atLeast` or `atMost`, `requests` mixed with
any bound form, an empty `requests` list, an unknown expectation field,
an unknown `requests` entry field, an entry payload of the wrong shape,
an inverted range
(`atLeast > atMost`), more than one path filter (outer or within one
entry), a negative or
non-integer bound, an invalid `pathMatches` pattern, or an unparseable
`deadline` SHALL report
`doc-validation` at load, naming the offending field, and exit 2.

#### Scenario: immediate count assert passes

- **GIVEN** a partner whose recorder holds three `POST` requests after
  earlier actions
- **WHEN** the scenario validates `target: {partner: ...}` with
  `expectation: {count: 3, method: POST}`
- **THEN** the action passes without a deadline

#### Scenario: count mismatch fails naming partner and counts

- **GIVEN** a partner whose recorder holds one request
- **WHEN** the scenario validates the partner with `count: 3`
- **THEN** the scenario fails with `validation-mismatch` naming the
  partner, the expected count 3, and the actual count 1

#### Scenario: filters narrow the counted requests

- **GIVEN** a partner holding two `GET` and two `POST` requests
- **WHEN** the scenario validates with `expectation: {count: 2, method: GET}`
- **THEN** the action passes

#### Scenario: deadline polls until the count settles

- **GIVEN** a route that retries a faulted partner asynchronously
- **WHEN** the scenario validates the partner with `count: 3` and
  `deadline: 5s` while the retries are still in flight
- **THEN** the action polls and passes once the third request lands,
  without waiting the full deadline

#### Scenario: count that never settles fails at the deadline

- **GIVEN** a partner whose filtered count reaches 4 without any poll
  observing 3
- **WHEN** the scenario validates the partner with `count: 3` and
  `deadline: 1s`
- **THEN** the scenario fails with `validation-mismatch` naming the
  partner, the expected count 3, and the actual count from the final
  snapshot

#### Scenario: atLeast settles early and passes

- **GIVEN** a partner holding two requests with a third in flight
- **WHEN** the scenario validates with `expectation: {atLeast: 3}` and
  `deadline: 5s`
- **THEN** the action polls and passes once the third lands, without
  waiting the full deadline

#### Scenario: atLeast fails at the deadline naming the actual

- **GIVEN** a partner whose recorder holds one request
- **WHEN** the scenario validates with `expectation: {atLeast: 3}` and
  `deadline: 1s`
- **THEN** the scenario fails with `validation-mismatch` naming the
  partner, `at least 3`, and the actual count 1

#### Scenario: atMost without a deadline decides on the snapshot

- **GIVEN** a partner whose recorder holds two requests
- **WHEN** the scenario validates with `expectation: {atMost: 2}`
- **THEN** the action passes on the immediate snapshot

#### Scenario: atMost with a deadline waits the full window

- **GIVEN** a partner holding one matching `POST` and a route that sends
  no further matching request (a nonmatching `GET` may still land)
- **WHEN** the scenario validates with
  `expectation: {atMost: 1, method: POST}` and `deadline: 2s`
- **THEN** the action waits the full deadline (no early pass) and
  decides on the final snapshot

#### Scenario: atMost fails fast when exceeded mid-window

- **GIVEN** a partner whose count rises above the bound while the
  validate window is open
- **WHEN** a poll observes the filtered count above `atMost: 2`
- **THEN** the scenario fails immediately with `validation-mismatch`
  naming the partner, `at most 2`, and the observed count

#### Scenario: atMost zero asserts absence over the window

- **GIVEN** a partner bound and dialed elsewhere, holding zero recorded
  requests
- **WHEN** the scenario validates with
  `expectation: {atMost: 0}` and `deadline: 1s`
- **THEN** the action waits the window and passes on the final snapshot

#### Scenario: range fails fast above the maximum

- **GIVEN** a partner whose filtered count reaches 5 with a range bound
  of `atLeast: 2, atMost: 4` and an open deadline
- **WHEN** a poll observes the count 5
- **THEN** the scenario fails immediately, before the deadline expires

#### Scenario: range passes on the final snapshot

- **GIVEN** a partner whose filtered count settles at 3 with a range
  bound of `atLeast: 2, atMost: 4` and `deadline: 1s`
- **WHEN** the deadline expires
- **THEN** the action passes on the final snapshot

#### Scenario: inverted range is a load error

- **GIVEN** a partner-target expectation carrying `atLeast: 4` and
  `atMost: 3`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  exits 2

#### Scenario: pathContains tolerates encoding drift

- **GIVEN** a partner whose recorder holds `/q?bbox=1.5%2C2.5` on the
  wire
- **WHEN** the scenario validates with
  `expectation: {atLeast: 1, pathContains: "bbox="}`
- **THEN** the action passes without pinning the encoded byte sequence

#### Scenario: pathMatches narrows by regular expression

- **GIVEN** a partner holding `/orders/42` and `/health`
- **WHEN** the scenario validates with
  `expectation: {count: 1, pathMatches: "^/orders/\\d+$"}`
- **THEN** the action passes

#### Scenario: query subset matches order- and encoding-independent

- **GIVEN** a partner whose recorder holds `/q?b=2&a=1%2B1` on the wire
- **WHEN** the scenario validates with
  `expectation: {atLeast: 1, query: {a: "1+1", b: "2"}}`
- **THEN** the action passes

#### Scenario: query subset fails when a declared pair is absent

- **GIVEN** a partner whose recorder holds `/q?a=1`
- **WHEN** the scenario validates with
  `expectation: {atLeast: 1, query: {a: "1", c: "3"}}`
- **THEN** the scenario fails with `validation-mismatch`

#### Scenario: count mixed with atLeast is a load error

- **GIVEN** a partner-target expectation carrying both `count` and
  `atLeast`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  exits 2

#### Scenario: two path filters are a load error

- **GIVEN** a partner-target expectation carrying both `path` and
  `pathContains`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  exits 2

#### Scenario: invalid pathMatches pattern is a load error

- **GIVEN** a partner-target expectation whose `pathMatches` does not
  compile
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the pattern and
  exits 2

#### Scenario: partner target with undeclared URI is a load error

- **GIVEN** a validate action whose `partner` URI is a plain string,
  or an object form no `partners:` entry names, and it equals no
  harness `http` endpoint ref declared by the scenario's
  `send`/`receive` actions
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the URI and exits 2

#### Scenario: object-form validate partner self-declares

- **GIVEN** a scenario whose only reference to an `http` partner is a
  validate action using the object form with `provisioning: harness`
  and a `bindVar`, and a `partners:` entry naming the URI, with no
  `send`/`receive` action referencing it
- **WHEN** the scenario runs
- **THEN** the driver binds the partner, fills the `bindVar` with the
  bound authority, exposes it through the harness-provisioned env
  fold, and the validate asserts on the partner's recorded requests —
  with no sacrificial `receive` and no timeout verdict

#### Scenario: deadline on a non-partner target is a load error

- **GIVEN** a validate action targeting `lastReceived` with a `deadline`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the action and
  `deadline`, and exits 2

#### Scenario: deadline on a sql target is accepted

- **GIVEN** a `validate` action whose target is `sql` and whose node
  carries `deadline: 2s`
- **WHEN** the document loads
- **THEN** the load succeeds

#### Scenario: missing count is a load error

- **GIVEN** a partner-target validate whose expectation lacks `count`
  and carries no `atLeast`, `atMost`, or `requests` either
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  exits 2

#### Scenario: missing bound is a load error

- **GIVEN** a partner-target validate whose expectation carries no
  `count`, `atLeast`, `atMost`, or `requests`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  exits 2

#### Scenario: shape asserts prove retry-identical bodies

- **GIVEN** a partner scripted to answer `500` then `200`, and a route
  with a retry policy that resends the same payload
- **WHEN** the scenario validates with
  `expectation: {method: POST, requests: [{body: {idempotencyKey: "idem-42", orderId: "ord-7"}}, {body: {idempotencyKey: "idem-42", orderId: "ord-7"}}]}`
  and a deadline — each bare body map is a literal `equals`
- **THEN** the action passes once both retries land, proving both
  recorded requests carry the same projected body value

#### Scenario: shape mismatch fails naming index and aspect

- **GIVEN** a partner whose filtered recording holds two requests, the
  second with a different body than its entry declares
- **WHEN** the scenario validates with a two-entry `requests` list
- **THEN** the scenario fails with `validation-mismatch` naming the
  partner, request 2 of the filtered sequence, the aspect `body`, and
  the expected versus observed values under the per-aspect redaction
  rules

#### Scenario: requests index the filtered sequence

- **GIVEN** a partner holding `GET /health` (twice) and `POST /order`
  (twice), recorder order interleaved
- **WHEN** the scenario validates with
  `expectation: {method: POST, requests: [{path: /order}, {}]}`
- **THEN** the entries assert the first and second POST — the health
  requests never occupy an index

#### Scenario: shape mismatch fails fast inside the window

- **GIVEN** a validate with a two-entry `requests` list and an open
  deadline, whose first filtered arrival already mismatches its entry
- **WHEN** a poll reads the snapshot
- **THEN** the scenario fails immediately, before the deadline expires

#### Scenario: requests mixed with a bound form is a load error

- **GIVEN** a partner-target expectation carrying both `requests` and
  `count`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  exits 2

#### Scenario: empty requests list is a load error

- **GIVEN** a partner-target expectation whose `requests` is an empty
  list
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the expectation and
  directing to `atMost: 0`, and exits 2

#### Scenario: unknown requests entry field is a load error

- **GIVEN** a partner-target `requests` entry carrying `bodySubset`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the field and the
  expected entry fields, and exits 2

### Requirement: Wire-fidelity lane key and mismatch diagnostics

The strict wire-bytes lane key SHALL keep its fidelity contract. The client-role lane key SHALL be the registered partner key joined with the wire `path_and_query` of the dialed target, so client-role roundtrip parking is path-aware: a standalone roundtrip receive (a parked response taken by a later `receive`, not `expectReply`) drains the parked responses of its own path, never another path's. Multiple in-flight sends under one lane key SHALL park their responses in a bounded FIFO ordered by wire arrival; receives under that key SHALL consume the oldest parked response first. The server-role receive SHALL derive its arrival lane from the INTERPOLATED reference's own path-and-query, while the registered key remains the adapter-lookup key: a dynamic-reference receive (`from: http://${MOCK}/billing`) drains the lane of its own path, not the registered key's path. A dynamic reference carrying no path (interpolated authority only) SHALL fail as an apparatus-class error naming the declaration. Apparatus-class errors that name an authored declaration or a lane key SHALL redact sensitive query values with the same masking the wire-path diagnostics use (ADR-0051), so naming a declaration or a lane never becomes credential disclosure.

#### Scenario: same-key sends park in arrival order

- **GIVEN** three sends to one lane key with no intervening receives
- **WHEN** three receives on that key follow
- **THEN** each receive resolves the oldest parked response first, in wire order

#### Scenario: Query-bearing receive matches after wire fidelity

- **Given** a scenario declaring an HTTP partner `from: http://0.0.0.0:PORT/api?flag=a&x=1` and a route sending to a matching target with the same authored query bytes
- **When** the partner `receive` action runs
- **Then** the request is recorded into the matching lane and the receive asserts against it (arrival key equals the declared endpoint's wire `path_and_query`)
- **And** the same fidelity holds for a dynamic reference: a receive `from: http://${MOCK}/api?x=1` matches the wire lane `/api?x=1` exactly — path AND query — and a divergent query (`?x=2`) times out listing the arrived wire paths

#### Scenario: Dynamic-reference receive drains its own path lane

- **Given** one declared harness endpoint with `bindVar: MOCK` whose listener serves two dial paths `/orders` and `/billing`, both lanes holding arrivals
- **When** a scenario receive uses the dynamic reference `from: http://${MOCK}/billing`
- **THEN** the receive drains the `/billing` lane and asserts the billing arrival — never the declared endpoint's `/orders` lane

#### Scenario: Declared-key receive lane selection unchanged

- **Given** a receive whose declared endpoint string names the registered key (placeholders resolving the same URI)
- **When** the receive runs
- **THEN** it drains the declared path's lane exactly as before — the interpolated-path derivation is a no-op for declared-key receives

#### Scenario: Receive-timeout lists arrived wire paths

- **Given** a partner `receive` that matches no arrival lane
- **When** the receive times out
- **Then** the error message lists every wire path (with query) that arrived in the lane group, so byte divergence is diagnosed without external packet capture

#### Scenario: Count mismatch lists recorded paths

- **Given** a partner `receive` whose count assertion fails (expected N, recorded M ≠ N)
- **When** the mismatch is reported
- **Then** the failure detail prints the recorded request paths, not only the counts

#### Scenario: Empty harness path is an apparatus error

- **Given** a harness HTTP target declaration whose path is empty or absent — including a dynamic reference interpolating to a bare authority (`from: http://${MOCK}` with no path)
- **When** the harness parses the target
- **Then** parsing fails with an apparatus-class error naming the declaration — no silent `/` fallback lane and no silent fallthrough to the registered key's lane

#### Scenario: Empty-path error redacts authored secret query values

- **Given** a harness HTTP target declaration `http://host?authPassword=x` (query present, path absent) where `authPassword` is a sensitive query key under the active secret-key set
- **When** the harness parses the target and the empty-path apparatus error names the declaration
- **THEN** the named declaration carries the sensitive value masked — the error preserves the query's diagnostic shape without echoing the secret

#### Scenario: Diagnostics redact sensitive query values

- **Given** a receive-timeout, count-mismatch, or client-lane FIFO-overflow diagnostic whose recorded wire path or lane-key path half contains a query value classified sensitive under ADR-0051
- **When** the harness renders the diagnostic message
- **Then** the sensitive value is redacted in the printed path — wire-path visibility never becomes credential disclosure

#### Scenario: Standalone roundtrip receives under dynamic references drain their own path

- **Given** two standalone sends (no `expectReply`) dialing `/a` and `/b` of one partner under dynamic references (`to: http://${MOCK}/a`, `to: http://${MOCK}/b`), each roundtrip parked under its own path's lane key
- **WHEN** two standalone roundtrip receives follow, crossed against the send order (the first names `/b`, the second names `/a`)
- **THEN** each receive drains the parked roundtrip of its own path — the `/b` receive gets the `/b` roundtrip and the `/a` receive gets the `/a` roundtrip, no cross-match
- **AND** sends to one path with no intervening receives still drain oldest-first by wire arrival within that path's lane

#### Scenario: Standalone roundtrip receives under dynamic references are path-blind

- **GIVEN** a standalone roundtrip receive naming a dynamic reference
- **WHEN** another path of the same partner is used by a different receive
- **THEN** lanes are keyed on path+key (this scenario is superseded by
  "drain their own path" above; name retained through archive for continuity)

### Requirement: Scenario boot shares the camel run composition root

The scenario tier SHALL boot through the same composition root as `camel run`: sealed config load and root-anchored route resolution follow the boot root, which is the nearest ancestor directory (including the document's own) containing a `Camel.toml`. Relative `routeFiles` entries SHALL resolve against the scenario document's own directory. A document with no `Camel.toml` ancestor SHALL fail named with exit 2 before boot. The resolved boot root SHALL be a usable, non-empty directory: an empty resolved root — a document named as a bare relative filename from its project directory — SHALL normalize to the working directory (`.`), the same empty-parent rule `camel run` applies to its project root, so every root-derived consumer (sealed config load, root-anchored route resolution, and the wasm bundle base dir) receives semantics identical to `camel run` booting the same project.

#### Scenario: boot root is the nearest Camel.toml ancestor

- **GIVEN** a scenario document at `tests/integration/layers/map/static.test.yaml` and a `Camel.toml` at `tests/integration/`
- **WHEN** the tier boots the document
- **THEN** the sealed config loads from `tests/integration/Camel.toml` and the boot succeeds

#### Scenario: no Camel.toml ancestor fails named

- **GIVEN** a scenario document with no `Camel.toml` in any ancestor directory
- **WHEN** the tier loads it
- **THEN** the run fails with exit 2 naming the missing project root

#### Scenario: relative routeFiles stay document-anchored

- **GIVEN** a nested scenario document declaring `routeFiles: [routes.yaml]` with `routes.yaml` colocated next to the document
- **WHEN** the tier boots from the ancestor root
- **THEN** `routeFiles` resolve against the document directory and the boot succeeds

#### Scenario: routeFilesFromRoot follows the resolved root

- **GIVEN** a nested scenario document declaring `routeFilesFromRoot: [routes/x.yaml]` present under the ancestor root's route space
- **WHEN** the tier boots from the ancestor root
- **THEN** the root-anchored paths resolve against the resolved boot root, not the document directory

#### Scenario: wasm route boots with the boot root as base dir

- **GIVEN** a scenario project whose route file declares a `wasm:` step and whose guest module sits under the project root
- **WHEN** the tier boots the document named as a bare relative filename from the project root directory
- **THEN** the wasm base dir resolves to the normalized boot root (never the empty path), the guest loads, and the boot succeeds — identical to `camel run` on the same project

#### Scenario: security_policy route boots in the tier

- **GIVEN** a scenario project whose Camel.toml declares native security
  and whose route file declares a route with a `security_policy`
- **WHEN** the scenario boot runs
- **THEN** the route boots successfully where the hand-rolled boot
  previously failed with the default security compile context

#### Scenario: keycloak config rejected offline

- **GIVEN** a scenario project whose Camel.toml declares keycloak/oidc
  security
- **WHEN** the scenario boot runs
- **THEN** the boot fails with `CamelError::AuthProviderUnavailable`, no
  network access is attempted, and the runner reports the
  `infra-unavailable` document-error class for this rejection (not
  `full-boot-failure`)

#### Scenario: wasm security policies rejected in v1

- **GIVEN** a scenario project whose Camel.toml declares wasm
  `security.policies` or `security.permissions`
- **WHEN** the scenario boot runs
- **THEN** the boot fails closed with a configuration error naming the v1
  tier limitation, before any route compiles

#### Scenario: non-loopback Public bind fails closed in the tier

- **GIVEN** a scenario project whose Camel.toml declares a non-loopback
  bind serving a `Public` route without `allow_public_exposure`
- **WHEN** the scenario boot starts the context
- **THEN** startup fails closed with the ADR-0061 acknowledgement error,
  identical to `camel run` behavior

#### Scenario: stream-cache threshold from config applies

- **GIVEN** a scenario project whose Camel.toml sets a non-default
  `[stream_caching]` threshold and whose route uses the stream_cache step
- **WHEN** the scenario boot loads routes through discovery
- **THEN** route compilation receives the configured threshold through the
  same wiring `camel run` uses

#### Scenario: templated route file materializes

- **GIVEN** a scenario project whose declared `routeFiles` contain a
  template and two templated routes
- **WHEN** the scenario boot loads the route source through discovery
- **THEN** both templated routes exist in the booted context, where the
  per-file parse previously yielded zero routes

#### Scenario: sql dynamic-query route fails closed at scenario startup

- **GIVEN** a scenario project whose route file contains a `sql:` endpoint
  with a dynamic query that ADR-0033 rejects at startup
- **WHEN** the scenario boot starts the context
- **THEN** startup fails with the ADR-0033 fail-closed check error,
  identical to `camel run` behavior

#### Scenario: hermetic env resolution

- **GIVEN** a route file containing `${env:X}` where `X` is defined only
  in the process environment and in no layer of the scenario environment
- **WHEN** the scenario boot loads routes
- **THEN** the boot fails with the unresolved-placeholder error and the
  process-environment value is never applied

#### Scenario: camel run unchanged

- **GIVEN** the repository's existing `camel run` test suite
- **WHEN** the shared-wiring delegation lands
- **THEN** every existing `camel run` test passes with assertions
  unchanged — mechanical call-site updates that swap local wiring
  helpers for the shared ones (same arrange, same assertions) do not
  count as modification

### Requirement: Minimum-elapsed arrival assertion

A `validate` action MAY carry `elapsedAtLeast: <humantime>` when, and
only when, its target is `lastReceived`. The runner SHALL anchor a
scenario-start instant. Each adapter SHALL capture the wire-arrival
instant — the monotonic time at which the transport finished receiving
the message — and the assertion SHALL compare THAT instant (not the
time the `receive` action consumed it from the queue) against the
scenario start. The assertion SHALL pass if and only if the wire
arrival of the last received message on the target endpoint is at least
`elapsedAtLeast` after the scenario start. A failed assertion SHALL be
a verdict failure of the existing `validation-mismatch` class naming
the endpoint, the bound, and the actual elapsed duration. An
`elapsedAtLeast` on a non-`lastReceived` target or an unparseable value
SHALL report `doc-validation` at load, naming the offending field, and
exit 2. This requirement delivers the not-before-X proof dimension
ADR-0069 §5 names; no §5 amendment is required (§13.3 admits new
assertion kinds through their own changes).

#### Scenario: waited arrival passes the bound

- **GIVEN** a partner script with `delay: 300ms` and a receive on that
  endpoint that completes
- **WHEN** the scenario validates the endpoint with
  `elapsedAtLeast: 200ms`
- **THEN** the action passes

#### Scenario: early arrival fails even when consumed late

- **GIVEN** a message whose wire arrival happens 20ms after scenario
  start but whose `receive` action runs after a later `sleep` and
  consumes it at 2s
- **WHEN** the scenario validates the endpoint with
  `elapsedAtLeast: 1s`
- **THEN** the scenario fails with `validation-mismatch` naming the
  endpoint, `1s`, and the actual wire-arrival elapsed of about 20ms

#### Scenario: too-early arrival fails naming the actual elapsed

- **GIVEN** a receive that completes within 50ms of scenario start
- **WHEN** the scenario validates the endpoint with
  `elapsedAtLeast: 10s`
- **THEN** the scenario fails with `validation-mismatch` naming the
  endpoint, `10s`, and the actual elapsed

#### Scenario: elapsedAtLeast on a partner target is a load error

- **GIVEN** a validate action targeting a `partner` with
  `elapsedAtLeast`
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the action and
  `elapsedAtLeast`, and exits 2

#### Scenario: unparseable elapsedAtLeast is a load error

- **GIVEN** a validate action whose `elapsedAtLeast` is not a humantime
  duration
- **WHEN** the document loads
- **THEN** the run reports `doc-validation` naming the field and
  exits 2

### Requirement: Load-time document validation

The scenario document loader SHALL reject statically-detectable document defects at load time with exit 2, before partner binding or boot, following the reserved-provisioning gate pattern.

#### Scenario: inline routes rejected at load

- **GIVEN** a scenario document whose route source is inline `routes:`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 directing the author to `routeFiles`, before any partner binds

#### Scenario: harness provisioning without bound authority rejected at load

- **GIVEN** a `provisioning: harness` entry with a `direct:` or `fake:` ref that also declares a `bindVar`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming the entry and the missing bound authority

#### Scenario: expectReply on a partner send is a load error

- **GIVEN** a send to an `http` partner ref or a `fake:` ref declaring `expectReply`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming the action index and the `expectReply` field

### Requirement: Direct reply assertion

The scenario tier SHALL assert the synchronous reply of a `direct:` send through an `expectReply` field parsed into the shared matcher algebra (`camel-matchers::Expectation`, the same verbs as `validate`). `expectReply` on any non-`direct:` target SHALL fail at load time (the fake adapter records sends and produces no synchronous reply). An `expectReply` mismatch SHALL fail verdict-class naming the expectation and the actual reply body.

#### Scenario: expectReply matches the direct reply body

- **GIVEN** a request/reply route behind `direct:reply` and a send declaring `expectReply: {contains: "ack"}`
- **WHEN** the send completes
- **THEN** the reply body satisfies the expectation and the action passes

#### Scenario: expectReply mismatch is a verdict failure

- **GIVEN** a send declaring `expectReply` whose reply body violates the expectation
- **WHEN** the send completes
- **THEN** the run fails verdict-class naming the expectation and the actual reply body

### Requirement: Inbound listener provisioning

The scenario harness SHALL provision inbound listeners on an ephemeral port and expose the bound address to route URIs through variable interpolation, reusing staged listener consumption. Documents pinning literal ports SHALL keep working unchanged.

#### Scenario: inbound listener binds port zero

- **GIVEN** a document declaring an inbound listener with a `bindVar`
- **WHEN** the harness provisions it
- **THEN** the listener binds `127.0.0.1:0` and the variable carries the bound `http://host:port` address

#### Scenario: route consumer serves on the staged listener

- **GIVEN** a route URI interpolating the inbound `bindVar`
- **WHEN** the document boots and a request targets the bound address
- **THEN** the route consumer serves from the staged listener without a second bind

#### Scenario: fixed-port inbound documents stay valid

- **GIVEN** an inbound document pinning a literal port in the route URI (the pre-change shape)
- **WHEN** it loads and boots
- **THEN** the behavior is unchanged

### Requirement: Log-content assertion vocabulary

A scenario document MAY declare one document-level `logs:` block with
`contains`, `regex`, and `noLevelAbove` clauses, evaluated after the action
list completes. The harness SHALL capture every tracing event (level,
target, rendered message) emitted while the document runs, through a
harness-owned capture layer installed at the tier entry BEFORE any
composition-root boot; the capture layer takes the global subscriber seat
first-wins, and later boot attempts degrade to their existing warn-and-skip
path. The capture window SHALL open at document start and close at action
list completion; an event SHALL be attributed to every window open at the
event's timestamp. No new ambient environment reads SHALL be introduced
(ADR-0069 section 4). When several clauses are declared, all SHALL hold
(conjunction); within `contains`/`regex`, every listed entry SHALL be
satisfied.

#### Scenario: malformed logs block is a load error

- **GIVEN** a `logs:` block carrying an unknown level value (for example `noLevelAbove: verbose`), an invalid `regex` pattern, or an unknown key
- **WHEN** the document loads
- **THEN** loading fails as a load error naming the offending clause — never a runtime surprise mid-scenario

#### Scenario: contains passes when a substring occurs in the window

- **GIVEN** a route processor that emits `cache served HIT` during the document
- **WHEN** the document declares `logs: {contains: ["cache served HIT"]}`
- **THEN** the document passes and the logs clause is reported as satisfied

#### Scenario: contains fails when no matching event is captured

- **GIVEN** a document whose run emits no event containing `cache served MISS`
- **WHEN** the document declares `logs: {contains: ["cache served Miss"]}`
- **THEN** the document fails with a diagnostic naming the unsatisfied `contains` entry

#### Scenario: regex matches within the window

- **GIVEN** a document whose run emits an event whose message matches `^processor .*emitted`
- **WHEN** the document declares `logs: {regex: ["^processor .*emitted"]}`
- **THEN** the document passes

#### Scenario: noLevelAbove passes on a clean window

- **GIVEN** a document whose run emits events at `info` and below only
- **WHEN** the document declares `logs: {noLevelAbove: info}`
- **THEN** the document passes

#### Scenario: noLevelAbove fails on a route-processor warning

- **GIVEN** a route processor that emits one `warn`-level event during the document
- **WHEN** the document declares `logs: {noLevelAbove: info}`
- **THEN** the document fails with a diagnostic naming the offending event's level, target, and message

#### Scenario: noLevelAbove counts harness-task events

- **GIVEN** the harness itself emits a `warn`-level event from one of its spawned tasks (for example an arrival-lane overflow) during the document
- **WHEN** the document declares `logs: {noLevelAbove: info}`
- **THEN** the document fails — the level cap spans all targets, not only route processors

#### Scenario: noLevelAbove passes on an empty window

- **GIVEN** a document whose run captures zero events
- **WHEN** the document declares `logs: {noLevelAbove: warn}`
- **THEN** the document passes — a level cap over zero events is vacuously satisfied

#### Scenario: events outside the window never satisfy clauses

- **GIVEN** an event containing `outside marker` emitted before the document's window opens
- **WHEN** the document declares `logs: {contains: ["outside marker"]}`
- **THEN** the document fails — attribution is bounded by the window, never by process lifetime

#### Scenario: foreign subscriber holding the seat is an apparatus error

- **GIVEN** a process where a subscriber other than the tier's capture layer already holds the global tracing seat
- **WHEN** a document declaring a `logs:` block opens its window
- **THEN** the harness fails the run with an apparatus-class error — log assertions never silently pass without capture

#### Scenario: later boots degrade to warn-and-skip and capture persists

- **GIVEN** two documents booted sequentially in one process, the tier capture layer holding the seat
- **WHEN** the second document's composition root attempts its own subscriber install
- **THEN** the install degrades to the existing warn-and-skip path and the second document's events are still captured by the tier layer

#### Scenario: multi-thread runtime events are captured

- **GIVEN** a document run under a multi-threaded tokio runtime (the `camel test` CLI driver) whose events are emitted from worker threads
- **WHEN** the document declares `logs: {contains: [...]}` over an emitted marker
- **THEN** the events are captured — attribution does not depend on the emitting thread

#### Scenario: concurrent windows attribute conservatively

- **GIVEN** two documents with open windows running concurrently in one process
- **WHEN** an event is emitted while both windows are open
- **THEN** the event is attributed to both windows — `contains`/`regex` are at-least semantics and `noLevelAbove` is a conservative superset (a sibling document's warning can fail this document's cap)

### Requirement: SQLite shared-cache mandate

The scenario boot SHALL reject any configured datasource whose `db_url` is
a SQLite in-memory URL (`sqlite::memory:` or `sqlite://:memory:` in any
letter case) whose query string does not carry `cache=shared`, failing
with the `sql-memory-not-shared` error class naming the datasource. The
check SHALL run ungated: with or without the `sql` Cargo feature, and for
documents with or without `sql:` actions.

The scenario-tier in-memory convention SHALL be the named shared-cache
memory URI — `sqlite:file:<name>?mode=memory&cache=shared`, with
`provider = "sqlx"` pinned because `sqlite:file:` matches no automatic
datasource prefix: one named database shared by every pool connection,
with pool size an author choice rather than a correctness constraint. The
bare `sqlite::memory:?cache=shared` form remains accepted, but
cross-connection sharing is not guaranteed there. The
`sql-memory-not-shared` failure SHALL name the datasource and steer
authors to the named form. (Convention landed in 7cc0cb23, bd rc-gcf9n.)

Rationale: SQLite `:memory:` databases are per-connection and the pool
default is more than one connection — INSERT and SELECT on different pool
connections hit different databases, a silent green lie. The named
shared-cache URI is the mandated remedy.

#### Scenario: bare memory sqlite fails boot

- **GIVEN** a Camel.toml declaring `[datasources.appdb] db_url =
  "sqlite::memory:"`
- **WHEN** the scenario boots
- **THEN** boot fails with `sql-memory-not-shared` naming `appdb`, whether
  or not the document uses a `sql:` action

#### Scenario: shared cache passes

- **GIVEN** a Camel.toml declaring `db_url = "sqlite::memory:?cache=shared"`
- **WHEN** the scenario boots
- **THEN** boot proceeds past the check

#### Scenario: file-backed sqlite is unaffected

- **GIVEN** a Camel.toml declaring a `sqlite::file:` or `sqlite:file:` URL
- **WHEN** the scenario boots
- **THEN** the shared-cache check does not apply

#### Scenario: lint fires without the sql feature or sql actions

- **GIVEN** a workspace built without the `sql` feature, a scenario
  document with no `sql:` action, and a bare `sqlite::memory:` datasource
- **WHEN** the scenario boots
- **THEN** the boot still fails `sql-memory-not-shared`

#### Scenario: named shared-cache URI shares across pool connections

- **GIVEN** a datasource with
  `db_url = "sqlite:file:memdb_probe?mode=memory&cache=shared"` and a pool
  of more than one connection
- **WHEN** one pool connection INSERTs a row and another connection
  SELECTs the count
- **THEN** the reading connection sees the inserted row — one named
  database backs the whole pool

#### Scenario: lint steers bare memory to the named form

- **GIVEN** a Camel.toml declaring `[datasources.appdb] db_url =
  "sqlite::memory:"`
- **WHEN** the scenario boots
- **THEN** the `sql-memory-not-shared` error names `appdb` and presents
  the named shared-memory URI (with the `sqlx` provider pin) as the
  remedy

### Requirement: SQL state assertion

A `validate` action MAY carry `target: {sql: {datasource: <name>, query:
<read>}}`. The `datasource` SHALL be a configured datasource name,
never env-interpolated (the identifier law). The `query` SHALL be a
read: its trimmed prefix (skipping leading `(`) SHALL be `select` or
`with` in any letter case; any other prefix is a load-time
`doc-validation` error naming the action index, in both feature
configurations. The `expectation` node of a sql target SHALL carry exactly
one row shape:

- `rows`: a non-empty list of row tuples; every cell parses through the
  shared dual matcher grammar (a bare value is a literal `equals`; a
  single-key matcher object is that matcher — including `ignore`, the
  wildcard verb whose payload SHALL be null and which matches any cell
  value including null);
- a row-count bound using the partner count keys: exactly one of
  `count: n`, `atLeast: n`, `atMost: n`, or `atLeast` combined with
  `atMost` (a range, `atLeast <= atMost`).

An optional `columns: [<name>, ...]` list projects the query result by
column name, in the declared order, before matching; omitted, the
projection is every column in query order. An optional `unordered:
true` (default `false`) switches the `rows` shape from ordered
(positional) to set (multiset) matching. Declaring both `rows` and a
count bound, an empty `rows` list, an unknown `expectation` field, an
unknown target field, an empty `columns` list, a non-string column
name, or a row tuple whose length differs from the projection width
SHALL be a load-time `doc-validation` error naming the action index
and the offending field — and, for a row-length mismatch, the row
index.

Determinism: when the `rows` shape is ordered (no `unordered: true`)
and the query text lacks `ORDER BY` (case-insensitive substring), the
loader SHALL emit exactly one WARN naming the action index; the load
still succeeds.

Execution (feature `sql`): the action SHALL resolve the datasource
through the same `DatasourceCatalog` the booted composition root built
(one datasource name, one pool; the executor SHALL NOT construct its
own pool), execute the query, and project each row into a tuple of
matcher values — NULL to null, INTEGER and REAL to numbers, TEXT to
strings, BLOB to json-first with lossy-UTF-8 fallback (the
`reply_bytes_value` precedent). An unknown `columns` name SHALL fail
closed naming the column. Without the feature, the action SHALL fail
with a verdict-class error naming the `sql` feature; without a booted
catalog, the action SHALL fail closed.

Poll semantics (papal deviation, recorded in the matcher doc-comments):
unlike partner request counts, SQL row sets are NOT monotone — a
DELETE can shrink them. A `validate` sql action therefore NEVER settles
early. Without a `deadline`, one immediate snapshot decides. With a
`deadline`, the action SHALL poll snapshots at a fixed interval,
failing immediately on a snapshot whose count is above the bound's
ceiling (`atMost` breach or above a range maximum), and otherwise SHALL wait
the full deadline and decide on the final snapshot: the `rows` shape
passes when the final snapshot's projected tuples match (ordered:
length and cell-wise; unordered: a perfect multiset matching), the
bound shape passes when `bound_holds` holds on the final count.

Redaction (ADR-0051): a mismatch or driver failure SHALL carry the
datasource name, the rendered bound or expected row count, the actual
row count, and (for the `rows` shape) the projection's column names —
and SHALL NOT contain the resolved `db_url` (driver errors pass
through the ADR-0051 sanitizer) or any actual cell value.

#### Scenario: ordered rows assertion passes

- **GIVEN** a `sql:` action that creates a table and inserts two rows,
  and a `validate` sql target selecting both columns with `ORDER BY`
- **WHEN** the scenario runs with `expectation: {rows: [[1, "alice"], [2,
  "bob"]]}`
- **THEN** the action passes and the document passes

#### Scenario: unordered rows match out of order

- **GIVEN** rows `(1, "alice")` and `(2, "bob")` seeded, and a query
  without `ORDER BY` selecting both
- **WHEN** the validate declares `unordered: true` and `rows: [[2,
  "bob"], [1, "alice"]]}`
- **THEN** the action passes

#### Scenario: wildcard ignore cell matches any value

- **GIVEN** one row `(7, null)`
- **WHEN** the validate declares `rows: [[{ignore: null}, {equals:
  null}]]` — the wildcard matches the integer, `equals` matches null
- **THEN** the action passes

#### Scenario: count bound passes on row count

- **GIVEN** the rows `(1, "alice")`, `(2, "bob")`, and `(3, "carol")`
  seeded, and a query selecting all three
- **WHEN** the validate declares `expectation: {atLeast: 2}` with no
  `rows`
- **THEN** the action passes

#### Scenario: mutation query is a load error

- **GIVEN** a validate sql target whose query is `"DELETE FROM users"`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index,
  whether or not the `sql` feature is compiled

#### Scenario: rows mixed with a count bound is a load error

- **GIVEN** a validate sql target whose expectation declares both `rows` and
  `count: 1`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the expectation node and
  the action index

#### Scenario: row length mismatch is a load error

- **GIVEN** a validate sql target with `columns: [id, name]` and a row
  tuple of three cells
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the row index

#### Scenario: ordered rows without ORDER BY warn exactly once

- **GIVEN** a validate sql target with an ordered `rows` shape whose
  query lacks `ORDER BY`
- **WHEN** the document loads
- **THEN** the load emits exactly one WARN naming the action index and
  succeeds

#### Scenario: unordered rows without ORDER BY do not warn

- **GIVEN** the same document with `unordered: true`
- **WHEN** the document loads
- **THEN** no WARN is emitted

#### Scenario: deadline poll passes when state settles in window

- **GIVEN** an empty table that a running route populates within the
  deadline
- **WHEN** the validate declares `deadline` and the `rows` the route
  will write
- **THEN** the final snapshot at expiry matches and the action passes

#### Scenario: no early settle — a matching snapshot is not proof

- **GIVEN** a row present at the first poll snapshot and deleted before
  the deadline, with `expectation: {rows: [[...]]}` and a `deadline`
- **WHEN** the deadline expires
- **THEN** the final snapshot decides and the action fails as a
  validation mismatch

#### Scenario: ceiling breach fails immediately

- **GIVEN** two rows present and `expectation: {atMost: 1}` with a deadline
- **WHEN** the first snapshot reads two rows
- **THEN** the action fails immediately without waiting the deadline

#### Scenario: column projection reorders by name

- **GIVEN** a query selecting `id, name` and `columns: [name, id]`
- **WHEN** the validate declares `rows: [["alice", 1]]`
- **THEN** the action passes

#### Scenario: unknown projection column fails closed

- **GIVEN** `columns: [id, missing]`
- **WHEN** the action executes
- **THEN** the action fails naming `missing`

#### Scenario: mismatch detail elides cells and db_url

- **GIVEN** a failing rows assertion against a datasource whose
  `db_url` embeds a credential
- **WHEN** the action fails
- **THEN** the detail names the datasource, the expected and actual
  row counts and the column names, and contains neither the `db_url`
  nor any actual cell value

#### Scenario: driver error is sanitized

- **GIVEN** a query that fails at execution (a missing table)
- **WHEN** the action executes
- **THEN** the failure carries the datasource name and sanitized driver
  error text, and never the resolved `db_url`

#### Scenario: feature off fails naming the gate

- **GIVEN** a document declaring a validate sql target, built without
  the `sql` feature
- **WHEN** the action runs
- **THEN** the action fails naming the `sql` feature

#### Scenario: no catalog fails closed

- **GIVEN** a validate sql action run through the single-action loop
  (no booted catalog)
- **WHEN** the action runs
- **THEN** the action fails closed naming the missing catalog

### Requirement: Scenario datasource teardown

Each scenario boot owns its `DatasourceCatalog`. The boot teardown
SHALL close the SQL datasource pools the boot opened, after the
context stops: a close timeout warns and does not fail the shutdown,
while a close error fails it, matching the bridge-pool teardown
semantics (providers without an explicit close keep their default
no-op). The same teardown SHALL release the surreal clients the boot
opened. The surrealdb SDK has no explicit client close
(`invalidate()` revokes authentication; it is not a process-level
shutdown call), so the release contract is: the factory's close hook
SHALL invalidate the boot's surreal clients (revoking any session
credentials — on the auth-free embedded `mem://` tier this is
hygiene; on remote tiers it terminates the session), and the boot's
references die with the boot's scope. The teardown SHALL NOT be claimed
to release the redis connection handles: the redis pool factory keeps
the default no-op close, and the catalog's `close_all` neither removes
the catalog's cached handle nor the boot context's health-registry
reference. A redis handle is released only when the boot-owned catalog
and context are dropped at boot scope end (drop-scoped, not
close-scoped); no shutdown step removes those references. Each boot owns
a fresh `DatasourceCatalog`, so a later boot over the same alias resolves
through a new catalog to a new client or connection. With the pools
closed, a SQLite in-memory database dies with
its boot: a later document booting the same `[datasources]` alias in
the same process SHALL start from an empty database, including named
shared-memory URIs (`file:<name>?mode=memory&cache=shared`), where a
lingering connection would otherwise carry rows into the later boot.
An embedded `mem://` SurrealDB datasource SHALL die with its boot the
same way, by construction plus invalidation: every
`connect("mem://")` builds a fresh isolated embedded instance, the
factory builds one client per datasource name, and the boot's
teardown invalidates it, so a later boot over the same alias
constructs a new empty instance. File-backed (and other durable)
datasources — including remote `ws://`/`http://` SurrealDB instances
and every Redis instance — are outside this guarantee: their state
persists across boots, and isolation is the document author's
responsibility through the prepare-action clean-first idiom (a
`DELETE FROM` or table-recreating statement as the first `sql:`
prepare statement, a `REMOVE TABLE` or `DELETE` statement as the first
`surrealdb` prepare statement, or a clean-first route step for Redis),
mirroring ADR-0069 section 9 — user-provided durable infrastructure is
never the harness's hermeticity contract.

The boot freshness regression verifies this requirement with a
test-unique named URI. The implementation must preserve its current
policy: close errors fail shutdown, while a close timeout warns
without failing shutdown, unless a separately reviewed change
explicitly amends that policy. The named shared-cache memory URI
remains the adopted sequential-boot convention; the per-test name is
fixture hardening, while concurrent boots sharing one alias remain
outside the v1 contract.

#### Scenario: All registered pools are closed before return

- **GIVEN** a scenario has initialized one or more datasource pools
- **WHEN** its boot shutdown invokes datasource teardown
- **THEN** the close future is awaited before the next boot is
  created, and the existing close-error and timeout policy is
  preserved

#### Scenario: a second boot over the same memory alias starts empty

- **GIVEN** a first document boot whose `sql:` prepare seeded rows
  over a `sqlite::memory:?cache=shared` alias, and that boot
  completed teardown
- **WHEN** a second document boots over the same alias in the same
  process
- **THEN** the second boot's reads see zero of the first boot's rows —
  the in-memory database died with the first boot's pools

#### Scenario: a named shared memory URI dies with its boot

- **GIVEN** a first document boot seeding rows over a named
  shared-memory URI (`sqlite:file:<name>?mode=memory&cache=shared`),
  whose connections share one named database, and that boot completed
  teardown
- **WHEN** a second document boots over the same URI in the same
  process
- **THEN** the second boot's reads see zero of the first boot's rows

#### Scenario: a second boot over a mem surreal datasource starts empty

- **GIVEN** a first document boot whose `surreal:` prepare seeded
  records over a `mem://` datasource, and that boot completed
  teardown
- **WHEN** a second document boots over the same alias in the same
  process
- **THEN** the second boot's reads see zero of the first boot's
  records — the first boot's client was invalidated at teardown, the
  embedded database died with the first boot, and the second boot
  resolves through a fresh catalog and a new client

#### Scenario: a second boot over a redis datasource gets a fresh handle

- **GIVEN** a first document boot that read a redis datasource, whose
  boot-owned catalog and context are dropped at boot scope end after
  teardown
- **WHEN** a second document boots over the same alias in the same
  process
- **THEN** the second boot resolves a fresh connection handle through a
  new catalog, while durable key state persists and is the document
  author's clean-first responsibility — the no-op close did not release
  the first handle

#### Scenario: shutdown closes the datasource pools

- **GIVEN** a booted scenario whose document opened a SQL datasource
  pool through a `sql:` action or a sql `validate` target, a surreal
  client through a `surreal:` action or a surreal `validate` target,
  or a redis connection handle through a redis `validate` target
- **WHEN** the boot-owning caller runs the boot teardown
- **THEN** the pools that boot opened are closed, the boot's
  surreal clients' close hook ran (invalidation issued) before the
  teardown returns, the redis factory's no-op close ran without
  releasing the handle, and the teardown returns without close errors

#### Scenario: file-backed state persists across boots

- **GIVEN** a first document boot seeding rows into a file-backed
  sqlite datasource, and that boot completed teardown
- **WHEN** a second document boots over the same file-backed alias
- **THEN** the second boot observes the first boot's rows, and the
  second document's prepare is responsible for cleaning them
  (clean-first idiom)

### Requirement: Circuit-breaker route-level fallback

The scenario tier SHALL drive the route-level `circuit_breaker` YAML
surface (no programmatic fallback): a route whose wrapped upstream
dials fail opens its breaker at `failure_threshold`, and the
`fallback` pipeline MUST serve in place of the wrapped steps for the
remainder of the boot. The shipped gate semantics hold: the tripping
call itself always observes the failure, never the fallback.

#### Scenario: fallback serves the stale cache entry on upstream failure

- **GIVEN** a route wrapping a cache-seeded upstream dial in a
  `circuit_breaker` with `failure_threshold: 1` whose `fallback` is
  `cache_peek_stale`, a harness partner scripted `fault: close` as
  the only upstream, and an opener document whose send seeds the
  entry and fails the dial open
- **WHEN** a consumer document sleeps past the entry's TTL and sends
  on the same booted route
- **THEN** the send short-circuits into the fallback, the reply body
  is the past-expiry entry's value, and no consumer action fails

#### Scenario: fallback cache miss stops the branch cleanly

- **GIVEN** an open circuit whose `fallback` peeks a key nothing ever
  wrote
- **WHEN** the consumer document sends on the booted route
- **THEN** the `cache_peek_stale` MISS Stops the fallback branch —
  the send completes without a transport failure, no error
  propagates, and the consumer document passes

### Requirement: Boot freshness regression protects the landed datasource teardown

The integration boot harness SHALL retain regression coverage for the landed
scenario datasource teardown contract: a named shared-cache SQLite database
cannot remain observable through a later boot after the first boot's awaited
shutdown succeeds.

#### Scenario: Sequential boots do not share named-memory rows

- **GIVEN** boot A and boot B use the same test-unique named shared-cache
  SQLite URI
- **WHEN** boot A inserts one row, awaits shutdown, and boot B starts and
  inserts one row
- **THEN** boot B observes exactly its own row

### Requirement: Boot freshness synchronization is observable

The boot freshness regression SHALL synchronize on awaited lifecycle and pool
state transitions, not on an unconditional sleep.

#### Scenario: Load does not change teardown ordering

- **GIVEN** the test runs while other workspace builds or test tasks create
  scheduler load
- **WHEN** boot A shutdown completes before boot B is created
- **THEN** the existing pool-drain contract is exercised and the result is
  independent of elapsed wall-clock delay

### Requirement: State prepare actions

The scenario grammar SHALL accept a state prepare action under two
family keys: `sql:` and `surreal:`. Each carries a `datasource` field
(a configured datasource name, never env-interpolated — the identifier
law) and a non-empty ordered `prepare` list of statements in the
family's query language. The document loader SHALL reject, as
load-time `doc-validation` errors naming the action index, a `prepare`
list containing a read statement and an empty `prepare` list. A read
is a statement whose trimmed prefix (skipping leading `(`) is, in any
letter case: `select` or `with` for the `sql` family; `select` for the
`surreal` family (SurrealQL has no other read prefix). Statement text
SHALL NOT be env-interpolated. When a family's Cargo feature is off,
a document declaring that family's action SHALL fail at load with a
named demand-gate error, mirroring `inbound:` activation behavior.

The executor SHALL resolve the datasource through the same
`DatasourceCatalog` the booted composition root built (one datasource
name, one pool or client; the executor SHALL NOT construct its own),
SHALL execute the statements sequentially in document order, and SHALL
stop at the first failure. Failure diagnostics SHALL carry the
datasource name, the failing statement index, and ADR-0051-sanitized
driver error text, and SHALL NOT contain the resolved `db_url` or any
row or record values; execution uses the non-fetching execute path,
and every statement response SHALL be checked for driver errors
before its results are discarded (the surreal driver reports
statement errors inside the response object, not only at await
time).

This requirement restates the contract first archived as `SQL prepare
action` (2026-09-08-sql-prepare-action). The 2026-09-18 canonical
spec rebuild (commit 02eec1be) dropped that requirement; this change
restores the sql coverage and extends it to the surreal family with no
observable behavior change to the landed sql grammar.

#### Scenario: sql prepare seeds schema and rows hermetically

- **GIVEN** a scenario document whose Camel.toml declares
  `[datasources.appdb] db_url = "sqlite::memory:?cache=shared"` and
  whose `scenario:` begins with a `sql:` action carrying one DDL and
  one INSERT statement
- **WHEN** the scenario runs
- **THEN** both statements execute in order against the booted pool
  and the scenario proceeds

#### Scenario: sql select-prefixed statement is a load error

- **GIVEN** a `sql:` action whose `prepare` list item 0 is
  `"(SELECT 1)"`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation`, naming the action index
  and statement index 0, whether or not the `sql` feature is compiled

#### Scenario: sql with-prefixed statement is a load error

- **GIVEN** a `sql:` action whose `prepare` list item 0 is
  `"with cte as (select 1) select * from cte"`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation`, naming the action index
  and statement index 0, whether or not the `sql` feature is compiled

#### Scenario: surreal prepare seeds records over the catalog

- **GIVEN** a scenario document whose Camel.toml declares
  `[datasources.statedb] db_url = "mem://"` with
  `provider = "surrealdb"`, and whose `scenario:` begins with a
  `surreal:` action carrying one DEFINE TABLE and one CREATE
  statement
- **WHEN** the scenario runs
- **THEN** both statements execute in order over the boot's surreal
  client and the scenario proceeds

#### Scenario: surreal select-prefixed statement is a load error

- **GIVEN** a `surreal:` action whose `prepare` list item 0 is
  `"SELECT * FROM user"`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation`, naming the action index
  and statement index 0, whether or not the `surreal` feature is
  compiled

#### Scenario: empty prepare list is a load error

- **GIVEN** a `sql:` or `surreal:` action with an empty `prepare`
  list
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index

#### Scenario: statement failure stops the sequence and redacts

- **GIVEN** a `sql:` action whose second statement violates a
  constraint and whose first statement seeds a row carrying a
  sentinel value, with the datasource `db_url` carrying its own
  sentinel query parameter
- **WHEN** the executor runs
- **THEN** the run fails naming the datasource name and statement
  index 1 with ADR-0051-sanitized database error text, neither
  sentinel appears in the diagnostic, and no later statement executes

#### Scenario: surreal statement failure stops and redacts

- **GIVEN** a `surreal:` action whose second statement fails at
  execution, a first statement that seeded a record carrying a
  sentinel field value, and a datasource `db_url` embedding a
  credential
- **WHEN** the executor runs
- **THEN** the run fails naming the datasource and statement index 1
  with sanitized driver error text, and the diagnostic contains
  neither the `db_url` nor the sentinel field value

#### Scenario: unknown datasource name fails closed

- **GIVEN** a `sql:` or `surreal:` action naming a datasource absent
  from the booted config
- **WHEN** the executor runs
- **THEN** the run fails naming the missing datasource name only

#### Scenario: family action without the feature is a named load error

- **GIVEN** a build without the `sql` feature and a document declaring
  `sql:`, and separately a build without the `surreal` feature and a
  document declaring `surreal:`
- **WHEN** each document loads
- **THEN** each load fails with the demand-gate error naming its
  family feature, exit 2

#### Scenario: single catalog invariant

- **GIVEN** a booted scenario with a configured datasource and a
  `sql:` or `surreal:` action
- **WHEN** the executor resolves the pool or client
- **THEN** the handle is the one the composition root's catalog built
  for that name — no second pool, client, or catalog is constructed

### Requirement: Surreal state assertion

A `validate` action MAY carry `target: {surreal: {datasource: <name>,
query: <read>}}`. The `datasource` SHALL be a configured datasource
name, never env-interpolated (the identifier law). The `query` SHALL
be exactly one read statement: its trimmed prefix (skipping leading
`(`) SHALL be `select` in any letter case, and a statement separator
(`;`) followed by further non-whitespace text SHALL be a load-time
`doc-validation` error (appended statements are rejected); any other
prefix is likewise a load-time `doc-validation` error naming the
action index, in both feature configurations. The prefix law is
grammar admission — the read/write family split — not proof that
execution is read-only. The `expectation` node, the `columns`
projection, and the `unordered` switch SHALL follow the SQL state
assertion grammar exactly: exactly one row shape (`rows` tuples
through the shared dual matcher grammar, or one row-count bound),
optional `columns` list projecting fields by name in declared order,
`unordered: true` switching to multiset matching, and the same
load-time error catalog naming the action index and the offending
field — with one surreal-specific deviation: the driver returns
result records as key-sorted objects, so the query's selection order
is not recoverable, and a surreal target with a `rows` expectation
SHALL declare `columns`; `rows` without `columns` is a load-time
`doc-validation` error naming the action index. Row-count bounds do
not require `columns`.

Execution (feature `surreal`): the action SHALL resolve the datasource
through the same `DatasourceCatalog` the booted composition root
built, execute the query, and check the response for statement
errors before projection (the surreal driver reports statement
errors inside the response object — an unchecked response SHALL NOT
count as a passing snapshot). Each result record projects into a
tuple of matcher values by `columns` order, following the
`surrealdb` 3.2.4 `Value` enum: None and Null to null, Bool to
boolean, Number to number when it is an integer or a finite float,
String to string, Uuid and Datetime to their string forms, a record
id (RecordId) to its `table:key` string form, and Object and Array
to structured values the matcher verbs see whole, mapped recursively
by this same law — an unsupported kind nested inside an Object or
Array fails closed naming the field path. Number forms without an
exact matcher representation (decimals, non-finite floats) and every
other value kind (Bytes, Duration, Geometry, Table, File, Range,
Regex, Set, ...) SHALL fail closed naming the field and its
SurrealQL type — never a silent null, never a lossy coercion, and
never a sentinel a wildcard could match away. An unknown `columns`
field SHALL fail closed naming the field. Without the feature, the
action SHALL fail with a named demand-gate error naming the `surreal`
feature; without a booted catalog, the action SHALL fail closed.

Poll semantics SHALL match the SQL state assertion: record sets are
not monotone, so the action never settles early; without a deadline
one immediate snapshot decides; with a deadline the action polls at a
fixed interval, fails immediately on a snapshot above the bound's
ceiling, and otherwise decides on the final snapshot. A `deadline` is
valid on a surreal target.

Hermetic tier: the embedded `mem://` SurrealDB backend is the
scenario-tier in-memory convention for this family. A `mem://`
datasource requires no credentials: the factory SHALL skip signin
for the `mem` scheme (a fresh embedded instance has no root user),
and `namespace` / `database` are optional extras defaulting to
`test` / `test`, while remote schemes keep the mandatory extras and
the signin step. The pool factory builds one client per datasource
name and the boot's catalog owns its lifecycle, so every boot starts
from an empty database — the SQLite per-connection `:memory:`
hazard does not exist, and no additional boot lint is required.
Remote backends (`ws://`, `wss://`, `http://`,
`https://`) address a real SurrealDB instance through the same
`db_url` steering; their state is durable and outside the boot
freshness guarantee, with isolation through the prepare-action
clean-first idiom (`REMOVE TABLE` or `DELETE` as the first
`surreal:` prepare statement).

Redaction (ADR-0051): a mismatch or driver failure SHALL carry the
datasource name, the rendered bound or expected row count, the actual
row count, and (for the `rows` shape) the projection's field names —
and SHALL NOT contain the resolved `db_url` (driver errors pass
through the ADR-0051 sanitizer) or any actual cell value.

#### Scenario: ordered rows assertion passes
- **GIVEN** a `surreal:` action that defines a table and creates two
  records carrying a user-defined numeric field `num`, and a
  `validate` surreal target selecting both fields with `ORDER BY`
- **WHEN** the scenario runs with `expectation: {columns: [num,
  name], rows: [[1, "alice"], [2, "bob"]]}`
- **THEN** the action passes and the document passes

#### Scenario: unordered rows match out of order
- **GIVEN** records with `(num = 1, name = "alice")` and `(num = 2,
  name = "bob")` seeded, and a query without `ORDER BY` selecting
  both
- **WHEN** the validate declares `unordered: true`, `columns: [num,
  name]`, and `rows: [[2, "bob"], [1, "alice"]]`
- **THEN** the action passes

#### Scenario: wildcard ignore cell matches any value
- **GIVEN** one record with `num = 7` and a stored null `name`
- **WHEN** the validate declares `columns: [num, name]` and `rows:
  [[{ignore: null}, {equals: null}]]`
- **THEN** the action passes

#### Scenario: count bound passes on record count

- **GIVEN** three records seeded and a query selecting all three
- **WHEN** the validate declares `expectation: {atLeast: 2}` with no
  `rows`
- **THEN** the action passes

#### Scenario: mutation query is a load error

- **GIVEN** a validate surreal target whose query is `"DELETE user"`
  or `"CREATE user SET name = 'x'"`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index,
  whether or not the `surreal` feature is compiled

#### Scenario: appended statement in a validate query is a load error

- **GIVEN** a validate surreal target whose query is `"SELECT * FROM
  user; CREATE x SET y = 1"` — a read prefix followed by a statement
  separator and a second statement
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index
  (the query SHALL be exactly one statement), whether or not the
  `surreal` feature is compiled

#### Scenario: rows without columns is a load error

- **GIVEN** a validate surreal target whose expectation declares
  `rows` tuples with no `columns` list
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index
  (the driver returns key-sorted objects, so projection order is not
  recoverable without `columns`), whether or not the `surreal`
  feature is compiled

#### Scenario: rows mixed with a count bound is a load error

- **GIVEN** a validate surreal target whose expectation declares both
  `rows` and `count: 1`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the expectation node
  and the action index

#### Scenario: row length mismatch is a load error

- **GIVEN** a validate surreal target with `columns: [id, name]` and
  a row tuple of three cells
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the row index

#### Scenario: ordered rows without ORDER BY warn exactly once

- **GIVEN** a validate surreal target with an ordered `rows` shape
  (`columns` declared) whose query lacks `ORDER BY`
- **WHEN** the document loads
- **THEN** the load emits exactly one WARN naming the action index and
  succeeds

#### Scenario: field projection reorders by name

- **GIVEN** a query selecting `id, name` and `columns: [name, id]`
- **WHEN** the validate declares `rows: [["alice", "user:1"]]`
- **THEN** the action passes

#### Scenario: record id cell maps to its string form

- **GIVEN** one record whose SurrealQL id is `user:1` and a query
  selecting `id`
- **WHEN** the validate declares `columns: [id]` and `rows:
  [["user:1"]]`
- **THEN** the action passes — the record id projects as the
  `table:key` string

#### Scenario: unknown projection field fails closed

- **GIVEN** `columns: [id, missing]`
- **WHEN** the action executes
- **THEN** the action fails naming `missing`

#### Scenario: unknown value kind fails closed

- **GIVEN** a record field holding a value kind outside the mapping
  table (for example a geometry value)
- **WHEN** the projection walks that field
- **THEN** the action fails naming the field and its SurrealQL type —
  never a silent null

#### Scenario: unsupported kind nested in a structured cell fails closed

- **GIVEN** a record field holding an array or object that itself
  contains an unsupported kind (for example an array containing a
  geometry value)
- **WHEN** the projection walks that field
- **THEN** the action fails naming the field path and the nested
  SurrealQL type — recursion never launders an unsupported kind into
  a structured value

#### Scenario: deadline poll passes when state settles in window

- **GIVEN** an empty table that a running route populates within the
  deadline
- **WHEN** the validate declares `deadline`, `columns`, and the
  `rows` the route will write
- **THEN** the final snapshot at expiry matches and the action passes

#### Scenario: no early settle — a matching snapshot is not proof

- **GIVEN** a record present at the first poll snapshot and deleted
  before the deadline, with `expectation: {columns: [...], rows:
  [[...]]}` and a `deadline`
- **WHEN** the deadline expires
- **THEN** the final snapshot decides and the action fails as a
  validation mismatch

#### Scenario: ceiling breach fails immediately

- **GIVEN** two records present and `expectation: {atMost: 1}` with a
  deadline
- **WHEN** the first snapshot reads two records
- **THEN** the action fails immediately without waiting the deadline

#### Scenario: deadline on a surreal target is accepted

- **GIVEN** a `validate` action whose target is `surreal` and whose
  node carries `deadline: 2s`
- **WHEN** the document loads
- **THEN** the load succeeds

#### Scenario: mismatch detail elides cells and db_url

- **GIVEN** a failing rows assertion against a datasource whose
  `db_url` embeds a credential
- **WHEN** the action fails
- **THEN** the detail names the datasource, the expected and actual
  row counts and the field names, and contains neither the `db_url`
  nor any actual cell value

#### Scenario: driver error is sanitized
- **GIVEN** a query that fails at execution (a SurrealQL parse
  error such as `SELECT FROM WHERE` — SurrealDB returns empty
  results for missing tables, so a parse error is the deterministic
  driver error)
- **WHEN** the action executes
- **THEN** the failure carries the datasource name and sanitized
  driver error text, and never the resolved `db_url`

#### Scenario: feature off fails naming the gate

- **GIVEN** a document declaring a validate surreal target, built
  without the `surreal` feature
- **WHEN** the action runs
- **THEN** the action fails naming the `surreal` feature

#### Scenario: no catalog fails closed

- **GIVEN** a validate surreal action run through the single-action
  loop (no booted catalog)
- **WHEN** the action runs
- **THEN** the action fails closed naming the missing catalog

### Requirement: Uniform datasource steering across state families

Every state-family operation — a prepare action where the family has
one, and a validate target, in each state family — SHALL resolve its
datasource by name through the boot's datasource catalog in one uniform
way. A resolution failure SHALL name the operation's family label (`sql
action`, `sql validation`, `surreal action`, `surreal validation`,
`redis validation`) and the datasource name, and SHALL NOT contain the
datasource URL: every exact, nonempty occurrence of the `db_url` SHALL
be replaced by `[REDACTED]` before the failure is reported, while
existing driver detail SHALL be retained otherwise.

#### Scenario: unknown datasource in a prepare action names the label and the name

- **GIVEN** a `sql:` prepare action naming datasource `appdb` and a boot
  whose catalog has no `appdb`
- **WHEN** the action executes
- **THEN** the failure is apparatus-class and its message reads
  `sql action: unknown datasource 'appdb'`, with the same shape
  (`surreal action: ...`) for a `surreal:` prepare action

#### Scenario: unknown datasource in a validate target names the label and the name

- **GIVEN** a `validate` sql target naming datasource `appdb` and a boot
  whose catalog has no `appdb`
- **WHEN** the action executes
- **THEN** the failure is apparatus-class and its message reads
  `sql validation: unknown datasource 'appdb'`, with the same shape
  (`surreal validation: ...`) for a surreal target and
  (`redis validation: ...`) for a redis target

#### Scenario: a pool failure redacts the datasource URL

- **GIVEN** a state-family operation whose datasource URL carries a
  secret path component
- **WHEN** pool creation fails
- **THEN** the failure message names the label and the datasource, and
  every occurrence of the `db_url` reads `[REDACTED]`

#### Scenario: a handle downcast failure keeps its driver detail

- **GIVEN** a state-family operation whose resolved pool handle is not
  the handle type the family expects
- **WHEN** the handle is downcast
- **THEN** the failure message names the label and the datasource,
  retains the downcast driver detail, and contains no datasource URL

### Requirement: Deadline poll driver contract

Every validate target that polls under a deadline — partner, sql,
surreal, and redis — SHALL run one shared poll discipline: without a
deadline, one immediate snapshot SHALL decide; with a deadline, the
harness SHALL fix the expiry instant before the first snapshot and poll
snapshots until it, where a snapshot error SHALL stop the poll at once,
a family-supplied early judgment MAY stop the poll before the expiry
instant (an in-flight snapshot is never cancelled by the deadline; its
early judgment still precedes the expiry decision), the snapshot at
expiry SHALL decide otherwise, and the sleep between snapshots SHALL
never exceed the remaining window. Per-family poll semantics (which
judgments settle early, which wait the window) SHALL stay owned by the
family requirements; this contract governs only the shared discipline.

#### Scenario: no deadline decides on one immediate snapshot

- **GIVEN** a `validate` action with a count bound and no `deadline`
- **WHEN** the action executes against a partner whose recorder already
  holds a satisfying count
- **THEN** the action decides on that single snapshot without polling

#### Scenario: an early judgment stops the poll before the deadline

- **GIVEN** a partner `validate` action with `deadline: 5s` and an
  `atLeast` count bound
- **WHEN** the filtered count reaches the bound while retries are still
  in flight
- **THEN** the action passes without waiting the full deadline

#### Scenario: the snapshot at expiry decides an absence claim

- **GIVEN** a partner `validate` action with `deadline: 2s` and an
  `atMost` bound the mid-window snapshots satisfy
- **WHEN** the deadline elapses
- **THEN** the action decides on the final snapshot, not on an earlier
  passing one

#### Scenario: a snapshot error stops the poll at once

- **GIVEN** a sql `validate` action with a deadline whose datasource
  query fails on the first snapshot
- **WHEN** the poll takes its first snapshot
- **THEN** the action fails apparatus-class immediately, without
  further snapshots or sleeps

#### Scenario: a redis target polls through the shared driver

- **GIVEN** a redis `validate` action with `deadline: 2s` whose key a
  route deletes mid-window after a matching snapshot
- **WHEN** the deadline elapses
- **THEN** the action decides on the final snapshot and the shared
  driver takes no early-settle shortcut

### Requirement: Redis state assertion

A `validate` action MAY carry
`target: {redis: {datasource: <name>, key: <key>, type: <t>, ttl: <bound>?}}`.
The `datasource` SHALL be a configured datasource name and the `key` SHALL
be a document-authored literal; neither is env-interpolated (the
identifier law). The `type` SHALL be one of `string`, `hash`, `list`,
`set`, or `zset`. The `expectation` SHALL reuse the SQL state assertion
grammar with the Redis-specific exception below: exactly one row shape
(`rows` tuples through the shared dual matcher grammar, or one row-count
bound), an optional `columns` list, `unordered: true` switching to
multiset matching, and the same load-time error catalog naming the
action index and the offending field. A `deadline` is valid on a redis
target.

One verb of the shared dual grammar is excluded by the value law: a
`rows` cell whose single matcher key is `jsonSubset` — whatever its
payload, including a null or non-object payload — SHALL be a
load-time `doc-validation` error naming the action index, the row
index, and the cell index. Redis cells hold strings, numbers, and null
(the fail-closed value law), never JSON objects, so a `jsonSubset` cell
is statically known never to match; the error names the remedy — match
the JSON text with `equals`, `contains`, or `regex`. The bound row
shape carries no cells and is unaffected.

The type schema is inherent and defines the projection:

- `string` projects `[value]`, one row.
- `hash` projects `[field, value]`, one row per field.
- `list` projects `[index, value]`, one row per element.
- `set` projects `[member]`, one row per member.
- `zset` projects `[member, score]`, one row per member.

`columns`, when declared, SHALL be a non-empty subset of the declared
type's schema in any order; a name outside the schema is a load-time
`doc-validation` error naming the action index. Every `rows` row SHALL
carry exactly as many cells as the effective projection (the declared
`columns`, or the full schema when absent); a length mismatch is a
load-time `doc-validation` error naming the row index, whether or not
`columns` is declared. `ttl`, when declared, SHALL be a map carrying at
least one of `atLeast` and `atMost`, each a positive humantime duration
whose nanosecond value is an exact multiple of one millisecond; a
sub-millisecond duration is a load-time error, never silently truncated.
Each bound SHALL convert to milliseconds with a checked `u128` to `u64`
conversion that fails the load on overflow; when both are present,
`atLeast` SHALL NOT exceed `atMost` in milliseconds. An empty `ttl` map,
a zero or sub-millisecond bound, an overflowing bound, and an inverted
bound are load-time `doc-validation` errors naming the action index.
These load-time rules run in every build, whether or not the `redis`
feature is compiled.

Execution (feature `redis`) SHALL resolve the datasource through the
same `DatasourceCatalog` the booted composition root built (one
datasource name, one connection handle; the executor SHALL NOT construct
its own) through the shared steering resolver, with the family label
`redis validation`. The datasource `db_url` SHALL be a Redis client URL
(`redis://` or `rediss://`) parsed by the driver's own URL support, not
the component endpoint parser: the grammar is
`redis://[<username>][:<password>@]<host>[:<port>][/<db>]`, including an
ACL username and a database index. A `rediss://` URL in a build without
the component `tls` feature, a scheme outside `redis`/`rediss`, and any
URL the driver rejects SHALL fail closed as a config-class apparatus
error naming the datasource, with the URL redacted; sentinel and cluster
topologies are not datasource-URL grammar and SHALL be rejected.

Each snapshot SHALL be one atomic, read-only `EVAL` execution of a fixed
Lua script over the single key that issues `TYPE`, the type-matching read,
and `PTTL` in one server-side execution, so the observed type, payload,
and remaining TTL are a single coherent view — no `TYPE`/read/`PTTL` race
can split them. The script SHALL issue only read commands. The executor
SHALL dispatch in Rust on the declared type to select the script read
(`GET`, `HGETALL`, `LRANGE`, `SMEMBERS`, or `ZRANGE ... WITHSCORES`) and
SHALL treat the observed type as snapshot data: a snapshot SHALL succeed
carrying the observed type, the projected rows, and the remaining TTL,
and SHALL NOT fail because the key is missing or the observed type
differs from the declared type. Type agreement and the `ttl` bound are
judged only by the poll's final decision, so a key that is initially
missing and appears within the deadline, and a transiently wrong-typed
key that is corrected within the deadline, both recover and pass; a key
still missing or still mistyped at expiry fails as a verdict-class
validation mismatch. The only mid-window exit is the count-bound ceiling
breach. A malformed script reply (not the expected three-element array),
an unsupported observed type, a driver error, and a connection failure
SHALL stop the poll as apparatus-class errors.

When the observed type equals the declared type, the executor SHALL
project the payload into matcher tuples:

- `string`: one row `[value]`; a Nil reply is a null cell.
- `hash`: `[field, value]` per pair, ordered by field.
- `list`: `[index, value]` per element, index a number.
- `set`: `[member]` per member, ordered lexicographically.
- `zset`: `[member, score]` per member in rank order.

Hash and set SHALL be ordered at projection so an ordered `rows`
assertion is deterministic; list and zset keep their server order.

The value law is fail-closed. A Nil reply maps to null, an integer reply
to a number, and a simple or bulk string to a string when it is valid
UTF-8. A sorted-set score SHALL parse to a finite `f64` and normalize. A
non-integral value is emitted as a JSON float (`1.5`). An integral value
SHALL be emitted as a JSON integer only when it lies in `[-2^63, 2^63)` —
inclusive lower bound `-2^63`, exclusive upper bound `+2^63` — checked
BEFORE any integer conversion, with no saturating cast. An integral score
outside that range (`+2^63`, `1e20`, ...) SHALL fail closed as an
apparatus error. The document SHALL spell an integral score expectation
as an integer (`2`, never `2.0`): the expected cell uses the shared exact
`serde_json::Number` equality, which distinguishes an integer from a
float, and the family's integer normalization is what makes the Redis
lexical form `2` or `2.0` match the integer `2`. A non-finite score fails
closed. Any other reply kind, and a reply whose arity contradicts the
declared type, SHALL fail closed naming the schema column and, for a
container row, the row ordinal — never an actual member or field
identifier. An empty container yields zero rows.

`ttl`, when declared, SHALL be checked over the remaining time to live
reported by the same atomic snapshot (`PTTL`, milliseconds) through the
shared count-bound algebra: `atLeast` alone is an `AtLeast` bound,
`atMost` alone an `AtMost` bound, and both a `Range` bound over whole
milliseconds. The `PTTL` reply SHALL be interpreted as `-2` (the key is
missing), `-1` (the key is persistent), or `>= 0` (whole milliseconds
remaining); any other negative value fails closed. All legal `ttl` bounds
are positive, so a remaining value of `0` satisfies every legal `atMost`
bound, and fails every legal `atLeast` bound and every `Range` bound
(whose minimum is positive). A nonnegative remaining value is compared
with `bound_holds` after a checked `i64`/`u64` to `usize` conversion that
fails closed on overflow. A persistent key (`-1`) and a missing key (`-2`)
SHALL both fail a declared `ttl` bound with a cell-free mismatch. TTL is
evaluated on every snapshot, so a deadline decides it with the final
snapshot.

Poll semantics SHALL match the SQL state assertion: Redis key contents
are not monotone, so the action never settles early; without a deadline
one immediate snapshot decides; with a deadline the action polls at a
fixed interval, fails immediately on a snapshot above a count bound's
ceiling, and otherwise decides on the final snapshot. Without the
feature, a well-formed redis target SHALL fail at action time with a
named demand-gate error naming the `redis` feature; without a booted
catalog, the action SHALL fail closed.

Redaction and diagnostics (ADR-0051). A mismatch or fail-closed
projection SHALL carry only: the datasource name; the document-authored
key; the declared and observed type names; the rendered bound or the
expected and actual row counts; for a `ttl` bound, the observed remaining
TTL in whole milliseconds or the missing/persistent status; the schema
column names in projection order; and, for a fail-closed cell, the schema
column name and the row ordinal. It SHALL NOT contain the resolved
`db_url` (driver errors pass through the ADR-0051 sanitizer) nor any
actual value, member, or field identifier. The connection handle's lifecycle is drop-scoped, not
close-scoped: the boot's datasource catalog and the boot context's health
registry hold the only references, the factory's `close` is the default
no-op, and no shutdown step removes those references. The handle is
therefore released only when the boot-owned catalog and context are
dropped at boot scope end; a later boot over the same datasource alias
resolves a fresh handle through a new catalog. No shutdown step is
claimed to release it.

#### Scenario: redis target requires datasource key and type

- **GIVEN** a `validate` redis target missing its `datasource`, `key`,
  or `type` field
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index and
  the missing field

#### Scenario: unknown redis type is a load error

- **GIVEN** a `validate` redis target declaring `type: stream`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index and
  the unrecognized type

#### Scenario: unknown projection column is a load error

- **GIVEN** a `validate` redis target declaring `type: hash` and
  `columns: [field, missing]`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index and
  `missing`

#### Scenario: row length mismatch is a load error without columns

- **GIVEN** a `validate` redis target declaring `type: list` with no
  `columns` and a `rows` shape whose row carries three cells
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the row index (the
  list schema is two cells)

#### Scenario: a jsonSubset cell is a load error

- **GIVEN** a `validate` redis target declaring `type: hash` whose
  `rows` shape carries a cell whose single key is `jsonSubset`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index, the
  row index, the cell index, and the remedy (`equals`, `contains`, or
  `regex` against the JSON text); a redis cell is never a JSON object,
  so the matcher could never match

#### Scenario: empty ttl bound is a load error

- **GIVEN** a `validate` redis target whose `ttl` node carries neither
  `atLeast` nor `atMost`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index

#### Scenario: inverted ttl bound is a load error

- **GIVEN** a `validate` redis target whose `ttl` declares
  `atLeast: 60s` and `atMost: 30s`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index

#### Scenario: sub-millisecond ttl bound is a load error

- **GIVEN** a `validate` redis target whose `ttl` declares
  `atLeast: 500us`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index — the
  bound is never silently truncated to zero

#### Scenario: zero ttl bound is a load error

- **GIVEN** a `validate` redis target whose `ttl` declares `atMost: 0s`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index

#### Scenario: overflowing ttl bound is a load error

- **GIVEN** a `validate` redis target whose `ttl` bound has more whole
  milliseconds than fit `u64`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action index — the
  checked conversion never wraps

#### Scenario: deadline on a redis target is accepted

- **GIVEN** a `validate` action whose target is `redis` and whose node
  carries `deadline: 2s`
- **WHEN** the document loads
- **THEN** the load succeeds

#### Scenario: string projection reads one value row

- **GIVEN** a string key seeded with `alice` and a redis target declaring
  `type: string`
- **WHEN** the validate declares `rows: [["alice"]]`
- **THEN** the action passes

#### Scenario: hash projection reads field value rows

- **GIVEN** a hash key holding `name = alice` and `age = 42`
- **WHEN** the validate declares `type: hash`, `columns: [field, value]`,
  and `unordered: true` with both pairs
- **THEN** the action passes

#### Scenario: list projection reads index value rows

- **GIVEN** a list key holding `a`, then `b`
- **WHEN** the validate declares `type: list` and
  `rows: [[0, "a"], [1, "b"]]`
- **THEN** the action passes

#### Scenario: set projection reads member rows

- **GIVEN** a set key holding members `a`, `b`, and `c`
- **WHEN** the validate declares `type: set` and `unordered: true` with
  all three members
- **THEN** the action passes

#### Scenario: sorted set projection reads member score rows

- **GIVEN** a sorted set key holding `alice` at score `1.5` and `bob` at
  score `2`
- **WHEN** the validate declares `type: zset` and
  `rows: [["alice", 1.5], ["bob", 2]]`
- **THEN** the action passes

#### Scenario: columns select and reorder the projection

- **GIVEN** a hash key holding `name = alice` and `age = 42`
- **WHEN** the validate declares `type: hash`, `columns: [value]`, and
  `unordered: true` with rows `[["42"], ["alice"]]`
- **THEN** the action passes — only the value column is projected

#### Scenario: count bound passes on projected row count

- **GIVEN** a set key holding three members
- **WHEN** the validate declares `type: set` and
  `expectation: {atLeast: 2}` with no `rows`
- **THEN** the action passes

#### Scenario: wildcard ignore cell matches any value

- **GIVEN** a hash key holding `name = alice`
- **WHEN** the validate declares `type: hash`, `columns: [field, value]`,
  and `rows: [[{ignore: null}, {equals: "alice"}]]`
- **THEN** the action passes

#### Scenario: unsupported datasource URL is a config error

- **GIVEN** a redis datasource whose `db_url` is a sentinel topology URL
  or a malformed Redis client URL
- **WHEN** the executor resolves the connection handle
- **THEN** the action fails apparatus-class naming the datasource with the
  URL redacted, and constructs no connection

#### Scenario: rediss without the tls feature is rejected

- **GIVEN** a `rediss://` datasource `db_url` in a build without the
  component `tls` feature
- **WHEN** the executor resolves the connection handle
- **THEN** the action fails apparatus-class naming the datasource with the
  URL redacted

#### Scenario: database index and ACL username are honored

- **GIVEN** a datasource `db_url` of `redis://alice:secret@host:6379/1`
- **WHEN** the executor connects
- **THEN** the driver's own URL parser applies the ACL username `alice`,
  the password, and database `1` — the component endpoint parser, which
  would reject `/1` and discard the username, is not used

#### Scenario: a missing key is a validation mismatch at expiry

- **GIVEN** a redis target declaring `type: string` for a key that does
  not exist at the deadline
- **WHEN** the final snapshot decides
- **THEN** the action fails as a validation mismatch naming the key, the
  declared type, and the observed type `none`

#### Scenario: an initially missing key that appears within the deadline passes

- **GIVEN** a redis target declaring `type: string` for a key absent at
  the first snapshot and written by a route before the deadline
- **WHEN** the final snapshot decides
- **THEN** the action passes — the missing first snapshot was verdict
  data, not a snapshot error

#### Scenario: a transient wrong type corrected within the deadline passes

- **GIVEN** a redis target declaring `type: hash` for a key that is a
  string on the first snapshot and is rewritten as a hash before the
  deadline
- **WHEN** the final snapshot decides
- **THEN** the action passes — the transient type mismatch was verdict
  data, not a snapshot error

#### Scenario: wrong type at expiry is a validation mismatch

- **GIVEN** a key holding a string and a redis target declaring
  `type: hash`
- **WHEN** the final snapshot decides
- **THEN** the action fails as a validation mismatch naming the declared
  type `hash` and the observed type `string`, and the value is not
  projected

#### Scenario: a mutated key is observed as one coherent snapshot

- **GIVEN** a key whose value and TTL a route mutates between snapshots
- **WHEN** a snapshot runs
- **THEN** the observed type, payload, and TTL come from the same atomic
  script execution — no `TYPE`/read/`PTTL` split is observable

#### Scenario: a non-utf8 cell fails closed by column and ordinal

- **GIVEN** a bulk string reply whose bytes are not valid UTF-8
- **WHEN** the projection walks that cell
- **THEN** the action fails naming the schema column and the row ordinal
  — never the member or field identifier, and never a lossy replacement

#### Scenario: secret hash fields and set members never reach diagnostics

- **GIVEN** a hash whose field name is a sentinel secret and a set whose
  member is a sentinel secret, each under a failing assertion
- **WHEN** the action fails
- **THEN** the diagnostic contains neither sentinel — only schema column
  names and row ordinals

#### Scenario: an unsupported reply kind fails closed by column and ordinal

- **GIVEN** a reply kind outside the value law for the declared type
- **WHEN** the projection walks that reply
- **THEN** the action fails naming the schema column and the row ordinal —
  never a silent null

#### Scenario: a wrong-arity reply fails closed by column and ordinal

- **GIVEN** a hash reply with an odd number of field and value elements
- **WHEN** the projection walks that reply
- **THEN** the action fails naming the schema column and the row ordinal,
  with no actual member or field identifier

#### Scenario: integral sorted-set scores normalize to integers

- **GIVEN** a sorted set whose Redis score spelling is `2` or `2.0`
- **WHEN** the validate declares `type: zset` and `rows: [["alice", 2]]`
- **THEN** the action passes — the finite integral score is emitted as the
  JSON integer `2`

#### Scenario: non-integral sorted-set scores match as floats

- **GIVEN** a sorted set whose Redis score is `1.5`
- **WHEN** the validate declares `type: zset` and
  `rows: [["alice", 1.5]]`
- **THEN** the action passes

#### Scenario: the i64 lower bound score is accepted as an integer

- **GIVEN** a sorted set whose Redis score is `-9223372036854775808`
  (`-2^63`, the inclusive lower bound)
- **WHEN** the validate declares `type: zset` and
  `rows: [["alice", -9223372036854775808]]`
- **THEN** the action passes — the range is checked before conversion and
  the value is exactly representable

#### Scenario: an integral score at +2^63 fails closed as apparatus

- **GIVEN** a sorted set whose Redis score is `9223372036854775808`
  (`+2^63`, the exclusive upper bound)
- **WHEN** the projection walks that score
- **THEN** the action fails closed as an apparatus error, and no
  saturating cast to `i64` occurs

#### Scenario: a large integral score fails closed as apparatus

- **GIVEN** a sorted set whose Redis score is `1e20`
- **WHEN** the projection walks that score
- **THEN** the action fails closed as an apparatus error, never emitting a
  wrapped or saturated integer

#### Scenario: ttl atLeast passes within bound

- **GIVEN** a key with 60 seconds of remaining TTL and a redis target
  declaring `ttl: {atLeast: 30s}`
- **WHEN** the action executes
- **THEN** the action passes

#### Scenario: ttl atMost fails above bound

- **GIVEN** a key with 60 seconds of remaining TTL and a redis target
  declaring `ttl: {atMost: 30s}`
- **WHEN** the action executes
- **THEN** the action fails as a validation mismatch naming the bound and
  the observed TTL, and contains no value

#### Scenario: persistent key fails a declared ttl bound

- **GIVEN** a key with no expiry and a redis target declaring
  `ttl: {atLeast: 1s}`
- **WHEN** the action executes
- **THEN** the action fails as a validation mismatch — the key is
  persistent

#### Scenario: missing key fails a declared ttl bound

- **GIVEN** a redis target declaring a `ttl` bound for a key that does
  not exist
- **WHEN** the action executes
- **THEN** the action fails as a validation mismatch naming the key and
  the observed type `none`

#### Scenario: a zero remaining ttl satisfies atMost but not atLeast or Range

- **GIVEN** a key whose `PTTL` reply is `0` (it expires within the next
  millisecond)
- **WHEN** a redis target declares `ttl: {atLeast: 1ms}`
- **THEN** the action fails as a validation mismatch; with
  `ttl: {atMost: 1ms}` the same key passes, and with a `Range` such as
  `ttl: {atLeast: 1ms, atMost: 60s}` it also fails — no legal bound is
  zero

#### Scenario: ttl mismatch detail includes the observed TTL status

- **GIVEN** a failing `ttl` assertion, on a persistent key and on an
  expiring key
- **WHEN** the action fails
- **THEN** the detail names the datasource, the key, and the rendered
  bound, plus the observed remaining milliseconds (expiring) or the
  persistent/missing status, and contains no value or identifier

#### Scenario: an unknown negative PTTL fails closed

- **GIVEN** a malformed `PTTL` reply of `-3`
- **WHEN** the snapshot interprets it
- **THEN** the action fails closed as an apparatus error, and never
  treats it as a remaining TTL

#### Scenario: ttl is decided at the deadline's final snapshot

- **GIVEN** a key whose TTL passes the bound on an early snapshot and
  fails it before the deadline
- **WHEN** the deadline expires
- **THEN** the final snapshot decides and the action fails — TTL never
  settles early

#### Scenario: deadline poll passes when state settles in window

- **GIVEN** a key a running route writes within the deadline
- **WHEN** the validate declares a `deadline` and the rows the route
  will write
- **THEN** the final snapshot at expiry matches and the action passes

#### Scenario: no early settle — a matching snapshot is not proof

- **GIVEN** a key present at the first poll snapshot and deleted before
  the deadline, with a `rows` expectation and a `deadline`
- **WHEN** the deadline expires
- **THEN** the final snapshot decides and the action fails as a
  validation mismatch

#### Scenario: ceiling breach fails immediately

- **GIVEN** a set key with two members and `expectation: {atMost: 1}`
  with a deadline
- **WHEN** the first snapshot reads two members
- **THEN** the action fails immediately without waiting the deadline

#### Scenario: unknown datasource names the redis validation label

- **GIVEN** a redis target naming datasource `missing` and a boot whose
  catalog has no `missing`
- **WHEN** the action executes
- **THEN** the failure is apparatus-class and its message reads
  `redis validation: unknown datasource 'missing'`

#### Scenario: mismatch detail elides values and db_url

- **GIVEN** a failing redis assertion against a datasource whose
  `db_url` embeds a credential
- **WHEN** the action fails
- **THEN** the detail names the datasource, the key, the declared and
  observed types, the expected and actual row counts, and the schema
  column names in projection order, and contains neither the `db_url` nor
  any actual value, member, or field identifier

#### Scenario: driver error is sanitized

- **GIVEN** a redis read that fails at execution with a driver error
  carrying the resolved URL
- **WHEN** the action executes
- **THEN** the failure carries the datasource name, the key, and
  ADR-0051-sanitized driver error text, and never the resolved `db_url`

#### Scenario: feature off fails naming the gate

- **GIVEN** a document declaring a validate redis target, built without
  the `redis` feature
- **WHEN** the action runs
- **THEN** the action fails naming the `redis` feature

#### Scenario: no catalog fails closed

- **GIVEN** a validate redis action run through the single-action loop
  (no booted catalog)
- **WHEN** the action runs
- **THEN** the action fails closed naming the missing catalog

#### Scenario: single catalog invariant

- **GIVEN** a booted scenario with a configured redis datasource and a
  redis target
- **WHEN** the executor resolves the connection handle
- **THEN** the handle is the one the composition root's catalog built for
  that name — no second client or catalog is constructed

#### Scenario: redis connection handle is drop-scoped, not close-scoped

- **GIVEN** a first document boot that read a redis datasource, whose
  boot-owned catalog and context are dropped at boot scope end
- **WHEN** a second document boots the same datasource alias in the same
  process
- **THEN** the second boot resolves a fresh handle through a new catalog;
  the factory's no-op close did not release the first handle, and durable
  key state persists as the document author's clean-first responsibility

### Requirement: Absence assertion

The scenario tier SHALL provide an explicit absence assertion: an `{absent: null}` matcher key on a `lastReceived` validate target that carries a `select` field. The `select` field SHALL project the last received message through the extract selector grammar (`headers.<name>` ASCII-case-insensitively, `body.<path>` dotted). The absent matcher SHALL pass exactly when the projection resolves to nothing, and SHALL fail otherwise with a mismatch naming the selector and the fact that a value was observed — the kind only (for example `present (string)`), never the value's content, because an absence diagnostic is a leak diagnostic and scenario output is shared. The absence claim is path-scoped: it proves the selected path resolves to nothing, not that the whole message part is absent. The `receive.extract` behavior SHALL NOT change: an extract whose source is absent keeps failing the scenario.

The loader SHALL reject at load time, each naming the action index: a `select` whose head is not `headers` or `body`, a `select` without a non-empty sub-path, a `select` paired with any expectation other than `absent`, an `absent` matcher on any target other than `lastReceived`, an `absent` matcher on a `lastReceived` target without `select`, an `absent` matcher with a non-null payload, and an `absent` matcher in every other grammar position that reuses the expectation parser — `send.expectReply`, partner `requests` body expectations, and sql/surreal/redis row cells. A misspelled selector head SHALL therefore fail loudly at load, never as a vacuous pass. A misspelled header name or body path under a valid head is indistinguishable from absence and SHALL pass the absent matcher; the documentation SHALL state this limit and recommend a positive control.

#### Scenario: absent header is assertable

- **GIVEN** a scenario whose route responds without a header named `X-Internal-Token`
- **WHEN** the document validates `lastReceived` on the receive endpoint with `select: headers.X-Internal-Token` and `{absent: null}`
- **WHEN** the scenario runs
- **THEN** the validate passes

#### Scenario: present header fails the absent matcher without disclosing the value

- **GIVEN** a scenario whose route responds with header `X-Internal-Token: s3cr3t`
- **WHEN** the document validates `lastReceived` with `select: headers.X-Internal-Token` and `{absent: null}`
- **THEN** the validate fails with a mismatch naming the selector and the observed kind, and the failure text does not contain `s3cr3t`

#### Scenario: header carrying a null value fails the absent matcher

- **GIVEN** a message whose header map contains `X-Flag` mapped to null
- **WHEN** the absent matcher projects `headers.X-Flag`
- **THEN** the matcher fails, and an extract of `headers.X-Flag` into a variable followed by a `variable` validate with `equals: null` passes

#### Scenario: body leaf carrying null fails the absent matcher

- **GIVEN** a message whose body is `{"receiptId": null}`
- **WHEN** the absent matcher projects `body.receiptId`
- **THEN** the matcher fails (the path resolves to a null value; it is present-null, not absent)

#### Scenario: misspelled selector head is a load error

- **GIVEN** a validate declaring `select: header.X-Internal-Token` (unknown head)
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming the action index and the selector

#### Scenario: bare or scalar select head is a load error

- **GIVEN** a validate declaring `select: body`, `select: headers`, or `select: status`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 explaining that the head always resolves and cannot prove absence

#### Scenario: absent outside lastReceived-with-select is a load error

- **GIVEN** a validate declaring `{absent: null}` on a `variable`, `partner`, `sql`, `surreal`, or `redis` target, or on a `lastReceived` target without `select`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming the action index and the restriction

#### Scenario: select paired with a non-absent expectation is a load error

- **GIVEN** a validate declaring `select: headers.X` with `expectation: {equals: "v"}`
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming the restriction that `select` exists solely for absence assertions

#### Scenario: absent response body path is assertable

- **GIVEN** a scenario whose route responds with a null (empty) body
- **WHEN** the document validates `lastReceived` with `select: body.receiptId` and `{absent: null}`
- **THEN** the validate passes

#### Scenario: absent matcher on an endpoint with no received message fails

- **GIVEN** a validate declaring `select: headers.X` with `{absent: null}` on an endpoint that has not received any message
- **WHEN** the action runs
- **THEN** the validate fails with the existing "no message has been received" error; absence never passes on a missing subject

#### Scenario: absent in expectReply, partner body, or row cell is a load error

- **GIVEN** a document declaring `{absent: null}` as a `send.expectReply` expectation, inside a partner `requests` body expectation, or as a sql/surreal/redis row cell
- **WHEN** the document loads
- **THEN** the load fails with exit 2 naming the action index and the restriction

#### Scenario: literal absent string stays a literal equals

- **GIVEN** a validate declaring the bare string expectation `absent`
- **WHEN** the document loads and the subject equals the literal string `absent`
- **THEN** the expectation behaves as `equals "absent"`, not as the absence matcher

#### Scenario: extract keeps failing on an absent source

- **GIVEN** a receive action extracting `headers.X-Internal-Token` when the header is absent
- **WHEN** the action runs
- **THEN** the scenario fails with the unchanged "resolved to nothing" failure naming the selector and variable

### Requirement: Scenario console SQLx verbosity

When the scenario harness owns the tracing subscriber, its console formatter SHALL emit SQLx events at INFO and higher severities.
It SHALL omit SQLx DEBUG and TRACE events from the console.
Other targets SHALL retain their existing TRACE-through-ERROR console output.
The harness SHALL apply this filter only to the formatter and SHALL preserve every event in the capture layer.
It SHALL NOT introduce an ambient configuration read for this policy.

#### Scenario: ordinary SQL statements do not reach the console

- **GIVEN** a SQL prepare action that emits SQLx DEBUG statement events
- **WHEN** `camel test` runs the document
- **THEN** the action succeeds and the console omits those statement events

#### Scenario: filtered SQL events still reach log assertions

- **GIVEN** a SQL action, `logs.noLevelAbove: trace`, and ambient `RUST_LOG=off`
- **WHEN** SQLx emits a DEBUG query event during the action
- **THEN** the document fails with a logs verdict naming `DEBUG sqlx::query`
- **AND** the console formatter omits the raw SQL statement

#### Scenario: warning events remain visible

- **GIVEN** a SQLx event at WARN severity
- **WHEN** the scenario harness receives it
- **THEN** the event remains eligible for console output and captured assertions

### Requirement: SQL scenario action labels

The CLI SHALL label a SQL prepare action as `scenario[i] sql`, where `i` is its zero-based scenario index.

#### Scenario: SQL preparation has a specific result row

- **WHEN** the first action prepares SQL state and the second action validates that state
- **THEN** their result rows are `scenario[0] sql` and `scenario[1] validate`

### Requirement: Document teardown with finally

A scenario document MAY declare a document-level `finally:` key, sibling of `scenario:`,
carrying an ordered teardown action list. The allowed set is exactly: `sleep`, `sql`,
`surreal`, the `redis` delete prepare action, and the `redis` `unlinkPrefix`
teardown action (namespace-scoped pattern delete, bd rc-ql8eq; grammar under
its own requirement). A `send`, `receive`, or `validate` entry
in `finally:` SHALL fail at load with a `doc-validation` error naming the action key and
the `finally:` position. A declared-but-empty `finally:` list SHALL fail at load, mirroring
the empty-`prepare` law. A document without the key SHALL behave exactly as before. Grammar
validation of `finally:` entries SHALL run before the feature demand gate (the `sql:`
precedent): a featureless build reports the grammar error for a malformed entry and the
named demand-gate error for a valid one.

Teardown SHALL run after the scenario verdict is fixed, before the report finalises, on
BOTH verdict paths. Each item SHALL run inside panic containment at the document boundary:
a panicking item SHALL be reported as the apparatus class `teardown-failure` (exit 2) and
SHALL NOT abort the process; the next item and the next document still run. A teardown
failure SHALL be recorded as `teardown-failure` after the recorded verdict and SHALL NEVER
mask or rewrite it: a passed scenario stays a pass with a `teardown-failure` record; a
failed scenario keeps its verdict-class failure. When teardown and boot shutdown both
fail, both records SHALL render.

The document outcome SHALL record an execution-order trace: one event per completed
scenario action, the verdict-fixed marker when a pass verdict is fixed, the logs-evaluated
marker after the logs evaluation, and one event per completed teardown item, strictly in
execution order. A failed scenario SHALL record no verdict-fixed marker.

#### Scenario: finally key parses and accepts prepare actions

- **GIVEN** a document whose `finally:` carries a `redis` del action and a `sleep` action
- **WHEN** the document loads
- **THEN** both entries parse and the document loads

#### Scenario: finally rejects a verdict action at load

- **GIVEN** a document whose `finally:` contains a `send` action
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming `send` and the `finally:` position

#### Scenario: finally is optional

- **GIVEN** a document without a `finally:` key
- **WHEN** the scenario runs
- **THEN** behavior is unchanged from the current runner

#### Scenario: declared-but-empty finally list is a load error

- **GIVEN** a document declaring `finally: []`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming `finally`

#### Scenario: finally runs after the scenario verdict

- **GIVEN** a passing scenario with two `finally:` items
- **WHEN** the scenario runs
- **THEN** the recorded trace reads verdict-fixed after the last action event and teardown
  events after it, in declared order

#### Scenario: finally failure does not mask a pass

- **GIVEN** a passing scenario whose single `finally:` item fails
- **WHEN** the run reports
- **THEN** the verdict stays recorded and a `teardown-failure` record renders after it,
  with exit 2

#### Scenario: finally panic is contained and reported

- **GIVEN** a `finally:` item that panics
- **WHEN** the teardown runs
- **THEN** the panic is reported as `teardown-failure` and the runner still executes the
  next document

#### Scenario: finally runs when the scenario fails

- **GIVEN** a scenario whose `validate` action asserts a variable target with an
  expectation no extract ever satisfies
- **WHEN** the scenario fails its verdict
- **THEN** every `finally:` item still runs after the failure and the recorded trace
  carries no verdict-fixed marker

#### Scenario: grammar validation precedes the demand gate

- **GIVEN** a build without the `sql` feature and a document whose `finally:` carries a
  malformed `sql:` entry
- **WHEN** the document loads
- **THEN** the load fails with the grammar error naming the `finally:` position, not the
  demand-gate error

#### Scenario: teardown failure and shutdown failure both render

- **GIVEN** a scenario whose `finally:` item fails and whose boot shutdown also fails
- **WHEN** the run reports
- **THEN** the `teardown-failure` record renders first and the `shutdown-failure` record
  renders after it, both apparatus-class

#### Scenario: finally accepts an unlinkPrefix entry

- **GIVEN** a document declaring a namespace and whose `finally:` carries a valid
  `unlinkPrefix` entry
- **WHEN** the document loads
- **THEN** the entry parses and the document loads

### Requirement: Redis delete prepare action

The scenario grammar SHALL accept a delete-only redis prepare action under the key
`redis: {datasource: <name>, del: [<keys>...]}`, in BOTH the `scenario:` list and the
`finally:` list. The `datasource` SHALL be a configured datasource name and every key
SHALL be a document-authored literal; neither is env-interpolated (the identifier law).
The `del` list SHALL be non-empty. A key containing a glob metacharacter (`* ? [ ] { }`)
SHALL fail at load naming the key. The action MUST be visibly distinct from the `validate`
redis target grammar (`datasource/key/type/ttl`): the prepare form carries `datasource` and
`del`. There SHALL be no `FLUSHDB`, no `FLUSHALL`, no pattern delete of authored keys, and
no generic command runner; the only pattern-shaped delete is the namespace-scoped
`unlinkPrefix` teardown exception (its own requirement, finally-only).

Load-time grammar rules SHALL run in every build before the `redis` demand gate (the
`sql:` precedent); when the feature is off, a valid entry SHALL fail at load with a named
demand-gate error, and a directly-constructed document SHALL fail closed at action time.

Execution (feature `redis`) SHALL resolve the datasource through the same
`DatasourceCatalog` the booted composition root built (one datasource name, one connection
handle; the executor SHALL NOT construct its own), SHALL issue one `DEL` over the literal
keys, and SHALL treat missing keys as success. A driver error SHALL surface as an
apparatus-class failure carrying the datasource name and ADR-0051-sanitized driver text,
with the resolved URL redacted. The boot selection scan SHALL route a document whose
`scenario:` or `finally:` needs the catalog (including this action) to the full boot.

#### Scenario: finally redis del removes exactly the listed keys

- **GIVEN** a document whose `finally:` carries a redis del action listing key `k1`
- **WHEN** the teardown runs against the catalog datasource with keys `k1` and `sentinel`
  seeded
- **THEN** `k1` is gone and `sentinel` is untouched

#### Scenario: redis del rejects a pattern key

- **GIVEN** a redis del action whose `del` list contains `orders:*`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the key and the metacharacter

#### Scenario: empty del list is a load error

- **GIVEN** a redis del action with `del: []`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the action

#### Scenario: redis del in the scenario list selects the full boot

- **GIVEN** a document whose only action is a redis del (no wired endpoints, no validate
  target)
- **WHEN** `camel test` selects the execution path
- **THEN** the document boots with the datasource catalog, not the smoke path

### Requirement: Document namespaces

<!-- openspec-scenario-ops
renamed: bindVar colliding with env is a load error -> bindVar colliding with a reserved name is a load error
-->

A scenario document MAY declare a top-level `namespaces:` list of
`{bindVar: NAME, base: BASE}` entries. The harness SHALL mint one namespace
value per entry per document with the fixed grammar
`BASE "~it~" RUN "~" ORD "~"`, where `BASE` matches
`[A-Za-z0-9][A-Za-z0-9_-]{0,31}`, `RUN` is four bytes from the
OS CSPRNG rendered as exactly eight lowercase hex characters, generated
once per `camel test` invocation and shared by every document of that run
(never derived from time, pid, or hostname), and `ORD`
is the 1-based zero-padded four-digit index of the document in the
deterministic sorted discovered-document list, before every filter (tier,
name, or explicit-set). An example
mint is `112~it~3f9a1c0e~0007~`; the maximum length is 50 bytes. The set of
minted values SHALL be prefix-free by two independent guarantees — the
trailing `~` terminator and the fixed-width zero-padded fields — and both
guarantees are load-bearing: no minted value is a prefix of another, so the
prefix of document 10's value never matches document 100's keys.

At load, the parser SHALL reject, with `doc-validation` errors naming the
offending entry: a `bindVar` duplicate within the document, a `base`
duplicate within the document (two entries with the same base would mint
identical values), a `base` outside the `BASE` grammar, and a `bindVar`
colliding with any document `env:` key, `envPassthrough` name, partner
`bindVar` (checked in both directions), or the inbound listener's
`bindVar`. A collision reported under the `namespaces[i]:` position SHALL
name the reserved source kind (env key, `envPassthrough` name, or inbound
`bindVar`) alongside the colliding key; a partner `bindVar` collision is
reported by the action-indexed walk below and names the endpoint. More
than 9999 discovered documents
in one invocation SHALL be a load error. The minted value SHALL bind in the
harness-provisioned layer of the layered environment — the same layer as
partner `bindVar` values — so `${env:NAME}` resolves to it with harness
precedence and the reserved-key rule keeps `NAME` out of the document env
map. Namespace grammar, validation, and minting SHALL run in every build
(no feature gate); they are harness-side and touch no datasource.

`namespaces:`-section load errors SHALL render under the
`doc-validation: namespaces[i]:` position prefix — never under the
`scenario[i]:` prefix, which names a failing scenario action. The
partner-vs-namespace walk remains action-indexed: an endpoint whose
`bindVar` shadows a declared namespace renders `scenario[i]:` because the
action is the offender.

#### Scenario: mint is prefix-free across documents 10 and 100

- **GIVEN** the same run id and base, with ordinals 10 and 100
- **WHEN** the harness mints both values
- **THEN** neither literal string is a prefix of the other

#### Scenario: namespace is minted per document and visible to env

- **GIVEN** one document declaring a `namespaces:` entry
- **WHEN** the harness runs an invocation with two scenario documents
- **THEN** each document's mint differs, matches the grammar, and
  `${env:NAME}` resolves to that document's mint in the harness layer

#### Scenario: run id is per invocation and shared

- **GIVEN** one `camel test` invocation over several documents
- **WHEN** every document's namespace is minted
- **THEN** the run segment is 8 lowercase hex and identical across all of
  them

#### Scenario: duplicate bindVar or base is a load error

- **GIVEN** a document whose `namespaces:` declares two entries with the
  same `bindVar`, or two entries with the same `base`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `namespaces[i]:`
  position prefix, naming the duplicated field, the offending value, and
  the entry

#### Scenario: bindVar colliding with a reserved name is a load error

- **GIVEN** a document whose `namespaces:` declares a `bindVar` equal to a
  document `env:` key or an `envPassthrough` name
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `namespaces[i]:`
  position prefix, naming the colliding key and the reserved source kind

#### Scenario: partner bindVar shadowing a namespace renders the action position

- **GIVEN** a document whose send/receive endpoint declares a `bindVar`
  equal to a declared namespace `bindVar` (either declaration order)
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `scenario[i]:`
  position prefix, naming the offending endpoint and the collision

#### Scenario: bindVar colliding with the inbound listener is a load error

- **GIVEN** a document (built with the `http` feature, the demand gate that
  admits an `inbound:` declaration) whose `inbound:` `bindVar` and
  `namespaces:` `bindVar` are equal
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` under the `namespaces[i]:`
  position prefix naming the colliding key and the `inbound bindVar`
  reserved source

#### Scenario: namespace errors never render the scenario position

- **GIVEN** a document whose `namespaces:` section fails load validation
  (grammar, duplicate, or a reservation against an env key, an
  `envPassthrough` name, or the inbound `bindVar`)
- **WHEN** the error renders
- **THEN** the message carries the `doc-validation: namespaces[i]:` prefix
  and contains no `scenario[` fragment

#### Scenario: ordinal is zero-padded and bounded

- **GIVEN** documents at ordinal positions 3 and 10000 of one invocation
- **WHEN** the mints render
- **THEN** ordinal 3 renders `0003`, and the 10000th document is a load
  error because more than 9999 documents were discovered

### Requirement: Redis unlinkPrefix teardown action

The scenario grammar SHALL accept a namespace-scoped pattern delete under
the existing `redis:` action key as
`redis: {datasource: <name>, unlinkPrefix: "<template>"}`, in the
`finally:` list ONLY; an `unlinkPrefix` entry in the `scenario:` list SHALL
fail at load with a `doc-validation` error naming the action and its
position. A raw `redis:` action item SHALL carry exactly one of `del` or
`unlinkPrefix`, never both; a malformed or absent namespace declaration
SHALL keep the load error named. The `unlinkPrefix` template SHALL be
exactly `${env:NAME}` plus an optional literal suffix, where `NAME` SHALL
be one of the same document's declared namespace `bindVar`s. A template
carrying a `:-default`, a second `${`, an unknown or undeclared `NAME`, or
a suffix containing a Redis glob metacharacter (`* ? [ ] \ ^`) SHALL fail
at load. The `datasource` keeps the identifier law (a configured datasource
name, never env-interpolated). Load-time grammar rules SHALL run in every
build before the `redis` demand gate (the `sql:` precedent); when the
feature is off, a valid entry SHALL fail at load with a named demand-gate
error. The boot selection scan SHALL count an `unlinkPrefix` entry as a
redis action. The general pattern-delete ban outside this exception, and
`KEYS`, `FLUSHDB`, `FLUSHALL`, and generic command runners, remain
forbidden; the `del` contract is unchanged.

#### Scenario: unlinkPrefix requires a declared binding

- **GIVEN** documents whose `unlinkPrefix` templates are a literal prefix,
  a `${env:DOCUMENT_ENV_KEY}` value, a `${env:NS:-default}` default, and an
  unknown `${env:NOT_DECLARED}` name respectively
- **WHEN** each document loads
- **THEN** every load fails `doc-validation` naming the template defect

#### Scenario: unlinkPrefix is rejected outside finally

- **GIVEN** a document whose `scenario:` list carries an `unlinkPrefix`
  entry
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming `unlinkPrefix` and the
  scenario position

#### Scenario: unlinkPrefix rejects glob metacharacters in the suffix

- **GIVEN** an `unlinkPrefix` template `${env:ns}orders:*`
- **WHEN** the document loads
- **THEN** the load fails `doc-validation` naming the suffix and the
  metacharacter

#### Scenario: unlinkPrefix selects the full boot

- **GIVEN** a document whose only teardown is an `unlinkPrefix` entry
- **WHEN** `camel test` selects the execution path
- **THEN** the document boots with the datasource catalog, not the smoke
  path

### Requirement: unlinkPrefix runtime deletion scope

At run time (feature `redis`) the executor SHALL resolve the template's
`NAME` from the harness-minted namespace layer ONLY — never the merged
environment, document env, or ambient values. It SHALL re-check that the
resolved value matches the mint grammar AND is byte-equal to the value
minted for this document, and SHALL fail without issuing any SCAN when
either check fails. It SHALL build the SCAN MATCH pattern as the escaped
concatenation of the namespace value and suffix followed by exactly one
unescaped `*`, and SHALL scan with `COUNT 500` (a hint — a reply may carry
more keys). The executor SHALL validate the ENTIRE scan reply with
byte-exact `starts_with(namespace || suffix)` BEFORE any UNLINK chunk
executes; if any key in the reply fails the check — including a key beyond
the first 500 entries — the batch SHALL fail as an infrastructure failure
and NOTHING from that reply SHALL be unlinked. It
SHALL UNLINK in batches of at most 500 keys inside a 10-second deadline and
a 100 000-key cap; a deadline or cap breach, or an unaligned scan result,
SHALL be reported under the existing `teardown-failure` apparatus class
with the reason and the number of keys deleted so far — no new failure
class. Cluster datasources SHALL be refused (at load when the config says
cluster, otherwise at run time). Keys outside the namespace SHALL survive.

#### Scenario: unlinkPrefix deletes only under the namespace

- **GIVEN** a document with an `unlinkPrefix` teardown, with keys seeded
  under the document's namespace and an out-of-namespace sentinel whose
  name differs from a namespace key only after the ordinal segment
- **WHEN** the teardown runs
- **THEN** every in-namespace key is gone and the sentinel survives

#### Scenario: unaligned scan result stops the batch

- **GIVEN** a scan result containing a key that does not byte-prefix-match
  the namespace-plus-suffix
- **WHEN** the executor classifies the batch
- **THEN** the batch fails with an infrastructure failure and none of its
  keys are unlinked

#### Scenario: violating key beyond the first 500 entries still refuses the reply

- **GIVEN** a scan reply whose violating key appears after the first 500
  entries
- **WHEN** the executor validates the full reply
- **THEN** no UNLINK chunk executes and the failure names the violating
  position

#### Scenario: deadline and cap report teardown failure

- **GIVEN** an executor run whose limits (deadline, key cap) are exceeded
- **WHEN** the breach is detected
- **THEN** the failure renders as `teardown-failure` carrying the reason
  and the number of keys deleted so far
