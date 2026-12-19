# Design: http-redaction-test-flake

Test-only determinism fix for bd rc-kevnm. Full flow, single phase, `skip_specs: true`.

## Approach

### Audit — capture mechanics (tracing-test 0.2.6, pinned via workspace dep, `no-env-filter`)

- **One process-wide buffer, installed once.** The macro expands to
  `INITIALIZED.call_once { set_global_default(FmtSubscriber.with_writer(MockWriter(&global_buf()))) }`
  (`tracing-test-macro-0.2.6/src/lib.rs`). With the workspace `no-env-filter` feature the
  env filter is the literal `"trace"` — **all targets, all levels** land in the shared
  buffer. The comment at `lib_tests.rs:11009` claiming a per-crate
  `camel_component_http=trace` filter is stale; this change corrects it.
- **No reset exists.** Neither the macro nor `internal.rs` ever clears/truncates the
  buffer; `GLOBAL_BUF` is append-only for the test-binary process lifetime. The
  order-hypothesized "per-test buffer wipe race" is structurally impossible in 0.2.6.
- **Inventory — 15 `#[traced_test]` tests on Linux** (all one lib test binary → one
  process, default parallel test threads): `lib_tests.rs` :1320, :2311, :2357,
  :11134, :11177, :11211 · `tls_allowlist_tests.rs` :411, :450 · `tls_tests.rs`
  :721, :766, :821, :912, :984 (`#[cfg(not(target_vendor = "apple"))]`), :1270, :1350.
  Whole-buffer readers: `captured_logs_contain` (`lib_tests.rs:11129`, used by the 3
  sentinel tests) and `count_expired_accept_warns` (`tls_allowlist_tests.rs:127`,
  already fingerprint-scoped per test). `logs_assert` closures
  (`lib_tests.rs:1388/1415/1437/2341/2384`) run **inside** the `global_buf` lock
  (`internal.rs::logs_assert`); current closures return `Err` (the macro panics outside
  the lock), but a panicking closure would poison the mutex permanently for every later
  reader. `unauthenticated_maps_to_401` (`lib_tests.rs:9102`) uses a `with_default`
  recorder — its warn goes to its own recording subscriber, never the global buffer.

### Audit — incident attribution (hypothesis, explicitly unconfirmed)

The incident's failing assertion and panic output were never recorded (bd rc-kevnm
kept totals only), so attribution cannot be confirmed from evidence. The
mechanically verified load-failure path for this test is a recv-deadline expiry: under
an extreme wall-clock stall the responder's
`timeout(Duration::from_secs(10), rx.recv())` fires (the value stays `Pending` while no
request is queued), the responder task panics, its receiver drops, and the handler's
`sender.send(envelope)` then fails → **503 "Consumer unavailable"**
(`src/lib.rs:1859-1864`) → `assert_eq!(status, 401)` fails. The 500 branch
(`reply_rx.await` Err, `:1867-1874`) is unreachable for this responder: its only panic
site is the recv deadline, and an already-queued envelope is drained first (tokio
`Timeout::poll` polls the value before the delay, `timeout.rs:215-221` — which is also
why the auth arm cannot fire from a stall: `authenticate_bearer` completes on its first
poll). This residual is pre-existing and astronomically rare; the deadline arms are a
deliberate lintwiden D4.2 pattern — documented here, explicitly out of scope. The
change's fix does not depend on this attribution: it targets the interference class
below, which is established mechanically.

### Audit — the interference class the change fixes (established, not hypothetical)

1. **Vacuous positive control (real today).** The query test's control
   (`captured_logs_contain("Authentication failed")`, :11172) asserts on the whole
   buffer. The cookie sibling (`:11177`, `/secure-cookie`) emits the identical warn
   message. With 15 traced tests on parallel threads, that residue can be in the
   buffer before the query request's record exists — the control then proves nothing
   about this request.
