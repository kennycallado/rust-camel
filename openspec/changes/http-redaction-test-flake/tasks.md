# Tasks: http-redaction-test-flake

Single phase. All work is `#[cfg(test)]`-scoped in `camel-component-http`; no
production code path changes. Task 1.1 introduces every NEW symbol; Tasks 1.2/1.3 only
consume it. Do NOT dispatch 1.2 or 1.3 before 1.1 is complete, and run 1.4 last.
NEW symbols (single source of truth): `crate::test_log_capture` (module),
`LogCaptureGuard`, `LogCaptureGuard::acquire() -> LogCaptureGuard`,
`LogCaptureGuard::window() -> String` (the only `global_buf` accessor other test
modules may use),
`test_log_capture::captured_logs_contain(needle: &str, guard: &LogCaptureGuard) -> bool`,
`test_log_capture::captured_logs_contain_all(needles: &[&str], guard: &LogCaptureGuard) -> bool`.

## camel-component-http test harness

### Task 1.1: Capture-lock harness module + lib_tests.rs migration

**Files:**
- `crates/components/camel-http/src/test_log_capture.rs` (new)
- `crates/components/camel-http/src/lib.rs` (modified — one line)
- `crates/components/camel-http/src/lib_tests.rs` (modified)

**Steps:**
1. Create `src/test_log_capture.rs` as a `pub(crate) mod test_log_capture` whose
   entire body is test-support code (the file is included under `#[cfg(test)]` in
   `lib.rs`, see step 2 — do NOT put `#[cfg(test)]` inside the file). Contents:
   - `static CAPTURE_LOCK: Mutex<()> = Mutex::new(());` (std::sync, const-init).
   - `pub(crate) struct LogCaptureGuard { _lock: MutexGuard<'static, ()>, start_len: usize }`.
   - `pub(crate) fn acquire() -> LogCaptureGuard`: lock `CAPTURE_LOCK` with
     `.unwrap_or_else(PoisonError::into_inner)` (poison-tolerant, no `unwrap()`), then
     record `start_len` as `tracing_test::internal::global_buf()
     .lock().unwrap_or_else(PoisonError::into_inner).len()`. The `MutexGuard<'static, ()>`
     is held for the struct's lifetime (guard outlives every test body that owns it).
   - `pub(crate) fn window(&self) -> String`: the guard method (call as
     `guard.window()`) locks `tracing_test::internal::global_buf()` poison-tolerantly
     and returns `String::from_utf8_lossy(&buf[self.start_len..]).into_owned()` — the
     ONLY `global_buf` accessor exported to other test modules; `captured_logs_contain*`
     call `guard.window()` internally, and `count_expired_accept_warns` (Task 1.2)
     consumes `guard.window()` directly so every buffer access stays in this file.
   - `pub(crate) fn captured_logs_contain(needle: &str, guard: &LogCaptureGuard) -> bool`:
     `guard.window().contains(needle)` — compile-enforced to run under the caller's lock.
   - `pub(crate) fn captured_logs_contain_all(needles: &[&str], guard: &LogCaptureGuard) -> bool`:
     true iff some SINGLE line of the window contains every needle (split window into
     `lines()`, `all(|n| line.contains(n))` for at least one line).
   - Doc comment on the module stating the contract: one process-wide capture buffer
     (tracing-test 0.2.6, append-only, filter `trace` all targets via workspace
     `no-env-filter`); the window is a TIME SLICE from guard acquisition to the last
     read — NOT an exclusive log stream: non-participant tests can still append to the
     buffer concurrently, but they never emit these sentinels or route-unique markers,
     so they cannot satisfy or violate these assertions. Every traced test in the
     crate must hold a `LogCaptureGuard` from its first body statement through its
     last assertion; window readers assert only on records appended during this test's
     slice — non-participant records can still appear in the slice, but they never
     carry these sentinels or route-unique markers.
2. In `src/lib.rs`, next to the other `#[cfg(test)]` module declarations (after
   `#[cfg(test)] mod tls_harness;` around line 44), add:
   `#[cfg(test)] mod test_log_capture;` with a one-line doc comment (`/// Test-only
   log-capture serialization; see design.md "Fix"`). Nothing else changes in `lib.rs`.
