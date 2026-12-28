# Tasks: keycloak-admin-path-validation

Single-phase change (no `## Phase N` headings). Scope:
`crates/components/camel-component-keycloak/**` and
`docs/src/components/keycloak.md` only. No Docker, no real Keycloak.
Blessed design: `openspec/changes/keycloak-admin-path-validation/design.md`.
Spec: `skip_specs: true` (ADR-0032 governs; no canonical delta).

Run all cargo commands from the worktree
`/home/shared/rust-camel-worktrees/keycloak-admin-path-validation` with the
worktree target dir. Do not build in main.

## crate: camel-component-keycloak

### Task 1.1: Validate path identifiers in `AdminOperation::build_path`

**Files:**
- `crates/components/camel-component-keycloak/src/admin_operation.rs` (modified)

**Steps:**
1. Add a private helper in `admin_operation.rs`:
   `fn validate_path_identifier(operation: &AdminOperation, field: &str, value: &str) -> Result<(), CamelError>`.
   Return `Err(CamelError::ProcessorError(format!("keycloak admin operation {operation}: invalid {field}: must be a single URL path segment")))`
   when `value.is_empty()`, `value == "."`, `value == ".."`, or any
   character satisfies `matches!(c, '/' | '\\' | '?' | '#' | '%') || c.is_whitespace() || c.is_control()`.
   The message must not interpolate `value`.
2. In `AdminOperation::build_path`, validate `realm` before the
   operation match for every variant except `CreateRealm`:
   `if !matches!(self, Self::CreateRealm) { validate_path_identifier(self, "realm", realm)?; }`.
3. In the `DeleteUser`, `GetUser`, and `AssignRole` arms, after the existing
   `ok_or_else` check that returns `CamelError::InvalidUri` for a missing
   user id, call `validate_path_identifier(self, "userId", uid)?;` before
   formatting the path. Keep the existing missing-parameter `InvalidUri`
   messages unchanged.
4. Keep `CreateRealm` returning `Ok("/admin/realms".to_string())` and ignoring
   both `realm` and `user_id`.

**Tests:**
Write these tests in the existing `#[cfg(test)] mod tests` block FIRST and
verify the red/green baseline listed below (only the three red tests fail;
UUID, CreateRealm, and existing tests pass):
- `build_path_rejects_invalid_user_id_for_each_operation` — setup: table
  `[(DeleteUser, "deleteUser"), (GetUser, "getUser"), (AssignRole, "assignRole")]`.
  Action: `op.build_path("test", Some("a/b"))`. Assert: `Err(CamelError::ProcessorError(msg))`
  where `msg == format!("keycloak admin operation {name}: invalid userId: must be a single URL path segment")`
  and `!msg.contains("a/b")`. Command: `cargo test -p camel-component-keycloak --lib build_path_rejects_invalid_user_id_for_each_operation`.
- `build_path_rejects_each_forbidden_user_id_form` — setup: values
  `["", ".", "..", "a/b", "a\\b", "a?b", "a#b", "a%b", "a\nb", "a\u{0}b", "user-id ", "user id"]`.
  Action: `AdminOperation::GetUser.build_path("test", Some(value))`.
  Assert: `Err(CamelError::ProcessorError(msg))`; every row asserts
  `msg.contains("getUser")`; for `value.is_empty()` assert
  `msg == "keycloak admin operation getUser: invalid userId: must be a single URL path segment"`;
  for every nonempty `value` assert `!msg.contains(value)`.
- `build_path_accepts_valid_uuid_user_id` — setup: none. Action:
  `AdminOperation::DeleteUser.build_path("test", Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"))`.
  Assert: `Ok("/admin/realms/test/users/5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b")`.
- `build_path_rejects_invalid_realm` — setup: operations
  `[(CreateUser, "createUser", None), (DeleteUser, "deleteUser", Some("valid-id"))]`
  and realms `["", "../other", "a/b", "a?b", "realm "]`. Action:
  `op.build_path(realm, user_id)`. Assert: `Err(CamelError::ProcessorError(msg))`;
  every row asserts `msg.contains(name)`; for empty realm assert
  `msg == format!("keycloak admin operation {name}: invalid realm: must be a single URL path segment")`;
  for nonempty realm assert `!msg.contains(realm)`.
