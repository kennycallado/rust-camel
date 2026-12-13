# Design: http-env-guard-window

## Root cause (verified against sources, not inferred)

1. `lib_tests.rs:3689` (and five siblings) call `reqwest::get`, which
   is `Client::builder().build()?.get(url).send().await` (reqwest
   0.13.5 `lib.rs:325-327`) — a default-backend client build whose
   failure surfaces as `Err` on the call site's `.expect`.
2. reqwest 0.13.5 `src/async_impl/client.rs:758-760`: with no custom
   roots configured, the rustls backend initializes
   `rustls_platform_verifier::Verifier::new(provider)`.
3. rustls-platform-verifier **0.7.0** (the `Cargo.lock` pin)
   `src/verification/others.rs:92-108`: the Linux verifier loads the
   native store (`rustls-native-certs 0.8.4`, which honors
   `SSL_CERT_FILE` / `SSL_CERT_DIR` via `openssl-probe 0.2.1`
   `lib.rs:120-129`); when the resulting root store is empty it
   returns `Error::General("No CA certificates were loaded from the
   system")` (others.rs:102-107).
4. Sibling TLS tests (`forced_fallback_env`, `tls_harness.rs:279-291`)
   hold `EnvGuard::acquire` — the canonical env lock
   (`camel-component-api/src/test_support/env.rs:68-136`: global
   mutex + RAII restore) — with `SSL_CERT_FILE` set to an empty file
   and `SSL_CERT_DIR` to an empty dir for the whole window.
5. A `reqwest::get` client build landing inside that window reads the
   emptied vars → zero roots → builder error → the flake. Intermittent
   by nature: it only fires when the scheduler interleaves the two
   critical sections.

**Second env class — proxy variables.** reqwest 0.13.5 sets
`auto_sys_proxy: true` unconditionally (`client.rs:310, 417-419`), so
every default builder `.build()` also reads
`ALL_PROXY`/`HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY` (+`REQUEST_METHOD`)
through `ProxyMatcher::system()` (`proxy.rs:515-517` → hyper-util 0.1.21
`matcher.rs:109-111, 228-240`). Proxy env does NOT contribute to this
defect — no camel-http test mutates proxy variables, and the CA-store
failure is independent of proxy resolution — but the audit below
distinguishes the two classes: "reads `SSL_CERT_*`" vs "reads proxy
env". Production `tls.rs` builders set `.no_proxy()` and therefore
skip proxy env (the primary `tls.rs:800` build still reads
`SSL_CERT_*`; only the preconfigured `tls.rs:576, 589, 704`
terminals read neither).

**Spec canon.** `openspec/specs/test-determinism/spec.md:727-789`
already mandates: "Reader tests that must observe ambient-controlled
configuration SHALL take the same lock via `EnvGuard::acquire()` for
the duration of the read." The six `reqwest::get` sites are
non-compliant call sites under existing canon — this change repairs
them; it introduces no new requirement, scenario, or capability.

The crate's own `plain_http_test_client()` (`tls_harness.rs:359-371`)
exists for exactly this: it takes `EnvGuard::acquire()`, builds
`reqwest::Client::new()` under the lock, and releases before returning.
Its doc comment already claims all plain builds are routed through it —
the six `reqwest::get` sites are the escaped ones.

## Probe: deterministic reproduction (runs before any fix)

A transient `#[test]` in `lib_tests.rs`, deleted after the evidence is
recorded (it asserts broken behavior and would fail forever). Gated
`#[cfg(not(target_vendor = "apple"))]` (empty-`SSL_CERT_*`
starvation is a non-Apple-Unix outcome; matches the window tests'
cfg discipline, `tls_tests.rs:368, 983`):

- **Main creates the fixtures BEFORE spawning** (tempdir + empty
  `empty-ca-bundle.pem`) — a fixture failure can then never leave a
  spawned holder stuck holding `ENV_LOCK`.
