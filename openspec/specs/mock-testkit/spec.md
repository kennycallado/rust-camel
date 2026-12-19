# mock-testkit Specification

## Purpose
The `camel test` declarative test runner. It parses `.test.yaml` documents,
boots one in-process context per document, delivers inputs, evaluates mock and
matcher expectations with settling, and reports through exit codes, an
optional JUnit XML file, filters, and a document env layer.
## Requirements
### Requirement: Declarative test document parsing

`camel test` SHALL accept one or more test documents (reserved suffix
predicate `camel_dsl::discovery::is_test_document`: `*.test.yaml`, with
`*.test.yml` as an alias of the same format). A test
document SHALL contain exactly one route source: `routeFiles` (paths to
route YAML files, resolved relative to the test document's directory),
`routeFilesFromRoot` (paths resolved against the nearest ancestor
`Camel.toml` directory), or inline `routes` (same schema as route files).
A document SHALL contain exactly one vocabulary: either the unit-tier
vocabulary (`inputs`, `expects`, `intercepts`) or the integration-tier
vocabulary (`scenario`, per the integration-tier spec). A document mixing
both vocabularies SHALL be rejected as `doc-validation`.
A unit-tier document MAY contain optional `inputs` (each input MAY declare an optional
`expectReply` block, see Reply capture and assertion) and SHALL contain a
mandatory non-empty `expects` map keyed by mock endpoint name — except that
a unit-tier document MAY omit `expects` (or leave it empty) when at least one input
declares `expectReply`, or when the document declares `expectFailure` (per the failure
expectation requirement); a unit-tier document with none of endpoint expectations, any
`expectReply`, or `expectFailure` SHALL be rejected. A unit-tier document MAY contain an
optional `intercepts` map keyed by real endpoint URI (any scheme except `mock:`),
where each key is used verbatim (no trimming or normalization; query
parameters are significant and participate in exact matching) and each value
carries exactly one action: `skipTo` (a `mock:` URI with a non-empty
endpoint path that replaces the send before component resolution) or
`divertCopyTo` (a `mock:` URI with a non-empty endpoint path that
receives a copy while the real send continues). Documents declaring
two or three route sources, or none, SHALL be rejected. Unknown fields
SHALL be rejected, including inside intercept action objects. A scenario
document MAY contain an optional `env` map and an optional ambient
passthrough allowlist, per the integration-tier spec.

Matcher grammar. Body matcher keys: `equals`, `regex`, `contains`,
`startsWith`, `endsWith`, `exists`, `jsonSubset`, `jsonSchema`. Header matcher keys:
`equals`, `regex`, `exists`. `exists` takes no argument (a `null` value).
`jsonSubset` SHALL be an object mapping and applies to bodies only; it is
a document error on a header value. `jsonSchema` SHALL be an object with a
required non-empty string `path` and an optional `type` (`json` or `yaml`)
and applies to bodies only; it is a document error on a header value; an
unknown field inside the object, a missing or empty `path`, a null or
non-string `type`, or an unknown `type` is a document error. Every `jsonSchema`
rejection SHALL name the document field and the key. The `path` SHALL be a
document-relative path, resolved against the unit test document's directory;
an absolute `path` SHALL be rejected at parse, naming the field, the key, and
the path (the absolute escape hatch of ADR-0100 covers `$ref` targets inside
the schema, not the matcher root path). Compilation uses the confined compiler
of the
`json-schema-validation` specification (ADR-0100) through
`SchemaSyntax::Auto`'s extension rule (`.yaml`/`.yml` are YAML, every other
extension is JSON) unless `type` overrides it, and SHALL happen once at
document load, never per assertion. The document SHALL fail closed at load,
naming the schema path, when the schema file is missing or unreadable, when a
`$ref` cannot be resolved, when the schema is invalid, or when `type` names an
unsupported schema language (`xsd`, `protobuf`) — the rejection SHALL name
the rejected value and the
supported set (json, yaml). An object whose sole key is
`predicate` SHALL be rejected with a message stating predicate matchers
are not supported, in every grammar position; in dual-grammar positions
(header values and `expectReply.body`), an object with multiple keys that
merely contains a `predicate` key is a literal value and parses
unchanged (in strict `bodies` entries, multi-key maps are rejected as
usual). Matchers SHALL be validated at
parse time: `regex` patterns SHALL compile, `jsonSchema` documents SHALL
compile their schema at load, and malformed values SHALL fail
parsing with exit code 2 naming the document field and the offending key.

`jsonSchema` matching. A received or replied body that is JSON (or text that
parses as JSON) and violates the schema SHALL fail the matcher (assertion
failure, exit 1); the failure
message SHALL carry the schema path and the first violation in the shape
`{message} at {instance_path}`. A body that is not JSON SHALL be a non-match,
not an error: the failure message SHALL carry the schema path and a note that
the body is not JSON, on the ordered expectation path, on the reply
assertion path, and — as a deterministic diagnostic candidate rendered with
the first unmatched body in receive order — on the anyOrder path, without
changing any matching semantics.

Matcher positions. `expects.bodies` list entries SHALL use strict matcher
syntax: a bare string is `equals` (exactly as before this change); a map
with exactly one recognized body matcher key is that matcher; any other
scalar, a bare array, or a map with zero, multiple, or unrecognized keys
is a document error (exit 2) stating body entries must be strings or
matcher maps, naming the key where present.

Header values (`expects.headers` and `expectReply.headers`) accepted any
JSON value before this change and SHALL keep that behavior: a bare scalar
or array, or an object that is not a single-recognized-key matcher map,
is a literal `equals` value compared structurally; a map whose sole key
is a recognized header matcher key (`equals`, `regex`, `exists`) is that
matcher. A sole `jsonSubset` key on a header value is a document error
stating `jsonSubset` applies to bodies only, a sole `jsonSchema` key on a
header value is a document error stating `jsonSchema` applies to bodies
only, and a sole `predicate` key
is rejected with the reserved-key message.

`expectReply.body` accepted strings and JSON structures before this
change, so it keeps both: every bare scalar (string, number, boolean,
null) and every array is a literal `equals` value; a JSON object with
exactly one recognized matcher key is that matcher; a JSON object whose
sole key is `predicate` is
rejected (exit 2); any other JSON object is a literal `equals` value
(structural equality), preserving the existing JSON-reply behavior.

#### Scenario: valid document with reference and expectations

- **Given** a test document with `routeFiles: [config/routes.yaml]` and `expects: {mock:result: {count: 3}}`
- **When** `camel test` parses the document
- **Then** parsing succeeds, `config/routes.yaml` resolves relative to the test document's directory, and one expectation set exists for endpoint `result`

#### Scenario: unknown field rejected

- **Given** a test document containing an unknown top-level field
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 and a message naming the unknown field

#### Scenario: empty expects rejected

- **Given** a test document with `expects: {}` or no `expects` key, no input declaring `expectReply`, and no `expectFailure` key
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating that `expects` is mandatory unless an input declares `expectReply` or the document declares `expectFailure`

#### Scenario: both routeFiles and routes rejected

- **Given** a test document containing both `routeFiles` and `routes`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating the route source keys are mutually exclusive and naming `routeFiles` and `routes`

#### Scenario: routeFilesFromRoot combined with another source rejected

- **Given** a test document containing `routeFilesFromRoot` together with `routeFiles`, with `routes`, or with both of the other keys
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating the route source keys are mutually exclusive and naming every present key

#### Scenario: no route source rejected

- **Given** a test document containing none of `routeFiles`, `routeFilesFromRoot`, or `routes`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating exactly one route source is required

#### Scenario: unsupported body scalar rejected

- **Given** an input whose `body` is a null, boolean, or number scalar
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating only string, object, and array bodies are supported

#### Scenario: settle out of range rejected

- **Given** a test document with `settle: 0ms` or `settle: 10s`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `settle` must satisfy `0 < settle <= 5s`

#### Scenario: intercepts with skipTo accepted

- **Given** a test document with `intercepts: {kafka:orders: {skipTo: mock:orders}}`
- **When** `camel test` parses the document
- **Then** parsing succeeds and one intercept rule exists mapping `kafka:orders` to a skip action targeting `mock:orders`

#### Scenario: intercepts with divertCopyTo accepted

- **Given** a test document with `intercepts: {seda:audit: {divertCopyTo: mock:audit}}`
- **When** `camel test` parses the document
- **Then** parsing succeeds and one intercept rule exists mapping `seda:audit` to a divert action targeting `mock:audit`

#### Scenario: intercept action with both keys rejected

- **Given** a test document with an intercept action containing both `skipTo` and `divertCopyTo`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating exactly one of `skipTo` or `divertCopyTo` is required

#### Scenario: intercept action with neither key rejected

