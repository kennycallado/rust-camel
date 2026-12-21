# Proposal: permission-value-source-spec

## Why

Mission 184 (bd rc-gddb2) shipped REJECT-ON-AMBIGUITY for
`security_policy.permission` `resource`/`action` value sources: a route
document that sets zero or more than one of `literal` / `header` /
`property` on a value-source mapping fails at parse time with a loud error
naming the field and the set of found sources
(`crates/camel-dsl/src/yaml.rs` `yaml_source_to_value_source`, error at
:605; tests `parse_security_policy_permission_*` in the same file). That
mission was forbidden from touching the openspec zone, so the canon delta
was deferred to bd rc-eng9c (this change).

Canon today: the route-lint spec pins the schema mirror
("R-SCHEMA mirrors runtime exactly-one permission value sources",
`openspec/specs/route-lint/spec.md` :1051), but `openspec/specs/dsl/spec.md`
does not pin the parse-time runtime rule itself. The runtime contract —
what a route author sees when a permission value source is ambiguous — is
observable behavior with no dsl-domain requirement. This change closes that
gap with an ADDED requirement grounded in the existing tests.

## What Changes

- ADD a requirement under `openspec/changes/permission-value-source-spec/specs/dsl/spec.md`
  (`## ADDED Requirements`) pinning the parse-time exactly-one rule for
  `security_policy.permission` `resource`/`action` value sources: accepted
  single-key shapes, rejected zero-key and multi-key shapes, the error
  message shape, explicit-`null`-sibling-as-absent semantics, and the
  absent-field default (`x-resource` / `x-action` headers).
- Cross-reference the route-lint R-SCHEMA requirement as the schema mirror;
  do not duplicate its diagnostics text here.
- No production code changes, no Rust test additions, no docs/** edits:
  the implementation and tests already exist and are cited as evidence.

## Acceptance criteria

- The delta adds exactly one requirement to the `dsl` domain with scenarios
  grounded in the named existing tests (single-key accepted for each of
  `literal` / `header` / `property`; zero-key rejected naming the field and
  `none set`; two-key and three-key rejected naming the offending field and
  the found sources). Grounding is recorded at two strengths and kept
  distinct in `design.md`: the tests assert message substrings (field name,
  `exactly one`, `none set`, source names); the set-list format, canonical
  ordering, and null-sibling semantics are verified from the code
  (`yaml.rs:585-616`) and pinned at that strength in the requirement.
- `openspec validate permission-value-source-spec --type change --json`
  and `--strict --json` pass with zero issues; `openspec validate --specs
  --json` keeps existing canon valid.
- Targeted evidence: `cargo test -p camel-dsl security_policy_permission`
  passes (existing tests, recorded counts).
- AC2 (stale-claim resolution) recorded in `design.md`: a versioned doc
  documenting value-source behavior exists (`crates/camel-dsl/README.md`
  §permission) but still carries the pre-rc-gddb2 precedence sentence;
  correction is out of this mission's writable zone and goes to the park
  for a master bd note.

## Risk budget

- Documentation-only risk: a requirement that over-specifies beyond the
  code would constrain future refactors — scenarios therefore pin what the
  tests assert (message substrings, field naming); the `(set: …)` list
  format and canonical ordering are code-backed (not test-asserted) and
  the requirement pins them at that strength.
- Out of bounds: any edit to `crates/**`, `docs/**`, `.opencode/*`,
  `.github/*`, `flake.nix`, ADRs, or `openspec/specs/**` (canonical sync
  happens at archive time).

## Affected crates

- None (spec delta only; `camel-dsl` is cited as evidence, not modified).

## References

- bd: rc-eng9c (deferred canon delta from rc-gddb2 / mission 184)
- CONTEXT-MAP.md domain language: SecurityPolicy boundary — "DSL declares
  route-level `security_policy`; Runtime wraps the Route Pipeline with
  `SecurityPolicyLayer`" (camel-dsl + camel-core + services/camel-auth).
