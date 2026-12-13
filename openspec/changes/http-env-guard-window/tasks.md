# Tasks: http-env-guard-window

Single-phase change (no `## Phase N` grouping). Order is load-bearing:
Task 1.1 records reproduction evidence on the UNFIXED tree; Task 1.2
must not start before 1.1 is done.

## crates/components/camel-http

### Task 1.1: Transient probe — deterministic reproduction on unfixed main

**Files:**
- `crates/components/camel-http/src/lib_tests.rs` (modified, then
  restored byte-identical to `main` by this task's final step)

**Steps:**
1. Insert the probe test below at a stable anchor: immediately before
   line 3700 — the `#[allow(clippy::await_holding_lock)]` attribute
   that belongs to `async fn
   wrong_host_staged_port_fails_deterministically` — keeping lines
   3700-3701 (the `#[allow…]` + `#[tokio::test]` pair) attached to
   that anchor fn (do not modify any other line):

```rust
// TRANSIENT PROBE (mission 725, bd rc-rhq9p) — deleted by this same
// task after the evidence is recorded. It asserts BROKEN behavior on
// purpose: on unfixed main it fails 8/8, deterministically.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn probe_ca_less_window_starves_plain_client_build() {
    use camel_component_api::test_support::EnvGuard;
    use std::sync::Arc;
    use std::sync::Barrier;

    const ITERATIONS: usize = 8;
    let mut starved = 0usize;
    for _ in 0..ITERATIONS {
        let empty_ca_dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap(test)
        let empty_ca_file = empty_ca_dir.path().join("empty-ca-bundle.pem");
        std::fs::write(&empty_ca_file, b"").expect("write empty CA file"); // allow-unwrap(test)

        let window_live = Arc::new(Barrier::new(2));
        let holder_file = empty_ca_file.clone();
        let holder_dir = empty_ca_dir.path().to_path_buf();
        let h_live = window_live.clone();
        let b_live = window_live.clone();
        let holder = std::thread::spawn(move || {
            let mut env = EnvGuard::acquire();
            env.and_set("SSL_CERT_FILE", &holder_file);
            env.and_set("SSL_CERT_DIR", &holder_dir);
            h_live.wait(); // window is live from here
            h_live.wait(); // released by main after the build was observed
        });

        let builder = std::thread::spawn(move || {
            b_live.wait();
            // The exact construction reqwest::get performs (lib.rs:325-327).
            reqwest::Client::builder().build()
        });

        // Capture the build result WITHOUT unwrapping, then release the
        // holder, then join it, then inspect — panic-safe: the holder is
        // always released and joined before any assertion unwinds.
        let built = builder.join();
        window_live.wait(); // main still owns window_live
        holder.join().expect("holder thread must exit"); // allow-unwrap(test)
        let built = built.expect("builder thread must not panic"); // allow-unwrap(test)

        match built {
            Err(e)
                if format!("{e:?}")
                    .contains("No CA certificates were loaded from the system") =>
            {
                starved += 1;
            }
            other => panic!( // allow-unwrap(test)
                "iteration did not starve as expected: {:?}",
                other.map(|_| "client built")
            ),
        }
    }
    panic!( // allow-unwrap(test)
        "DETERMINISTIC REPRODUCTION (rc-rhq9p): the CA-less sibling window \
         starved {starved}/{ITERATIONS} unprotected plain client builds. \
         This probe test is expected to FAIL on unfixed main and is \
         deleted once the evidence is recorded."
    );
}
```

Barrier generation note: a fresh 2-party `Barrier` per iteration;
generation 1 pairs holder+builder, generation 2 pairs holder+main.
Both threads clone the Arc before spawning; main keeps the original.

2. Run ONLY the probe (env vars mandatory):
   `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http --lib probe_ca_less_window_starves_plain_client_build -- --exact --nocapture`
3. Record the exact result (starved count, error text) in the task
   report — this is the evidence the park report and fix commit body
   cite. Expected: 8/8 starved, every error containing
   `No CA certificates were loaded from the system`; exit code
   non-zero (test FAILED — that is the deliverable).
4. Re-run once more to confirm determinism (second 8/8).
5. Delete the probe block; verify restoration:
   `git -C /home/shared/rust-camel-worktrees/http-env-guard-window diff --stat -- crates/components/camel-http/src/lib_tests.rs`
   prints nothing (file byte-identical to main again). If it is NOT
   empty: `git -C /home/shared/rust-camel-worktrees/http-env-guard-window restore
   crates/components/camel-http/src/lib_tests.rs` and re-verify.

**Tests:** (this task IS a test run; the spec of it is the block above)
- `probe_ca_less_window_starves_plain_client_build`: setup = tempdir
  with empty `empty-ca-bundle.pem`, holder thread holding `EnvGuard`
  with `SSL_CERT_FILE`/`SSL_CERT_DIR` emptied, barrier-sequenced;
  action = build `reqwest::Client::builder().build()` on a second
  thread inside the armed window, 8 iterations;
  assert = each build errors with `No CA certificates were loaded
  from the system` (probe then panics with the `8/8` count).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http --lib probe_ca_less_window_starves_plain_client_build -- --exact --nocapture`
- expected: FAILS on unfixed main (deterministically, 8/8), which is
  the required reproduction evidence. After step 5 the file is
  restored, so nothing from this task remains in the tree.

**Acceptance:**
- The probe ran twice on the unfixed tree and starved 8/8 both times,
  with the exact `No CA certificates were loaded from the system`
  error text captured in the task report.
- `git status --short crates/` is empty after step 5 (probe fully
  removed; no other file touched).
- No `sleep` anywhere in the added code (removed with the probe; the
  run itself must also have used no `--test-threads=1` tricks).

- [x] 1.1

### Task 1.2: Fix — route the six sites through the helper + permanent regression test

**Files:**
- `crates/components/camel-http/src/lib_tests.rs` (modified)

**Steps:**
1. Replace the six `reqwest::get` call sites (exact old → new; keep
   each site's expect/unwrap text unchanged):
   - ~3554 in `staged_listener_first_spawn_serves_without_second_bind`:
     old: `let resp = reqwest::get(format!("http://127.0.0.1:{port}/__staged_probe__"))\n        .await\n        .expect("http request against staged listener must connect");`
     new: `let resp = plain_http_test_client()\n        .get(format!("http://127.0.0.1:{port}/__staged_probe__"))\n        .send()\n        .await\n        .expect("http request against staged listener must connect");`
   - ~3689 in `unstaged_spawn_binds_legacy` (the reported site):
     old: `let resp = reqwest::get(format!("http://127.0.0.1:{port}/__legacy_probe__"))\n        .await\n        .expect("connect to freshly bound port must succeed");`
     new: `let resp = plain_http_test_client()\n        .get(format!("http://127.0.0.1:{port}/__legacy_probe__"))\n        .send()\n        .await\n        .expect("connect to freshly bound port must succeed");`
   - ~3848 in `distinct_keys_stage_independently` (P1):
     old: `let r1 = reqwest::get(format!("http://127.0.0.1:{}/__distinct__", addr1.port()))\n        .await\n        .expect("connect P1");`
     new: `let r1 = plain_http_test_client()\n        .get(format!("http://127.0.0.1:{}/__distinct__", addr1.port()))\n        .send()\n        .await\n        .expect("connect P1");`
   - ~3852 same test (P2):
     old: `let r2 = reqwest::get(format!("http://127.0.0.1:{}/__distinct__", addr2.port()))\n        .await\n        .expect("connect P2");`
     new: `let r2 = plain_http_test_client()\n        .get(format!("http://127.0.0.1:{}/__distinct__", addr2.port()))\n        .send()\n        .await\n        .expect("connect P2");`
   - ~3938 in `with_listener_direct_spawn_keyed_by_actual_addr`:
     old: `let resp = reqwest::get(format!("http://127.0.0.1:{port}/__with_listener__"))\n        .await\n        .expect("connect on actual port");`
     new: `let resp = plain_http_test_client()\n        .get(format!("http://127.0.0.1:{port}/__with_listener__"))\n        .send()\n        .await\n        .expect("connect on actual port");`
   - ~3993 in `test_dispatch_handler_returns_404_for_unknown_path`
     (its `.unwrap()` stays, per blessed design):
     old: `let resp = reqwest::get(format!("http://127.0.0.1:{port}/unknown"))\n        .await\n        .unwrap();`
     new: `let resp = plain_http_test_client()\n        .get(format!("http://127.0.0.1:{port}/unknown"))\n        .send()\n        .await\n        .unwrap();`
2. Add the permanent regression test immediately before line 3700 —
   the `#[allow(clippy::await_holding_lock)]` attribute that belongs
   to `async fn wrong_host_staged_port_fails_deterministically` —
   keeping lines 3700-3701 (the `#[allow…]` + `#[tokio::test]` pair)
   attached to that anchor fn (do not modify any other line). Note:
   by the time this task runs, Task 1.1 has restored the file, so
   line 3700 is again the anchor's attribute; locate it by content,
   not by remembered line number:

```rust
/// Regression (bd rc-rhq9p, mission 725): a plain test client build
/// must not observe a sibling TLS test's CA-less env window. The
/// window is armed by a holder thread; the builder's
/// `EnvGuard::acquire` (inside `plain_http_test_client`) serializes
/// BEHIND the holder, so the build reads the restored environment.
/// The `window_open` flag + `done` channel make the assertion
/// deterministic: on the pass path the builder can only read the flag
/// AFTER the holder flipped it back to false; a mutant that removes
/// the acquire from the helper builds under the armed window and
/// reads true (or panics on Linux), failing both assertions. Bounded
/// barrier/recv_timeout loop — no sleeps.
#[test]
fn plain_client_build_survives_sibling_ca_less_env_window() {
    use camel_component_api::test_support::EnvGuard;
    use std::sync::Arc;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    const ITERATIONS: usize = 4;
    const WINDOW_HOLD: Duration = Duration::from_millis(50);

    for _ in 0..ITERATIONS {
        let empty_ca_dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap(test)
        let empty_ca_file = empty_ca_dir.path().join("empty-ca-bundle.pem");
        std::fs::write(&empty_ca_file, b"").expect("write empty CA file"); // allow-unwrap(test)

        let window_open = Arc::new(AtomicBool::new(false));
        let window_live = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<bool>();

        let h_flag = window_open.clone();
        let h_live = window_live.clone();
        let h_file = empty_ca_file.clone();
        let h_dir = empty_ca_dir.path().to_path_buf();
        let holder = std::thread::spawn(move || {
            let mut env = EnvGuard::acquire();
            env.and_set("SSL_CERT_FILE", &h_file);
            env.and_set("SSL_CERT_DIR", &h_dir);
            h_flag.store(true, Ordering::Release);
            h_live.wait(); // window armed; builder released
            let early = done_rx.recv_timeout(WINDOW_HOLD);
            h_flag.store(false, Ordering::Release);
            drop(env); // restore under the held lock; frees the builder
            assert!(
                matches!(early, Err(RecvTimeoutError::Timeout)),
                "builder observed the armed window: {early:?}"
            );
        });

        let b_flag = window_open.clone();
        let b_live = window_live.clone();
        let builder = std::thread::spawn(move || {
            b_live.wait();
            let _client = plain_http_test_client();
            let saw_open = b_flag.load(Ordering::Acquire);
            let _ = done_tx.send(saw_open); // receiver may be gone
            assert!(
                !saw_open,
                "plain client build ran while the sibling window was armed"
            );
        });

        // Join BOTH threads before asserting anything here: both must
        // terminate even when their internal assertions fail, so no
        // thread is leaked holding ENV_LOCK.
        let holder_res = holder.join();
        let builder_res = builder.join();
        holder_res.expect("holder thread assertion"); // allow-unwrap(test)
        builder_res.expect("builder thread assertion"); // allow-unwrap(test)
    }
}
```

3. Verify the sweep is complete:
   `grep -n "reqwest::get(" crates/components/camel-http/src/lib_tests.rs`
   prints NOTHING; `grep -c "plain_http_test_client()" crates/components/camel-http/src/lib_tests.rs`
   increased by exactly 7 relative to main (56 → 63: the 6 routed
   call sites plus the 1 build inside the new regression test).
4. Run the new regression test alone:
   `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http --lib plain_client_build_survives_sibling_ca_less_env_window -- --exact`
   → pass.
5. Run the five fixed tests (five test functions own all six call
   sites — `distinct_keys_stage_independently` owns two):
   `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http --lib -- unstaged_spawn_binds_legacy staged_listener_first_spawn_serves_without_second_bind distinct_keys_stage_independently with_listener_direct_spawn_keyed_by_actual_addr test_dispatch_handler_returns_404_for_unknown_path`
   (libtest treats multiple filters after `--` as OR) → all pass. If
   a filter substring matches unintended tests, that is acceptable as
   long as the five named tests ran and passed (report the list).
6. Run the crate lane and lib suite:
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http` (the crate's lane row) → exit 0
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http --lib` → exit 0
7. Format + lint the touched crate (mission gates; same env prefix on
   every cargo/xtask command):
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo fmt --check --all` → exit 0
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo clippy -p camel-component-http --all-targets -- -D warnings` → exit 0
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo xtask lint-test-sleep` → exit 0
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo xtask lint-unwrap` → exit 0
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo xtask lint-no-env-mutation-unguarded` → exit 0
   - `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo xtask lint-context-citations` → exit 0

**Tests:** (executable specs)
- `plain_client_build_survives_sibling_ca_less_env_window`: setup =
  per iteration: tempdir + empty CA file, holder thread arms the
  window (`EnvGuard` + `SSL_CERT_FILE`/`SSL_CERT_DIR` emptied,
  `window_open=true` Release, 2-party barrier), `mpsc` done channel;
  action = builder thread passes the barrier, calls
  `plain_http_test_client()` (blocks on the env lock until the holder
  times out, flips the flag and drops the guard), then reads the flag
  and reports; assert = holder observes `RecvTimeoutError::Timeout`
  (builder never saw the armed window), builder observes
  `window_open == false`, main joins both then asserts; 4 iterations.
  command: `CARGO_TARGET_DIR=/home/shared/tmp/http-env-guard-window/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G cargo test -p camel-component-http --lib plain_client_build_survives_sibling_ca_less_env_window -- --exact`
  expected: PASS with the fix in place; would FAIL deterministically
  if `EnvGuard::acquire()` were removed from `plain_http_test_client`.
- `unstaged_spawn_binds_legacy`: setup = registry test mutex held,
  fresh port reserved and released; action = legacy-path
  `get_or_spawn` then the (now locked) plain client GET
  `http://127.0.0.1:{port}/__legacy_probe__`; assert = connect
  succeeds (status >= 200) and `bound_addr` equals the legacy
  (host, port). command: the five-test run in step 5. expected: PASS.
  (Unchanged assertions; only the client construction route changed.)
- `staged_listener_first_spawn_serves_without_second_bind`,
  `distinct_keys_stage_independently`,
  `with_listener_direct_spawn_keyed_by_actual_addr`,
  `test_dispatch_handler_returns_404_for_unknown_path`: same pattern
  — assertions untouched, client construction routed through the
  helper; all PASS in the step-5 run.

**Acceptance:**
- `grep -n "reqwest::get(" crates/components/camel-http/src/lib_tests.rs`
  → zero matches (all six sites routed).
- The permanent regression test passes (step 4) and the six fixed
  tests pass (step 5).
- `cargo test -p camel-component-http` (lane) and
  `cargo test -p camel-component-http --lib` both exit 0.
- `cargo fmt --check --all`,
  `cargo clippy -p camel-component-http --all-targets -- -D warnings`,
  and the mission lints `cargo xtask lint-test-sleep`,
  `lint-unwrap`, `lint-no-env-mutation-unguarded`,
  `lint-context-citations` all exit 0.
- No production file modified: `git diff --name-only` lists ONLY
  `crates/components/camel-http/src/lib_tests.rs`.
- No TLS test assertion weakened: `git diff` shows no changed
  `assert!`/`expect` text on any pre-existing line except the six
  mechanical call-site replacements above.

- [x] 1.2
