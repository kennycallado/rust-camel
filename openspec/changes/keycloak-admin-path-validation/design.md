# Design: keycloak-admin-path-validation

## Approach

### Probe: today's behavior (red evidence)

A temporary integration test ran the real producer against a `wiremock`
`MockServer`, with `AdminOperation::DeleteUser`, `realm = "test"`, no config
`user_id`, and exchange property `camel.keycloak.userId = "../../other"`.
The mock mounted `DELETE /admin/realms/other` returning 204.

Observed before the fix:

```text
PROBE result_ok=true hits=1
PROBE method=DELETE path=/admin/realms/other
```

The request succeeded and the server received exactly one request. `url`
normalized `users/../../other` to the realm-level `/admin/realms/other`. This
confirms the alert: a property-driven identifier retargets a `deleteUser`
call to `DELETE` on a different realm.

### Identifiers reaching `AdminOperation::build_path`

Current call sites (`keycloak_producer.rs:39-49`,
`admin_operation.rs:46-73`):

1. `realm` — `AdminEndpointConfig::target_realm`, set from the URI parameter
   `realm`, defaulted to `""` in the producer. It is interpolated into every
   operation path except `createRealm`.
2. `user_id` — `AdminEndpointConfig::user_id` (URI parameter `userId`, config)
   or the exchange property `camel.keycloak.userId`. Config wins when present;
   the property supplies the value when config is absent. It is interpolated
   into `deleteUser`, `getUser`, and `assignRole`.
3. No other dynamic identifier reaches `build_path`. `operation` is a closed
   enum, and the remaining path literals are constants.

`server_url` is part of the request URL but is validated separately
(`validate_server_url` / `resolve_validated_addrs`), not by `build_path`.

### Validation rule

Add a private helper in `admin_operation.rs`:

```text
validate_path_identifier(operation, field, value) -> Result<(), CamelError>
```

Reject when `value` is empty, `"."`, `".."`, contains any of `/ \ ? # %`,
contains a character where `char::is_whitespace()` or `char::is_control()`
is true. Whitespace rejection (including ASCII space) keeps accepted values
segment-safe: `url` strips trailing spaces, so an accepted `"user-id "` would
otherwise change the target segment or become empty. Accepted identifiers
contain no separator, dot-segment, percent escape, whitespace, or control
character, so concatenation into the URL preserves them unchanged.

Return `CamelError::ProcessorError` with the exact message:

```text
keycloak admin operation {operation}: invalid {field}: must be a single URL path segment
```

where `field` is `userId` or `realm`. The message never includes `value`.

`build_path` calls the helper:

- `realm` for every operation that interpolates it (all except `createRealm`,
  which keeps ignoring the `realm` argument).
- `user_id` in `deleteUser`, `getUser`, and `assignRole` after the existing
  missing-parameter check. Missing `userId` keeps the current error path.

The rule applies to parsed identifier values. Malformed Camel URI syntax can
fail earlier at endpoint parsing with `CamelError::InvalidUri` before an
`AdminEndpointConfig` exists; that syntax boundary is separate from this
validation.

### Producer ordering and diagnostic redaction

Move path construction and validation before `token_provider.get_token()` in
`KeycloakAdminProducer::execute`. An invalid identifier then fails before any
HTTP request, including the token request. A valid path proceeds to token
acquisition and the admin request as today.

`build_path` error mapping in the producer passes an existing
`CamelError::ProcessorError` through unchanged (so the invalid-identifier
error text is exactly the validation message) and wraps other errors as
before (`keycloak admin path error: {e}`).

Diagnostic redaction contract (covers invalid and accepted identifiers):

- Validation error messages name the operation and field only; no raw
  identifier value appears in the error text.
- The producer adds no log statement that prints an identifier. A rejected
  value never reaches the HTTP client, so no request error can echo it.
- `AdminEndpointConfig` `Debug` output renders `target_realm` and `user_id`
  as `Some("REDACTED")` when present (presence-preserving, like
  `token_provider`).
- Transport errors from `reqwest` strip the request URL with
  `reqwest::Error::without_url()` before formatting (`send` failure and
  response-body read failure). Accepted identifiers therefore never appear in
  request error diagnostics.
- A non-2xx response reports the operation and HTTP status only:
  `keycloak admin {operation} failed: {status}`. The producer does not read
  or include the response body, so a server or proxy that echoes the request
  path cannot leak identifiers into route logs.

### Tests

Unit tests in `src/admin_operation.rs`:

- `build_path_rejects_invalid_user_id_for_each_operation` — for
  `deleteUser`, `getUser`, `assignRole`, call `build_path("test", Some("a/b"))`
  and assert `Err(CamelError::ProcessorError(msg))` where `msg` equals
  `keycloak admin operation <op>: invalid userId: must be a single URL path segment`
  (`<op>` is the operation display name) and does not contain `a/b`.