- `build_path_create_realm_ignores_unused_identifiers` — setup: none.
  Action: `AdminOperation::CreateRealm.build_path("../other", Some("a/b"))`.
  Assert: `Ok("/admin/realms".to_string())`.
- Existing `admin_operation_build_path_delete_user_missing_id_returns_error`
  stays unchanged and passes.
  Command (all unit tests): `cargo test -p camel-component-keycloak --lib admin_operation::tests`.
  Baseline before implementation:
  - RED (must fail until implementation):
    `build_path_rejects_invalid_user_id_for_each_operation`,
    `build_path_rejects_each_forbidden_user_id_form`,
    `build_path_rejects_invalid_realm`.
  - GREEN (must pass before and after):
    `build_path_accepts_valid_uuid_user_id`,
    `build_path_create_realm_ignores_unused_identifiers`,
    `admin_operation_build_path_delete_user_missing_id_returns_error`, and
    the remaining existing lib tests.

**Acceptance:**
- `cargo test -p camel-component-keycloak --lib admin_operation::tests` exits 0.
- `cargo test -p camel-component-keycloak --lib` exits 0 (existing tests green).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-keycloak --all-targets -- -D warnings` exits 0.

- [x] 1.1

### Task 1.2: Validate before token acquisition and reject invalid identifiers in the producer

**Files:**
- `crates/components/camel-component-keycloak/src/keycloak_producer.rs` (modified)
- `crates/components/camel-component-keycloak/tests/admin_producer.rs` (modified)

**Steps:**
1. In `tests/admin_producer.rs`, add test helpers and import
   `KeycloakEndpointConfig` from `camel_component_keycloak`:
   - `CountingTokenProvider { calls: Arc<std::sync::atomic::AtomicUsize> }`
     implementing `TokenProvider`: `get_token` increments `calls` with
     `Ordering::SeqCst` and returns `Ok("test-admin-token".to_string())`.
     Add `fn counting_provider() -> (Arc<CountingTokenProvider>, Arc<AtomicUsize>)`.
   - `PanicTokenProvider` implementing `TokenProvider`: `get_token` calls
     `panic!("token provider must not be called")`.
   - `make_config_with_provider(server_url: &str, operation: AdminOperation, realm: &str, user_id: Option<&str>, token_provider: Arc<dyn TokenProvider>, http: reqwest::Client) -> AdminEndpointConfig`.
2. Write this integration test set FIRST in `tests/admin_producer.rs` and
   confirm the red failures described:
   - `admin_producer_rejects_traversal_user_id_with_zero_hits` — setup:
     `MockServer`, mount `DELETE /admin/realms/other` returning 204, config
     `DeleteUser`, realm `test`, `user_id = None`, counting token provider,
     property `camel.keycloak.userId` = `"../../other"`. Action:
     `producer.call(exchange)`. Assert: `Err(CamelError::ProcessorError(msg))`;
     `msg.contains("deleteUser")`; `!msg.contains("../../other")`;
     `server.received_requests().await.unwrap().is_empty()`; `calls == 0`.
   - `admin_producer_rejects_each_invalid_user_id_with_zero_hits` — setup:
     table `["", ".", "..", "a/b", "a\\b", "a?b", "a#b", "a%b", "a\nb", "a\u{0}b", "user-id "]`;
     for each a fresh `MockServer`, config `DeleteUser`, realm `test`,
     `user_id = None`, counting provider, property value. Action:
     `producer.call(exchange)`. Assert: `Err(ProcessorError(msg))`; every row
     asserts `msg.contains("deleteUser")`; for empty
     `msg == "keycloak admin operation deleteUser: invalid userId: must be a single URL path segment"`;
     for nonempty `!msg.contains(value)`; zero recorded requests; `calls == 0`.
   - `admin_producer_rejects_config_sourced_invalid_user_id` — setup:
     `MockServer`, config `DeleteUser`, realm `test`, `user_id = Some("../../other")`,
     counting provider, property `camel.keycloak.userId` = valid UUID
     `"5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"`. Action: `producer.call(exchange)`.
     Assert: `Err(ProcessorError(msg))` naming `deleteUser`, raw absent, zero
     recorded requests, `calls == 0`.
   - `admin_producer_rejects_config_sourced_invalid_realm` — setup: for each
     `(CreateUser, None, "createUser")` and
     `(DeleteUser, Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"), "deleteUser")`
     a fresh `MockServer`, config realm `"../other"`, counting provider.
     Action: `producer.call(exchange)`. Assert: `Err(ProcessorError(msg))`
     naming the operation, `!msg.contains("../other")`, zero recorded requests,
     `calls == 0`.
   - `admin_producer_rejects_uri_sourced_invalid_user_id` — setup:
     `MockServer`, `let (provider, calls) = counting_provider();`, call
     `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=deleteUser&realm=test&userId=../../other", &server.uri(), true, provider)`;
     assert the constructor returns `Ok(KeycloakEndpointConfig::Admin(admin))`,
     build `KeycloakAdminProducer::new(admin, test_rt())`. Action:
     `producer.call(exchange)`. Assert: `Err(ProcessorError(msg))` naming
     `deleteUser`; `!msg.contains("../../other")`; zero recorded requests;
     `calls == 0`.
   - `admin_producer_rejects_uri_sourced_invalid_realm` — setup:
     `MockServer`, `let (provider, calls) = counting_provider();`, call
     `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=createUser&realm=../other", &server.uri(), true, provider)`;
     assert the constructor returns `Ok(KeycloakEndpointConfig::Admin(admin))`,
     build `KeycloakAdminProducer::new(admin, test_rt())`. Action:
     `producer.call(exchange)`. Assert: `Err(ProcessorError(msg))` naming
     `createUser`; `!msg.contains("../other")`; zero recorded requests;
     `calls == 0`.
   - `admin_producer_config_user_id_wins_over_property` — setup: `MockServer`
     mounts `GET /admin/realms/test/users/config-id` returning 200 JSON;
     config `GetUser`, realm `test`, `user_id = Some("config-id")`; property
     `camel.keycloak.userId` = `"property-id"`; counting provider. Action:
     `producer.call(exchange)`. Assert: `Ok`; one recorded request with path
     `/admin/realms/test/users/config-id`; `calls == 1`.
   - `admin_producer_create_realm_ignores_invalid_identifiers` — setup:
     `MockServer` mounts `POST /admin/realms` returning 201; config
     `CreateRealm`, realm `"../other"`, `user_id = None`; property
     `camel.keycloak.userId` = `"a/b"`; counting provider. Action:
     `producer.call(exchange)`. Assert: `Ok`; one recorded request
     `POST /admin/realms`; `calls == 1`.
   - `admin_producer_valid_uuid_user_id_still_works` — setup: `MockServer`
     mounts `DELETE /admin/realms/test/users/5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b`
     returning 204; config `DeleteUser`, realm `test`,
     `user_id = Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b")`; counting
     provider. Action: `producer.call(exchange)`. Assert: `Ok`; one recorded
     request; `calls == 1`.
   - `admin_producer_validation_precedes_token_acquisition` — setup:
     `MockServer`, config `DeleteUser`, realm `test`, `user_id = None`,
     `Arc::new(PanicTokenProvider)`, property `camel.keycloak.userId` =
     `"a?b"`. Action: `producer.call(exchange)`. Assert:
     `Err(ProcessorError(msg))` naming `deleteUser`; the token panic is not
     triggered (the call returns an `Err`).
   - `admin_producer_rejects_valid_trailing_space_segment` — setup:
     `MockServer`, config `GetUser`, realm `test`, `user_id = None`, counting
     provider, property `camel.keycloak.userId` = `"user-id "`. Action:
     `producer.call(exchange)`. Assert: `Err(ProcessorError(_))`; zero recorded
     requests.
   Baseline before Task 1.2 implementation (Task 1.1 already done):
   - RED (must fail until implementation):
     `admin_producer_rejects_traversal_user_id_with_zero_hits` (token called
     before validation, `calls == 1`),
     `admin_producer_rejects_each_invalid_user_id_with_zero_hits` (exact
     error text currently has the `keycloak admin path error:` prefix and
     `calls == 1`),
     `admin_producer_rejects_config_sourced_invalid_user_id` (`calls == 1`),
     `admin_producer_rejects_config_sourced_invalid_realm` (`calls == 1`),
     `admin_producer_rejects_uri_sourced_invalid_user_id` (`calls == 1`),
     `admin_producer_rejects_uri_sourced_invalid_realm` (`calls == 1`),
     `admin_producer_validation_precedes_token_acquisition` (panics in the
     token provider).
   - GREEN (must pass before and after):
     `admin_producer_config_user_id_wins_over_property`,
     `admin_producer_create_realm_ignores_invalid_identifiers`,
     `admin_producer_valid_uuid_user_id_still_works`,
     `admin_producer_rejects_valid_trailing_space_segment` (Task 1.1 makes
     `build_path` reject the trailing space before the admin request; this
     task keeps it rejected), and the existing happy-path tests
     `admin_producer_create_user_success`,
     `admin_producer_delete_user_success`, `admin_producer_get_user_success`,
     `admin_producer_create_role_success`,
     `admin_producer_assign_role_success`,
     `admin_producer_create_client_success`,
     `admin_producer_create_realm_success`,
     `admin_producer_user_id_from_header`.
   `admin_producer_api_error` is extended in Task 1.3 and stays on its
   current body until then.
3. Reorder `KeycloakAdminProducer::execute`: read `user_id`, `target_realm`,
   and compute `path` via `self.config.operation.build_path(target_realm, user_id)`
   BEFORE calling `self.config.token_provider.get_token().await`. Keep
   `extract_body` and the request builder after the token.
4. Change the `build_path` error mapping to pass a `ProcessorError` through
   unchanged and wrap other variants:
   `map_err(|e| match e { CamelError::ProcessorError(msg) => CamelError::ProcessorError(msg), other => CamelError::ProcessorError(format!("keycloak admin path error: {other}")) })`.
   Keep the missing-`userId` path producing `ProcessorError`.
5. Do not add any log statement printing an identifier.

**Tests:**
- `cargo test -p camel-component-keycloak --test admin_producer` — expected
  before implementation: the rejection/ordering tests fail as described; after
  implementation: all pass, including every existing test in the file
  (`admin_producer_create_user_success`, `admin_producer_delete_user_success`,
  `admin_producer_get_user_success`, `admin_producer_create_role_success`,
  `admin_producer_assign_role_success`, `admin_producer_create_client_success`,
  `admin_producer_create_realm_success`, `admin_producer_user_id_from_header`;
  `admin_producer_api_error` is extended in Task 1.3).
- `cargo test -p camel-component-keycloak --lib` remains green.

**Acceptance:**
- `cargo test -p camel-component-keycloak --test admin_producer` exits 0.
- `cargo test -p camel-component-keycloak --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-keycloak --all-targets -- -D warnings` exits 0.

- [x] 1.2

### Task 1.3: Redact identifiers in config Debug and HTTP error diagnostics

**Files:**
- `crates/components/camel-component-keycloak/src/admin_endpoint_config.rs` (modified)
- `crates/components/camel-component-keycloak/src/keycloak_producer.rs` (modified)
- `crates/components/camel-component-keycloak/tests/admin_producer.rs` (modified)

**Steps:**
1. Write/extend these tests FIRST and confirm the red failures:
   - `admin_config_debug_redacts_identifiers` in `src/admin_endpoint_config.rs`
     tests — setup: `AdminEndpointConfig` with
     `server_url: "http://localhost:8080"`, `target_realm: Some("../other".into())`,
     `operation: AdminOperation::GetUser`, `user_id: Some("../../other".into())`,
     `token_provider: Arc::new(MockTokenProvider)`, `http: crate::hardened_http_client().unwrap()`.
     Action: `let debug_str = format!("{config:?}");`. Assert:
     `debug_str.contains("target_realm: Some(\"REDACTED\")")`,
     `debug_str.contains("user_id: Some(\"REDACTED\")")`,
     `debug_str.contains("token_provider: \"REDACTED\"")`,
     `!debug_str.contains("../other")`, `!debug_str.contains("../../other")`.
     Expected before implementation: fails (identifiers printed raw).
   - Extend existing `admin_producer_api_error` in `tests/admin_producer.rs` —
     setup: `MockServer` mock `GET /admin/realms/test/users/secret-id`
     responds 404 with JSON body
     `{"error":"User not found","path":"/admin/realms/test/users/secret-id"}`;
     config `GetUser`, realm `test`, `user_id = Some("secret-id")`. Action:
     `producer.call(exchange)`. Assert: `Err(CamelError::ProcessorError(msg))`;
     `msg.contains("getUser")`; `msg.contains("404")`;
     `!msg.contains("secret-id")`; `!msg.contains("/admin/realms")`;
     `!msg.contains("User not found")`.
     Expected before implementation: fails (current message includes the body).
   - `admin_producer_transport_error_redacts_request_url_identifier` — setup:
     `let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();`,
     `let addr = listener.local_addr().unwrap();`,
     `let server_url = format!("http://{addr}");`, config `GetUser`, realm
     `"realm-marker-7f3"`, `user_id = Some("accepted-secret-id")`, counting
     provider, client `reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_millis(100)).build().unwrap()`;
     keep `listener` alive without accepting. Action: `producer.call(exchange)`.
     Assert: `Err(CamelError::ProcessorError(msg))`;
     `msg.contains("keycloak admin request failed")`;
     `!msg.contains("accepted-secret-id")`;
     `!msg.contains("realm-marker-7f3")`;
     `!msg.contains(&server_url)`;
     `!msg.contains("/admin/realms")`.
     Expected before implementation: fails (reqwest error includes the URL).
   - `admin_producer_body_read_error_redacts_request_url_identifier` — setup:
     import `HttpTestServer`, `Responder`, and `Response` from
     `camel_component_api::test_support::http`; start
     `HttpTestServer::start(Responder::Fixed(Response::raw(b"HTTP/1.1 200 OK\r\nContent-Length: 32\r\nConnection: close\r\n\r\nshort".to_vec()))).await.expect("truncated-body server")`;
     `server_url = format!("http://{}", server.local_addr())`; config
     `GetUser`, realm `"realm-marker-7f3"`, `user_id = Some("accepted-secret-id")`,
     counting provider, client
     `reqwest::Client::builder().no_proxy().build().unwrap()`. Action:
     `tokio::time::timeout(std::time::Duration::from_secs(5), producer.call(exchange)).await.expect("producer completes before deadline")`.
     Assert: `Err(CamelError::ProcessorError(msg))`;
     `msg.contains("failed to read response")`;
     `!msg.contains("accepted-secret-id")`;
     `!msg.contains("realm-marker-7f3")`;
     `!msg.contains(&server_url)`;
     `!msg.contains("/admin/realms")`;
     `server.recorded().len() == 1`. Then `server.shutdown().await`.
     Expected before implementation: the call reaches the body-read branch and
     fails on `!msg.contains(&server_url)` because reqwest's body-read error
     includes the URL (not a timeout or panic).
   - Supporting fixture change: in `tests/admin_producer.rs` `make_config`,
     build its client with
     `reqwest::Client::builder().no_proxy().build().expect("test http client")`
     so ambient proxies are disabled in loopback fixtures.
2. In `src/admin_endpoint_config.rs` `impl fmt::Debug for AdminEndpointConfig`,
   replace raw `target_realm` and `user_id` fields with
   `&self.target_realm.as_deref().map(|_| "REDACTED")` and
   `&self.user_id.as_deref().map(|_| "REDACTED")`. Keep `server_url`,
   `operation`, `token_provider` (`"REDACTED"`), and `finish_non_exhaustive()`.
3. In `src/keycloak_producer.rs`:
   - In the `builder.send().await.map_err` closure, format `e.without_url()`
     instead of `e` in the `keycloak admin request failed: {e}` message.
   - In the `response.text().await.map_err` closure, format `e.without_url()`
     instead of `e` in the `failed to read response: {e}` message.
   - Non-2xx arm: remove `let body = response.text().await.unwrap_or_default();`
     and return
     `Err(CamelError::ProcessorError(format!("keycloak admin {} failed: {}", self.config.operation, status)))`.
     Do not read or include the response body.
4. Keep successful responses unchanged (JSON body parsed to `Body::Json`,
   plain text to `Body::Text`, empty to `Body::Empty`).

**Tests:**
- `cargo test -p camel-component-keycloak --lib admin_config_debug_redacts_identifiers`
- `cargo test -p camel-component-keycloak --test admin_producer admin_producer_api_error`
- `cargo test -p camel-component-keycloak --test admin_producer admin_producer_transport_error_redacts_request_url_identifier`
- `cargo test -p camel-component-keycloak --test admin_producer admin_producer_body_read_error_redacts_request_url_identifier`
- `cargo test -p camel-component-keycloak` (full crate: lib + all integration tests).
  Baseline before Task 1.3 implementation (Tasks 1.1 and 1.2 already done):
  - RED (must fail until implementation):
    `admin_config_debug_redacts_identifiers`,
    `admin_producer_api_error` (extended),
    `admin_producer_transport_error_redacts_request_url_identifier`,
    `admin_producer_body_read_error_redacts_request_url_identifier`.
  - GREEN (must pass before and after): all other lib tests and all other
    `admin_producer` tests from Tasks 1.1 and 1.2, including the happy-path
    success tests.

**Acceptance:**
- `cargo test -p camel-component-keycloak` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-keycloak --all-targets -- -D warnings` exits 0.
- No `tracing::` or `log::` macro prints `user_id`, `target_realm`, the request
  URL, or a response body.

- [x] 1.3

### Task 1.4: Document identifier validation and error redaction

**Files:**
- `crates/components/camel-component-keycloak/README.md` (modified)
- `docs/src/components/keycloak.md` (modified)

**Steps:**
1. Load the `ste-writing` skill before editing
   `docs/src/components/keycloak.md` (required by `docs/AGENTS.md`).
2. Confirm the task-start worktree is clean: `git status --porcelain` prints
   nothing (the conductor commits completed earlier tasks before this task).
   If it is not empty, stop and report `worktree-not-clean`.
3. In `README.md`, under `### Admin API Producer`, replace the sentence
   "The `userId` can be provided via URI parameter or the `camel.keycloak.userId`
   exchange property." with:
   "The `userId` value comes from the URI parameter or the
   `camel.keycloak.userId` exchange property. The URI parameter takes
   precedence when both are set. The producer validates `userId` and `realm`
   as single URL path segments. It rejects empty values, `.`, `..`, and
   values containing `/`, `\`, `?`, `#`, `%`, whitespace, or control
   characters. An invalid value returns `ProcessorError` naming the operation
   before any HTTP request. Validation applies to parsed identifier values;
   malformed URI syntax can fail earlier with `InvalidUri` at endpoint
   parsing. Validation applies only to identifiers the operation uses;
   `createRealm` uses neither `realm` nor `userId`."
4. In `docs/src/components/keycloak.md`:
   - Under `## Producer (Admin API)`, replace the sentence "The exchange
     property `camel.keycloak.userId` overrides the URI parameter when set."
     with: "The URI parameter `userId` takes precedence over the exchange
     property `camel.keycloak.userId` when both are set."
   - In the same section, add the validation rule in STE prose, citing
     [ADR-0032](../adr/0032-exchange-data-trust-boundary.md): per ADR-0032
     exchange properties are untrusted; the producer validates `userId` and
     `realm` as single URL path segments; reject empty, `.`, `..`, `/`, `\`,
     `?`, `#`, `%`, whitespace, and control characters; an invalid value
     returns `ProcessorError` naming the operation before any HTTP request;
     the rule applies to parsed identifier values, and malformed URI syntax
     can fail earlier with `InvalidUri` at endpoint parsing; validation
     applies only to identifiers the operation uses, so `createRealm` uses
     neither `realm` nor `userId`.
   - Under `## Error handling`, state that a non-2xx response returns `Err`
     with the operation and HTTP status and does not include the response
     body.
   - Add `[0032 Exchange-data trust boundary](../adr/0032-exchange-data-trust-boundary.md)`
     to the `ADRs:` list in the Reference paragraph.
5. Do not change `CONTEXT.md`; no log policy changed.

**Tests:**
- No new Rust test. Verify:
  - `mdbook build docs` exits 0 (mdbook 0.5.2 is in the nix dev shell; if a
    worker shell lacks the binary, run `nix shell nixpkgs#mdbook -c mdbook build docs`).
  - `mdbook test docs` exits 0 (same nix fallback if the binary is absent).
  - `openspec validate keycloak-admin-path-validation --type change --strict --json`
    exits 0.
  - `rg -n "single URL path segment" crates/components/camel-component-keycloak/README.md docs/src/components/keycloak.md`
    returns two matches.
  - `rg -n "takes precedence" crates/components/camel-component-keycloak/README.md docs/src/components/keycloak.md`
    returns matches in both files.
  - `rg -n "InvalidUri" crates/components/camel-component-keycloak/README.md docs/src/components/keycloak.md`
    returns matches in both files.

**Acceptance:**
- `mdbook build docs` exits 0.
- `mdbook test docs` exits 0.
- `openspec validate keycloak-admin-path-validation --type change --strict --json` exits 0.
- `rg -n "single URL path segment" crates/components/camel-component-keycloak/README.md docs/src/components/keycloak.md` prints matches in both files.
- `rg -n "takes precedence" crates/components/camel-component-keycloak/README.md docs/src/components/keycloak.md` prints matches in both files.
- `rg -n "InvalidUri" crates/components/camel-component-keycloak/README.md docs/src/components/keycloak.md` prints matches in both files.
- `rg -n "response body" docs/src/components/keycloak.md` prints a match under Error handling.
- `rg -n "0032-exchange-data-trust-boundary" docs/src/components/keycloak.md` prints a match.
- At task end `git status --porcelain` prints exactly two lines:
  ` M crates/components/camel-component-keycloak/README.md` and
  ` M docs/src/components/keycloak.md` (no other staged, unstaged, or
  untracked paths).

- [x] 1.4

## Mission gate handoff (Stage 4, conductor-owned)

Per mission order item 6 and the conductor workflow, after task
implementation the conductor runs these gates from the worktree and records
each exit code in the park report:

- `cargo build --workspace`
- `cargo test --workspace --lib`
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
- `cargo test -p camel-component-keycloak`
- `cargo clippy -p camel-component-keycloak --all-targets -- -D warnings`
- `cargo fmt --check --all`
- `openspec validate keycloak-admin-path-validation --type change --json`
- `openspec validate keycloak-admin-path-validation --type change --strict --json`
- `bash scripts/gates-local.sh` (foreground, or a transient
  `systemd-run --user --unit=gates-keycloak-admin-path-validation --collect`
  unit polled inside the same turn; exit 0; N/A and docker defaults
  enumerated; touched lanes pass)

The park report must list every gate with its exit code and explicitly
enumerate every N/A or skipped gate with its reason. No gate is silently
skipped. Task 1.4's `mdbook build docs` and `mdbook test docs` results are
also recorded. No merge, push, tag, archive, or bd close in the mission.