- **Given** a test document with an empty intercept action `{}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating exactly one of `skipTo` or `divertCopyTo` is required

#### Scenario: non-mock intercept target rejected

- **Given** a test document with `intercepts: {kafka:orders: {skipTo: direct:orders}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the offending rule and target and stating intercept targets must start with `mock:`

#### Scenario: mock intercept source rejected

- **Given** a test document with `intercepts: {mock:a: {skipTo: mock:b}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the offending rule and stating intercept sources must not use `mock:`

#### Scenario: empty intercept source URI rejected

- **Given** a test document with `intercepts: {"": {skipTo: mock:orders}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the offending rule and stating the intercept source URI must not be empty

#### Scenario: intercept target with empty endpoint path rejected

- **Given** a test document with `intercepts: {kafka:orders: {skipTo: "mock:"}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the offending rule and stating the intercept target needs a mock endpoint name

#### Scenario: query parameters on an intercept source are significant

- **Given** a route sending to `kafka:orders?x=1` and a document whose only intercept key is `kafka:orders`
- **When** `camel test` executes the document
- **Then** no rule matches the send (exact URI matching), and the document fails at route load with an error naming `kafka` as unresolvable

#### Scenario: unknown intercept action field rejected

- **Given** a test document with an intercept action containing an unknown field such as `replaceWith`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 and a message naming the unknown field

#### Scenario: bare string body stays exact match

- **Given** a test document with `expects: {mock:result: {count: 1, bodies: ["plain"]}}`
- **When** `camel test` parses and executes the document against a body of `plain`
- **Then** parsing succeeds without matcher interpretation and the expectation passes exactly as before this change

#### Scenario: matcher map body accepted

- **Given** a test document with `expects: {mock:result: {count: 1, bodies: [{regex: "^order-[0-9]+$"}]}}`
- **When** `camel test` parses the document
- **Then** parsing succeeds and one body expectation carries a regex matcher

#### Scenario: matcher map header accepted

- **Given** a test document with `expects: {mock:result: {count: 1, headers: {X-Trace: {regex: "^[a-f0-9]{8}$"}}}}`
- **When** `camel test` parses the document
- **Then** parsing succeeds and the header expectation carries a regex matcher

#### Scenario: unknown matcher key rejected

- **Given** a test document with `expects: {mock:result: {count: 1, bodies: [{xpath: "//id"}]}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field (`bodies`) and the unrecognized key (`xpath`)

#### Scenario: reserved predicate key rejected

- **Given** a test document whose body expectation uses the sole key `predicate`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating predicate matchers are not supported

#### Scenario: multi-key object containing predicate stays literal

- **Given** a header value `{predicate: "raw", mode: "batch"}` (multiple keys)
- **When** `camel test` parses and executes the document against a received header equal to that object
- **Then** parsing succeeds without matcher interpretation and the header expectation passes by structural equality

#### Scenario: matcher map with wrong key count rejected

- **Given** a test document with a body expectation `{}` or `{regex: "a", contains: "b"}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating a matcher map must have exactly one key

#### Scenario: invalid regex rejected at parse

- **Given** a test document with a body expectation `{regex: "(unclosed"}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field and the regex error

#### Scenario: jsonSubset with non-object rejected at parse

- **Given** a test document with a body expectation `{jsonSubset: [1, 2]}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `jsonSubset` must be an object

#### Scenario: jsonSubset on a header value rejected at parse

- **Given** a test document with a header expectation `{jsonSubset: {a: 1}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `jsonSubset` applies to bodies only

#### Scenario: jsonSchema on a header value rejected at parse

- **Given** a test document with a header expectation `{jsonSchema: {path: "order.schema.json"}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field and stating `jsonSchema` applies to bodies only

#### Scenario: reply body object without matcher keys stays literal JSON

- **Given** an input with `expectReply: {body: {"status": "ok"}}` (single unrecognized key)
- **When** `camel test` parses and executes the document against the JSON reply body `{"status": "ok"}`
- **Then** parsing succeeds without matcher interpretation and the reply assertion passes by structural equality

#### Scenario: jsonSchema with valid body matches

- **Given** a schema file `order.schema.json` next to the test document requiring a string `id` property, and an expectation `{jsonSchema: {path: "order.schema.json"}}`
- **When** `camel test` parses and executes the document against the JSON body `{"id": "order-1"}`
- **Then** parsing compiles the schema once at load and the expectation passes

#### Scenario: jsonSchema violation fails with the first violation

- **Given** the same schema and expectation, executed against the JSON body `{}`
- **When** the assertion evaluates and the document exits with code 1
- **Then** the failure message names the schema path and the first violation in the shape `{message} at {instance_path}`

#### Scenario: yaml schema selected by file extension

- **Given** a schema file `order.schema.yaml` next to the test document and an expectation `{jsonSchema: {path: "order.schema.yaml"}}`
- **When** `camel test` parses and executes the document against a conforming JSON body
- **Then** parsing succeeds (extension-based YAML parsing) and the expectation passes

#### Scenario: explicit type overrides the extension rule

- **Given** a file named `order.schema.txt` containing YAML-only schema content (invalid when parsed as JSON) and an expectation `{jsonSchema: {path: "order.schema.txt", type: "yaml"}}`
- **When** `camel test` parses and executes the document against a conforming JSON body
- **Then** parsing succeeds (the explicit `type` selects the YAML parser, which the extension rule alone would not) and the expectation passes

#### Scenario: jsonSchema with non-JSON body is a non-match

- **Given** the valid schema and expectation of the matching scenario
- **When** the document executes against a body of `not json at all` and exits with code 1
- **Then** the matcher fails as a non-match — the failure message names the schema path and reports the body is not JSON — and no error is raised by the matcher itself

#### Scenario: jsonSchema on expectReply.body asserts the reply

- **Given** the valid schema of the matching scenario referenced from `expectReply: {body: {jsonSchema: {path: "order.schema.json"}}}`
- **When** `camel test` parses and executes the document and the route replies with a body violating the schema
- **Then** the reply assertion fails with the schema path and the first violation in the established shape

#### Scenario: jsonSchema failure under anyOrder diagnoses an unconsumed body

- **Given** a document with `bodies` declared with `anyOrder`, two identical `jsonSchema` expectations for the same schema, and received bodies `[valid, invalid]` in that order
- **When** the assertions evaluate (the first expectation consumes the valid body; the second finds no match)
- **Then** the failure names the schema path and the violation of the `invalid` body — the first unmatched body in receive order — and matching semantics are unchanged

#### Scenario: jsonSchema missing file rejected at load

- **Given** a test document with an expectation `{jsonSchema: {path: "missing.schema.json"}}` and no such file in the document's directory
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the schema path

#### Scenario: jsonSchema unreadable file rejected at load

- **Given** a schema file in the document's directory that exists but cannot be read by the process (e.g. a directory at the declared path)
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the schema path

#### Scenario: jsonSchema unresolvable ref rejected at load

- **Given** a schema file whose `$ref` points at a file outside the schema's directory
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the schema path and the confinement rejection (per the `json-schema-validation` specification)

#### Scenario: jsonSchema ref to a missing file inside the directory rejected at load

- **Given** a schema file whose `$ref: "defs.json#/$defs/x"` names a file that does not exist inside the schema's directory
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the schema path and the unresolved reference

#### Scenario: jsonSchema invalid schema rejected at load

- **Given** a schema file containing malformed JSON, or a syntactically valid document whose keywords do not compile (e.g. `maximum: "five"`)
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the schema path and the parse or compile error

#### Scenario: jsonSchema unsupported type rejected at load

- **Given** a test document with an expectation `{jsonSchema: {path: "order.xsd", type: "xsd"}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field, the key, the rejected value (`xsd`), the supplied path, and the supported set (json, yaml)

#### Scenario: jsonSchema absolute path rejected at parse

- **Given** a test document with an expectation `{jsonSchema: {path: "/abs/order.schema.json"}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field, the key, and the absolute path, stating the path must be relative to the document's directory

#### Scenario: jsonSchema relative path resolves against the document directory

- **Given** a test document at `docs/case.test.yaml` with an expectation `{jsonSchema: {path: "schemas/order.schema.json"}}`, the schema at `docs/schemas/order.schema.json`, and the process current directory set elsewhere (e.g. the repository root)
- **When** `camel test` parses the document
- **Then** parsing succeeds — the schema path resolved against the document's directory, not the process current directory

#### Scenario: jsonSchema unknown field inside the object rejected

- **Given** a test document with an expectation `{jsonSchema: {path: "order.schema.json", format: "draft7"}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field (`bodies` or `expectReply.body`) and the unknown field (`format`)

#### Scenario: jsonSchema without path rejected

- **Given** a test document with an expectation `{jsonSchema: {type: "json"}}` or `{jsonSchema: "order.schema.json"}` (non-object payload)
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field and the key, stating `jsonSchema` requires an object with a `path`

#### Scenario: jsonSchema with non-string type rejected

- **Given** a test document with an expectation `{jsonSchema: {path: "order.schema.json", type: 42}}` or `{jsonSchema: {path: "order.schema.json", type: null}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the field and the key, stating `type` must be `json` or `yaml`

#### Scenario: mixed vocabulary rejected at load

- **Given** a document declaring both `scenario:` and `inputs:`
- **When** `camel test` parses the document
- **Then** the run reports `doc-validation` and exits 2 before any boot

#### Scenario: scenario document with unit-tier fields rejected

- **Given** a document declaring `scenario:` and `expects:`
- **When** `camel test` parses the document
- **Then** the run reports `doc-validation` and exits 2

#### Scenario: scenario-only document with env accepted

- **Given** a scenario document declaring `scenario:` and an `env` map
- **When** `camel test` parses the document
- **Then** parsing succeeds under the integration-tier vocabulary

### Requirement: In-process route execution

`camel test` SHALL boot one `CamelContext` in-process per document. LEAN
documents (per the integration-tier tier derivation) boot the lean
registration: the real mock component (plus direct, timer, log, seda), with
routes loaded through the same per-file YAML parser `camel run` uses, and
SHALL NOT start WASM plugins, file-watch, or network servers, and SHALL NOT
load user beans (including WASM or native beans); they MAY register built-in
in-process stub beans declared in the test document's `beans:` block. Route
execution SHALL involve no IPC and no RuntimeBus/QueryBus traffic. FULL
documents whose scenario endpoints declare any real wire scheme boot
through the shared `camel-bundles` cascade in-process, driven
by the document's nearest `Camel.toml`; FULL documents whose scenario
endpoints are all in-memory (`fake:` scheme) run the in-memory smoke
path in every build — they exercise document shape and action grammar,
not the system under test, so no boot adds information. The harness MAY bind partner-side
loopback listeners on `127.0.0.1` for FULL documents, which is traffic under
test, not a control channel. No document tier ever drives a separately
deployed `camel run` process.

#### Scenario: routes run in-process
- **Given** a test document referencing a route file with `from: direct:start` → `to: mock:result`
- **When** `camel test` executes the document with an input `{to: direct:start, body: "x"}`
- **Then** the exchange reaches the in-process mock endpoint and `mock:result` records body `x`

#### Scenario: self-starting route without inputs
- **Given** a test document whose route uses `timer:tick?period=50&repeatCount=3` → `to: mock:result` and `expects: {mock:result: {count: 3}}`
- **When** `camel test` executes the document with no `inputs`
- **Then** the timer drives 3 exchanges and the count expectation is evaluated against them

#### Scenario: full document boots the shared cascade in-process

- **Given** a scenario document whose routes need the http bundle
- **When** `camel test` executes it
- **Then** the boot registers bundles through `camel-bundles` from the nearest `Camel.toml`, in-process, and any harness partner listener binds on loopback

### Requirement: Input delivery restriction

`inputs.to` SHALL accept only `direct:` endpoints in this change. Any other
scheme SHALL be a document error.

#### Scenario: non-direct input target rejected
- **Given** a test document with `inputs: [{to: seda:queue, body: "x"}]`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating only `direct:` input targets are supported

### Requirement: Expectation evaluation via change #1 API

For each entry in `expects`, the runner SHALL obtain the endpoint via
`MockComponent::get_endpoint` (name = URI suffix after `mock:`), map fields to
change #1 setters (`count` → `expect_count`, `minCount` →
`expect_minimum_count`, `maxCount` → `expect_maximum_count`, `bodies` →
`expect_body_matcher` (bare strings as `equals`, matcher maps as their
matcher), `headers` → `expect_header_matcher` (literal values as `equals`,
matcher maps as their matcher)), and evaluate with `try_assert_satisfied()`.
`count` SHALL be mutually exclusive with `minCount` and with `maxCount` (a
document error, exit 2); `minCount` together with `maxCount` SHALL mean the
inclusive range `[minCount, maxCount]`, and `minCount` greater than
`maxCount` SHALL be a document error (exit 2). Assertion failures SHALL be reported
without aborting remaining endpoints. Header regex matchers SHALL reach the
existing header-regex engine; matcher mismatches SHALL be assertion failures
(exit 1) whose error text names the matcher kind, its pattern or value, and
the received body or header values.

#### Scenario: body and count expectations pass

- **Given** a running document with `expects: {mock:result: {count: 2, bodies: ["a", "b"]}}` and inputs producing exactly those bodies in order
- **When** evaluation runs
- **Then** the endpoint reports PASS and the summary counts it as passed

#### Scenario: mismatch reports change #1 error detail

- **Given** `expects: {mock:result: {count: 3}}` with only 2 exchanges received
- **When** evaluation runs
- **Then** the endpoint reports FAIL with the `MockAssertionError` text containing "expected 3 exchanges, got 2", remaining endpoints still evaluate, and the process exits 1

#### Scenario: count and minCount together rejected

- **Given** a document entry containing both `count` and `minCount`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating they are mutually exclusive

#### Scenario: count and maxCount together rejected

- **Given** a document entry containing both `count` and `maxCount`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating they are mutually exclusive

#### Scenario: minCount greater than maxCount rejected

- **Given** a document entry containing `{minCount: 3, maxCount: 2}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating the range is empty

#### Scenario: minCount and maxCount form an inclusive range

- **Given** `expects: {mock:result: {minCount: 1, maxCount: 2}}` and inputs producing 2 exchanges
- **When** evaluation runs after settling
- **Then** the endpoint reports PASS; with 3 exchanges it reports FAIL with text in the house style ("expected at most 2 exchanges, got 3" form)

#### Scenario: maxCount zero asserts absence after settling

- **Given** `expects: {mock:silent: {maxCount: 0}}` on an endpoint that received no exchanges, and a route wired so one exchange WOULD arrive late without settling
- **When** evaluation runs after settling completes
- **Then** the endpoint reports PASS when nothing arrived before settling completes; an arrival before settling completes makes it FAIL with the at-most error text

#### Scenario: unknown mock endpoint fails the document

- **Given** `expects: {mock:ghost: {count: 1}}` where no route creates `mock:ghost`
- **When** evaluation runs
- **Then** the endpoint reports FAIL with a message naming `ghost` as absent, and the process exits 1

#### Scenario: regex body matcher passes on nondeterministic content

- **Given** a document whose route emits a body matching `^order-[0-9]+$` and `expects: {mock:result: {count: 1, bodies: [{regex: "^order-[0-9]+$"}]}}`
- **When** evaluation runs
- **Then** the endpoint reports PASS

#### Scenario: body matcher mismatch names the matcher

- **Given** a route emitting `total: 12` and `expects: {mock:result: {count: 1, bodies: [{contains: "total: 13"}]}}`
- **When** evaluation runs
- **Then** the endpoint reports FAIL with text naming the `contains` matcher, its value, and the received body, and the process exits 1

#### Scenario: header regex matcher evaluated

- **Given** a route emitting header `X-Trace: ab12cd34` and `expects: {mock:result: {count: 1, headers: {X-Trace: {regex: "^[a-f0-9]{8}$"}}}}`
- **When** evaluation runs
- **Then** the endpoint reports PASS

#### Scenario: jsonSubset partial body match passes

- **Given** a route emitting the JSON body `{"id": 7, "status": "ok", "meta": {"ts": "...", "seq": 3}}` and `expects: {mock:result: {count: 1, bodies: [{jsonSubset: {status: "ok", meta: {seq: 3}}}]}}`
- **When** evaluation runs
- **Then** the endpoint reports PASS (unmatched fields are ignored; nested subset matches)

### Requirement: Settling before assertion

The runner SHALL settle traffic before evaluating, driven by completion
notifications — not periodic sampling. The document's mode is structural:
completion mode when no route consumes from a self-firing source, stability
mode when some route does. In the lean registry the only self-firing source
is `timer:` (direct, log, mock, seda are demand-driven).

Completion mode: settle SHALL complete when the harness receives the
in-flight quiescence notification — the context-global accepted-not-completed
counter releasing its last claim. No quiet window SHALL be imposed. The
settle timeout starts when settling begins (after input delivery, so
delivery time never consumes the settle budget) and equals the declared
`settle:` value (default 5 seconds). Deadline precedence: at entry and on
every wake, an expired deadline yields the timeout failure before any idle
acceptance; an idle counter with an unexpired deadline completes
immediately.

Stability mode: future emissions from a self-firing source are unclaimed,
so quiescence of the counter is not completion. The quiet window (default
250ms, `settle:` override) must elapse with no change in the expected
endpoints' `received_count` — every arrival notification that changes a
sampled count resets the window. The document-wide settle deadline starts
when route execution begins and equals one full quiet window plus a
5-second instability budget (so any valid `settle` value can always satisfy
its own window).

Both modes: count values above expectations do NOT end settling — only the
mode's completion condition does. Hitting the deadline without settling
SHALL fail the document with a settle-timeout message (exit 1), never hang.
Documents SHALL continue to execute sequentially in CLI argument order with
settle confined to one document at a time.

#### Scenario: lean document settles on the completion notification

- **Given** a document whose routes consume from no self-firing source, whose input-triggered traffic completes
- **When** the in-flight counter releases its last claim
- **Then** evaluation proceeds promptly — no quiet window and no sampling floor delays it

#### Scenario: timer route settles before assertion

- **Given** a timer-driven route emitting 3 exchanges and `expects: {mock:result: {count: 3}}`
- **When** the counts are stable for the quiet window within the deadline
- **Then** evaluation proceeds and passes

#### Scenario: count change resets the quiet window

- **Given** a stability-mode endpoint whose `received_count` changes 100ms into a 250ms quiet window
- **When** the arrival notification is received and the sample differs
- **Then** the quiet window restarts from that change and evaluation waits for a full stable window or the deadline

#### Scenario: unstable traffic hits the deadline

- **Given** a route still emitting when the settle deadline (quiet window + 5-second budget) is reached
- **When** the deadline hits
- **Then** the document fails with a settle-timeout message and exit code 1

#### Scenario: settle timeout fires when no completion arrives

- **Given** a completion-mode document whose in-flight work never completes (a stuck claim) and `settle: 50ms`
- **When** the settle timeout elapses
- **Then** the document fails with a settle-timeout message and exit code 1 — the runner never hangs

### Requirement: Exit codes, reporting, and multi-document execution

`camel test` SHALL execute documents in CLI argument order, sequentially. A
document-level error (unreadable file, parse error, boot failure, or input
delivery failure such as a processor error propagating out of the route)
SHALL be reported and execution SHALL continue with the next document; a
document whose input delivery failed SHALL skip settling, endpoint
evaluation, and reply evaluation for that document. An input delivery failure
of a document declaring `expectFailure` that surfaces an eligible route
failure (per the failure expectation requirement) SHALL NOT be a document
error: the document produces its `<failure>` verdict row(s) instead. Exit codes: 0 when every
expectation of every document passes; 1 when any expectation (endpoint or
reply) fails, a settle timeout occurs, or a scenario verdict fails
(`receive-timeout`, `validation-mismatch`);
2 for misuse, unreadable files, document/route parse errors, input delivery
failures (other than an eligible route failure under `expectFailure`, which
is a verdict per the failure expectation requirement — an ineligible
delivery failure under `expectFailure` stays in this exit-2 class), and
apparatus failures (runtime `scenario-var-unresolved` — an
unset variable is an authoring bug — `doc-validation`, `tier-filter-collision`,
`partner-bind-failure`, `partner-startup-failure`, `action-transport-failure`,
`infra-unavailable`, `full-boot-failure`, `shutdown-failure`). When classes
coexist, precedence is 2 > 1 > 0. stdout SHALL carry one `PASS`/`FAIL` line
per endpoint per document, one `PASS`/`FAIL` line per asserted reply per
document, one line per scenario action verdict for scenario documents, a tier
annotation per document, and a final `N passed, M failed`
summary. The tier annotation SHALL tell the truth about execution: `lean`
for lean-derived documents, `full` for scenario documents (which execute
through the full boot), and `full*` for unit documents that derive FULL but
execute on the lean boot — the lean registry is pinned (ADR-0064: direct,
log, mock, seda, timer) and is not grown for unit documents. Each `full*`
unit document SHALL also print one stderr advisory naming the lean registry
and the scenario-tier alternative. A FULL-derived unit document that fails
with a document-level error SHALL have its failure text carry an appended
hint naming the lean registry and directing wasm and other full-boot
components to a scenario document; a bare `Component not found: <scheme>`
alone SHALL NOT be the reported failure for these documents. A
`shutdown-failure` after a recorded verdict SHALL NOT mask the
verdict.

When one or more entries fail with a parse-class error (expansion errors,
unreadable files, document/route parse errors, boot failures, tier-filter
collisions on explicitly named documents, and input delivery failures other
than an eligible route failure under `expectFailure`), the
summary line SHALL carry the passed and failed counts plus an additive
segment `, N parse-error docs (skipped)` (`doc` singular when N is 1).
Parse-class failures SHALL NOT count toward the passed or failed counts, and
the exit-code rules above SHALL apply unchanged. stderr SHALL name every
parse-error entry on one line, in occurrence order, immediately before the
summary line; the per-failure stderr diagnostics SHALL stay as before. When
no parse-class failure occurred and no case is `not run`, the summary SHALL
read exactly `N passed, M failed` and stderr SHALL carry no naming line.

The run SHALL count the cases each attempted document declares, using the
row labels a successful run prints: for a unit document the `expects:` keys,
the `reply[i] <to>` label per input that declares a reply expectation,
`<sequence>` when a sequence is declared, and `<failure>` when `expectFailure`
is declared; for a scenario document the
`scenario[i] <kind>` label per declared action. A document that fails to
read or parse SHALL declare no cases. The run SHALL count a case as
`not run` when its document parsed but the case produced no verdict row:
per document, `not run` is the declared case count minus the document's
verdict rows, saturated at zero. Verdict rows beyond the declared set (a
failed `logs:` block, a failed teardown row) SHALL NOT push the count
negative. The summary SHALL carry the additive segment `, N not run`
immediately after the failed count and only when N > 0, placed before any
parse-error segment. When the segment appears, the summary SHALL end with
` — N cases`, where N is the total declared case count over attempted
documents that parsed, and ` in M docs` SHALL follow when the run attempted
more documents than completed. An attempted document is a document that
produced a report or a parse-error entry; a completed document is an
attempted document that reached evaluation with no document-level error.
Documents excluded silently by a document filter, and expansion-level
entries, are neither attempted nor completed; a tier-filter collision on an
explicitly named document is attempted and not completed. A
settled-but-timed-out document keeps its one `<settle>` failed verdict row;
the declared cases it replaced SHALL count as `not run`. When no
parse-class failure occurred and no case is `not run`, the summary SHALL
read exactly `N passed, M failed`; when parse-class failures occurred and
no case is `not run`, the summary SHALL read exactly the parse-error form
above with no trailer. The exit-code rules SHALL apply unchanged, and a
`not run` case SHALL NOT move the exit code.

#### Scenario: all pass
- **Given** a document whose expectations all hold
- **When** `camel test <doc>` runs
- **Then** stdout lists PASS lines and a summary with zero failed, and the exit code is 0

#### Scenario: any failure exits 1
- **Given** two documents where the second has one failing expectation
- **When** `camel test a.test.yaml b.test.yaml` runs
- **Then** both documents' endpoints are evaluated and reported, and the exit code is 1

#### Scenario: parse error with assertion failure exits 2
- **Given** a first document with one failing expectation and a second document that fails parsing
- **When** `camel test a.test.yaml bad.test.yaml` runs
- **Then** both documents are attempted, the parse error is reported, and the exit code is 2

#### Scenario: malformed document exits 2
- **Given** a document that is not valid YAML or fails schema validation
- **When** `camel test <doc>` runs
- **Then** the error is printed to stderr and the exit code is 2

#### Scenario: input delivery failure exits 2 and skips evaluation
- **Given** a document that declares no `expectFailure` and whose route input delivery fails (for example a bean processor returning an error with no error handler configured)
- **When** `camel test <doc>` runs
- **Then** the failure is reported, no endpoint lines are printed for that document, and the exit code is 2

#### Scenario: scenario receive timeout exits 1

- **Given** a scenario `receive` action whose partner never sends
- **When** the deadline elapses
- **Then** the action line reports `receive-timeout` and the exit code is 1

#### Scenario: tier annotation appears per document

- **Given** a run of one lean and one full document
- **When** `camel test` executes both
- **Then** each document's output line carries its derived tier annotation

#### Scenario: full-derived unit document annotates full* with advisory

- **Given** a unit-tier document whose route file contains a `wasm:` step
- **When** `camel test <doc>` runs
- **Then** the document's output line carries the `full*` annotation, stderr carries one advisory naming the lean registry (direct, log, mock, seda, timer) and the scenario-tier alternative, and the lean registry is unchanged

#### Scenario: lean registry miss is actionable

- **Given** a unit-tier document whose route file contains a `wasm:` step
- **When** `camel test <doc>` runs and route add fails on the registry miss
- **Then** the reported failure names the missing component AND the lean registry and points to the scenario document vocabulary — never a bare `Component not found: wasm`

#### Scenario: apparatus failure keeps precedence over verdict failure

- **Given** a first document with a failing expectation and a second document failing with `partner-bind-failure`
- **When** `camel test a.test.yaml b.test.yaml` runs
- **Then** both failures are reported and the exit code is 2

#### Scenario: parse-error doc shows in the summary

- **Given** one document whose expectations pass and one document that fails parsing
- **When** `camel test a.test.yaml bad.test.yaml` runs
- **Then** stdout ends with a summary `1 passed, 0 failed, 1 parse-error doc (skipped)`, stderr names `bad.test.yaml` on the line immediately before the summary, and the exit code is 2

#### Scenario: parse-error doc only

- **Given** a run whose only document fails parsing
- **When** `camel test bad.test.yaml` runs
- **Then** stdout ends with `0 passed, 0 failed, 1 parse-error doc (skipped)` and the exit code is 2

#### Scenario: clean run carries no parse-error segment

- **Given** a run where every document parses and every expectation passes
- **When** `camel test a.test.yaml b.test.yaml` runs
- **Then** the summary reads `N passed, 0 failed` with no parse-error segment, and stderr carries no naming line

#### Scenario: settle timeout reports not run cases

- **Given** a passing unit document with 2 declared cases and a unit document with 8 declared cases whose settle phase times out
- **When** `camel test a.test.yaml b.test.yaml` runs
- **Then** the settle document keeps its one failed `<settle>` row, the summary reads `2 passed, 1 failed, 7 not run — 10 cases`, and the exit code is 1

#### Scenario: document error reports not run cases

- **Given** a passing unit document with 2 declared cases and a unit document with 3 declared cases whose input delivery fails
- **When** `camel test a.test.yaml b.test.yaml` runs
- **Then** the summary reads `2 passed, 0 failed, 3 not run, 1 parse-error doc (skipped) — 5 cases in 2 docs`, and the exit code is 2

#### Scenario: scenario early stop reports not run actions

- **Given** a scenario document with 4 declared actions where actions 0 and 1 pass and action 2 fails
- **When** the document runs
- **Then** action 3 produces no verdict row, the summary counts `2 passed, 1 failed, 1 not run — 4 cases`, and the exit code is 1

#### Scenario: clean run prints no not run segment

- **Given** a run where every declared case of every document produces a verdict row
- **When** the run completes
- **Then** the summary carries no `not run` segment and no `cases` trailer and is byte-identical to the previous format

### Requirement: camel run non-interference

Route YAML files SHALL remain unchanged by this feature: `camel run`'s route
discovery (initial load and watch reload) SHALL skip files whose names end
in `.test.yaml` or `.test.yml` on every pattern path, and test documents
SHALL NOT alter route file schema or runtime behavior. This replaces the
previous contract that honored an explicit `*.test.yaml` glob as a user
override: it is an accepted breaking change (route-shaped files using the
reserved suffix must be renamed). An explicit no-wildcard pattern naming a
test-suffixed file SHALL fail with the reserved-suffix error (see the dsl
specification, "Reserved test suffix in route discovery"). A wildcard
pattern that matches only test documents SHALL yield no routes from those
files.

#### Scenario: run ignores test documents

- **Given** a routes directory containing `routes/demo.yaml` and `routes/demo.test.yaml`
- **When** `camel run` discovers routes with default globs
- **Then** only `demo.yaml` loads as a route and no error occurs

#### Scenario: explicit Camel.toml routes entry ignores test documents

- **Given** `Camel.toml` with explicit `routes = ["routes/*.yaml"]` and a colocated `routes/demo.test.yaml`
- **When** `camel run` starts
- **Then** the test document is skipped, startup succeeds, and a watch reload triggered by saving the test document is a no-op

#### Scenario: explicit glob override honored

- **Given** a user invoking `camel run --routes 'routes/*.test.yaml'`
- **When** discovery runs
- **Then** the explicit glob is processed and every matched test document is skipped (never parsed as a route document); when no other routes match, the command reports that no routes were found

#### Scenario: explicit file naming errors instead of parsing

- **Given** a user invoking `camel run --routes routes/demo.test.yaml`
- **When** discovery runs
- **Then** the run fails with the reserved-suffix error directing the user to `camel test`; the document is never parsed as a route document

### Requirement: Root-anchored route file references

A test document MAY declare `routeFilesFromRoot`, a list of route file paths
resolved against the project root. The project root SHALL be the nearest
ancestor directory of the test document that contains a `Camel.toml` file,
located by walking up from the test document's directory. Resolution SHALL
be independent of the process working directory. When no ancestor directory
contains `Camel.toml`, the document run SHALL fail with exit code 2 and a
`NoProjectRoot` error that names the test document's directory.

#### Scenario: nested test document resolves from project root

- **GIVEN** a project with `Camel.toml` at its root, a route file `routes/orders.yaml`, and a test document at `tests/integration/orders.test.yaml` containing `routeFilesFromRoot: [routes/orders.yaml]`
- **WHEN** `camel test` runs on that document (given by an absolute or otherwise cwd-valid path) from any working directory
- **THEN** the route file resolves to `<project-root>/routes/orders.yaml` and the document executes

#### Scenario: nearest ancestor Camel.toml wins

- **Given** a monorepo with `Camel.toml` at the repository root and a second `Camel.toml` in `services/orders/`, and a test document at `services/orders/tests/a.test.yaml`
- **When** the document declares `routeFilesFromRoot: [routes/a.yaml]`
- **Then** the path resolves against `services/orders/`, the nearest ancestor

#### Scenario: no ancestor Camel.toml rejected

- **Given** a test document in a directory tree with no `Camel.toml` in any ancestor
- **When** `camel test` runs the document with `routeFilesFromRoot` declared
- **Then** the run fails with exit code 2 and a `NoProjectRoot` error naming the test document's directory

### Requirement: Directory argument expansion

`camel test` SHALL accept directory arguments alongside file
arguments. Each directory argument SHALL expand to the test documents
(`*.test.yaml` / `*.test.yml`, per the reserved-suffix predicate
`camel_dsl::discovery::is_test_document`) contained in it, discovered
recursively. Directory names `target`, `.git`, and `node_modules`
SHALL be skipped at any depth. Within one directory argument the
expanded documents SHALL be ordered by byte-sorted path; across
arguments, CLI argument order SHALL be preserved. A file reached more
than once (explicit argument plus directory expansion) SHALL run once,
at its first occurrence. Plain file arguments SHALL keep their existing
verbatim behavior. A directory argument that expands to zero test
documents SHALL be reported as a misuse error (exit 2 class) naming
the directory, and the remaining arguments SHALL still run.

#### Scenario: directory expands recursively to sorted test documents

- **GIVEN** a directory containing `b.test.yaml`, `a.test.yaml`, and a nested subdirectory containing `c.test.yml`
- **WHEN** `camel test <dir>` runs
- **THEN** the documents run in the order `a.test.yaml`, `b.test.yaml`, `c.test.yml` (byte-sorted within the directory argument)

#### Scenario: excluded directory names are skipped

- **GIVEN** a directory whose `target/` subdirectory contains `gen.test.yaml`
- **WHEN** `camel test <dir>` runs
- **THEN** `gen.test.yaml` does not run

#### Scenario: zero-document directory is a misuse error

- **GIVEN** a directory containing no test documents
- **WHEN** `camel test <empty-dir> <other.test.yaml>` runs
- **THEN** an error naming `<empty-dir>` is reported, `<other.test.yaml>` still runs, and the exit code is 2

#### Scenario: duplicate documents run once

- **GIVEN** a directory containing `a.test.yaml` and the invocation `camel test <dir> <dir>/a.test.yaml`
- **WHEN** the run completes
- **THEN** `a.test.yaml` runs exactly once

#### Scenario: plain file arguments unchanged

- **GIVEN** an explicit file argument with any name
- **WHEN** `camel test <file>` runs
- **THEN** the file is read and parsed exactly as before this requirement (no expansion, no suffix filtering)

### Requirement: Declarative intercept application

`parse_test_document` SHALL construct the Stage A `InterceptRules` from
the document's `intercepts` map and store them on the parsed document.
The runner SHALL apply the stored rules through the camel-core builder
surface before any route registration or start, so the Stage A freeze
contract holds by construction. `skipTo` SHALL replace the send before
component resolution (the real component need not be registered).
`divertCopyTo` SHALL deliver a pre-send copy to the mock while the real
send continues (the real component must be registered in the lean boot
set). Intercept targets and `expects` keys SHALL each resolve to mock
endpoint names (expects keys by parse-time normalization; `mock:` URIs
by endpoint path), so both surfaces address the same endpoint. The
driver SHALL lock the divert-copy weave with an end-to-end driver test:
the copy is recorded AND the real send proceeds. `camel run` SHALL NOT
read the `intercepts` block.

#### Scenario: skip exercises a route referencing an unregistered component

- **Given** a route `from: direct:start` → `to: kafka:orders` and a document with `intercepts: {kafka:orders: {skipTo: mock:orders}}`, one input to `direct:start`, and `expects: {mock:orders: {count: 1}}`
- **When** `camel test` executes the document
- **Then** the exchange reaches `mock:orders`, the expectation passes, and the process exits 0 without any kafka component registered

#### Scenario: divert copies to the mock while the real endpoint receives traffic

- **Given** a route `from: direct:start` → `to: seda:audit` → `to: mock:sink`, a route `from: seda:audit` → `to: mock:drained`, and a document with `intercepts: {seda:audit: {divertCopyTo: mock:audit}}` plus `expects: {mock:audit: {count: 1}, mock:drained: {count: 1}}`
- **When** `camel test` executes the document with one input
- **Then** the mock copy records the exchange AND the real `seda:audit` queue still delivers to `mock:drained`, both expectations pass

#### Scenario: divert copy locked by a driver test

- **Given** the divert scenario above expressed as a driver-level test in `camel-cli/src/commands/test/driver_tests.rs`
- **When** the driver test suite runs
- **Then** the copy recorded at the divert target and the delivery to the real endpoint's consumer are both asserted end to end

#### Scenario: divert on an unregistered real component fails at route load

- **Given** a route `from: direct:start` → `to: kafka:orders` and a document with `intercepts: {kafka:orders: {divertCopyTo: mock:orders}}`
- **When** `camel test` executes the document
- **Then** route loading fails with an error naming `kafka` as unresolvable, reported as a document error (exit code 2, unchanged failure class)

#### Scenario: intercept target and expects key meet on the same endpoint

- **Given** a document whose intercept target is `mock:orders` and whose `expects` key is `mock:orders`
- **When** evaluation runs
- **Then** the expectation is evaluated against the mock endpoint the intercept targeted: both the target URI and the expects key resolve to endpoint name `orders`

#### Scenario: camel run non-interference for intercepts

- **Given** a project whose `*.test.yaml` declares an `intercepts` block
- **When** `camel run` starts with the project's production routes
- **Then** no interception is applied and production behavior is identical to a project without the block

### Requirement: Declarative bean stubs

`camel test` SHALL support a `beans:` block in the test document mapping bean
names to built-in in-process stub declarations
(`{kind, methods?, config?}`). The runner SHALL register each declared stub in
a bean registry threaded through the context builder before routes load, so
routes containing `bean:` steps compile and run. `kind` SHALL be one of
`echo`, `setBody`, `fail`. Validation SHALL be eager: unknown kinds, invalid
or kind-inappropriate `config`, nested unknown fields, empty `methods` lists,
blank bean names, and blank `methods` entries SHALL be document errors
(exit 2) at parse time. Bean names and `methods` entries SHALL be non-blank.
Method allowlists SHALL be cross-validated against the routes' `bean:` steps
(recursively, including nested sub-pipelines such as circuit-breaker
fallbacks) before boot: when `methods` is omitted the stub SHALL accept every
method the routes invoke on it; when `methods` is declared, every route
invocation outside the list SHALL be a document error (exit 2).

#### Scenario: setBody stub transforms the body
- **Given** a test document with `beans: {enricher: {kind: setBody, config: {body: "stubbed"}}}` and a route `from: direct:start` with steps `bean: {name: enricher, method: enrich}` then `to: mock:out`, and an input `{to: direct:start, body: "x"}`
- **When** `camel test` executes the document
- **Then** the route loads, the stub runs, and `mock:out` records body `stubbed` with count 1

#### Scenario: echo stub passes the exchange through
- **Given** a test document with `beans: {gate: {kind: echo}}` and a route whose `bean: {name: gate, method: anyName}` step precedes `to: mock:out`, with input body `x`
- **When** `camel test` executes the document
- **Then** `mock:out` records body `x` unchanged, count 1

#### Scenario: fail stub surfaces as a document error
- **Given** a test document with `beans: {gate: {kind: fail, config: {message: boom}}}` and a route whose `bean: {name: gate, method: check}` step precedes `to: mock:out`, with one input
- **When** `camel test` executes the document
- **Then** execution fails with exit code 2, the failure output contains `boom`, and `mock:out` receives no exchange (input delivery fails before settling and endpoint evaluation)

#### Scenario: fail stub without message uses the exact default
- **Given** a test document with `beans: {gate: {kind: fail}}` (no `config`) and a route whose `bean: {name: gate, method: check}` step precedes `to: mock:out`, with one input
- **When** `camel test` executes the document
- **Then** execution fails with exit code 2 and the failure output contains exactly `fail bean gate`

#### Scenario: undeclared method is a document error
- **Given** a test document with `beans: {enricher: {kind: echo, methods: [enrich]}}` and a route invoking `bean: {name: enricher, method: transform}`
- **When** `camel test` executes the document
- **Then** execution fails with exit code 2 before the route starts, stating `bean enricher: method transform is not declared`

#### Scenario: omitted methods accepts route invocations
- **Given** a test document with `beans: {gate: {kind: echo}}` (no `methods`) and a route invoking `bean: {name: gate, method: whateverTheRouteUses}`
- **When** `camel test` executes the document
- **Then** the route loads and the stub accepts the invocation (downstream mock records the exchange)

#### Scenario: unknown kind is a document error
- **Given** a test document with `beans: {x: {kind: teleport}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 listing the unknown kind and the supported kinds

#### Scenario: setBody without body config is a document error
- **Given** a test document with `beans: {x: {kind: setBody, config: {}}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `body` is required for kind `setBody`

#### Scenario: kind-inappropriate config key is a document error
- **Given** a test document with `beans: {x: {kind: echo, config: {body: y}}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating config key `body` is not valid for kind `echo`

#### Scenario: empty methods list is a document error
- **Given** a test document with `beans: {x: {kind: echo, methods: []}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `methods` must be non-empty or omitted

#### Scenario: blank bean name is a document error
- **Given** a test document with `beans: {"  ": {kind: echo}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating bean names must be non-blank

#### Scenario: blank methods entry is a document error
- **Given** a test document with `beans: {x: {kind: echo, methods: ["enrich", ""]}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `method names must be non-blank`

#### Scenario: nested unknown field in a bean declaration is a document error
- **Given** a test document with `beans: {x: {kind: echo, metod: [enrich]}}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 identifying the unknown field

#### Scenario: multiple beans in one document
- **Given** a test document with `beans: {a: {kind: setBody, config: {body: first}}, b: {kind: echo}}` and a route invoking both `bean: {name: a, method: m1}` and `bean: {name: b, method: m2}` before `to: mock:out`, with one input
- **When** `camel test` executes the document
- **Then** both stubs run and `mock:out` records body `first`, count 1

#### Scenario: intercepts and beans compose
- **Given** a test document with both an `intercepts:` block (diverting `kafka:orders` to `mock:orders`) and a `beans:` block used by a second route
- **When** `camel test` executes the document
- **Then** both mechanisms apply independently and both routes' expectations evaluate

#### Scenario: camel run ignores the beans block
- **Given** a `*.test.yaml` file containing an intentionally invalid `beans:` declaration (`beans: {x: {kind: teleport}}`) and a route file loadable by `camel run`
- **When** `camel run` executes the route file
- **Then** `camel run` never reads the test document; neither stdout nor stderr contains the test-document filename, the invalid kind name `teleport` (which exists only in the test document), or the validation fragment `unknown variant`

### Requirement: Reply capture and assertion

`camel test` SHALL capture the reply exchange each `direct:` input's producer
oneshot returns and SHALL support asserting it via an optional per-input
`expectReply: {body?, headers?}` block. Reply `body` SHALL use the dual
grammar of the MODIFIED parsing requirement (all bare scalars — string,
number, boolean, null —, arrays, and non-matcher objects are literal
`equals`; a single-recognized-key object is
that matcher). Reply `headers` values SHALL use the same dual header
grammar as `expects.headers` (literal JSON values stay `equals`; a
sole-key `equals`/`regex`/`exists` map is that matcher). Reply assertions
SHALL be evaluated through the mock component's public
matcher API, not a CLI-private comparison. The reply's message is its
`output` message when the route set one, else its final input message —
body (string or JSON) and/or `headers` (JSON values, matching
`Message.headers`). At least one of `body`/`headers` SHALL be present (an
empty `expectReply` is a document error, exit 2). Replies pair with inputs
by delivery order (delivery is strictly sequential). A failed reply
assertion SHALL be an assertion failure — a `FAIL` line counted into the
summary and exit code 1 — never a document error. Inputs without
`expectReply` SHALL behave exactly as before (reply captured, nothing
asserted). The document-level `expects` relaxation for reply-only documents
is specified in the MODIFIED parsing requirement.

#### Scenario: reply body asserted

- **Given** a test document with a route `from: direct:in` whose steps set the body to `enriched` then `to: mock:out`, and one input `{to: direct:in, body: "x", expectReply: {body: "enriched"}}`
- **When** `camel test` executes the document
- **Then** the reply assertion passes, a PASS line is printed for the reply, and the summary counts it

#### Scenario: reply body mismatch fails with exit 1

- **Given** the same route with an input `expectReply: {body: "wrong"}`
- **When** `camel test` executes the document
- **Then** a FAIL line is printed for the reply, the summary counts one failed, and the exit code is 1

#### Scenario: reply headers asserted

- **Given** a route whose steps set header `stamp` to `yes` then `to: mock:out`, and an input `expectReply: {headers: {stamp: "yes"}}`
- **When** `camel test` executes the document
- **Then** the reply assertion passes

#### Scenario: reply composes with endpoint expectations

- **Given** a document whose route both transforms the body and forwards to `mock:out`, with `expects: {mock:out: {count: 1, bodies: ["enriched"]}}` and `expectReply: {body: "enriched"}` on the input
- **When** `camel test` executes the document
- **Then** both the endpoint expectation and the reply assertion evaluate and both PASS lines print, exit code 0

#### Scenario: absent expectReply keeps behavior

- **Given** a document identical to the body-asserted scenario but without `expectReply`
- **When** `camel test` executes the document
- **Then** no reply line is printed and the result is identical to the pre-change behavior (endpoint expectations only)

#### Scenario: empty expectReply is a document error

- **Given** a test document with an input `expectReply: {}`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `body` or `headers` must be present

#### Scenario: multiple inputs pair by order

- **Given** a route that appends a per-input marker and two inputs, the first `expectReply: {body: "first-done"}`, the second `expectReply: {body: "second-done"}`
- **When** `camel test` executes the document
- **Then** each reply is matched to its own input's expectation and both pass

#### Scenario: reply-only document

- **Given** a test document with no `expects` block, one route `from: direct:in` whose steps set the body to `done`, and one input `{to: direct:in, body: "x", expectReply: {body: "done"}}`
- **When** `camel test` executes the document
- **Then** the document is valid, the reply assertion passes, and the exit code is 0

#### Scenario: JSON reply body

- **Given** a route whose steps set the body to a JSON document and an input `expectReply: {body: {"status": "ok"}}` (JSON form)
- **When** `camel test` executes the document
- **Then** the reply assertion passes against the JSON body

#### Scenario: bean stub reply

- **Given** a route `from: direct:in` with a `bean: {name: enricher, method: enrich}` step backed by a `beans: {enricher: {kind: setBody, config: {body: enriched}}}` stub, and an input `expectReply: {body: "enriched"}`
- **When** `camel test` executes the document
- **Then** the reply assertion passes against the stub's transformation

#### Scenario: reply body regex matcher passes

- **Given** a route whose steps set the body to `order-42` and an input `expectReply: {body: {regex: "^order-[0-9]+$"}}`
- **When** `camel test` executes the document
- **Then** the reply assertion passes

#### Scenario: reply body jsonSubset matcher passes

- **Given** a route whose steps set a JSON body `{"status": "ok", "ts": 1234}` and an input `expectReply: {body: {jsonSubset: {status: "ok"}}}`
- **When** `camel test` executes the document
- **Then** the reply assertion passes

#### Scenario: reply matcher mismatch names the matcher

- **Given** a route whose steps set the body to `done` and an input `expectReply: {body: {contains: "unfinished"}}`
- **When** `camel test` executes the document
- **Then** a FAIL line names the `contains` matcher, its value, and the received reply body, and the exit code is 1

#### Scenario: reply header regex matcher passes

- **Given** a route whose steps set header `X-Trace` to an 8-char hex value and an input `expectReply: {headers: {X-Trace: {regex: "^[a-f0-9]{8}$"}}}`
- **When** `camel test` executes the document
- **Then** the reply assertion passes

### Requirement: Declarative repository stubs

`camel test` SHALL support a `repositories:` block in the test document with
three optional maps — `cache`, `idempotent`, `claimCheck` — each mapping a
repository name to the stub target `memory`. The runner SHALL register a
`MemoryCacheRepository`, `MemoryIdempotentRepository`, or
`MemoryClaimCheckRepository` under each declared name before routes are
added and compiled, so routes whose steps reference named repositories
(`cache:`, `cache_invalidate:`, `cache_clear:`, `cache_peek_stale:`,
`cache_stats:`, idempotent consumer, claim check) compile and run against
in-memory stubs. Validation SHALL be eager at parse time: unknown registry
kinds, unknown stub targets, blank repository names, and use of the
built-in name `memory` as a stub name SHALL be document errors (exit 2).
Only the literal target `memory` SHALL be valid. Repository names that the
document does not declare SHALL continue to fail route compilation with the
same unknown-repository error production uses.

A stub is lossy by design: a green run under `memory` proves
backend-agnostic decision logic only, and it bypasses production
`Camel.toml` repository registration, so it cannot validate missing or
invalid backend configuration. Surfaces a stub does NOT exercise, by
registry: for cache stubs, prefix purge (`invalidate_prefix` — memory
fails closed, redb range-deletes, redis SCAN+UNLINK), backend-specific
TTL/stale-retention timing fidelity, disk-offload decorator behavior,
backend-specific `stats` fidelity, and backend-failure error paths; for
idempotent and claim-check stubs, persistence semantics and backend-failure
error paths. Coverage of those surfaces belongs to the integration tier.

#### Scenario: cache stub compiles a named-repository route

- **Given** a route `from("direct:in").cache(repository: "persistent",
  key: "k").to("mock:out")` and a test document declaring
  `repositories: { cache: { persistent: memory } }` with two inputs for
  the same key
- **When** `camel test` runs the document
- **Then** the route compiles, the first input takes the miss path, the
  second takes the hit path, and the mock expectations pass

#### Scenario: idempotent stub filters duplicate inputs

- **Given** a route with an idempotent consumer referencing repository
  `redis` and a test document declaring
  `repositories: { idempotent: { redis: memory } }`, with two duplicate
  inputs (same message id) delivered
- **When** `camel test` runs the document
- **Then** the route compiles and the downstream mock endpoint receives
  exactly one exchange — the duplicate is filtered by the in-memory
  idempotent repository

#### Scenario: claimCheck stub round-trips content

- **Given** a test document declaring
  `repositories: { claimCheck: { redb: memory } }` for a route that
  claim-checks a body to the repository `redb` and later restores it
- **When** `camel test` runs the document
- **Then** the route compiles and the restored body equals the checked-in
  body, asserted through the mock expectation

#### Scenario: undeclared repository name still fails route load

- **Given** a route referencing repository `persistant` (typo) and a test
  document declaring `repositories: { cache: { persistent: memory } }`
- **When** `camel test` runs the document
- **Then** route loading fails with the unknown-repository error naming the
  step and the repository, as a document error (exit 2) — identical to a
  run without the `repositories:` block

#### Scenario: unknown registry kind is a document error

- **Given** a test document with `repositories: { blob: { x: memory } }`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 rejecting the unknown field and
  listing the supported registry kinds

#### Scenario: unknown stub target is a document error

- **Given** a test document with
  `repositories: { cache: { persistent: rocksdb } }`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 naming the unsupported target and
  listing the supported target `memory`

#### Scenario: blank repository name is a document error

- **Given** a test document with `repositories: { cache: { "  ": memory } }`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating repository names must be
  non-blank

#### Scenario: stubbing the built-in memory name is a document error

- **Given** a test document with `repositories: { cache: { memory: memory } }`
- **When** `camel test` parses the document
- **Then** parsing fails with exit code 2 stating `memory` is a built-in
  repository name and cannot be stubbed

#### Scenario: stubbing emits a per-run warning

- **Given** a test document declaring any repository stub
- **When** `camel test` runs the document
- **Then** the run emits a stderr warning with the code
  `R-REPOSITORY-STUB` naming each stubbed registry and repository name, and
  stating that backend semantics (for cache: prefix purge, TTL/stale
  timing, disk offload, stats; for idempotent/claim-check: persistence) and
  backend-failure paths are not exercised and belong to the integration
  tier

#### Scenario: camel run ignores the repositories block

- **Given** a project whose route files are loaded by `camel run` and whose
  test documents declare `repositories:` blocks
- **When** `camel run` boots from the same project
- **Then** runtime repository registration is driven solely by
  `Camel.toml` as before — the block lives only in test documents, which
  `camel run` never parses

### Requirement: JUnit XML report

`camel test --junit <FILE>` SHALL write a JUnit-format XML report after
the run. The report SHALL contain one `testsuite` per attempted document
(named by the document path as displayed in stdout) and one `testcase` per
assertion row, using the same row labels as the `PASS`/`FAIL` lines
(endpoint name, `reply[i] <to>` reply label, `<settle>`, `<failure>`). A failing
row
SHALL carry a `<failure>` element; a document-level error (unreadable file, parse error, boot failure, route load
failure, input delivery failure other than an eligible route failure under
`expectFailure`; an eligible route failure under `expectFailure` is an
assertion row per the failure expectation requirement) SHALL appear as one
`<error>` testcase named
`<document>` in that document's suite. `failure` and `error` elements SHALL carry a
`message` attribute holding the first line of the detail text and element
text holding the full detail. An expansion-level error (unreadable
directory entry, zero-document directory) SHALL appear as one synthetic
`testsuite` named by the path in the error message with a single `<error>`
testcase named `<expansion>`. Each declared case of a parsed document that
produced no verdict row SHALL appear as one `<testcase>` named by the row
label a successful run would print, with the document path as the
`classname` attribute, carrying a `<skipped>` element whose
`message` attribute starts with `not run:`. The message SHALL read
`not run: document error` when the document failed at the document level,
`not run: settle timeout` when the suite holds a failed `<settle>` row, and
`not run: stopped after scenario[i] failure` when a scenario action failed
and later declared actions produced no row. A document that failed to read
or parse SHALL contribute no skipped testcases. Attribute counts on both
the `testsuites` and per-suite levels SHALL follow exact formulas: `tests`
= testcase count = `passed + failed + errors + skipped`, `failures` =
failing rows, `errors` = error testcases, `skipped` = skipped testcases.
The `skipped` attribute SHALL appear on a `testsuite` and on `testsuites`
only when that level holds at least one skipped testcase, and SHALL be
omitted otherwise. A fully evaluated document's suite SHALL be byte-identical
to the previous format. When the flag validates, the report SHALL be
written on exit-0, exit-1, and exit-2 runs alike; an invalid filter flag
(before validation completes) SHALL produce no report. A report write
failure SHALL print to stderr and exit 2. Text SHALL be XML-escaped, and
characters XML 1.0 forbids in content SHALL be removed. When the flag is
absent, no report is written and behavior is unchanged.

#### Scenario: all-pass report
- **Given** a document whose expectations all hold
- **When** `camel test doc.test.yaml --junit r.xml` runs
- **Then** `r.xml` holds one suite with a testcase per endpoint and reply row, `failures="0"`, `errors="0"`, and the exit code is 0

#### Scenario: failure detail lands in the report
- **Given** a document with one failing expectation
- **When** `camel test doc.test.yaml --junit r.xml` runs
- **Then** the failing row's testcase carries a `<failure>` containing the mismatch detail text, the exit code is 1, and the report is written

#### Scenario: document error lands in the report
- **Given** a run where one document fails to parse and another passes
- **When** `camel test a.test.yaml bad.test.yaml --junit r.xml` runs
- **Then** `r.xml` holds the passing suite plus an `errors="1"` suite for the broken document with one `<error>` testcase named `<document>` and no skipped testcases, and the exit code is 2

#### Scenario: XML-significant characters are escaped
- **Given** a document whose settle phase times out (row label `<settle>`) and whose detail contains `<`, `&`, a quote, and a control character
- **When** the report is written
- **Then** the output is well-formed XML with `<`, `&`, and the quote escaped and the control character removed, and the testcase name renders the `<settle>` label escaped

#### Scenario: invalid filter flag writes no report
- **Given** `--junit r.xml` combined with an invalid glob in `--filter-file`
- **When** `camel test . --junit r.xml --filter-file '['` runs
- **Then** the pattern error is printed to stderr, no document runs, `r.xml` is not created, and the exit code is 2

#### Scenario: no flag writes nothing
- **Given** any run without `--junit`
- **When** `camel test doc.test.yaml` runs
- **Then** no report file is created and stdout matches the flag-less behavior

#### Scenario: settle timeout produces skipped testcases

- **Given** a unit document with 8 declared cases whose settle phase times out
- **When** the report is written
- **Then** the suite holds the failed `<settle>` testcase plus 8 skipped testcases named by the declared labels with message `not run: settle timeout`, and the attributes read `tests="9"`, `failures="1"`, `errors="0"`, `skipped="8"`

#### Scenario: document error produces skipped testcases and one error

- **Given** a unit document with 3 declared cases whose boot fails
- **When** the report is written
- **Then** the suite holds one `<error>` testcase named `<document>` plus 3 skipped testcases with message `not run: document error`, and the attributes read `tests="4"`, `errors="1"`, `skipped="3"`

#### Scenario: early stop produces skipped testcases for unreached actions

- **Given** a scenario document with 4 declared actions where action 2 fails and actions 0 and 1 pass
- **When** the report is written
- **Then** the suite holds the 3 executed action rows plus one skipped testcase for action 3 with message `not run: stopped after scenario[2] failure`, and the attributes read `tests="4"`, `failures="1"`, `skipped="1"`

#### Scenario: fully evaluated suite carries no skipped testcases

- **Given** a document whose declared cases all produce verdict rows
- **When** the report is written
- **Then** the suite holds no `<skipped>` elements, carries no `skipped` attribute, and is byte-identical to the previous format

### Requirement: Document filters

`camel test --filter-file <GLOB>` (repeatable) SHALL narrow the expanded
document set to documents whose entire displayed-path string matches at
least one glob (`glob`-crate semantics: `*` does not cross `/`; `**`
does); the match happens before reading, so file-filtered-out documents
are never read or parsed. `camel test --filter-endpoint <NAME>`
(repeatable) SHALL narrow the set to file-admitted documents whose
`expects` map contains at least one of the given names, evaluated after
parsing; a file-admitted document that fails to parse SHALL still report
its error and set the exit code to 2 regardless of the endpoint filter,
and SHALL count as a survivor. `camel test --unit` and `camel test
--integration` SHALL narrow the set by derived tier, symmetrically: a
nonmatching document admitted through directory expansion is excluded
silently, while a nonmatching document named explicitly as a CLI argument
fails with `tier-filter-collision` and exit 2; supplying both flags is misuse
with exit 2. With no filter flags, every expanded document runs at its
derived tier. When filters of different kinds are given, all SHALL apply
(AND); repeats of one kind are OR. When at least one filter is
given and no document survives, `camel test` SHALL report a misuse error
naming the filters and exit 2. An invalid glob pattern SHALL exit 2
before any document runs. Filtered-out documents SHALL produce no stdout
lines, no summary counts, and no JUnit rows. Survivors' stdout SHALL be
identical to running them directly.

#### Scenario: file glob narrows the run
- **Given** two documents `a.test.yaml` and `sub/b.test.yaml`
- **When** `camel test a.test.yaml sub/b.test.yaml --filter-file '*.test.yaml'` runs
- **Then** only `a.test.yaml` runs, and `sub/b.test.yaml` produces no lines or counts

#### Scenario: file filter applies before reading
- **Given** a document excluded by `--filter-file` that also fails to parse
- **When** `camel test bad.test.yaml --filter-file 'other*'` runs
- **Then** the document is skipped without a read attempt and the exit code is 2 only from the zero-survivors misuse error

#### Scenario: endpoint filter matches expects keys
- **Given** two parseable documents where only one declares `expects: {orders: ...}`
- **When** `camel test . --filter-endpoint orders` runs
- **Then** only the document declaring `orders` runs and the other is skipped silently

#### Scenario: filters compose AND across kinds
- **Given** documents matching the glob and documents declaring the endpoint, overlapping only in one document
- **When** `camel test . --filter-file './sub/**' --filter-endpoint orders` runs
- **Then** only the overlap document runs

#### Scenario: zero survivors is misuse
- **Given** a filter set matching no expanded document
- **When** `camel test . --filter-endpoint nosuch` runs
- **Then** a misuse error naming the filter is printed to stderr and the exit code is 2

#### Scenario: invalid glob is misuse
- **Given** a glob pattern `glob::Pattern` rejects
- **When** `camel test . --filter-file '['` runs
- **Then** the pattern error is printed to stderr, no document runs, and the exit code is 2

#### Scenario: parse error still surfaces under endpoint filter
- **Given** a broken document and a filter-endpoint that would exclude it had it parsed
- **When** `camel test . --filter-endpoint orders` runs
- **Then** the broken document's parse error is reported to stderr and the exit code is 2

#### Scenario: unit filter excludes full documents silently

- **Given** a directory holding lean and full documents
- **When** `camel test . --unit` runs
- **Then** only lean documents run and no error is reported for the excluded full documents

#### Scenario: explicitly named full document collides under unit filter

- **Given** a document deriving FULL
- **When** `camel test doc.test.yaml --unit` runs with that explicit path
- **Then** the run reports `tier-filter-collision` and exits 2

#### Scenario: both tier flags are misuse

- **Given** any document set
- **When** `camel test . --unit --integration` runs
- **Then** the run exits 2 without reading any document

#### Scenario: tier filter composes with file filter

- **Given** lean and full documents where one lean document matches a glob
- **When** `camel test . --unit --filter-file 'sub/**'` runs
- **Then** only the lean glob-matching document runs

#### Scenario: no filter runs everything at derived tier

- **Given** a directory holding lean and full documents
- **When** `camel test .` runs
- **Then** every document executes at its derived tier

### Requirement: shared matcher algebra consumption

The mock component's matcher evaluation SHALL consume the shared
`camel-matchers` algebra — string verbs (`regex`, `contains`, `startsWith`,
`endsWith`) and `jsonSubset` SHALL delegate to
`camel_matchers::expectation_matches` through per-tier projections of the
received `Body` (`Text(s)` projected as the JSON string `s` for string verbs;
non-text bodies project to nothing and fail closed; JSON bodies project their
value for `jsonSubset`, with a non-object pattern still failing before
delegation). Variant-tagged equality (`equals` via `body_eq`) and `exists`
SHALL remain observation-typed evaluations inside the mock. The mock's public
assertion API and diagnostics (matcher names, mismatch notes, error text)
SHALL be byte-identical to the pre-change behavior.

#### Scenario: string verbs delegate through the text projection

- **Given** a received body `Body::Text("order-42")` and the matcher `Regex("^order-[0-9]+$")`
- **When** the matcher evaluates
- **Then** it passes, and the identical verdict comes from `camel_matchers::expectation_matches` over the projected JSON string

#### Scenario: non-text bodies fail closed for string verbs

- **Given** a received `Body::Json` body and the matcher `Contains("total")`
- **When** the matcher evaluates
- **Then** it fails with the "body is not text" mismatch note, exactly as before the change

#### Scenario: no duplicate json-subset logic remains

- **Given** the mock component's source
- **When** searched for a local recursive JSON-subset implementation
- **Then** none exists; the evaluation path routes through `camel_matchers`

#### Scenario: camel-test exposes the shared types

- **Given** a programmatic user of the `camel-test` kit
- **When** asserting on mock endpoints
- **Then** the matcher and bound types visible at the kit's surface are the `camel_matchers` types (re-exported), not mock-private duplicates

### Requirement: Arrival sequence assertion

`camel test` SHALL support a top-level `sequence:` key in the test
document: a list of `mock:` endpoint references in expected arrival
order. The parser SHALL normalize entries to bare endpoint names exactly
as `expects` keys are normalized, and SHALL reject the block as a
document error (exit 2) when it holds fewer than two entries or an entry
lacks the `mock:` scheme or names an empty endpoint path. The mock
component SHALL stamp a component-wide strictly-increasing arrival index
on every recorded exchange. After settling and after per-endpoint
expectation evaluation, the runner SHALL collect every arrival at the
endpoints listed in `sequence:` — as `(arrival index, endpoint name)`
pairs ordered by index — and SHALL require that projection to equal the
declared list exactly; arrivals at unlisted endpoints SHALL be ignored.
A mismatch SHALL fail as a verdict-class assertion (exit 1) naming the
first divergence: position, expected name, and actual name (or that the
arrivals ran out). `camel run` SHALL NOT read the `sequence:` block.
The testing documentation SHALL state that cross-endpoint order is
deterministic only between causally-ordered sends.

#### Scenario: causally-ordered sends pass

- **Given** a route `from: direct:start` → `to: mock:probe-a` → `to: mock:probe-b`, a document with one input to `direct:start`, `expects: {mock:probe-a: {count: 1}, mock:probe-b: {count: 1}}`, and `sequence: [mock:probe-a, mock:probe-b]`
- **When** `camel test` executes the document
- **Then** the process exits 0 and the sequence assertion passes (route sends are awaited in step order, so their arrivals are causally ordered; divert-copy probes deliver detached wire-tap copies, and the sequence over them reports happened order only)

#### Scenario: reversed declaration fails naming the first divergence

- **Given** the same route and document as the passing scenario, but `sequence: [mock:probe-b, mock:probe-a]`
- **When** `camel test` executes the document
- **Then** the process exits 1 with a verdict-class failure whose message names position 0, expected `probe-b`, and actual `probe-a`

#### Scenario: repeats and narrowing

- **Given** a route that sends to `mock:probe-a`, then `mock:probe-b`, then `mock:probe-a` again, and a document with `sequence: [mock:probe-a, mock:probe-b, mock:probe-a]` plus traffic to a third endpoint `mock:noise`
- **When** `camel test` executes the document
- **Then** the sequence assertion passes: repeated entries match consecutive arrivals at the same endpoint, and arrivals at the unlisted `mock:noise` are ignored

#### Scenario: sequence grammar errors are document errors

- **Given** a document with `sequence: [mock:only]`
- **When** `camel test` parses the document
- **Then** parsing fails with a document error (exit 2) stating the sequence needs at least two entries; a document whose sequence entry is `direct:x` fails the same way naming the offending ref

#### Scenario: global arrival indices are strictly increasing

- **Given** a `MockComponent` with two endpoints hit in interleaved order
- **When** the recorded arrival indices of both endpoints are read
- **Then** the merged indices are strictly increasing, each endpoint's own indices preserve its arrival order, bounded retention truncates indices in lockstep with exchanges, and resetting an endpoint does not reset the component-wide counter

#### Scenario: camel run non-interference for sequence

- **Given** a project whose `*.test.yaml` declares a `sequence:` block
- **When** `camel run` starts with the project's production routes
- **Then** production behavior is identical to a project without the block

### Requirement: LEAN tier resolves env placeholders in route sources via the document env layer with boot parity

The unit-tier runner (`camel test --unit`) MUST load route sources — `routeFiles`,
`routeFilesFromRoot`, and inline `routes:` — after interpolating `${env:NAME:-default}`
placeholders with a lookup that consults the document `env:` map first, then the
inline default, and that MUST NOT read the ambient environment (ADR-0069 §13.1
global-state flake class), using the SAME interpolation strategy and typing
semantics as the route loader (`camel run` boot parity): string-valued fields
interpolate; integer-typed positions carrying a whole-scalar
placeholder load through the loader's typed probe — including when
the document `env:` map supplies the value (the coerced value parses as
the boot path's parser accepts). LEAN
accepts exactly what the boot path accepts, no more. Unresolved no-default
placeholders in value positions — not in the document `env:` map either — MUST fail
the document with an error naming the variable, mirroring the boot path's
`DiscoveryError::Env` wording.

#### Scenario: file route with string-field placeholder loads under LEAN

- **Given** a `.test.yaml` whose `routeFiles` reference a route with a `set_header`
  step value `${env:LEAN_T:-hello}`
- **When** the document's routes load
- **Then** the route loads with the header value `"hello"` and no document error occurs

#### Scenario: document env value steers a route-file string field before the default

- **Given** a `.test.yaml` declaring `env: { LEAN_T: docval }` whose `routeFiles`
  reference a route with a `set_header`
  step value `${env:LEAN_T:-hello}`
- **When** the document's routes load
- **Then** the route loads with the header value `"docval"` — the document layer wins over
  the inline default

#### Scenario: inline routes with string-field placeholder load under LEAN

- **Given** a `.test.yaml` with inline `routes:` containing a `set_header` step value
  `${env:P:-one}` and no `env:` map
- **When** the document's routes load
- **Then** the route loads with the header value `"one"` and no document error occurs

#### Scenario: document env value steers an inline-routes string field

- **Given** a `.test.yaml` declaring `env: { P: two }` with inline `routes:`
  containing a `set_header` step value `${env:P:-one}`
- **When** the document's routes load
- **Then** the route loads with the value `"two"` and no document error occurs

#### Scenario: no-default placeholder resolves from the document env map

- **Given** a `.test.yaml` declaring `env: { LEAN_DEF: supplied }` whose route file
  contains a `set_header` step value `${env:LEAN_DEF}`
- **When** the document's routes load
- **Then** the route loads with the header value `"supplied"` — no unresolved-variable
  error

#### Scenario: file route with integer-field placeholder loads via the typed probe

- **Given** a `.test.yaml` whose `routeFiles` reference a route with
  `circuit_breaker.open_duration_ms: ${env:CB_MS:-750}`
- **When** the document's routes load
- **Then** the route loads with `open_duration_ms == 750` — the loader's
  typed probe coerces the whole-scalar leaf exactly as `camel run`
  does (boot parity: LEAN accepts what the boot path accepts)

#### Scenario: integer-field placeholder loads when the document env supplies the value

- **Given** a `.test.yaml` declaring `env: { CB_MS: "500" }` whose `routeFiles`
  reference a route with `circuit_breaker.open_duration_ms: ${env:CB_MS:-750}`
- **When** the document's routes load
- **Then** the route loads with `open_duration_ms == 500` — the document env value
  flows through the same probe regardless of the value's source (boot parity)

#### Scenario: inline routes with integer-field placeholder load under LEAN

- **Given** a `.test.yaml` with inline `routes:` containing a route step
  `throttle: {max_requests: ${env:CB_MS:-750}}` and no `env:` map
- **When** the document's routes load
- **Then** the route loads with `max_requests == 750` — the inline branch
  routes through the same interpolation seam, so the probe applies
  (boot parity with the file forms)

#### Scenario: file route with integer-field placeholder fails with doc_error (boot parity)

Supersession note: before the typed probe, every integer-field placeholder
failed here. Whole-integer defaults now load — see the preceding scenarios.
The failure surface that remains:

- **Given** a `.test.yaml` whose `routeFiles` reference a route with
  `circuit_breaker.open_duration_ms: ${env:CB_MS:-soon}`
- **When** the document's routes load
- **Then** loading fails with a document error exactly as `camel run` rejects
  the same value; LEAN accepts what the boot path accepts (boot parity)

#### Scenario: integer-field placeholder fails even when the document env supplies the value

Supersession note: numeric document-env values now flow through the typed
probe and load. The failure surface that remains — a non-numeric value
fails regardless of its source:

- **Given** a `.test.yaml` declaring `env: { CB_MS: "soon" }` whose `routeFiles`
  reference a route with `circuit_breaker.open_duration_ms: ${env:CB_MS:-750}`
- **When** the document's routes load
- **Then** loading fails with a document error — the probe never coerces
  non-numeric leaves; the unit tier resolves exactly what the boot tier
  resolves (boot parity)

#### Scenario: unresolved no-default placeholder fails the document naming the variable

- **Given** a route file referenced by a `.test.yaml` containing
  a `set_header` step value `${env:LEAN_UNDEF}`, with no `LEAN_UNDEF` entry in
  the document `env:` map
- **When** the document's routes load
- **Then** the result is an error string containing `LEAN_UNDEF` (boot-parity
  wording), not a serde type error

#### Scenario: LEAN ignores ambient environment

- **Given** ambient `LEAN_T=ambient` set in the process environment and a route
  with a `set_header` step value `${env:LEAN_T:-hello}`, no `env:` map in the document
- **When** the document's routes load with ambient values present
- **Then** the header value is still `"hello"` (document env absent, default applies;
  ambient never consulted; hermetic determinism)

### Requirement: Doc-side identifiers interpolate through the document env layer for name-match parity with route sources

`camel test` document parsing SHALL resolve `${env:NAME:-default}`
placeholders in identifier fields of unit-tier `*.test.yaml` documents using the
same scanner and grammar as route sources, with a lookup that consults the
document `env:` map first, then the inline default: no ambient process-environment
lookup ever runs, defaults resolve verbatim, and the escape forms `$${env:...}`
and `$$` yield literal text exactly as in route files. Interpolation SHALL run
immediately after deserialization and BEFORE all other document validation, so
every subsequent guard (scheme checks, blank-name guards, built-in `memory`
guard) evaluates the RESOLVED value.

The identifier fields SHALL be exactly: (1) `repositories` map keys in every
registry map (`cache`, `idempotent`, `claimCheck`); (2) `beans` map keys;
(3) `intercepts` map keys (source URIs) and their action target values (`skipTo`,
`divertCopyTo`); (4) `mock:` references — `expects` map keys and `sequence`
entries; (5) `inputs[].to` values.

Assertion data SHALL NOT interpolate: input `body` and `headers` values,
`expectReply` blocks, expectation matcher contents, bean `methods` and `config`
values, repository stub targets, `settle`, and the route source PATH fields
(`routeFiles`, `routeFilesFromRoot`) all stay literal — the identifier pass never
touches them. Inline `routes` content is likewise untouched by the identifier
pass; it interpolates only through the route-source loading layer, exactly like
route-file content. Path and glob fields (`routeFiles`, `routeFilesFromRoot`)
SHALL never interpolate — declarations like
`routeFiles: ["${env:ROUTE_DIR:-routes}/demo.yaml"]` reach route resolution as
the literal text, and the run fails to open that literal path when it does not
exist. The scenario (integration-tier) vocabulary is out of scope for this
requirement.

A `${env:NAME}` placeholder WITHOUT a default, in any identifier field, not
present in the document `env:` map, SHALL fail document validation with exit code
2 and a message naming the environment variable and the field position (mirroring
the route-side wording), never a resolved value. Two keys of one map that resolve
to the same string SHALL fail document validation naming the map and the resolved
value (no silent stub shadowing). The intercept key verbatim-matching clause of
the declarative test document parsing requirement applies to the RESOLVED key:
interpolation happens first, then the resolved source URI matches verbatim (no
trimming, query parameters significant).

#### Scenario: repository stub key default matches the interpolated route reference (rc-4hexo)

- **GIVEN** a route file whose cache step declares
  `repository: "${env:CACHE_REPO_NAME:-persistent}"` and a test document
  declaring `repositories: { cache: { "${env:CACHE_REPO_NAME:-persistent}": memory } }`,
  with no `CACHE_REPO_NAME` variable resolved anywhere
- **WHEN** `camel test` runs the document
- **THEN** the route-side reference and the doc-side stub key both resolve to
  `persistent`, the stub registers, and the run passes — the
  "repository 'persistent' is not registered" error is gone

#### Scenario: document env steers both the route reference and the stub key (rc-l7m7t)

- **GIVEN** a route file whose cache step declares
  `repository: "${env:CACHE_REPO_NAME:-persistent}"`, a test document declaring
  `env: { CACHE_REPO_NAME: faststub }` and
  `repositories: { cache: { "${env:CACHE_REPO_NAME:-persistent}": memory } }`
- **WHEN** `camel test` runs the document
- **THEN** the route-side reference and the doc-side stub key both resolve to
  `faststub`, the stub registers under that name, and the run passes — steering
  through one shared layer preserves name-match parity by construction

#### Scenario: bean key default matches

- **GIVEN** a route invoking a bean named via `${env:BEAN_NAME:-audit}` and a
  test document declaring `beans: { "${env:BEAN_NAME:-audit}": { kind: echo } }`
- **WHEN** `camel test` runs the document
- **THEN** both sides resolve to `audit` and the stub bean handles the invocation

#### Scenario: intercept source and target defaults match

- **GIVEN** a route sending to `direct:${env:TARGET:-archive}` and a test
  document declaring an intercept keyed `"direct:${env:TARGET:-archive}"` with
  `skipTo: "mock:${env:SINK:-skipped}"`
- **WHEN** `camel test` runs the document
- **THEN** the intercept applies to the resolved source URI `direct:archive` and
  the copy lands on `mock:skipped`

#### Scenario: mock references in expects and sequence resolve

- **GIVEN** a test document whose `expects` key and `sequence` entries are
  `mock:${env:EP:-result}` and whose single input declares
  `to: "direct:${env:IN:-start}"`
- **WHEN** `camel test` parses the document
- **THEN** the expectation registers for bare endpoint `result`, the sequence
  entry normalizes to `result`, and the input targets `direct:start`

#### Scenario: no-default identifier fails naming the variable at exit 2

- **GIVEN** a test document declaring
  `repositories: { cache: { "${env:NO_SUCH_VAR}": memory } }` with the variable
  unresolved and absent from the document `env:` map
- **WHEN** `camel test` parses the document
- **THEN** parsing fails with exit code 2 and a message naming `NO_SUCH_VAR` and
  the field position, mirroring the route-side wording — the message names no
  resolved value

#### Scenario: no-default identifier resolves from the document env map

- **GIVEN** a test document declaring `env: { BEAN_NAME: audit }` and
  `beans: { "${env:BEAN_NAME}": { kind: echo } }`
- **WHEN** `camel test` parses the document
- **THEN** the bean key resolves to `audit` and the stub registers — no
  unresolved-variable error

#### Scenario: assertion data stays literal (anti-widening witness)

- **GIVEN** a test document whose input body, input headers, `expects` matcher
  body, and bean `config` value each contain text like `${env:PAYLOAD:-leaked}`
- **WHEN** `camel test` parses the document
- **THEN** the parsed fields carry the placeholder text verbatim — no value
  position interpolates, and the run compares and delivers the literal text

#### Scenario: escaped placeholder key stays literal

- **GIVEN** a test document declaring
  `repositories: { cache: { "$${env:CACHE_REPO_NAME:-persistent}": memory } }`
  and a route file whose repository reference is the same escaped form
- **WHEN** `camel test` parses the document and loads the route
- **THEN** both sides keep the literal name
  `${env:CACHE_REPO_NAME:-persistent}` (one `$` stripped by the shared escape
  grammar) and the stub registers under that literal name

#### Scenario: route file path never interpolates

- **GIVEN** a test document declaring
  `routeFiles: ["${env:ROUTE_DIR:-routes}/demo.yaml"]` where no such literal path
  exists
- **WHEN** `camel test` runs the document
- **THEN** route resolution receives the literal entry text unchanged and the run
  fails to open it — the path is never substituted

#### Scenario: empty default resolving to a blank name is a document error

- **GIVEN** a test document declaring
  `repositories: { cache: { "${env:NAME:-}": memory } }`
- **WHEN** `camel test` parses the document
- **THEN** the resolved key is empty and parsing fails with exit code 2 stating
  repository names must be non-blank — the blank-name guard sees the RESOLVED
  value

#### Scenario: default resolving to the built-in memory name is rejected

- **GIVEN** a test document declaring
  `repositories: { cache: { "${env:NAME:-memory}": memory } }`
- **WHEN** `camel test` parses the document
- **THEN** parsing fails with exit code 2 stating `memory` is a built-in
  repository name and cannot be stubbed — the built-in guard sees the RESOLVED
  value

#### Scenario: two keys resolving to the same name collide as a document error

- **GIVEN** a test document declaring
  `repositories: { cache: { "${env:A:-x}": memory, "x": memory } }`
- **WHEN** `camel test` parses the document
- **THEN** parsing fails with exit code 2 naming the map (`repositories.cache`)
  and the resolved value `x` — no silent stub shadowing

### Requirement: Unit-tier document env layer

A unit-tier `*.test.yaml` document MAY declare an optional `env:` map of fixture
values. The map MUST contain string keys and string values; a non-string value
(YAML number, boolean, or null) MUST fail document validation with an error naming
the `env` field. When the map is present, every unit-tier interpolation seam —
route-file loading (`routeFiles`, `routeFilesFromRoot`), inline `routes:`
interpolation, and doc-side identifier interpolation — MUST consult the map BEFORE
any inline `${env:NAME:-default}` default. The layer MUST be strictly
document-sourced: no ambient process-environment read, no passthrough allowlist, no
harness provisioning. Values in the `env:` map MUST NOT themselves be interpolated
(no recursive resolution); a value containing `${env:...}` text substitutes that
text verbatim. The `env:` map MUST NOT participate in tier derivation: a document
declaring `env:` and no `scenario:` vocabulary stays unit tier and runs LEAN.
Scenario-tier documents keep their own layered environment (ADR-0069 §4) and are
out of scope.

#### Scenario: non-string env value is a document error

- **GIVEN** a `.test.yaml` declaring `env: { CB_MS: 500 }` (YAML integer value)
- **WHEN** `camel test` parses the document
- **THEN** parsing fails with a document error naming the `env` field — fixture
  values are strings (numeric knobs resolve through the typed probe as quoted
  strings)

#### Scenario: env values are never themselves interpolated

- **GIVEN** a `.test.yaml` declaring `env: { A: "${env:B:-x}literal" }` and a route
  field `${env:A:-d}`
- **WHEN** the document's routes load
- **THEN** the field carries the verbatim text `${env:B:-x}literal` — the fixture
  value is data, not a template

#### Scenario: absent env map keeps default-only behavior

- **GIVEN** a `.test.yaml` without an `env:` map and a route with
  `title: ${env:LEAN_T:-hello}`
- **WHEN** the document's routes load
- **THEN** the field is `"hello"` — documents predating the layer behave exactly
  as before

#### Scenario: ambient variable without doc entry or default stays unresolved

- **GIVEN** a variable set in the ambient process environment, absent from the
  document `env:` map, referenced as `${env:AMBIENT_ONLY}` in a route value
  position
- **WHEN** the document's routes load
- **THEN** loading fails naming `AMBIENT_ONLY` — the ambient environment is never
  a resolution source in the unit tier

#### Scenario: env map does not change tier derivation

- **GIVEN** a `.test.yaml` declaring `env: { NAME: value }`, a route source, and
  expectations — no `scenario:` vocabulary
- **WHEN** `camel test` derives the document's tier
- **THEN** the document stays unit tier and runs through the LEAN runner

### Requirement: Camel.toml bean declarations in the test tiers

The FULL boot SHALL register the WASM bean plugins declared in the
profile-selected bean sections of the document's nearest `Camel.toml`
(e.g. `[default.beans.*]`) on the booted context's bean registry before
route compilation, through the same shared loader `camel run` uses, with
the same validations (plugin-name charset, `plugins_dir` validation,
canonical path-escape rejection) and the same project-root trust model. A
validation or load failure SHALL surface as a `full-boot-failure` document
error. This registration SHALL run only for the FULL boot. Notwithstanding
the smoke-path selection for all-in-memory documents, a scenario document
whose route source invokes a bean SHALL run through the full boot so the
bean executes on the booted context; a scenario document with a wired
scheme outside the boot set keeps today's `infra-unavailable` adapter
error (the carve-out applies only where the smoke path was the selected
outcome); in a build where no full boot exists
(no integration feature), such a document SHALL report the
`infra-unavailable` apparatus class naming the missing full boot instead
of silently running the smoke path. A build without the `wasm` feature
booting a document whose `Camel.toml` declares beans SHALL fail closed
with a `full-boot-failure` error naming the `wasm` feature and the
declared bean names. The LEAN tier SHALL NOT load user beans (including
WASM or native beans) — when a LEAN document's routes invoke a bean it
does not stub and only `Camel.toml` declares, `camel test` SHALL reject
the document before boot naming the bean, the file, and the tier policy,
reading the declared bean names from the same sealed, profile-selected
view the FULL boot loads; that read SHALL run only when the document has
an uncovered bean invocation, and any read failure SHALL fall back to
today's route-add failure rather than becoming a new rejection class. A
LEAN stub bean whose name matches a `Camel.toml` bean
declaration SHALL resolve to the stub; the two populations never share a
registry, so no silent shadowing occurs. LEAN documents with no
`Camel.toml` ancestor keep today's behavior (the stub registry alone is
populated); scenario documents with no `Camel.toml` ancestor keep the
existing named no-ancestor rejection.

#### Scenario: FULL boot registers Camel.toml WASM beans

- **GIVEN** a scenario document whose routes invoke `bean: text_utils`
  (method `upper`) and a project `Camel.toml` declaring
  `[default.beans.text_utils] plugin = "text_utils"` with the plugin
  present in the project's `plugins/` directory
- **WHEN** `camel test` runs the document on the FULL boot
- **THEN** the `bean:` step resolves to the WASM plugin, the route reply is
  the uppercased body, and the document passes (today this fails with
  `Bean not found: text_utils`)

#### Scenario: LEAN still refuses Camel.toml beans with a pointed error

- **GIVEN** a LEAN (unit-tier) document with no `beans:` block whose route
  invokes `bean: text_utils`, and a `Camel.toml` declaring
  `[default.beans.text_utils]`
- **WHEN** `camel test` runs the document
- **THEN** the document fails before boot with an error naming
  `text_utils`, the `Camel.toml` that declares it, the LEAN policy that user
  beans are never loaded, and the escapes (declare a stub bean or use a
  scenario document) — never a bare `Bean not found`

#### Scenario: LEAN stub wins over a same-named Camel.toml bean

- **GIVEN** a LEAN document whose `beans:` block declares a stub named
  `text_utils`, and a `Camel.toml` that also declares
  `[default.beans.text_utils]` as a WASM plugin whose plugin file is
  absent from `plugins/` (loading it would fail loudly)
- **WHEN** `camel test` runs the document
- **THEN** the stub executes with stub semantics, the document passes (no
  attempt to load the absent plugin was made), and the collision resolved
  by tier isolation, not by silent shadowing

#### Scenario: no Camel.toml keeps stub-only behavior

- **GIVEN** a LEAN document that declares its stub beans and has no
  `Camel.toml` ancestor
- **WHEN** `camel test` runs the document
- **THEN** behavior is unchanged: the stub registry alone is populated and
  the document runs as today

#### Scenario: no-wasm build fails closed naming feature and bean

- **GIVEN** a build of `camel-cli` without the `wasm` feature but with a
  full-boot-capable feature set, and a scenario document whose `Camel.toml`
  declares `[default.beans.text_utils]`
- **WHEN** `camel test` boots the document
- **THEN** the boot fails closed with a `full-boot-failure` error naming
  the `wasm` feature and `text_utils`, and no `Bean not found` error from
  the route compiler is produced

#### Scenario: bean-invoking all-fake document runs through the full boot

- **GIVEN** a scenario document whose wired endpoints are all `fake:` and
  whose route source invokes a bean declared in `Camel.toml` with the
  plugin present
- **WHEN** `camel test` runs the document
- **THEN** the document runs through the full boot — the bean loads and the
  routes compile on the booted context (observable counterpart: the same
  document with the plugin file absent fails with the named plugin
  rejection, where the smoke path would have passed it)

#### Scenario: bean-invoking document in a build without the full boot

- **GIVEN** a build of `camel-cli` with no integration feature (no full
  boot compiled) and a scenario document whose route source invokes a bean
- **WHEN** `camel test` runs the document
- **THEN** the document reports the `infra-unavailable` apparatus class
  naming the missing full boot, and no smoke-path pass is reported

#### Scenario: plugin validation failures fail the boot loudly

- **GIVEN** a scenario document whose `Camel.toml` declares a bean whose
  plugin name contains characters outside alphanumeric/`-`/`_`, or whose
  plugin file is missing from `plugins/`, or whose resolved plugin path
  escapes the plugins directory
- **WHEN** `camel test` boots the document on the FULL tier
- **THEN** the boot fails with the same named rejection `camel run`
  produces for the same input, surfaced as a `full-boot-failure` document
  error

### Requirement: Failure expectation assertion

A unit-tier test document SHALL support an optional top-level
`expectFailure` key that asserts the run ends in an eligible route failure
surfaced through `direct:` input delivery. The key SHALL be either an empty
mapping (match any eligible failure) or a mapping whose sole optional field
is `message`. `message` SHALL use the strict body-entry grammar (the
`expects.bodies` grammar): a bare string is exact `equals`; a mapping with
exactly one recognized body-matcher key selects that matcher; a mapping
with zero, multiple, or unrecognized keys, a bare array or non-string
scalar, and an explicit null are document errors. A `regex` payload SHALL
compile at parse time. `expectFailure` set to null, or to any non-mapping
value, SHALL be a document error.

The assertion target SHALL be the rendered route-failure error: the
`Display` of the surfaced `CamelError` — the text the document-error line
carries after `input to <to> failed: `. `equals` SHALL match the full
rendered text: a declarative `fail` bean with message `M` renders
`Processor error: M`; without a configured message it renders
`Processor error: fail bean <name>`.

Eligibility SHALL be decided by error class, not message content: a
delivery error qualifies as an eligible route failure unless it is a
harness or authoring fault — endpoint creation failure (including a
missing `direct:` consumer), producer creation failure, unregistered
component, invalid URI, configuration error, or shutdown/stop signaling.
Harness and authoring faults SHALL remain document errors even under
`expectFailure`; the assertion SHALL NOT turn them into passing verdicts.

`expectFailure` SHALL be mutually exclusive at parse time with a non-empty
`expects` map, with `sequence`, and with any input-level `expectReply`;
each conflict SHALL be a document error naming both keys. A document
declaring `expectFailure` SHALL declare at least one input; with no inputs
the document SHALL be a document error. `beans`, `repositories`,
`intercepts`, `env`, `settle`, and plain `inputs` SHALL remain declarable.

The verdict SHALL be decided at delivery time, and a document declaring
`expectFailure` SHALL NOT emit a `<settle>` row. The first eligible route
failure decides: a matching error produces one `PASS` row labeled
`<failure>` whose stdout line carries the actual rendered error (keeping
the typed diagnostic visible per the typed evaluation error requirement),
the remaining inputs are not delivered, and settling and endpoint
evaluation are skipped; a non-matching eligible failure produces one `FAIL`
row labeled `<failure>` naming the expected matcher and the actual rendered
error; when every input delivers cleanly, the run produces one `FAIL` row
labeled `<failure>` stating the route did not fail, decided before
settling. The `<failure>` label SHALL participate in declared-case
accounting like `<settle>` and `<sequence>`.

A scenario-tier document (the `scenario:` vocabulary) declaring
`expectFailure` SHALL be rejected as `doc-validation` by the scenario
parser's unknown-field rule, exit 2.

#### Scenario: Matching failure passes

- **GIVEN** a unit-tier document whose route invokes a declarative `fail`
  bean with message `boom`, one `direct:` input, and
  `expectFailure: {message: {contains: "boom"}}`
- **WHEN** the runner delivers the input and the route fails
- **THEN** the run prints one `PASS` row labeled `<failure>` whose line
  carries the actual rendered error `Processor error: boom`, counts the row
  into `passed`, and exits 0

#### Scenario: equals matches the full rendered error

- **GIVEN** the same route and
  `expectFailure: {message: {equals: "Processor error: boom"}}`
- **WHEN** the delivery fails with that error
- **THEN** the run prints one `PASS` row labeled `<failure>` and exits 0

#### Scenario: Regex matcher on the rendered error

- **GIVEN** a unit-tier document whose route invokes a declarative `fail`
  bean named `gate` with no configured message and
  `expectFailure: {message: {regex: "fail bean [a-z]+"}}`
- **WHEN** the delivery fails with the rendered error
  `Processor error: fail bean gate`
- **THEN** the run prints one `PASS` row labeled `<failure>` and exits 0

#### Scenario: Route succeeds but failure expected

- **GIVEN** a unit-tier document with `expectFailure: {}` whose route
  delivers to a `mock:` endpoint without failing, one `direct:` input
- **WHEN** every input delivers cleanly
- **THEN** the run prints exactly one `FAIL` row labeled `<failure>`
  stating the route did not fail, emits no `<settle>` row, counts the row
  into `failed`, and exits 1

#### Scenario: Mismatched failure message

- **GIVEN** a unit-tier document whose route fails with message `boom` and
  `expectFailure: {message: {equals: "other"}}`
- **WHEN** the delivery fails with the non-matching error
- **THEN** the run prints one `FAIL` row labeled `<failure>` naming the
  expected matcher and the actual rendered error, and exits 1

#### Scenario: Harness faults stay document errors

- **GIVEN** a unit-tier document declaring `expectFailure: {}` whose input
  targets `direct:` (empty endpoint name, rejected with the invalid-URI
  class) and a second document whose input targets `direct:missing` (no
  consumer registered, rejected with the endpoint-creation class)
- **WHEN** each delivery fails with its harness error class
- **THEN** both failures remain document errors, no `<failure>` row is
  produced for either, and the process exits 2

#### Scenario: Parse-time conflict and grammar rejections

- **GIVEN** documents declaring `expectFailure` together with a non-empty
  `expects` map, with `sequence`, with an input-level `expectReply`, or
  with no `inputs`; `expectFailure: null`; a non-mapping `expectFailure`;
  an unknown key inside the mapping; a `message` with an unknown matcher
  key, multiple keys, or a non-compiling `regex`; or `message: null`
- **WHEN** the document is parsed
- **THEN** each rejection is a document error with a clear message naming
  the offending keys, reported through the existing parse-error protocol,
  and `camel test` exits 2

#### Scenario: Multi-input first eligible failure decides

- **GIVEN** a unit-tier document with `expectFailure: {message: {contains: "boom"}}`
  whose first input targets a route failing with `boom` and whose second
  input targets a route failing with a different message
- **WHEN** the first delivery fails and matches
- **THEN** the run prints one `PASS` row labeled `<failure>`, the second
  input is not delivered, and the process exits 0

#### Scenario: Clean delivery decides before settling

- **GIVEN** a unit-tier document with `expectFailure: {}` whose route
  delivers to a `mock:` endpoint cleanly
- **WHEN** all inputs deliver
- **THEN** the `<failure>` row is produced without entering the settle
  phase, and no `<settle>` row can appear for the document

#### Scenario: Scenario-tier document rejected

- **GIVEN** a document with a `scenario:` section that also declares
  `expectFailure`
- **WHEN** `camel test` parses the document
- **THEN** the scenario parser rejects the unknown field as
  `doc-validation` and the process exits 2

#### Scenario: Documents without expectFailure keep today's behavior

- **GIVEN** a unit-tier document without `expectFailure` whose route fails
  during input delivery
- **WHEN** the run executes
- **THEN** the failure remains a document error reported on stderr with no
  verdict rows, the JUnit report carries an `<error>` testcase, and the
  process exits 2

#### Scenario: Typed diagnostic stays visible on pass

- **GIVEN** a unit-tier document with `expectFailure` whose route fails
  with a typed evaluation error
- **WHEN** the error matches and the row passes
- **THEN** the `PASS <failure>` line carries the rendered error text
  (class and step identification), so the typed diagnostic remains in the
  output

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

### Requirement: Unit tier route files materialize templates and templated routes

The unit-tier runner (`camel test --unit`) SHALL load `routeFiles` and
`routeFilesFromRoot` route files through the same discovery two-pass the boot tier uses, so
`templates:` and `templated_routes:` declared in route files materialize into runnable routes
exactly as `camel run` and the scenario tier materialize them — including across files of one
document (a template declared in one file, instantiated in another). A declared route-file
path containing glob metacharacters (`*`, `?`, `[`, `]`, `{`, `}`) SHALL be rejected as a
document error naming the path (declared paths are literal files, not patterns); the
reserved-suffix gate applies to the original declared path. The document `env:` map SHALL
remain the first resolution layer, inline `:-default`s the second, and the ambient environment
SHALL remain unreachable. The loader's typed env probe parity SHALL hold for ordinary route
positions (string-valued positions keep string typing, integer-typed whole-scalar placeholders
coerce); template parameter values are NOT route positions — after env interpolation each
parameter SHALL be coerced to its DECLARED parameter type at materialization resolution, so a
non-numeric document-env value in a `Number`-typed parameter position fails materialization
naming the parameter, type, and value (resolution validates coercibility against the declared
type; whole-node substitution then emits the typed number — the route typed probe never sees
parameter positions). An aggregate instance materialization failure SHALL be
reported as a document error (apparatus class, exit 2) with one line per failing instance
naming the route file, the template reference, and the explicit route id when declared;
a duplicate materialized route id SHALL be a separate document error naming the route file
and the route id (it carries no template reference). A missing declared route file SHALL be
reported (naming the file) before any sibling file's parse failure or unresolved-env failure,
via the declared-order existence pre-check the boot tier uses. A declared literal path
containing glob metacharacters, or not representable as UTF-8, SHALL be rejected as a
document error naming the original anchored spelling. Runner-rendered path fields in every
document error SHALL use the original anchored spelling; when multiple declarations produce
the same discovery path, the first declared spelling is used. Template-free route files in supported
YAML form
SHALL load with unchanged executable routes and the same document-error classes and message
wording as the per-file loader produces today — with these explicit exceptions: a `.json`
route file now loads through discovery's JSON arm (previously it was sent to the YAML
loader), an unknown
extension fails `UnsupportedExtension`, and a route file carrying the reserved
`.test.yaml`/`.job.yaml` suffix fails loud naming the path (previously a schema parse error);
when an earlier declared file fails parse or env resolution and a later declared file is
missing, the missing
file is the reported error (boot-tier precedence, not the per-file loader's parse-first
order). Spelling inside DSL-generated diagnostic payloads (e.g. a parser-embedded missing
`source_file` reference) may follow the loader's own resolution — the unchanged-wording
requirement does not extend inside such payloads.

#### Scenario: templated route file materializes in the unit tier (routeFiles)

- **GIVEN** a `.test.yaml` whose `routeFiles` reference one route file containing one template
  (`direct:{{name}}` → `mock:{{name}}`) and two `templated_routes` instantiations with
  explicit route ids producing `direct:t1` and `direct:t2`
- **WHEN** the unit tier boots the document and sends one input to each of `direct:t1` and
  `direct:t2`
- **THEN** both sends complete through the materialized routes (arrival at `mock:t1` and
  `mock:t2`), where the per-file parse previously booted zero routes

#### Scenario: template and instantiation split across files materialize (routeFilesFromRoot)

- **GIVEN** a project with `Camel.toml` at its root, a `.test.yaml` declaring
  `routeFilesFromRoot: [routes/tpl.yaml, routes/inst.yaml]` where `routes/tpl.yaml` declares
  the template and `routes/inst.yaml` declares two instantiations of it (explicit route ids
  `t1`, `t2`)
- **WHEN** the unit tier loads the document
- **THEN** both materialized routes exist and accept sends — materialization is document-wide,
  not per-file

#### Scenario: instance materialization failure names file, template, and route id

- **GIVEN** a `.test.yaml` whose `routeFiles` reference a route file with a `Number`-typed
  template parameter and a `templated_routes` instantiation declaring an explicit
  `route_id: bad1` and a non-numeric value for that parameter
- **WHEN** the unit tier loads the document
- **THEN** the run exits 2 as a document error whose message names the route file, the
  template reference, and the explicit route id `bad1`, with the materialization failure
  naming the parameter, its declared type, and the offending value — no silent zero-route boot

#### Scenario: document env fixture resolves a typed template parameter (numeric and invalid)

- **GIVEN** two otherwise-identical documents (route file mirroring the
  `envtyped_route_docs.rs` typed-template shape: template with a `type: number` parameter
  `delay` consumed as the entire whole-node `delay: "{{delay}}"` value, instantiated through
  `templated_routes` with `delay: "${env:T_MS}"`), one declaring `env: { T_MS: "1" }` and one
  declaring `env: { T_MS: soon }`
- **WHEN** the unit tier loads each document
- **THEN** the numeric document materializes with the numeric delay (route exists and runs —
  resolution validated coercibility, whole-node substitution emitted the number), and the
  invalid document fails materialization reporting
  `parameter 'delay' declared type number but value 'soon' is not coercible` (lowercase
  `number`) — declared-type coercion at resolution, not the route typed probe

#### Scenario: template-free route file keeps today's routes, errors, and classes

- **GIVEN** a `.test.yaml` whose `routeFiles` reference a template-free route file (plain
  `routes:` list, optionally with `${env:NAME:-default}` placeholders), plus three single-fault
  documents: one referencing a missing file, one with an unresolved no-default placeholder,
  one with malformed YAML
- **WHEN** the unit tier loads each document
- **THEN** the template-free document's loaded routes execute exactly as before this
  requirement (same endpoints, same step behavior); the missing-file document exits 2 with
  today's `IO error: Failed to read metadata of <path>` wording; the unresolved-placeholder
  document exits 2 naming the variable with today's `Environment variable '<var>' not set
  (required by <path>)` wording; the malformed-YAML document exits 2 with today's
  `Route error: <parse message> (in <path>)` wording