- `build_path_rejects_each_forbidden_user_id_form` — table:
  `""`, `"."`, `".."`, `"a/b"`, `"a\\b"`, `"a?b"`, `"a#b"`, `"a%b"`,
  `"a\nb"`, `"a\x00b"`, `"user-id "`, `"user id"`. For each, `getUser`
  `build_path("test", Some(value))` returns `Err(ProcessorError)` naming
  `getUser`. For `value == ""`, assert the message equals exactly
  `keycloak admin operation getUser: invalid userId: must be a single URL path segment`;
  for every nonempty `value`, assert the message does not contain `value`.
- `build_path_accepts_valid_uuid_user_id` — `build_path("test", Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"))` equals
  `/admin/realms/test/users/5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b`.
- `build_path_rejects_invalid_realm` — `createUser` and `deleteUser` with
  realm `""`, `"../other"`, `"a/b"`, `"a?b"`, `"realm "` return
  `Err(ProcessorError)` naming the operation. For `realm == ""`, assert exact
  `keycloak admin operation <op>: invalid realm: must be a single URL path segment`;
  for nonempty values, assert the raw realm is absent.
- `build_path_create_realm_ignores_unused_identifiers` — `CreateRealm`
  `build_path("../other", Some("a/b"))` returns `Ok("/admin/realms")`.
- `build_path_delete_user_missing_id_returns_error` stays unchanged.

Integration tests in `tests/admin_producer.rs` (`wiremock` mock server plus a
counting token provider `CountingTokenProvider { calls: Arc<AtomicUsize> }`):

- `admin_producer_rejects_traversal_user_id_with_zero_hits` — setup:
  `MockServer`, mount `DELETE /admin/realms/other` returning 204, config
  `DeleteUser`, realm `test`, `user_id = None`, counting token provider,
  exchange property `camel.keycloak.userId = "../../other"`. Action:
  `producer.call(exchange)`. Assert: `Err(ProcessorError)` whose message
  contains `deleteUser`, message does not contain `../../other`;
  `server.received_requests()` is empty; token provider `calls == 0`.
- `admin_producer_rejects_each_invalid_user_id_with_zero_hits` — table over
  `""`, `"."`, `".."`, `"a/b"`, `"a\\b"`, `"a?b"`, `"a#b"`, `"a%b"`,
  `"a\nb"`, `"a\x00b"`, `"user-id "`. For each: fresh `MockServer`, property
  value, `DeleteUser`. Assert `Err(ProcessorError)`. For `value == ""`, assert
  the message equals exactly
  `keycloak admin operation deleteUser: invalid userId: must be a single URL path segment`;
  for every nonempty value, assert the message does not contain `value`.
  Assert zero recorded requests and zero token calls for every row.
- `admin_producer_rejects_config_sourced_invalid_user_id` — config
  `user_id = Some("../../other")`, `DeleteUser`, `MockServer`, and exchange
  property set to a valid UUID in the same exchange (pins config precedence:
  the config invalid value is rejected, not the property value). Assert
  `Err(ProcessorError)` naming `deleteUser`, message omits `../../other`,
  zero recorded requests, zero token calls.
- `admin_producer_rejects_config_sourced_invalid_realm` — config realm
  `"../other"` on `CreateUser` and `DeleteUser` (valid UUID `user_id`). Assert
  `Err(ProcessorError)` naming the operation, raw realm absent, zero hits,
  zero token calls.
- `admin_producer_rejects_uri_sourced_invalid_user_id` — build the config
  through the real public URI constructor
  `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=deleteUser&realm=test&userId=../../other", server_url, true, counting_provider)`
  against a loopback `MockServer`, extract the `Admin` config, and run the
  producer. Assert the constructor succeeds, `Err(ProcessorError)` names
  `deleteUser`, the raw value is absent, zero hits, zero token calls.
- `admin_producer_rejects_uri_sourced_invalid_realm` — build the config
  through `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=createUser&realm=../other", server_url, true, counting_provider)`
  and run the producer. Assert the constructor succeeds,
  `Err(ProcessorError)` names `createUser`, the raw realm is absent, zero
  hits, zero token calls.
- `admin_producer_config_user_id_wins_over_property` — config
  `user_id = Some("config-id")`, exchange property `camel.keycloak.userId =
  "property-id"`, `GetUser`, mock expects
  `/admin/realms/test/users/config-id`. Assert `Ok`, one recorded request to
  the config path.
- `admin_producer_create_realm_ignores_invalid_identifiers` — config realm
  `"../other"` and property user id `"a/b"`, `CreateRealm`. Assert `Ok`, one
  recorded request `POST /admin/realms`, one token call.
- `admin_producer_valid_uuid_user_id_still_works` — config `user_id =
  Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b")`, `DeleteUser`, mock expects
  `/admin/realms/test/users/5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b`. Assert
  `Ok`, one recorded request.
- `admin_producer_validation_precedes_token_acquisition` — token provider
  panics if `get_token` is called; property invalid `"a?b"` on `DeleteUser`.
  Assert `Err(ProcessorError)` naming `deleteUser` and the panic never runs.
- `admin_producer_rejects_valid_trailing_space_segment` — property
  `"user-id "` on `GetUser`. Assert `Err(ProcessorError)`, zero hits (URL
  space-stripping regression).
