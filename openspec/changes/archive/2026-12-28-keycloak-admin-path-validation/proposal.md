# Proposal: keycloak-admin-path-validation

## Why

GitHub code-scanning alert #13 (CWE-22, medium raised to high because the
request carries the Keycloak admin bearer token) reports that the Keycloak
admin producer takes `user_id` from the exchange property
`camel.keycloak.userId` without validation. `AdminOperation::build_path`
formats the value directly into paths such as
`/admin/realms/{realm}/users/{uid}`. The `url` crate normalizes dot segments,
so `../../other` turns `deleteUser` into `DELETE /admin/realms/other`. That
deletes another realm with the component's admin token.

ADR-0032 says exchange data (headers, body, properties) is untrusted and must
not cross into an interpretable sink without validation. This producer
violates that boundary. The bug blocks final v0.76.0 (bd `rc-ff3jq`).

## What Changes

Included:

- `AdminOperation::build_path` validates every interpolated path identifier
  (`userId` and `realm`). One identifier must be exactly one path segment.
  Reject empty, `.`, `..`, and values containing `/`, `\`, `?`, `#`, `%`,
  whitespace, or control characters. The error is
  `CamelError::ProcessorError` and names the operation. The message never
  contains the raw value.
- The admin producer validates the path before token acquisition, so a
  rejected identifier sends no HTTP request at all.
- Diagnostic redaction: validation errors omit raw identifiers;
  `AdminEndpointConfig` `Debug` output redacts `target_realm` and `user_id`;
  transport errors strip the request URL (`reqwest::Error::without_url`) so
  accepted identifiers do not leak through request errors; non-2xx responses
  report operation and status only and omit the response body; the producer
  logs no raw identifier.
- Tests prove the red behavior (mock server sees the normalized
  `/admin/realms/other` before the fix), zero hits and zero token calls after
  the fix, valid UUIDs still work, and config-sourced invalid identifiers
  fail the same way.
- Minimal docs note the identifier rule.

Excluded:

- No shared helper outside `camel-component-keycloak`.
- No changes to other crates, ADRs, canonical specs, or GitHub alert state.

## Acceptance criteria

- `../../other` with `deleteUser` is rejected before HTTP; the mock server
  records zero requests and the token provider is not called.
- A valid UUID `userId` still succeeds; existing admin producer tests pass.
- `a?b`, `a#b`, empty, `.`, `..`, `/`, `\`, `%`, trailing space, and control
  characters are rejected for `userId`; invalid `realm` values are rejected;
  `createRealm` ignores unused identifiers as today.
- Config-sourced (`userId=...`, `realm=...`), URI-constructor-sourced, and
  property-sourced invalid values fail the same way; config `userId`
  precedence is preserved. Malformed URI syntax may fail earlier with
  `InvalidUri` at endpoint parsing.
- Errors are `ProcessorError`, name the operation, and omit the raw value;
  config `Debug` redacts each identifier field; failed-request diagnostics
  omit the URL and accepted identifiers; non-2xx errors omit the response
  body.
- `openspec validate --strict` passes with `skip_specs: true` (ADR-0032
  governs; no stale canonical requirement).

## Risk budget

Low. Validation is fail-closed on malformed identifiers only. Valid realm
names and user identifiers without the forbidden characters keep working.
Compatibility change: whitespace inside an identifier (for example
`"my realm"`) is now rejected; previously URL construction accepted some
interior whitespace. No canonical valid identifier relies on whitespace.
CreateRealm ignores the realm identifier, as it does today.
