# Proposal: http-env-guard-window

## Why

`cargo test --workspace --lib` intermittently fails
`camel-http::tests::unstaged_spawn_binds_legacy`
(`crates/components/camel-http/src/lib_tests.rs:3689`) with
`Builder error: No CA certificates were loaded from the system`. The
cause is a parallel window (bd: `rc-rhq9p`, discovered by
rc-u1cak.2's workspace run): `reqwest::get` builds a fresh
`reqwest` client whose default backend initializes
`rustls-platform-verifier`, whose Linux verifier probes the native CA
store through `SSL_CERT_FILE` / `SSL_CERT_DIR`. Sibling TLS tests hold
`EnvGuard::acquire` (`tls_harness.rs:279-291`,
`forced_fallback_env`) with both variables set to empty values for
the whole window. When the client build lands inside a sibling's
window, the platform verifier loads zero roots and the build errors.
The crate already has the serialization primitive for exactly this —
`plain_http_test_client()` (`tls_harness.rs:368`) builds the plain
client under `EnvGuard::acquire` — but the six `reqwest::get` call
sites bypass it because they do not look like client builds.

## What Changes

- **Deterministic reproduction first**: a transient probe test that
  holds the CA-less `EnvGuard` window on one thread and performs the
  unprotected plain client build on another, sequenced by barriers
  (no sleeps), bounded loop. On unfixed `main` it fails every
  iteration with the exact reported error; recorded before any fix
  lands, then deleted (it asserts broken behavior).
- **Fix the window, not the assertion**: the six `reqwest::get`
  probe sites in `lib_tests.rs` are routed through the existing
  `plain_http_test_client()` helper — one mechanism, the canonical
  `EnvGuard` lock, the same lock the sibling TLS tests' critical
  sections already take. No second lock, no new harness primitive,
  no assertion changes: every test still performs a real client
  build and a real HTTP request against the crate's own loopback
  server.
- **Permanent regression test**: a barrier-sequenced test proving a
  plain client build (via `plain_http_test_client`) succeeds while a
  sibling thread holds the CA-less window — the builder serializes
  behind the window holder through the canonical lock and builds
  only after the environment is restored.
- **Crate-wide audit** of env-reading client builds
  (`reqwest::get`, `Client::new()`, `Client::builder()`,
  native-CA/proxy env): every site listed in `design.md` with its
  lock status; vulnerable sites fixed, safe sites justified against
  the reqwest 0.13.5 / rustls-platform-verifier 0.7.0 sources.
- No production code changes: `tls.rs`, `client_cache.rs`,
  `config.rs` and friends are untouched. The production
  `build_client` env-reading is the behavior under test (it drives
  the webpki fallback) and its test drivers already hold the guard.

Explicitly excluded: weakening any TLS test assertion; a second
test-only lock alongside `EnvGuard`; moving the fix into production
code (the component may legitimately read env at client build —
that is the fallback trigger the TLS tests exercise); touching
`.opencode/*`, `.github/*`, `flake.nix`, ADRs.

## Acceptance criteria

- The transient probe test, run on the unfixed tree, fails
  deterministically every iteration (100 % failure rate over the
  bounded loop) with `No CA certificates were loaded from the
  system`; the rate is recorded before the fix lands.
- After the fix, the whole crate suite is green and the permanent
  regression test passes over its bounded barrier loop (zero
  failures across repeated crate runs).
- All six former `reqwest::get` sites build their client through
  `plain_http_test_client()`; each test's assertions are unchanged.
- The audit table in `design.md` names every client build in the
  crate with its lock status; every non-fixed site carries a
  justification grounded in the reqwest/rustls-platform-verifier
  source.
- `openspec validate http-env-guard-window --type change` passes
  (`skip_specs: true` — test-harness-only change).
- Gates: `cargo test -p camel-component-http`, `cargo test -p
  camel-component-http --lib`, `cargo clippy -p
  camel-component-http --all-targets -- -D warnings`, `cargo fmt
  --check --all`, `cargo xtask lint-test-sleep`,
  `lint-unwrap`, `lint-no-env-mutation-unguarded`,
  `lint-context-citations` — all exit 0.

## Risk budget

Test-only change; the blast radius is the camel-http test module.
The fix cannot change production behavior (no production file is
edited). Two behavioral risks examined:

- Adding `EnvGuard::acquire` into tests that also hold
  `lock_registry_test_mutex()`: `plain_http_test_client()` acquires
  and releases the env lock synchronously inside the call, before any
  `.await`, so no lock is held across an await point
  (`await_holding_lock` stays clean). Deadlock-freedom follows from a
  strictly one-way lock order — `REGISTRY_TEST_MUTEX` → `ENV_LOCK` —
  already established across the existing helper call sites
  (`lib_tests.rs:4895..5338`): no `EnvGuard` holder ever acquires the
  registry mutex, so no AB-BA cycle can form.
- `reqwest::get` surfaces its build failure as `Err` on the call's
  `.expect` (it is `Client::builder().build()?.get(url).send().await`,
  reqwest 0.13.5 `lib.rs:325-327`) — not a panic inside
  `Client::new()`. Routing through the helper changes only WHERE the
  backend initializes (under the lock), not what the test asserts.