- Loop `ITERATIONS = 8`. Each iteration:
  1. **Window-holder thread**: `EnvGuard::acquire()`,
     `and_set("SSL_CERT_FILE", empty file)`, `and_set("SSL_CERT_DIR",
     empty dir)`, then `Barrier` sync (2 parties: holder + builder)
     making the window live before the build starts; holder then
     waits on a second barrier (holder + main) so the window stays
     armed until the build result has been OBSERVED.
  2. **Builder thread**: passes the first barrier, then performs the
     exact construction `reqwest::get` performs —
     `reqwest::Client::builder().build()` — capturing the `Result`.
     The unprotected build runs entirely inside the armed window, so
     the failure is deterministic, not timing luck.
  3. **Main joins the builder first, capturing the result WITHOUT
     unwrapping**; only then releases the holder through the second
     barrier and joins it; the captured builder result is inspected
     LAST. Panic-safe by construction: if the builder panicked, the
     holder is still released and joined before the assertion
     unwinds, so the holder can never deadlock holding `ENV_LOCK`
     past the test's end.
  4. Count `Err(msg)` where `msg` contains `No CA certificates were
     loaded from the system`.
- Assertion: `failures == 0`. On unfixed main the probe fails
  reporting `8/8` starved builds. Barrier-sequenced, no sleeps
  (lint-test-sleep clean), bounded.
- Recorded evidence lands in the park report and in the fix commit
  message body. The probe is removed in the same task that recorded
  it; the permanent regression test below takes over.

## Fix

Route all six probe sites through the existing helper — the same
construction each site performs today, plus the canonical lock:

| Line | Test fn | Fix |
|------|---------|-----|
| 3554 | `staged_listener_first_spawn_serves_without_second_bind` | `reqwest::get(url)` → `plain_http_test_client().get(url).send()` |
| 3689 | `unstaged_spawn_binds_legacy` (reported site) | same |
| 3848 | `distinct_keys_stage_independently` (P1) | same |
| 3852 | `distinct_keys_stage_independently` (P2) | same |
| 3938 | `with_listener_direct_spawn_keyed_by_actual_addr` | same |
| 3993 | `test_dispatch_handler_returns_404_for_unknown_path` | same (its `.unwrap()` stays) |

`plain_http_test_client` is already in scope (`lib_tests.rs:55`,
`use crate::tls_harness::*;`). Semantics are identical
(`reqwest::get` is `Client::builder().build()?.get(url).send().await`,
reqwest 0.13.5 `lib.rs:325-327`); the only change
is that the client's TLS backend initializes under the env lock. The
guard is acquired and dropped inside the helper's synchronous body —
before any `.await` — so no lock is held across an await point
(`await_holding_lock` stays clean; the tests already carry
`#[allow(clippy::await_holding_lock)]` for the registry mutex).
Deadlock-freedom with `lock_registry_test_mutex()` follows from the
strictly one-way lock order `REGISTRY_TEST_MUTEX` → `ENV_LOCK`
(already established across the existing helper call sites,
`lib_tests.rs:4895..5338`): no `EnvGuard` holder ever acquires the
registry mutex, so no AB-BA cycle can form.

Why reuse `EnvGuard` and not a second lock: one mechanism. The
sibling TLS tests' critical sections are protected by `EnvGuard`'s
global mutex; any new lock would serialize only its own users while
the windows stay dangerous to everything else. The helper's lock is
the same mutex the windows hold, so a plain build physically cannot
overlap a window — it blocks until the holder restores the env.

## Permanent regression test

`plain_client_build_survives_sibling_ca_less_env_window` (sync
`#[test]` in `lib_tests.rs`, platform-independent — it asserts the
serialization CONTRACT, not the CA-starvation outcome, so it needs no
apple cfg). 4 iterations, per iteration:

1. **Main creates the fixtures first**: tempdir + empty
   `empty-ca-bundle.pem`, shared `Arc<AtomicBool> window_open`
   (starts `false`), 2-party `Barrier window_live` (holder +
   builder), and an `mpsc::channel::<bool>()` (`done_tx`/`done_rx`).
2. **Holder thread**: `EnvGuard::acquire()`; `and_set` both
   `SSL_CERT_*` vars; `window_open.store(true, Release)`;
   `window_live.wait()` (window armed; the builder is released to
   start its attempt); then
   `done_rx.recv_timeout(Duration::from_millis(50))`; then
   `window_open.store(false, Release)`; **drop the guard**; assert
   the recv was `Err(RecvTimeoutError::Timeout)` — i.e. the builder
   did NOT report seeing the open window.
