# Tasks: keycloak-public-client-pin

Single delivery phase. Primary crate: `camel-component-keycloak`. Tests
`name/arrange/act/assert` are executable specs; workers write EXACTLY those
tests and implement until they pass. Restructured per plan-bless r1
(resolver + pin builder are introduced WITH their callers in Task 1.2 so no
`dead_code` window exists; the public-constructor pinning test uses a
non-resolving hostname and a `userId` so the request actually reaches the
wire).

## camel-component-keycloak

### Task 1.1: Harden the helper (no_proxy)

**Files:**
- `crates/components/camel-component-keycloak/src/lib.rs` (modified)

**Steps:**
1. In `hardened_http_client()` (lib.rs:~225), insert `.no_proxy()`
   immediately after the `.redirect(reqwest::redirect::Policy::none())`
   builder call and before `.connect_timeout(Duration::from_secs(10))`.
   Update the doc comment's hardening list to add:
   "**No proxy** — environment proxies (`HTTP_PROXY`/`HTTPS_PROXY`) are
   ignored so a configured proxy cannot bypass DNS pinning or receive
   credentials; the helper remains DNS-unpinned (no URL context)."
2. Nothing else changes in this task: `validate_server_url`,
   `KeycloakComponent`, and every other item stay byte-identical.

**Tests:**
- `hardened_http_client_builds_successfully` (EXISTING): setup = none →
  action = `hardened_http_client()` → assert = `Ok` client. command:
  `cargo test -p camel-component-keycloak --lib
  hardened_http_client_builds_successfully`. expected: pass (unchanged).

**Acceptance:**
- `cargo test -p camel-component-keycloak --lib` exits 0.
- `cargo clippy -p camel-component-keycloak --all-targets -- -D warnings`
  exits 0 (satisfiable: this task adds no function without callers).
- `cargo fmt --check --all` reports diffs ONLY in
  `tests/proxy_no_leak.rs` (baseline rustfmt hunks; Task 1.3 step 1
  formats that file — formatting-only changes are in its scope).
- The diff touches ONLY the `hardened_http_client` function body and its
  doc comment (no other line changes).

- [x] 1.1

### Task 1.2: Add resolver + pin builder and split from_uri into a self-building public constructor and a private with-client constructor

**Files:**
- `crates/components/camel-component-keycloak/src/lib.rs` (modified)
- `crates/components/camel-component-keycloak/src/keycloak_endpoint.rs`
  (modified)

**Steps:**
1. Add the production lookup wrapper in lib.rs:
   `fn real_lookup(host: &str, port: u16) ->
   std::io::Result<Vec<std::net::SocketAddr>>` wrapping
   `(host, port).to_socket_addrs()` and collecting the iterator. This is
   the lookup the PUBLIC constructor passes; tests pass stubs instead.
