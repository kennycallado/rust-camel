## ADDED Requirements

### Requirement: Permission value sources enforce exactly-one at parse time

Once a route document deserializes into the authoring AST and permission
lowering reaches a `security_policy.permission` value-source mapping
(`yaml_source_to_value_source` in `crates/camel-dsl/src/yaml.rs`, rc-gddb2
REJECT-ON-AMBIGUITY), the DSL SHALL reject it at parse time unless it
specifies exactly one non-null source among `literal`, `header`, and
`property`. Malformed value-source mappings (deserialization type errors)
and earlier permission-form checks MAY fail first with their own errors;
this requirement governs the lowering-stage exactly-one rejection. The
rejection SHALL be a route error whose message names the field
(`resource` or `action`), contains `must specify exactly one of: literal,
header, or property`, and reports the set of non-null sources found —
`none set` when no source is non-null, otherwise the sources in the
canonical order `literal, header, property` (e.g. `(set: literal, header)`).
An explicit `null` sibling SHALL count as absent (serde `Option`
deserialization), so a mapping with one non-null source and one or more
explicit `null` siblings is accepted, while a mapping whose sources are
all `null` or absent fails with `(set: none set)`. A `resource` or
`action` field with no mapping authored at all — or explicitly `null` —
SHALL NOT trip this rejection: each field independently falls back to its
documented default header source (`x-resource` for `resource`, `x-action`
for `action`). A mapping that sets exactly one source SHALL resolve to the
corresponding `PermissionValueSource` variant (`Literal`, `Header`, or
`Property`). The parse-time behavior is owned by this DSL requirement; the
route-lint requirement "R-SCHEMA mirrors runtime exactly-one permission
value sources" cites the parser anchor and mirrors this message wording in
schema diagnostics, owning lint severity, count, and anchoring.

#### Scenario: single literal source resolves

- **GIVEN** a route whose `security_policy.permission.action` sets only
  `action: { literal: "read" }`
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the action resolves to the `Literal`
  value source carrying `"read"`

#### Scenario: single header source resolves

- **GIVEN** a route whose `security_policy.permission.resource` sets only
  `resource: { header: "CamelResourceId" }`
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the resource resolves to the `Header`
  value source carrying `"CamelResourceId"`

#### Scenario: single property source resolves

- **GIVEN** a route whose `security_policy.permission.resource` sets only
  `resource: { property: "route.resource" }`
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the resource resolves to the `Property`
  value source carrying `"route.resource"`

#### Scenario: no source key is rejected

- **GIVEN** a route whose `security_policy.permission.resource` is an
  empty mapping (`resource: {}`)
- **WHEN** the route document is parsed
- **THEN** parsing fails with a message containing `security_policy
  permission resource`, `exactly one`, and `(set: none set)`

#### Scenario: two sources are rejected

- **GIVEN** a route whose `security_policy.permission.resource` sets two
  sources (e.g. `literal` and `header`), or whose `action` sets two
  sources (e.g. `header` and `property`)
- **WHEN** the route document is parsed
- **THEN** parsing fails with a message naming the offending field
  (`resource` or `action`), containing `exactly one`, and listing the
  found sources in canonical order (e.g. `(set: literal, header)`)

#### Scenario: three sources are rejected

- **GIVEN** a route whose `security_policy.permission.resource` sets all
  three sources (`literal`, `header`, and `property`)
- **WHEN** the route document is parsed
- **THEN** parsing fails with a message containing `security_policy
  permission resource` and the full canonical set `(set: literal, header,
  property)`

#### Scenario: absent field keeps the default header source

- **GIVEN** a route whose `security_policy.permission` declares a `policy`
  but no `resource` or `action` mapping at all
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the resource/action resolve to the
  documented defaults (the `x-resource` / `x-action` header sources) —
  no exactly-one rejection is raised for the absent keys
