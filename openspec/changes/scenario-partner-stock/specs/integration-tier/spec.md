## MODIFIED Requirements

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
