# Design: permission-value-source-spec

## Approach

Author a canon delta under `openspec/changes/permission-value-source-spec/specs/dsl/spec.md`
(`## ADDED Requirements`) that pins the parse-time exactly-one rule for
`security_policy.permission` `resource`/`action` value sources, then cite
the existing implementation and tests as evidence. The probe below records
the observable contract read from code and tests; every scenario in the
delta is grounded in one of the named tests.

## Probe — observable contract (yaml.rs)

Anchor: `yaml_source_to_value_source` (`crates/camel-dsl/src/yaml.rs:585-616`),
invoked from the AST→model lowering at `:884-897` with
`field = "resource"` / `"action"`. Error kind: `CamelError::RouteError`.

- **Scope of the rule.** The check runs only when a value-source mapping is
  authored for `resource` or `action`. `RouteDslPermissionPolicy.resource`
  / `.action` are `Option<RouteDslPermissionValueSource>` with
  `#[serde(default)]` (`route_ast.rs:317-328`); when the key is absent
  entirely, the lowering substitutes the defaults
  `Header("x-resource")` / `Header("x-action")` (`yaml.rs:888-897`).
  Grounded: `parse_security_policy_permission` (:3731, no resource/action
  keys → default headers asserted) and the README's field table
  (`defaults to the x-resource/x-action header`).