3. In `src/lib_tests.rs`:
   - Delete the local helper `fn captured_logs_contain` (lines ~11127-11133) and its
     doc comment; add `use crate::test_log_capture::{captured_logs_contain,
     captured_logs_contain_all, LogCaptureGuard};` at the top of the file's test
     imports.
   - For each of the 6 `#[tracing_test::traced_test]` tests (attribute lines :1320,
     :2311, :2357, :11134, :11177, :11211), insert
     `let _capture = LogCaptureGuard::acquire();` as the FIRST statement of the test
     body (before any server spawn). For the 3 sentinel tests (:11134
     `error_context_redacts_query_sentinel`, :11177 `error_context_redacts_cookie_sentinel`,
     :11211 `error_reply_no_credential_value`) additionally change every
     `captured_logs_contain(x)` call to `captured_logs_contain(x, &_capture)`; in
     `error_context_redacts_query_sentinel` replace the positive control
     `captured_logs_contain("Authentication failed")` with
     `captured_logs_contain_all(&["Authentication failed", "path=/secure-query"], &_capture)`
     and update the assert message to say the control pins this request's record
     (route-unique `path` field marker). Keep every assert! condition direction
     unchanged (negatives stay `!`, positive stays bare).
   - Replace the stale capture-scope comment block at :11009-11013: state that
     `#[traced_test]` (workspace feature `no-env-filter`) installs ONE process-global
     subscriber with env filter `trace` (all targets, all levels) writing to an
     append-only shared buffer, and that per-test isolation comes from
     `LogCaptureGuard` window slicing, not from target filtering.
   - Also reword the second stale comment beside the query test's positive control
     (:11169-11171, "If the per-crate env filter ever stops matching..."): the control
     now pins THIS request's record — a window line carrying both the
     `Authentication failed` message and the route-unique `path=/secure-query` field
     marker — so it fails loudly if capture breaks for this request specifically.
4. Do not touch anything else in the files; no production (`#[cfg(not(test))]`) code
   changes.

**Tests:**
- `window_reader_excludes_prior_records_and_includes_new_ones` (new `#[test]` in
  `src/test_log_capture.rs`, exactly ONE test in the module): setup → acquire guard
  `g1`, push `b"STALE_PROBE_LINE\n"` into `tracing_test::internal::global_buf()`
  (poison-tolerant lock), drop `g1`; action → acquire `g2` (its `start_len` is past
  the stale line), push `b"WINDOW_PROBE_LINE Authentication failed
  path=/secure-probe\n"` and then `b"UNRELATED_LINE path=/other-probe\n"`, then assert
  → `!g2.window()` contains `STALE_PROBE_LINE` (via
  `!captured_logs_contain("STALE_PROBE_LINE", &g2)`),
  `captured_logs_contain("WINDOW_PROBE_LINE", &g2)`,
  `captured_logs_contain_all(&["Authentication failed", "path=/secure-probe"], &g2)`
  (same line → true), `!captured_logs_contain_all(&["Authentication failed",
  "path=/other-probe"], &g2)` (both needles present in the window but on SEPARATE
  lines → must be false; this catches a broken matcher that only checks
  window-contains-anywhere), and `!captured_logs_contain("SENTINEL_QRY_42", &g2)`.
  command: `cargo test -p camel-component-http --lib test_log_capture`. expected:
  BEFORE this task the crate compiles with no matching tests (filter matches nothing,
  exit 0, `691 filtered out`); AFTER exactly 1 test exists and passes.
- `error_context_redacts_query_sentinel`: setup → route registered, server spawned
  (inside the guard window) → act → GET with `?token=SENTINEL_QRY_42` → assert → 401,
  body `"Unauthorized"`, `!captured_logs_contain("SENTINEL_QRY_42", &_capture)`,
  `captured_logs_contain_all(&["Authentication failed", "path=/secure-query"], &_capture)`.
  command: `cargo test -p camel-component-http --lib error_context_redacts`. expected:
  PASS before and after (behavior-preserving refactor; the pin must not regress).
- `error_context_redacts_cookie_sentinel` + `error_reply_no_credential_value`: same
  pattern with their sentinels; window-scoped negatives only (no positive control —
  unchanged from blessed design). command: `cargo test -p camel-component-http --lib --
  error_context_redacts_cookie_sentinel error_reply_no_credential_value`. expected:
  PASS before and after.

**Acceptance:**
- `cargo test -p camel-component-http --lib` exits 0 (all 692 tests: 691 existing +
  the new harness self-test).
- `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-unwrap` exits 0 (no new `unwrap()`; only
  `unwrap_or_else(PoisonError::into_inner)`).
- `git -C /home/shared/rust-camel-worktrees/http-redaction-test-flake grep -n "global_buf" -- crates/components/camel-http/src/lib_tests.rs`
  returns nothing (all buffer access moved into `test_log_capture.rs`; note
  `tls_allowlist_tests.rs:127` still holds its access until Task 1.2 lands).

- [x] 1.1

### Task 1.2: tls_allowlist_tests.rs migration

**Files:**
- `crates/components/camel-http/src/tls_allowlist_tests.rs` (modified)