3. **Builder thread**: `window_live.wait()`; call
   `plain_http_test_client()` — its `EnvGuard::acquire` blocks until
   the holder drops the guard; AFTER the build returns read
   `saw_open = window_open.load(Acquire)`; best-effort
   `let _ = done_tx.send(saw_open)` (the receiver may already have
   timed out — never panic on a failed send); assert `!saw_open`.
4. **Main joins BOTH threads first, then asserts** (panic-safe: both
   threads terminate before any assertion unwinds).

Why this shape kills the mutant deterministically (the first draft —
a 3-party barrier feeding straight into the holder's release — let
the holder drop the guard before the builder reached the lock, so a
mutant with `EnvGuard::acquire` deleted from the helper would usually
pass):

- **Pass path (fix intact)**: the builder's acquire cannot complete
  while the holder's guard is alive, and the holder's guard lives at
  least the 50 ms recv window; the holder times out (the builder has
  sent nothing — it is blocked in `acquire`), flips the flag, drops
  the guard; the builder then builds under its own restored guard and
  reads `window_open == false`. The ordering is forced, not lucky:
  the builder's send requires its acquire to complete, which requires
  the holder's drop, which requires the timeout. Zero false failures
  under CI load.
- **Mutant path (`EnvGuard::acquire` deleted)**: the builder does not
  block — it builds while the window is armed and reads
  `window_open == true`; its `send(true)` lands before the holder's
  timeout, so the holder's assertion (`Timeout` expected) fails. On
  Linux the armed-window build additionally errors (builder panic →
  `done_tx` dropped → holder sees `Disconnected` ≠ `Timeout` → also
  fails); on macOS, where the build succeeds under the window, the
  `saw_open` flag is the kill signal. Either platform, either
  outcome: the mutant dies deterministically, with no timing
  dependence.
- No sleeps: the only timed wait is the bounded 50 ms
  `recv_timeout` (lint-test-sleep / lint-unbounded-wait clean); 4
  iterations bound the runtime (~200 ms).

## Crate-wide audit (deliverable 3)

Environment reading happens at client build time only (platform
verifier init and default proxy resolution); sends never re-read
env. Construction sites in
`crates/components/camel-http/{src,tests,benches}`:

| # | Site | Construction | Reads env | Window-vulnerable | Verdict |
|---|------|--------------|-----------|-------------------|---------|
| 1 | lib_tests.rs:3554 | `reqwest::get` → `Verifier::new` | `SSL_CERT_*`: yes; proxy: yes | YES | FIX (this change) |
| 2 | lib_tests.rs:3689 | `reqwest::get` (reported site) | `SSL_CERT_*`: yes; proxy: yes | YES | FIX |
| 3 | lib_tests.rs:3848 | `reqwest::get` | `SSL_CERT_*`: yes; proxy: yes | YES | FIX |
| 4 | lib_tests.rs:3852 | `reqwest::get` | `SSL_CERT_*`: yes; proxy: yes | YES | FIX |
| 5 | lib_tests.rs:3938 | `reqwest::get` | `SSL_CERT_*`: yes; proxy: yes | YES | FIX |
| 6 | lib_tests.rs:3993 | `reqwest::get` | `SSL_CERT_*`: yes; proxy: yes | YES | FIX |
| 7 | lib_tests.rs:3894 (`tls_prebound_listener_served`) | `Client::builder().add_root_certificate(..).build()` → `Verifier::new_with_extra_roots` | `SSL_CERT_*`: yes (probe); proxy: yes | NO | Justified: reqwest 0.13.5 `client.rs:767` routes custom-root builds through `new_with_extra_roots`; rustls-platform-verifier 0.7.0 (`Cargo.lock` pin) `others.rs:81-110` adds the custom CA to the root store BEFORE `load_native_certs()`, and the empty-store error (others.rs:102-107) fires only when the store is empty — the custom CA keeps it non-empty, so the build cannot fail under the window (the tests verify against exactly that custom CA). |
| 8 | lib_tests.rs:9679 (`consumer_tls_handshake_roundtrip`) | same as 7 | same as 7 | NO | Justified: same extra-roots rescue. |
| 9 | tls_tests.rs:19 (`test_webpki_fallback_config_builds_client`) | `tls_backend_preconfigured(webpki_root_client_config())` | `SSL_CERT_*`: no (no platform verifier); proxy: yes (no `.no_proxy()`) | NO | Justified: preconfigured webpki backend never initializes rustls-platform-verifier, so no `SSL_CERT_*` read and no CA-store window sensitivity. Proxy env is read (unlike rows 10/11, which set `.no_proxy()`), but no camel-http test mutates proxy variables, so no window exists for it. |
| 10 | tls.rs:41 `client_builder()` → `build_client` primary | production builder; terminal `build()` hits the platform verifier when no TLS config/custom roots | `SSL_CERT_*`: yes; proxy: no (`.no_proxy()`) | BY DESIGN | Justified: production code — the `SSL_CERT_*`-starved primary build IS the webpki-fallback trigger the TLS tests exercise (ADR-0106 seam). Guard-locked drivers: `forced_fallback_env` windows (`tls_tests.rs:493, 662, 681, 1007`) and direct `EnvGuard::acquire()` drivers (`tls_tests.rs:374, 446`, `tls_allowlist_tests.rs:319, 343, 395`) hold the guard across the build. Unlocked drivers outside windows — `lib_tests.rs:7264` and `client_cache.rs:317, 322` — rely on `build_client`'s webpki fallback, which succeeds under foreign windows without any lock; the preconfigured terminals (`tls.rs:576, 589, 704`) read no `SSL_CERT_*`. No production change (mission constraint). |
| 11 | tls.rs:589 `emergency_webpki_client` | `tls_backend_preconfigured(webpki)` + `.no_proxy()` | no | NO | Justified: preconfigured backend + `.no_proxy()` — genuinely zero env reads. |
| 12 | tls_harness.rs:370 `plain_http_test_client` | `Client::new()` under `EnvGuard::acquire` | `SSL_CERT_*`: yes (serialized); proxy: yes (serialized) | NO | Already locked — the primitive this change routes through. |
| 13 | lib_tests.rs:1306..13091 (56 sites) | via `plain_http_test_client` | `SSL_CERT_*`: yes (serialized); proxy: yes (serialized) | NO | Already locked. |
| 14 | client_cache.rs:266-506 (9 test sites) | via `plain_http_test_client` | `SSL_CERT_*`: yes (serialized); proxy: yes (serialized) | NO | Already locked. |

Sweep commands (for reproducibility), over
`crates/components/camel-http/{src,tests,benches}`:
`grep -rn "reqwest::get(\|Client::new()\|Client::builder()\|Client::default()\|ClientBuilder::"` plus
`grep -rn "env::var\|var_os\|set_var\|remove_var"` (only false
positives: `reset_variant`). `tests/` and `benches/` contain zero
direct reqwest client builds. The HTTP test servers used by this
crate's tests are `HttpTestServer` from
`camel-component-api::test_support::http` (not wiremock, which this
crate does not depend on) — they run their own hyper stack, not
reqwest client builds, and are out of scope. Every remaining
env-reading client build in the crate is now accounted for in the
table above.

## Alternatives rejected

- **Second test-only mutex**: two mechanisms; the windows stay
  dangerous to every future unprotected build. Rejected — the
  canonical lock already covers both sides.
- **Fix in production** (make the component not read env at build):
  the env read is the webpki-fallback trigger, deliberate behavior
  under test (rc-97uah, ADR-0106 seam). Rejected per mission
  constraint; would be a behavior change needing its own change.
- **`#[serial]`-style global test serialization**: heavyweight,
  kills parallelism crate-wide, and still needs a lock primitive —
  `EnvGuard` already is that primitive, scoped to the critical
  section that matters (the build).
- **Delete/rename the flaky test**: drops real registry coverage
  (legacy bind path). Rejected — coverage preserved, assertion
  untouched.