- **Non-null counting.** The three source keys are `Option<String>` with
  `#[serde(default)]` (`route_ast.rs:343-350`): an explicit `null` sibling
  deserializes to `None` and counts as absent — same semantics the
  route-lint R-SCHEMA requirement pins on the schema side ("runtime accepts
  it: serde treats null as absent", route-lint spec :1086-1088). Nuance
  recorded honestly: among the cited tests there is no dedicated runtime
  null-sibling fixture; this treatment is verified by code reading
  (`yaml.literal.as_ref()` on `Option`) plus the schema-side scenario.
- **Accepted single-key shapes.** Exactly one non-null source resolves to
  `camel_auth::PermissionValueSource::{Literal, Header, Property}`.
  Grounded: `parse_security_policy_permission_full_shape` (:3774,
  `resource: {header: …}`, `action: {literal: …}`),
  `parse_security_policy_permission_property_single_key_resolves` (:4630,
  `resource: {property: …}` → Property variant asserted).
- **Defaults are independent per field and SHALL-pinned.** Omitted and
  explicitly `null` `resource`/`action` each fall back to their own
  default (`x-resource` / `x-action`) without tripping exactly-one
  (yaml.rs:884-897 `unwrap_or` per field); a mapping present with all
  sources `null`/absent fails with `(set: none set)`, and a `null`
  sibling beside one non-null source does not count.
- **Rejected zero-key shape.** Error message
  `security_policy permission {field} must specify exactly one of: literal, header, or property (set: none set)`.
  Grounded: `parse_security_policy_permission_no_source_key_rejected`
  (:4608, `resource: {}` → asserts field name, `exactly one`, `none set`).
- **Rejected multi-key shapes.** Same message with `(set: {found})` where
  `found` is the non-null sources in canonical order `literal, header,
  property` (the found-list is built in that array order, yaml.rs:589-603).
  Test assertions (substring containment only): the two-key tests assert
  the field name (`security_policy permission resource` / `… action`),
  `exactly one`, and the source names involved; the three-key test
  (:4582) asserts the field name and the source names only — none of the
  multi-key tests assert the
  `(set: …)` list, its format, or its order
  (`parse_security_policy_permission_multi_key_resource_rejected`
  :4532, literal+header on `resource`;
  `parse_security_policy_permission_multi_key_action_rejected` :4557,
  header+property on `action`;
  `parse_security_policy_permission_all_three_source_keys_rejected` :4582,
  all three on `resource`). The set-list format and canonical ordering are
  code-backed (yaml.rs:598-606) and pinned in the requirement at that
  strength; the zero-key test additionally asserts the `none set` marker
  (:4608).
- **Message shape pinned** (matches the wording route-lint already canonizes
  as "the exact runtime error wording"): prefix
  `security_policy permission ` + field name (`resource`/`action`) +
  ` must specify exactly one of: literal, header, or property (set: ` +
  (`none set` | canonical-order comma-separated list) + `)`. Tests assert
  substring containment (`none set` marker, field name, source names),
  not byte equality; the full `(set: …)` format and canonical ordering
  are code-backed (yaml.rs:598-606), not test-asserted — the requirement
  pins the wording from the code, at the granularity R-SCHEMA canonizes.
- **Adjacent rejections (context, not this requirement's scope).**
  `parse_security_policy_permission_empty_policy_rejected` (:3873, empty
  `policy` string) and `parse_security_policy_permission_with_all_required_rejected`
  (:4083, `all_required` with permission form) pin neighboring permission
  validations; the security_policy form-selection exactly-one
  (:758-763) is a separate contract.

## Placement

`openspec/specs/dsl/spec.md` has no `security_policy` requirement today
(the mission order's "~:107" pointer lands on circuit-breaker scenarios;
a full-heading grep confirms no security_policy paragraphs exist in that
file). Placement is therefore a fully new requirement via
`## ADDED Requirements` in the delta, written in the file's existing style
(`### Requirement:` + `#### Scenario:` GIVEN/WHEN/THEN bullets, "The DSL
SHALL …" body). Chosen requirement title:
**`Permission value sources enforce exactly-one at parse time`**.
Ownership split: the DSL owns parse-time behavior (this requirement); the
route-lint requirement "R-SCHEMA mirrors runtime exactly-one permission
value sources" (`openspec/specs/route-lint/spec.md` :1051) cites the
parser anchor `yaml_source_to_value_source`, mirrors the message wording
in schema diagnostics, and owns lint severity, count, and span anchoring.
The delta cross-references the lint requirement rather than duplicating
its diagnostic text (single-source canon).

## AC2 — stale-claim resolution (grep result)

A versioned doc documenting permission value-source behavior **exists**:
`crates/camel-dsl/README.md` §permission (field table at :736-743, prose at
:744-746). It is **stale**: the sentence "When several are set, resolution
follows that order (`literal`, then `header`, then `property`)." describes
the pre-rc-gddb2 implicit precedence and contradicts the shipped
reject-on-ambiguity behavior. No other versioned doc claims a precedence:
`docs/src/services/auth.md` and `docs/src/yaml-dsl/top-level-blocks.md`
document `security_policy` without value-source precedence wording;
`docs/src/user-telemetry.md:130` and `docs/src/yaml-dsl/step-verbs/basic.md:80`
match the grep on unrelated surfaces (metric label projections, endpoint
value sources). `docs/**` and `crates/**` are outside this mission's
writable zone (`openspec/changes/permission-value-source-spec/**` only), so
the correction goes to the park as a master bd note: update the README
sentence to "Declare exactly one; a mapping with none or several fails at
load time naming the field and the set of sources found." and close r_glm's
stale-claim note on rc-gddb2 with that pointer.

## Affected crates

- None. `camel-dsl` is read as evidence; no crate is modified.

## Architecture boundaries

Canon documentation only: the DSL domain spec (authoring surface) gains the
parse-time requirement; the route-lint domain keeps the schema mirror. No
Runtime / Components / Services / Languages / Functions surface is
described or changed. Domain language per CONTEXT-MAP.md:147 (SecurityPolicy
boundary: DSL declares, Runtime wraps).

## Alternatives considered

- **MODIFIED requirement in dsl spec** — rejected: no existing dsl
  requirement covers security_policy, so there is nothing to modify; ADDED
  is the only structurally valid delta.
- **Duplicate the R-SCHEMA diagnostics text in the dsl spec** — rejected:
  the lint rule already canonizes the exact wording and cites the runtime
  anchor; duplicating it would create two sources of truth for one
  contract. The dsl requirement pins the parse-time rule and names the lint
  requirement as its schema mirror.
- **Fold the absent-field default into route-lint** — rejected: the default
  is a parse-time (DSL) behavior, observable without the linter; it belongs
  in the dsl domain where route documents are specified.
