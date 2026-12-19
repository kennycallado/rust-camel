## ADDED Requirements

### Requirement: Unit-tier input body delivery

The unit tier SHALL deliver `inputs[].body` to the target `direct:` endpoint
preserving its declared form: a string body SHALL arrive as text carrying
exactly the declared characters; an object or array body SHALL arrive as JSON
carrying the declared structure; an absent body SHALL arrive empty. No input
body form SHALL be silently replaced with an empty body.

#### Scenario: map body arrives as JSON

- **Given** a unit-tier document whose input declares `body: {a: 1}` and whose route sends to a `mock:` endpoint with `bodies: [{equals: {a: 1}}]`
- **When** `camel test` executes the document
- **Then** the mock receives the declared structure as JSON, the `equals` matcher matches, and the document exits with code 0

#### Scenario: array body arrives as JSON

- **Given** a unit-tier document whose input declares `body: [1, 2]` and whose expectation asserts `equals: [1, 2]`
- **When** `camel test` executes the document
- **Then** the mock receives the declared array as JSON, the matcher matches, and the document exits with code 0

#### Scenario: string body arrives unchanged

- **Given** a unit-tier document whose input declares `body: "x"`
- **When** `camel test` executes the document
- **Then** the route observes the body as the text `x` with no serialization added

#### Scenario: absent body arrives empty

- **Given** a unit-tier document whose input declares no `body`
- **When** `camel test` executes the document with the expectation `bodies: [{exists: null}]`
- **Then** the `exists` matcher fails because the received body is empty, the document reports FAIL, and the exit code is 1

### Requirement: Body matcher shape mismatch diagnostics

This requirement is an explicit, scoped exception to the byte-identical
diagnostics rule of the "shared matcher algebra consumption" requirement: an
`equals` body matcher whose expected payload variant differs from the received
body variant (for example a text payload against a received JSON body) SHALL
fail as an assertion failure whose message carries a shape note naming the
mismatch — `body is JSON, expected text` when the expected body is text and the
received body is JSON, `body is text, expected JSON` for the reverse, and the
static fallback note `body variant differs from expected` for every other
cross-variant pair (including `Body::Bytes`, `Body::Xml`, `Body::Empty`, and
`Body::Stream`) — on the
ordered endpoint-assertion path and on the `expectReply` assertion path. An
equal-variant value mismatch SHALL keep rendering through the matcher `Display`
with no shape note. Matcher evaluation semantics SHALL NOT change: a variant
mismatch is and stays a non-match; the note renders only after the matcher
fails. All other matchers, the `anyOrder` diagnostic path, and every
non-`equals` diagnostic SHALL stay byte-identical to the pre-change behavior.

#### Scenario: equals text payload against JSON body names the shape mismatch

- **Given** a unit-tier document whose input declares `body: {a: 1}` and whose expectation asserts `bodies: [{equals: '{"a":1}'}]`
- **When** `camel test` executes the document
- **Then** the endpoint reports FAIL and the failure message contains `body is JSON, expected text`, and the process exits with code 1

#### Scenario: reply text equals against JSON reply names the shape mismatch

- **Given** a unit-tier document whose input declares `body: {a: 1}` and `expectReply: {body: '{"a":1}'}`
- **When** `camel test` executes the document
- **Then** the reply row reports FAIL and the failure message contains `body is JSON, expected text`, and the process exits with code 1

#### Scenario: equals JSON payload against text body names the shape mismatch

- **Given** a unit-tier document whose input declares `body: "x"` and whose expectation asserts `bodies: [{equals: {other: 1}}]`
- **When** `camel test` executes the document
- **Then** the endpoint reports FAIL and the failure message contains `body is text, expected JSON`, and the process exits with code 1

#### Scenario: equal-variant value mismatch renders without a shape note

- **Given** a unit-tier document whose input declares `body: {a: 1}` and whose expectation asserts `bodies: [{equals: {a: 2}}]`
- **When** `camel test` executes the document
- **Then** the endpoint reports FAIL naming the `equals` matcher and the received body with neither shape note in the message, and the process exits with code 1
