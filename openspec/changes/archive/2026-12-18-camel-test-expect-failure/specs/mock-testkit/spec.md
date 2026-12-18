## ADDED Requirements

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

## MODIFIED Requirements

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