- `admin_producer_transport_error_redacts_request_url_identifier` — setup:
  `TcpListener::bind("127.0.0.1:0")` kept alive and not accepted, config
  `GetUser` realm `"realm-marker-7f3"`, `user_id =
  Some("accepted-secret-id")` (distinct markers), client
  `reqwest::Client::builder().no_proxy().timeout(Duration::from_millis(100))`.
  Action: `producer.call(exchange)`. Assert `Err(ProcessorError)` whose
  message contains `keycloak admin request failed` and contains none of:
  `accepted-secret-id`, `realm-marker-7f3`, the server URL, `/admin/realms`,
  or the request path.
- `admin_producer_body_read_error_redacts_request_url_identifier` — setup:
  `HttpTestServer::start(Responder::Fixed(Response::raw(b"HTTP/1.1 200 OK\r\nContent-Length: 32\r\nConnection: close\r\n\r\nshort".to_vec())))`
  serves a truncated body response; config `GetUser` realm
  `"realm-marker-7f3"`, `user_id = Some("accepted-secret-id")`, client
  `reqwest::Client::builder().no_proxy()`. Action: `tokio::time::timeout(Duration::from_secs(5), producer.call(exchange))`
  and await the server teardown. Assert the call completes before the
  deadline, returns `Err(ProcessorError)` whose message contains
  `failed to read response` and none of `accepted-secret-id`,
  `realm-marker-7f3`, the server URL, `/admin/realms`, or the request path;
  `server.recorded().len() == 1`. Red run must reach this body-read branch and
  fail the URL-absence assertion (not a timeout).
- `admin_producer_api_error` (extended) — mock responds 404 with a body that
  echoes the request path and identifier, for example
  `{"error":"User not found","path":"/admin/realms/test/users/secret-id"}`,
  config `GetUser` realm `test`, `user_id = Some("secret-id")`. Assert
  `Err(ProcessorError)` whose message contains `getUser` and `404`, and does
  not contain `secret-id`, `/admin/realms`, or the echoed response body.
- `admin_config_debug_redacts_identifiers` — config with
  `target_realm = Some("../other")`, `user_id = Some("../../other")`; assert
  `format!("{config:?}")` contains `target_realm: Some("REDACTED")`,
  `user_id: Some("REDACTED")`, and `token_provider: "REDACTED"`, and contains
  neither raw identifier.

Existing admin producer tests stay green (createUser, deleteUser, getUser,
createRole, assignRole, createClient, createRealm, user id from header).

### Docs

`docs/src/components/keycloak.md` and the crate `README.md` state that
`userId` and `realm` identifiers must be a single path segment (reject empty,
`.`, `..`, separators, query/fragment/percent, whitespace, and control
characters), and invalid values fail with `ProcessorError` before the
request. The rule applies to parsed identifier values; malformed URI syntax
can fail earlier with `InvalidUri` at endpoint parsing. Validation applies
only to identifiers the operation uses (`createRealm` uses neither `realm`
nor `userId`). Both documents correct the stale precedence claim: the URI
parameter `userId` takes precedence over the exchange property
`camel.keycloak.userId` when both are set, matching code.
`docs/src/components/keycloak.md` cites ADR-0032 (two-source rule) and states
in error handling that a non-2xx response returns the operation and status
without the response body. Documentation changes pass `mdbook build docs` and
`mdbook test docs`. `CONTEXT.md` needs no change (no log-policy change).

## Affected crates

- `camel-component-keycloak`: `src/admin_operation.rs`,
  `src/keycloak_producer.rs`, `src/admin_endpoint_config.rs`,
  `tests/admin_producer.rs`, `README.md`, `CONTEXT.md` (checked, unchanged),
  plus `docs/src/components/keycloak.md`. No other crates.

## Architecture boundaries

Component-layer fix only. No runtime, DSL, or core API changes. The
exchange-to-sink crossing (ADR-0032) is enforced at the component boundary
where the untrusted property becomes part of an admin URL. Operator
configuration remains trusted, but config-sourced identifiers get the same
segment check, so malformed config fails closed instead of producing a
malformed path.

## Alternatives considered

- **Percent-encode the identifier in `build_path`.** Rejected: Keycloak user
  ids and realm names are identifiers, not free text. Encoding would still
  allow an encoded dot segment or separator to affect routing after
  normalization in some clients. Rejecting invalid values is simpler and
  matches the ruling.
- **Validate only the exchange property.** Rejected: the ruling requires the
  same rule for every identifier reaching `build_path`, including
  config-sourced values.
- **Validate at endpoint construction only.** Rejected: the exchange property
  is only known at execution time. `build_path` is the single choke point for
  both sources.
- **Redact only in the validation error.** Rejected: config `Debug` and
  transport errors could still echo the value. Config `Debug` redaction plus
  `without_url()` on transport errors closes those paths.

## Spec decision

`skip_specs: true`. ADR-0032 already states the normative boundary; the
existing `keycloak-public-client` spec covers only client construction, and
`security` covers kernel/config behavior. No canonical requirement is stale,
so no delta is added.