2. Add the internal resolver in lib.rs (below `validate_server_url`, NOT
   replacing it):
   `fn resolve_validated_addrs(server_url: &str, allow_internal: bool,
   lookup: &dyn Fn(&str, u16) -> std::io::Result<Vec<std::net::SocketAddr>>)
   -> Result<(String, Vec<std::net::SocketAddr>), CamelError>` where the
   returned `String` is the normalized host (from `url::Host`, IPv6 WITHOUT
   brackets, exactly like `build_ssrf_pinned_client`'s `url::Host` match).
   Behavior (the fallback contract is machine-distinguishable WITHOUT
   error-variant matching — under `allow_internal=true` a lookup failure or
   empty answer set is `Ok((host, vec![]))`, so the caller's fallback
   condition is exactly "the set is empty"):
   - parse with `url::Url::parse` (error string identical to
     `validate_server_url`'s "invalid keycloak URL: {e}"); reject
     non-http(s) schemes with the identical "keycloak URL must use
     http/https, got: {}" message; missing host → "keycloak URL '{url}' is
     missing a host" — these are ALWAYS `Err` regardless of
     `allow_internal` (validation failures never fall back).
   - call `lookup(&normalized_host, port)` (port from
     `parsed.port_or_known_default().unwrap_or(0)`).
   - when `allow_internal` is FALSE: lookup error → "failed to resolve
     keycloak host '{host}': {e}"; empty answer set → "keycloak host
     '{host}' resolved to zero addresses" (framework parity wording); ANY
     blocked address (`camel_api::is_ssrf_blocked_ip`) rejects the whole
     set with the identical "keycloak URL resolves to blocked SSRF address:
     {ip}" message.
   - when `allow_internal` is TRUE: lookup error or empty set →
     `Ok((host, vec![]))` (best-effort pinning; the caller falls back to
     the no-proxy unpinned client on the empty set); a nonempty set is
     returned unfiltered (the internal opt-in waives the SSRF filter, as
     `validate_server_url` does today).
   `validate_server_url` itself stays byte-identical legacy code.
3. Add `fn pinned_http_client(host: &str, addrs: &[std::net::SocketAddr]) ->
   Result<reqwest::Client, CamelError>` in lib.rs:
   `reqwest::Client::builder().resolve_to_addrs(host, addrs).no_proxy()
   .redirect(Policy::none()).connect_timeout(10s).timeout(30s).build()` with
   its own build-error mapping `keycloak HTTP client build failed: {e}`
   (deliberately distinct from `hardened_http_client`'s
   "HTTP client build failed: {e}"; no test asserts the message).
4. In `keycloak_endpoint.rs`, add a private shared builder
   `fn build_config(uri: &str, server_url: &str, token_provider:
   Arc<dyn TokenProvider>, http: reqwest::Client) ->
   Result<KeycloakEndpointConfig, CamelError>` holding the EXISTING
   uri-parse/kind/param logic (`camel_endpoint::parse_uri`, kind match,
   Admin params, Events `from_params`) — one definition used by BOTH
   constructors below (no duplicated uri→config logic).
5. Add the shared private core in `keycloak_endpoint.rs`:
   `fn from_uri_resolved(uri: &str, server_url: &str, allow_internal: bool,
   token_provider: Arc<dyn TokenProvider>, lookup: &dyn Fn(&str, u16) ->
   std::io::Result<Vec<std::net::SocketAddr>>) ->
   Result<KeycloakEndpointConfig, CamelError>` — resolver + client build +
   `build_config` in one place: call
   `crate::resolve_validated_addrs(server_url, allow_internal, lookup)?`;
   on `Ok` with a NONEMPTY address set build the endpoint client with
   `crate::pinned_http_client(&normalized_host, &addrs)?`; on `Ok` with an
   EMPTY address set (which under the resolver contract only happens when
   `allow_internal` is true — lookup failure or empty answer set) build
   the fallback with `crate::hardened_http_client()?`; any `Err` from the
   resolver propagates — never a fallback; then delegate to
   `build_config(uri, server_url, token_provider, client)`.
6. Change the public `KeycloakEndpointConfig::from_uri` signature to
   `pub fn from_uri(uri: &str, server_url: &str, allow_internal: bool,
   token_provider: Arc<dyn TokenProvider>) -> Result<Self, CamelError>` —
   the `http: reqwest::Client` parameter is REMOVED — with a `///` doc
   comment stating the contract (server-URL validation with
   `validate_server_url`-equivalent semantics, then a DNS-pinned no-proxy
   client built from the validated resolution; internal opt-in falls back
   to a no-proxy unpinned client on lookup failure or empty answer set).
   Its body: `from_uri_resolved(uri, server_url, allow_internal,
   token_provider, &crate::real_lookup)` — the production lookup is
   hardwired here.
6. Add `pub(crate) fn from_uri_with_client(uri: &str, server_url: &str,
   allow_internal: bool, token_provider: Arc<dyn TokenProvider>, http:
   reqwest::Client) -> Result<Self, CamelError>` in `keycloak_endpoint.rs`
   with the CURRENT from_uri body (legacy `crate::validate_server_url`
   first line unchanged, then `build_config(uri, server_url,
   token_provider, http)`). This is the framework path; its observable
   behavior is unchanged.
7. Add the test-only resolver seam as a `#[cfg(test)] pub(crate) fn
   from_uri_with_resolver(uri: &str, server_url: &str, allow_internal:
   bool, token_provider: Arc<dyn TokenProvider>, lookup: &dyn Fn(&str,
   u16) -> std::io::Result<Vec<std::net::SocketAddr>>) ->
   Result<Self, CamelError>` in `keycloak_endpoint.rs` — a thin wrapper
   that delegates to the NAMED shared core `from_uri_resolved` with the
   stub lookup. The PUBLIC `from_uri` keeps delegating to
   `from_uri_resolved` with `real_lookup`; the seam changes ONLY the
   lookup.
8. In `lib.rs`, `KeycloakComponent::create_endpoint` calls
   `KeycloakEndpointConfig::from_uri_with_client(uri, &self.server_url,
   self.allow_internal, Arc::clone(&self.token_provider), self.http.clone())`.
   `KeycloakComponent::new` is NOT changed (build_ssrf_pinned_client,
   http field, token provider all stay).
9. Update the in-crate call sites: in `keycloak_endpoint.rs` `mod tests`,
   remove the `mock_http()` helper and drop the client argument from every
   `from_uri` call (tests `endpoint_config_from_uri_admin_valid`,
   `endpoint_config_from_uri_admin_with_user_id`,
   `endpoint_config_from_uri_admin_missing_operation`,
   `endpoint_config_from_uri_events_valid`,
   `endpoint_config_from_uri_events_missing_realm`,
   `endpoint_config_from_uri_unknown_kind`). In `lib.rs` `mod tests`, no
   call-site changes are needed (`new_for_test` and
   `keycloak_component_create_endpoint_valid` go through the component and
   keep their behavior: create_endpoint_valid uses allow_internal=true with
   `example.com` — `validate_server_url` is DNS-free under
   `allow_internal=true` (early Ok), so the framework path needs no
   network and no fallback).
10. Add the new symbols' `use` lines per ADR-0091 style norms (one module
    per `use`, no nested braces) and `///` doc comments for the new
    functions (the crate is published; keep internal fns documented too).

**Tests:** (in-crate `#[cfg(test)]` modules; stub lookups are plain
closures counting invocations with a `Cell<usize>`; the HttpTestServer
harness comes from the dev-dependency `camel-component-api` with
`test-support`)
- `resolve_validated_addrs_rejects_non_http_scheme`: setup = none → action
  = `resolve_validated_addrs("ftp://mixed.example:8080", false, &stub)`
  where `stub` is any closure returning `Ok(vec![])` (never called) →
  assert = `Err`, message contains "http/https" (parity with the existing
  `validate_server_url_rejects_non_http_scheme`; validation failures never
  fall back). command: `cargo test -p camel-component-keycloak --lib
  resolve_validated_addrs_rejects_non_http_scheme`. expected: pass.
- `resolve_validated_addrs_internal_opt_in_returns_empty_on_lookup_failure`:
  setup = stub returning `Err(io::Error::new(ErrorKind::Other, "dns
  down"))` → action = `resolve_validated_addrs("http://down.example:8080",
  true, &stub)` → assert = `Ok`, the address set is EMPTY (best-effort
  contract; the caller falls back on the empty set). command: `cargo test
  -p camel-component-keycloak --lib
  resolve_validated_addrs_internal_opt_in_returns_empty_on_lookup_failure`.
  expected: pass.
- `resolve_validated_addrs_rejects_blocked_mixed_set`: setup = stub lookup
  returning `vec![SocketAddr from "1.1.1.1:8080", SocketAddr from
  "127.0.0.1:8080"]` → action =
  `resolve_validated_addrs("http://mixed.example:8080", false, &stub)` →
  assert = `Err`, message contains "SSRF" (whole set rejected, NOT filtered
  down to 1.1.1.1). command: `cargo test -p camel-component-keycloak --lib
  resolve_validated_addrs_rejects_blocked_mixed_set`. expected: pass.
- `resolve_validated_addrs_rejects_empty_answer_set`: setup = stub
  returning `vec![]` → action =
  `resolve_validated_addrs("http://empty.example:8080", false, &stub)` →
  assert = `Err`, message contains "zero addresses". command: `cargo test
  -p camel-component-keycloak --lib
  resolve_validated_addrs_rejects_empty_answer_set`. expected: pass.
- `resolve_validated_addrs_rejects_failed_resolution`: setup = stub
  returning `Err(std::io::Error::other("dns down"))` → action =
  `resolve_validated_addrs("http://down.example:8080", false, &stub)` →
  assert = `Err`, message contains "failed to resolve". command: `cargo
  test -p camel-component-keycloak --lib
  resolve_validated_addrs_rejects_failed_resolution`. expected: pass.
- `resolve_validated_addrs_normalizes_ipv6_host`: setup = stub capturing
  the host argument and returning
  `vec![SocketAddr from "[::1]:8080"]` → action =
  `resolve_validated_addrs("http://[::1]:8080", true, &stub)` → assert =
  `Ok`, the captured host argument equals `"::1"` (no brackets), the
  returned set has one element. command: `cargo test -p
  camel-component-keycloak --lib
  resolve_validated_addrs_normalizes_ipv6_host`. expected: pass.
- `pinned_http_client_reaches_target_without_dns`: setup = start
  `HttpTestServer::start(Responder::Fixed(Response::ok(b"{}".to_vec())))`
  → action = `pinned_http_client("pin-target.invalid",
  &[server.local_addr()])` then GET `http://pin-target.invalid:{port}/`
  and `send()` → assert = response `status().is_success()` and
  `server.recorded()` has length 1. command: `cargo test -p
  camel-component-keycloak --lib
  pinned_http_client_reaches_target_without_dns`. expected: pass — a
  non-resolvable `.invalid` hostname only succeeds through the pinned set.
- `from_uri_pins_controlled_resolution_with_single_lookup`: setup =
  `HttpTestServer` target started; stub lookup returns
  `vec![server.local_addr()]` for host `"pin-target.invalid"` and
  increments an invocation counter → action = call the test seam
  `from_uri_with_resolver` with
  `uri = "keycloak:admin?operation=getUser&realm=test&userId=user-1"`
  (the `userId` is REQUIRED — `AdminOperation::GetUser::build_path`
  errors without one and the producer would fail before sending any
  request), `server_url = "http://pin-target.invalid:{target_port}"`,
  `allow_internal = true`; then build
  `KeycloakAdminProducer::new(admin config, PanicRuntimeObservability rt)`
  and `call` it with an
  `Exchange::new(Message::new(Body::Json(json!({"username": "u"}))))` →
  assert = the counter equals EXACTLY 1 (one lookup, no second
  resolution), the producer result is `Ok`, and `server.recorded()` has
  length 1 (the pinned set from the stub's answer was reused — the
  hostname cannot resolve through DNS, so only the pinned set reaches the
  target). command: `cargo test -p camel-component-keycloak --lib
  from_uri_pins_controlled_resolution_with_single_lookup`. expected: pass.
- `endpoint_config_from_uri_admin_valid` (EXISTING, updated signature):
  setup/action unchanged apart from the dropped client argument → assert =
  unchanged (Admin config fields identical). command: `cargo test -p
  camel-component-keycloak --lib endpoint_config_from_uri_admin_valid`.
  expected: pass.
- `from_uri_rejects_blocked_server_url` (NEW): setup = none → action =
  `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=getUser",
  "http://localhost:8080", false, mock_provider())` → assert = `Err` and
  the message contains "SSRF" (legacy-strength validation on the public
  path). command: `cargo test -p camel-component-keycloak --lib
  from_uri_rejects_blocked_server_url`. expected: pass.
- `from_uri_rejects_bad_scheme_with_internal_allowed` (NEW): setup = none
  → action =
  `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=getUser",
  "ftp://localhost:8080", true, mock_provider())` → assert = `Err` and the
  message contains "http/https" — a validation failure NEVER falls back,
  even on the internal opt-in. command: `cargo test -p
  camel-component-keycloak --lib
  from_uri_rejects_bad_scheme_with_internal_allowed`. expected: pass.
- `from_uri_with_client_preserves_caller_client` (NEW, framework-path
  twin): setup = none → action =
  `KeycloakEndpointConfig::from_uri_with_client("keycloak:admin?operation=getUser&realm=test",
  "http://localhost:8080", true, mock_provider(), reqwest::Client::new())`
  → assert = `Ok`, the value destructures as
  `KeycloakEndpointConfig::Admin(admin)`, `admin.server_url` equals
  "http://localhost:8080", and `admin.operation` equals
  `AdminOperation::GetUser`; with `server_url = "http://localhost:8080"`
  and `allow_internal = false` the same call returns `Err` containing
  "SSRF" (legacy validator ran). command: `cargo test -p
  camel-component-keycloak --lib
  from_uri_with_client_preserves_caller_client`. expected: pass.

**Acceptance:**
- `cargo test -p camel-component-keycloak --lib` exits 0.
- TRANSIENT-SCOPED GATE: `cargo clippy -p camel-component-keycloak --lib
  -- -D warnings` exits 0 (`--all-targets` is unsatisfiable at this task —
  tests/ does not compile until Task 1.3 step 4; run the full
  `--all-targets` gate at Task 1.3). After this task the tests/ lane does
  NOT compile — expected and fixed by Task 1.3 step 4 (the drop-http-arg
  step). Do NOT park after this task with a broken lane; full-lane green
  returns at Task 1.3. No `#[allow(dead_code)]` is needed anywhere: every
  new function has callers within this task (the resolver and pin builder
  are called by `from_uri`; `from_uri_with_resolver` is called by its
  test).
- `cargo fmt --check --all` reports diffs ONLY in
  `tests/proxy_no_leak.rs` (baseline rustfmt hunks; Task 1.3 step 1
  formats that file — formatting-only changes are in its scope).
- `KeycloakComponent::new` body is unchanged in the diff (only
  `create_endpoint`'s from_uri call changes).
- No in-repo src/ caller of the old 5-arg `from_uri` remains: run
  `grep -rnE "from_uri\(" crates/components/camel-component-keycloak/src |
  grep -v "from_uri_with_client" | grep -v "from_uri_with_resolver" | grep
  -v "from_uri_resolved"` and confirm the only remaining hits are the
  new 4-arg `pub fn from_uri` definition itself and its updated in-crate
  test calls (`tests/proxy_no_leak.rs` still holds the 5-arg call until
  Task 1.3 — it is outside src/ and expected to be red here).

- [x] 1.2

### Task 1.3: Committed proxy regressions to the new signature plus the fallback no-proxy test

**Files:**
- `crates/components/camel-component-keycloak/tests/proxy_no_leak.rs`
  (modified — the probe version was committed at the spec stage; bring it
  to the post-fix contract)

**Steps:**
1. Run `cargo fmt -p camel-component-keycloak` — formatting-only changes
   are in scope for this task (the file has two baseline rustfmt hunks:
   the target-count `assert_eq!` in
   `admin_producer_never_sends_credentials_through_configured_proxy` and
   the `http.get(&url)` send chain in
   `hardened_http_client_ignores_environment_proxy`);
   `cargo fmt --check --all` must exit 0 after this step.
2. Append the adjudication marker to the `tokio::task::spawn_blocking`
   call inside the `proxy_capture` helper (the joined closure is
   deadline-bounded, so the ratchet's escape hatch applies):
   `// allow-test-wait: joined closure is deadline-bounded by recv_timeout(PROXY_QUIET_WINDOW); purely in-memory`
   — `cargo xtask lint-unbounded-wait` must exit 0 after this step.
3. Update the module doc comment (lines ~10-14): it still describes the
   retired `from_uri` + `hardened_http_client()` pair. Rewrite it to the
   post-fix contract: the PUBLIC `from_uri` (which now builds its own
   pinned no-proxy client) and the `hardened_http_client` helper must
   never deliver the admin bearer token or the exchange body to a
   configured proxy.
4. Update `admin_producer_never_sends_credentials_through_configured_proxy`
   (this is the step that makes the tests/ lane compile again): drop the
   `hardened_http_client()` call and the `http` argument — the public
   `from_uri` now builds its own client. Everything else (fixtures,
   assertions on target recording, bearer header, body, bounded proxy quiet
   window) stays as committed.
5. Keep `hardened_http_client_ignores_environment_proxy` as committed (the
   helper path is unchanged by Task 1.2's signature split).
6. Add `from_uri_fallback_ignores_environment_proxy`: setup = raw loopback
   capture proxy (existing `capture_proxy()` helper) + `EnvGuard`-armed
   `HTTP_PROXY` pointing at it → action =
   `KeycloakEndpointConfig::from_uri("keycloak:admin?operation=createUser&realm=test",
   "http://nonexistent.invalid:8080", true, Arc::new(FixedTokenProvider))`
   — assert construction `Ok`; then build
   `KeycloakAdminProducer::new(admin config, test_rt())` and call it with
   an exchange carrying `Body::Text("sensitive-body")` → assert the
   producer result is `Err` (the unresolvable target cannot be reached —
   the proxy would have answered its canned 200 had the traffic been sent
   there) and the capture proxy received nothing within the bounded
   `PROXY_QUIET_WINDOW` (`proxy_capture` helper, `recv_timeout` under
   `spawn_blocking`).
7. Run the full keycloak lane (unit + integration suites) and the in-crate
   `validate_server_url` tests to prove the framework paths stay
   unaffected.

**Tests:**
- `admin_producer_never_sends_credentials_through_configured_proxy`
  (UPDATED signature): setup = harness target + capture proxy + armed
  `HTTP_PROXY` → action = public `from_uri` (4-arg) → producer call with
  body → assert = producer `Ok`, target recorded exactly one request with
  `Authorization: Bearer leaky-admin-bearer-token` and a body containing
  `sensitive-body`, capture proxy silent over the bounded window. command:
  `cargo test -p camel-component-keycloak --test proxy_no_leak
  admin_producer_never_sends_credentials_through_configured_proxy`.
  expected: pass (this test FAILED pre-fix — red evidence recorded in
  design.md Probe log).
- `hardened_http_client_ignores_environment_proxy` (UNCHANGED): command:
  `cargo test -p camel-component-keycloak --test proxy_no_leak
  hardened_http_client_ignores_environment_proxy`. expected: pass (FAILED
  pre-fix — red evidence recorded).
- `from_uri_fallback_ignores_environment_proxy` (NEW): as described in
  step 6. command: `cargo test -p camel-component-keycloak --test
  proxy_no_leak from_uri_fallback_ignores_environment_proxy`. expected:
  pass.
- Full lane: command: `cargo test -p camel-component-keycloak`. expected:
  all suites pass (`admin_producer`, `event_consumer`, `introspection`,
  `uma`, `proxy_no_leak`, lib tests) — proving framework paths stay
  unaffected.

**Acceptance:**
- `cargo test -p camel-component-keycloak` exits 0.
- `cargo clippy -p camel-component-keycloak --all-targets -- -D warnings`
  exits 0 (the full gate deferred from Task 1.2).
- `cargo fmt --check --all` exits 0.
- No test uses `std::thread::sleep`/`tokio::time::sleep` in a test body
  (`cargo xtask lint-test-sleep` count does not increase) and no unbounded
  waits (`cargo xtask lint-unbounded-wait` exits 0).
- No raw HTTP response literal without `Connection: close`
  (`cargo xtask lint-no-raw-http-test-server` count does not increase).
- Env mutation goes through `EnvGuard` only (`cargo xtask
  lint-no-env-mutation-unguarded` exits 0 with no ledger growth).

- [x] 1.3