**Steps:**
1. Add `use crate::test_log_capture::LogCaptureGuard;` to the module's imports.
2. For each `#[tracing_test::traced_test]` test (attribute lines :411
   `acceptance_warn_is_rate_limited`, :450 `allowlist_info_log_present`), insert
   `let _capture = LogCaptureGuard::acquire();` as the FIRST statement of the test
   body.
3. Change `fn count_expired_accept_warns(fingerprint: &str) -> usize` (:127-139) to
   `fn count_expired_accept_warns(fingerprint: &str, capture: &LogCaptureGuard) -> usize`:
   apply the existing
   `line.contains("accepted expired TLS certificate") && line.contains(fingerprint)`
   filter to `capture.window()` lines only (zero `global_buf` access remains in this
   file; the window slice replaces the whole-buffer read, preserving the fingerprint
   scoping). Remove the now-stale `.expect("log buffer lock poisoned")` and its
   `// allow-unwrap(test)` marker with it. Update the single call site (:442, inside
   `acceptance_warn_is_rate_limited`) to pass `&_capture`. Keep the function's doc
   comment, updating the "process-wide buffer" sentence to note the fingerprint filter
   now runs on the caller's window slice.
4. Do not touch anything else.

**Tests:**
- `acceptance_warn_is_rate_limited`: setup → CA + expired leaf + spawned TLS server →
  act → client build attempts against the expired cert → assert → existing rate-limit
  assertions pass with the fingerprint-scoped window count unchanged. command:
  `cargo test -p camel-component-http --lib acceptance_warn_is_rate_limited`. expected:
  PASS before and after (behavior-preserving refactor).
- `allowlist_info_log_present`: setup → allowlist config with zero fingerprint → act →
  client build → assert → existing log-presence assertions pass. command:
  `cargo test -p camel-component-http --lib allowlist_info_log_present`. expected:
  PASS before and after.

**Acceptance:**
- `cargo test -p camel-component-http --lib` exits 0.
- `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `git -C /home/shared/rust-camel-worktrees/http-redaction-test-flake grep -n "global_buf" -- crates/components/camel-http/src/tls_allowlist_tests.rs`
  returns nothing (the read moved to `capture.window()`; the only direct buffer access
  in the crate now lives in `test_log_capture.rs`).

- [x] 1.2

### Task 1.3: tls_tests.rs migration

**Files:**
- `crates/components/camel-http/src/tls_tests.rs` (modified)

**Steps:**
1. Add `use crate::test_log_capture::LogCaptureGuard;` to the module's imports.
2. For each of the 7 `#[tracing_test::traced_test]` tests (attribute lines :721
   `tls_handshake_strict_custom_ca_carried`, :766
   `tls_handshake_strict_material_free_fails_same_server`, :821
   `tls_handshake_strict_mtls_identity_carried`, :912
   `tls_handshake_nonstrict_valid_ca_carried`, :984
   `tls_handshake_mtls_identity_only_genuine_fallback_anchor` (non-Apple-gated),
   :1270 `non_strict_rebuild_failure_drops_custom_trust`, :1350
   `tls_parity_nonstrict_itemwise_valid_ca_bad_identity`), insert
   `let _capture = LogCaptureGuard::acquire();` as the FIRST statement of the test
   body. These tests use only the macro-injected span-scope-filtered `logs_contain`,
   so no reader signature changes. Do not touch anything else.

**Tests:**
- `tls_handshake_strict_custom_ca_carried`: setup → hermetic CA + spawned TLS server →
  act → strict handshake with carried custom CA → assert → existing `logs_contain`
  assertions (span-scope-filtered) pass. command:
  `cargo test -p camel-component-http --lib tls_handshake_strict_custom_ca_carried`.
  expected: PASS before and after (behavior-preserving refactor).
- `non_strict_rebuild_failure_drops_custom_trust`: same pattern; command:
  `cargo test -p camel-component-http --lib non_strict_rebuild_failure_drops_custom_trust`.
  expected: PASS before and after.
- Migration completeness (the `tls_` prefix alone matches ~65 baseline tests — do NOT
  count by prefix; libtest `--list` prints module-prefixed names like
  `tls::tests::<name>: test`, so match the suffix, not an anchored prefix): command:
  `cargo test -p camel-component-http --lib -- --list | grep -Ec "(tls_handshake_strict_custom_ca_carried|tls_handshake_strict_material_free_fails_same_server|tls_handshake_strict_mtls_identity_carried|tls_handshake_nonstrict_valid_ca_carried|tls_handshake_mtls_identity_only_genuine_fallback_anchor|non_strict_rebuild_failure_drops_custom_trust|tls_parity_nonstrict_itemwise_valid_ca_bad_identity): test$"`.
  expected: exactly 7 (the seven migrated test names from Step 2; the :984 test is
  `#[cfg(not(target_vendor = "apple"))]`-gated and present on Linux).