2. **Cross-window contamination of whole-buffer reads (real today).** A whole-buffer
   read observes every prior and concurrent window: sibling residue can leak into any
   assertion, and a sibling's record can satisfy (or, if a sentinel string were ever
   logged by a sibling, violate) another test's assertion depending on interleaving.
   Serialization alone does not remove prior-window contamination — only per-window
   scoping does.

### Fix

- `#[cfg(test)] pub(crate) mod test_log_capture` (`src/test_log_capture.rs`, one
  `#[cfg(test)] mod test_log_capture;` line in `lib.rs`):
  - `static Mutex<()>` with poison-tolerant acquisition
    (`unwrap_or_else(PoisonError::into_inner)`) returning a guard that records
    `start_len` (`global_buf().lock()` length) at acquisition.
  - Window readers, all taking `&LogCaptureGuard` (bypassing the lock is a compile
    error): `captured_logs_contain(needle, &guard)` and
    `captured_logs_contain_all(&[&str], &guard)` assert against
    `buf[start_len..]` under the buffer mutex — the slice appended during this test's
    window. Nothing is reset; the buffer stays append-only.
  - Each of the 15 traced tests acquires the guard as its first body statement and
    holds it through the assert window. The 3 sentinel tests switch to the window
    readers; the query test's positive control becomes
    `captured_logs_contain_all(["Authentication failed", "path=/secure-query"], &guard)`
    (the warn is structured `warn!(error = %msg, path = %path, ...)`,
    `src/lib.rs:3792`; `%`-sigil fields render unquoted, message on the same line;
    paths are registry-unique — `.expect("unique HTTP registration")`). The tls
    allowlist reader applies its existing fingerprint filter to its window slice.
  - This matches the tests' own stated intent ("no tracing record **during request
    handling** may render the credential") and is a scoping correction, not an
    assertion weakening: every window that presents a sentinel keeps its negative
    check, the body checks are untouched, and the positive control now proves this
    request's warn was captured.
- Non-goals of the lock: it does not fix the deadline-stall residual (above) and does
  not give non-participant tests exclusive windows (non-participants do not read the
  buffer).
- Rejected alternatives: scoped `tracing::subscriber::with_default` (thread-local,
  sound only while every producing task stays on the test's current thread; breaks
  silently under a multi-thread runtime flavor; the global subscriber is installed
  process-wide regardless); buffer reset at window start (changes append-only
  semantics every participant relies on; window slices give the same isolation
  without it).
- Also corrects the stale capture-scope comment at `lib_tests.rs:11009`.

### Poisoning notes

All readers `.unwrap()`/`.expect()` and panic on poison. Poisoned **writes** fail
closed: `MockWriter::write` maps poison to `io::Error` and the record is **not
appended** (`subscriber.rs:22-40`). Poisoning is permanent, so ruling it out for the
incident requires later buffer readers to have succeeded: with 15 traced tests and 5
`logs_assert` closures among the 691 passing tests in that run, later reader execution
is near-certain (inferred, not directly observed). The new lock acquisition is
poison-tolerant, and the window readers read under a fresh poison-tolerant lock of the
buffer mutex, so the change does not add poisoning exposure.

## Affected crates

- `camel-component-http`: `#[cfg(test)]` modules only (`lib_tests.rs`,
  `tls_allowlist_tests.rs`, `tls_tests.rs`, new `test_log_capture.rs`, one `lib.rs`
  module line). No production path changes.

## Architecture boundaries

No runtime/DSL/component/service surface changes. The harness module sits behind
`#[cfg(test)]`; the hexagonal boundary suite and production gates are unaffected.

## Determinism evidence plan

Pre-fix: 10 repeated `cargo test -p camel-component-http --lib` runs (default
parallelism) — all green (691/691 each). This establishes non-reproduction under
normal load; it does not by itself establish that extreme load is required (the one
observed failure ran under 7 concurrent builds). Post-fix: 20+ runs of
`cargo test -p camel-component-http --lib` (default
thread count) recorded with commands and results; every run must include the 3
sentinel tests green.
