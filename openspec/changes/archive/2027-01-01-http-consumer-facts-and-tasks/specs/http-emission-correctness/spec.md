## ADDED Requirements

### Requirement: Consumer request header ingestion

The HTTP consumer SHALL build exchange headers from an inbound wire
request in a fixed order. It SHALL first copy each client header whose
name does not start with `camel` in ASCII case-insensitive comparison.
It SHALL drop every inbound client header whose name starts with `camel`
(the Apache Camel default inbound filter). It SHALL then set the consumer
facts `CamelHttpMethod`, `CamelHttpPath`, `CamelHttpQuery`, and each
`CamelHttpPath_<param>` header produced by the existing REST parameter
projection (`path_param_headers`), unchanged. The existing projection's
case-insensitive replacement applies when two REST parameters differ only
by case. This change does not alter that projection and tracks
case-collision handling separately. A client header SHALL NOT overwrite
or delete a consumer fact or a projected parameter header. The filter
predicate SHALL match the first five bytes `camel` in any letter case.
Existing non-Camel header conversion and duplicate handling SHALL stay
unchanged: a client header name is Title-Cased on copy, a header value is
copied only when `HeaderValue::to_str()` returns `Ok`, and `set_header`
replaces prior case-insensitive equivalents so a repeated field's later
value wins. The filter SHALL apply only to exchange header population.
Boundary authentication SHALL continue to read the raw inbound header
map, including any `Camel*` header.

#### Scenario: client camel path header cannot replace the real path

- **GIVEN** an inbound request to `/users/42` with client header
  `camelhttppath: /evil`
- **WHEN** the consumer builds the exchange headers
- **THEN** exact `header("CamelHttpPath")` equals `/users/42`

#### Scenario: client camel path-param header cannot override the matched param

- **GIVEN** a REST template match with path parameter `id=42` and an
  inbound client header `camelhttppath_id: ../x`
- **WHEN** the consumer builds the exchange headers
- **THEN** `header("CamelHttpPath_id")` equals `42`

#### Scenario: normal client header still arrives

- **GIVEN** an inbound request with client header `X-Foo: bar`
- **WHEN** the consumer builds the exchange headers
- **THEN** the exchange carries `X-Foo` with value `bar`

#### Scenario: inbound filter drops camel names in mixed case

- **GIVEN** an inbound request to `/users/42` with client headers
  `CamelCustom: a`, `CaMeLFoo: b`, and `camelhttppath: /evil`
- **WHEN** the consumer builds the exchange headers
- **THEN** case-insensitive lookup finds no `CamelCustom` or `CaMeLFoo`
  entry under any letter case, and lookup of `camelhttppath` returns the
  generated consumer fact `/users/42`

#### Scenario: raw authentication headers stay outside the filter

- **GIVEN** a route whose credential source is a header named
  `CamelApiKey`, and an inbound request carrying `CamelApiKey: secret`
- **WHEN** the consumer builds the exchange headers and runs boundary
  authentication
- **THEN** authentication succeeds by extracting the credential from the
  raw inbound header map, and case-insensitive lookup finds no
  `CamelApiKey` entry in the exchange headers

### Requirement: Policy documentation consumer request direction

ADR-0057 SHALL document a consumer request direction rule. The rule SHALL
state the inbound `Camel*` filter (case-insensitive `camel` prefix), the
consumer fact set that wins over client headers, and the order: copy
client headers first, then set consumer facts.

#### Scenario: ADR-0057 defines the consumer request direction

- **GIVEN** the change is complete
- **WHEN** `docs/adr/0057-http-header-emission-policy.md` is inspected
- **THEN** it defines the inbound `Camel*` filter and the consumer fact
  precedence for the request direction