**Acceptance:**
- `cargo test -p camel-component-http --lib` exits 0.
- `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `git -C /home/shared/rust-camel-worktrees/http-redaction-test-flake grep -c "LogCaptureGuard::acquire" -- crates/components/camel-http/src/tls_tests.rs`
  returns 7.

- [x] 1.3

### Task 1.4: Determinism evidence runs (no code changes)

**Files:**
- (none under the repo — the evidence summary goes into the park report; log files
  live under `/home/shared/tmp/http-redaction-test-flake/`. Do NOT add any file under
  `openspec/changes/http-redaction-test-flake/`: every file there except
  `.bless.json`/`.review.json` feeds the bless hash and would invalidate the blessing.)

**Steps:**
1. Confirm `/home/shared` has >= 55 GiB free (`df -h /home/shared`). Expect iteration 1
   to compile the dep tree cold in the fresh `CARGO_TARGET_DIR` (sccache mitigates;
   allow a long timeout for it); later iterations are incremental.
2. Run 20 sequential iterations of the crate lib test suite with default parallel
   threads, stopping at the FIRST failure. Start with a fresh summary
   (`: > /home/shared/tmp/http-redaction-test-flake/postfix-evidence.log`) so reruns
   cannot mix evidence. The loop MUST be errexit-safe (`if` forms — never
   `[ ... ] && { ... }` as a trailing command, which returns 1 on success; never rely
   on `rc=$?` surviving `set -e` after a failed cargo). Per iteration `i`:
   ```bash
   LOGDIR=/home/shared/tmp/http-redaction-test-flake
   if CARGO_TARGET_DIR=/home/shared/tmp/http-redaction-test-flake/target cargo test \
       -p camel-component-http --lib > "$LOGDIR/postfix-run-$i.log" 2>&1; then
     rc=0
   else
     rc=$?
   fi
   echo "run$i exit=$rc" >> "$LOGDIR/postfix-evidence.log"
   grep "test result:" "$LOGDIR/postfix-run-$i.log" \
     >> "$LOGDIR/postfix-evidence.log" || true
   if [ "$rc" -ne 0 ]; then
     echo "determinism-violation in run$i" >> "$LOGDIR/postfix-evidence.log"
     exit 1
   fi
   if ! grep -q "test result:" "$LOGDIR/postfix-run-$i.log"; then
     echo "missing test result line in run$i" >> "$LOGDIR/postfix-evidence.log"
     exit 1
   fi
   ```
   — each iteration must exit 0; the rc guard fires BEFORE anything can skip it, and a
   run log without a `test result:` line is itself a violation. On failure, capture the
   failing test name + relevant output from the full log and STOP.
3. Verify per iteration (grep the full run logs) that all four named tests passed:
   `error_context_redacts_query_sentinel`, `error_context_redacts_cookie_sentinel`,
   `error_reply_no_credential_value`,
   `window_reader_excludes_prior_records_and_includes_new_ones` — each with `... ok`
   on its result line in every `postfix-run-$i.log`.
4. Compose the evidence summary (exact command, iteration count, per-iteration
   `test result:` lines, named-test verification, pre-fix baseline = 10 runs all green
   from the STAGE 1 audit — non-reproduction under normal load, not proof extreme load
   is required) into the mission state for the PARK REPORT. If ANY iteration fails:
   report `determinism-violation: <test>` instead of proceeding.

**Tests:**
- (evidence task — no new code) verification commands:
  `grep -c "^run[0-9]* exit=0" /home/shared/tmp/http-redaction-test-flake/postfix-evidence.log`
  → 20; `grep -c "test result: ok. 692 passed; 0 failed"
  /home/shared/tmp/http-redaction-test-flake/postfix-evidence.log` → 20; and for each
  of the four named tests,
  `grep -l "<name> ... ok" /home/shared/tmp/http-redaction-test-flake/postfix-run-*.log | wc -l`
  → 20. expected: exactly 20 everywhere.

**Acceptance:**
- 20/20 iterations green (`692 passed; 0 failed` each), full per-run logs retained,
  summary composed for the park report; no new file under the change directory.
- Full crate lane green: `cargo test -p camel-component-http` (compiles and runs
  `tests/` too — `http_consumer_stop_reply.rs`, `sse_consumer_route.rs`,
  `static_traversal_regression.rs`; `--lib` alone never does) exits 0.
- `bash scripts/gates-local.sh` exits 0 (run as a transient
  `systemd-run --user --unit=gates-http-redaction-test-flake --collect` unit and poll
  it in-turn; wrap the script itself in `nix develop -c` inside the unit).
- `openspec validate http-redaction-test-flake --type change --json` exits 0.
- No test modification in this task (pure evidence run + summary doc).

- [x] 1.4
