## ADDED Requirements

### Requirement: XSD schema-set discovery refusals

The XSD schema-set discovery layer (`schema_set.rs`) SHALL refuse, with an
endpoint-class error at endpoint creation (before any bridge call):

- any input to virtual-path normalization — the literal root basename, an
  alias value, or a resolved import/include target — that contains a
  backslash `\`, a question mark `?`, or a hash `#`, whether literal or
  produced by the single percent-decode applied to alias values and resolved
  targets; and
- any schema resource whose bytes declare a DOCTYPE.

Exact-match absolute alias URI keys are NOT subject to this refusal (they are
validated as absolute URIs and never normalized).

This policy is a deliberate fail-closed superset of the Java xml-bridge
reference: the bridge refuses raw `?`/`#` only in relative references and
`\` via `normalizeVirtual`, treating `?`/`#` as filename data in root names,
alias values, and decoded references, and it refuses DOCTYPE-bearing
resources only at first validate (`preparseForDoctype`). Rust refuses the
same inputs earlier (endpoint creation) and uniformly in every normalization
position, including decoded `?`/`#` the bridge would accept post-decode.

#### Scenario: separator-bearing root filename refused at endpoint creation

- **GIVEN** a schema root whose file name contains a backslash, `?`, or `#`
- **WHEN** the endpoint is created
- **THEN** endpoint creation fails with an endpoint-class refusal error and no
  bridge call is made

#### Scenario: separator-bearing import target refused at endpoint creation

- **GIVEN** a root schema importing `weird?.xsd` (or `a\b.xsd`, `c#d.xsd`)
  from a nested importer or as an alias value
- **WHEN** the endpoint is created
- **THEN** the discovery layer refuses the virtual path with an
  endpoint-class refusal error before any bridge call

#### Scenario: decoded-delimiter import target refused at endpoint creation

- **GIVEN** a root schema importing `nested/child%23v1.xsd` or
  `nested/child%3Fv1.xsd`, whose single percent-decode produces `#` / `?`
- **WHEN** the endpoint is created
- **THEN** the discovery layer refuses the decoded virtual path with an
  endpoint-class refusal error (the bridge would accept the decoded key;
  Rust refuses it fail-closed)

#### Scenario: DOCTYPE-bearing schema resource refused at endpoint creation

- **GIVEN** a schema resource whose XML declares a DOCTYPE
- **WHEN** the endpoint is created
- **THEN** the discovery layer refuses the resource with an endpoint-class
  refusal error before any bridge call

#### Scenario: otherwise-valid separator-free schema sets remain accepted

- **GIVEN** a schema set whose virtual paths are separator-free after the
  applicable percent-decode (literal root basename, decoded alias values,
  decoded resolved targets) and whose resources declare no DOCTYPE
- **WHEN** the endpoint is created
- **THEN** discovery succeeds and behavior is unchanged
