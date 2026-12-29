## ADDED Requirements

### Requirement: Local JWT not-before enforcement

The local JWT validation path (`LocalJwtValidator`) SHALL enforce the optional
`nbf` claim using `jsonwebtoken` validation with `validate_nbf = true` and the
library default leeway (60 seconds). `nbf` remains optional: a token without
`nbf` SHALL pass this check. A correctly signed token whose `nbf` is greater
than the current time plus the 60-second leeway SHALL be rejected as
`AuthError::TokenInvalid`; a token whose `nbf` is at or before the current
time, or within the leeway, SHALL be accepted when all other checks pass.
`jsonwebtoken` 11.1.0 rounds fractional numeric-date `nbf` values to whole
seconds before its whole-second comparison (`validation.rs:289,366-371`), so
the cutoff is whole-second granularity rather than sub-second precise. The
check applies to the shared signature-validation path used by both
constructor-fixed validation and request-scoped issuer/audience validation.
The introspection path's zero-leeway `nbf > now` check is unchanged; the
local path does not claim leeway parity with it. The rejection error SHALL NOT
include token bytes.

#### Scenario: future nbf beyond leeway is rejected

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry, and `nbf` one hour in the future
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation fails with an `AuthError::TokenInvalid` error and the
  error message does not contain the token string

#### Scenario: nbf at or before now is accepted

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry, and `nbf` equal to or earlier than the current time
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation succeeds and returns the mapped principal

#### Scenario: nbf within the default leeway is accepted

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry, and `nbf` ten seconds in the future (inside the 60-second leeway)
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation succeeds and returns the mapped principal

#### Scenario: missing nbf is accepted

- **GIVEN** a correctly signed RS256 token with valid issuer, audience and
  expiry and no `nbf` claim
- **WHEN** `LocalJwtValidator::validate` is called on the token
- **THEN** validation succeeds and returns the mapped principal

### Requirement: Permission cache key binds the full principal

The permission decision cache SHALL derive its key from one canonical JSON
representation with a fixed outer field order over the full request and full
principal: subject, issuer, resource, action, requested scopes, request
context, principal roles, principal scopes, audience, and claims. The
representation SHALL NOT sort list elements or JSON object keys anywhere:
principal roles, principal scopes, audience, requested scopes, and arrays
inside claims/context preserve their list order, and claims/context objects
preserve their serialized key order, because the wrapped evaluator receives
the original request (and serialized claims/context JSON) and may be
order-sensitive under `serde_json/preserve_order`. Canonical JSON framing
SHALL make field boundaries unambiguous even when string fields contain NUL
bytes. Requests that differ in principal roles, principal scopes, audience,
claims, or any list or serialized object-key order SHALL NOT share a cached
decision, even when subject and issuer match. Cache keys SHALL remain SHA-256
hex digests and SHALL NOT store or log raw claims.

#### Scenario: fewer roles misses the cache

- **GIVEN** a cached grant for a principal with roles `["admin", "viewer"]`
- **WHEN** a request arrives with the same subject, issuer, resource, action,
  requested scopes, context, principal scopes, audience and claims but roles
  `["admin"]`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: different principal scopes miss the cache

- **GIVEN** a cached grant for a principal with scopes `["read", "write"]`
- **WHEN** a request arrives with the same subject, issuer, resource, action,
  `requested_scopes`, context, roles, audience and claims but principal
  scopes `["read"]`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: different audience misses the cache

- **GIVEN** a cached decision for a principal with audience `["camel-api"]`
- **WHEN** a request arrives with the same subject, issuer and remaining
  fields but audience `["other-api"]`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: different claims miss the cache

- **GIVEN** a cached decision for a principal whose claims object carries
  `{"tenant": "a"}`
- **WHEN** a request arrives with the same subject, issuer and remaining
  fields but claims `{"tenant": "b"}`
- **THEN** the cache key differs and the inner evaluator is invoked again

#### Scenario: same full principal hits the cache

- **GIVEN** a cached decision for a principal
- **WHEN** a second request repeats the same principal and request fields
- **THEN** the cached decision is returned and the inner evaluator is invoked
  once

#### Scenario: embedded NUL field boundaries stay distinct

- **GIVEN** two requests whose subject/issuer strings place a NUL byte on
  opposite sides of the field boundary (for example subject `"a\u{0}b"`,
  issuer `"c"` versus subject `"a"`, issuer `"b\u{0}c"`)
- **WHEN** the cache keys are computed
- **THEN** the keys differ

#### Scenario: reordered principal lists produce different keys

- **GIVEN** a principal whose roles, scopes, or audience are in one order
- **WHEN** the cache key is computed for an otherwise identical principal
  with any of those lists reordered
- **THEN** the keys differ

#### Scenario: order-sensitive evaluator cannot reuse a grant across reordered roles

- **GIVEN** a cached grant produced by an evaluator that distinguishes
  `roles = ["a", "b"]` from `roles = ["b", "a"]`
- **WHEN** a request with the same subject and request fields but the
  reordered roles arrives
- **THEN** the cache misses, the inner evaluator is invoked again, and its
  distinct decision is returned

#### Scenario: reordered claims or context object keys produce different keys

- **GIVEN** a request whose claims object (or context object) keys are in one
  serialized order, with `serde_json/preserve_order` enabled
- **WHEN** the cache key is computed for an otherwise identical request with
  those object keys in a different serialized order
- **THEN** the keys differ

#### Scenario: order-sensitive evaluator cannot reuse a grant across reordered claims keys

- **GIVEN** a cached grant produced by an evaluator that distinguishes
  serialized claims `{"b":2,"a":1}` from `{"a":1,"b":2}`
- **WHEN** a request with the same subject and request fields but the
  reordered claims object arrives
- **THEN** the cache misses, the inner evaluator is invoked again, and its
  distinct decision is returned

#### Scenario: request and claims array order stays significant

- **GIVEN** a cached request with requested scopes `["a", "b"]` and claims
  array `[1, 2]`
- **WHEN** the cache key is computed for the same request with requested
  scopes `["b", "a"]` or with claims array `[2, 1]`
- **THEN** the keys differ
