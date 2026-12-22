# Proposal: itest-namespace-error-polish

## Why

Three non-blocking minors from the scenario-namespaces reviews (bd rc-6ruk0,
discovered-from rc-ql8eq):

1. **Namespace load errors render under a misleading position prefix.**
   Every `namespaces:`-section error is wrapped in `DocError::Validation`,
   whose Display hardcodes `doc-validation: scenario[{index}]:` — so a
   namespace grammar or reservation failure prints `scenario[0]:` even when
   no scenario action is involved, and Phase B prints the helper's own
   `namespaces[i]:` prefix inside it (a double position). The
   `finally:` section hit the same defect and already has the fix pattern:
   the dedicated `FinallyValidation` variant.
2. **The inbound-bindVar vs namespace-bindVar collision has no
   document-level parse fixture.** The reserved list enforces it
   (document.rs pushes the inbound bindVar into the reservation walk).
   Env and `envPassthrough` collisions are covered by
   `namespace_rejects_env_collision`; its partner arm and the reverse
   walk exercise the action-indexed h2 check (`scenario[i]:`), which
   runs before Phase B over the same bindings — so a Phase-B partner
   collision is unreachable through the document parser and cannot have
   a document-level fixture. The inbound direction is the reserved
   source without any fixture.
3. **The collision error names the key but not the reserved source.**
   `bindVar "X" collides with a reserved key` does not say whether the
   reserving side was an env key, an `envPassthrough` name, a partner
   bindVar, or the inbound bindVar.

## What Changes

- Add a `DocError::NamespacesValidation { index, message }` variant
  rendering `doc-validation: namespaces[{index}]: {message}` (the
  `finally:` precedent); route both `namespaces:` parse phases through it.
  Strip the now-redundant inline `namespaces[i]:` prefixes from Phase A/Phase B
  messages. Partner-vs-namespace action-indexed errors (the h2 walk) keep
  `scenario[index]:` — those are legitimately action-scoped.
- Carry reserved-key provenance: `validate_namespace_entries` takes
  `reserved: &[(String, ReservedSource)]` and a collision reported under
  `namespaces[i]:` names the source kind (env key / `envPassthrough` name /
  inbound `bindVar`). `PartnerBindVar` stays as the provenance tag, but the
  partner collision renders through the action-indexed h2 walk
  (`scenario[i]:`, naming the endpoint) because that walk precedes Phase B
  over the same bindings — unchanged.
- Add a document-level parse fixture for the inbound-vs-namespace
  collision (`#[cfg(feature = "http")]`, the demand-gate precedent:
  without the feature the declaration itself is rejected first).
- Spec delta on `integration-tier` "Document namespaces": reserved list
  includes the inbound bindVar, collision errors reported under
  `namespaces[i]:` name the reserved source, namespace-section load errors
  render under the `namespaces[i]:` position, and the partner collision is
  pinned to its action-indexed rendering. Wording-fidelity edits carried
  by the delta (accurate to the code, listed here because the canon text
  changes): "passthrough name" becomes "`envPassthrough` name" (two
  sites), the duplicate-entry scenario's THEN additionally names "the
  offending value", and the collision scenario is retitled to
  "bindVar colliding with a reserved name is a load error".
- No behavior change to successful parses; no other crate touched;
  no docs/README changes (they do not mention namespace validation errors).

## Acceptance criteria

- Namespace-section load errors render `doc-validation: namespaces[i]: ...`
  and never contain `scenario[`; partner-vs-namespace collisions keep the
  action-indexed `scenario[i]:` prefix naming the endpoint; inbound errors
  keep their existing variant/prefix (`ReservedEnvKey`, endpoint
  `inbound`).
- The inbound-vs-namespace collision fails the parse with the
  `NamespacesValidation` shape (fixture covered by the `--features http`
  lane row).
- `cargo test -p camel-integration-test` and
  `cargo test -p camel-integration-test --features http` stay green
  (counts recorded before/after); `openspec validate
  itest-namespace-error-polish --type change --json` passes.

## Risk budget

Single crate (`camel-integration-test`); `DocError` is `#[non_exhaustive]`
and has no consumers outside the crate (audited), so the enum and helper
signature changes are internal. Acceptable: exact error strings for
namespace-section errors change (that is the point); prohibited: touching
other crates, changing successful-parse behavior, weakening any existing
error mapping.
