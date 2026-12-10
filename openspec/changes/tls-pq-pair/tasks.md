# Tasks: tls-pq-pair

<!-- Single-phase change (design.md has no `## Phases` section): flat task
     list, no `## Phase N` headings. Every worker MUST prefix each cargo/fmt/
     clippy invocation with:
       export CARGO_TARGET_DIR=/home/shared/tmp/tls-pq-pair/target TMPDIR=/home/shared/tmp
     and run from the worktree root /home/shared/rust-camel-worktrees/tls-pq-pair.
     Blessed context: spec bless BLESS at
     sha256:a4713e979742c95c08bcc40f5efccc25af9dc8658dae4e786050510bf262d61a
     (round-4 verdict, /tmp/nix-shell.JSu4Pc/opencode/bless-699-spec-round4-verdict.md).

     ORDERING INVARIANT: Task 1.1 lands first and alone. 2.1, 3.1 and 5.1 are
     evidence only against the bumped lock — both smoke tests pass at the
     baseline versions, the handshake assertion passes at 0.23.47
     (`prefer-post-quantum` is in the rustls default feature), and the fixture
     is byte-identical there — so none of them starts before 1.1's acceptance
     holds. 4.1 is lock-independent.

     CONDUCTOR-OWNED (never dispatched to a worker; each lands in the park):
     (a) ordered gates with exit codes — full `bash scripts/gates-local.sh`
     (carries the clippy registry and `lint-no-deprecated`, ratchet exactly
     1), `cargo build --workspace`, `cargo test --workspace --lib`, the seam
     handshake test, `cargo test -p camel-cli --test feature_profiles`,
     `cargo tree --workspace -e features | grep -c ring` (the ordered
     expression is substring-polluted: record 56 -> 56 diagnostic plus the
     1.1 exact-string gates), standalone `cargo audit`, standalone
     `openspec validate`;
     (b) suppression-site census before/after — `grep -rn 'allow(deprecated)'
     crates/ scripts/` keeps exactly one code site
     (`crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs:279`;
     the other hits are the xtask lint's own source) and no
     `expect(deprecated)` site;
     (c) park fields — lock delta, xtask provider decision (KEEP, design.md
     approach 2) with reason, handshake result, allow census before/after,
     fixture line inventory, gate table, target size; the absent aws-lc
     0.45 -> 0.47 move; `ureq-proto` 0.7.1 -> 0.7.2 carried as the
     mission-order deviation item for the master conductor's ruling before
     any merge.
     -->

## Workspace lock

### Task 1.1: Take the pair in Cargo.lock and record the ring evidence

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. In the worktree root run `cargo update -p rustls --precise 0.23.48` with
   the env preamble above.
2. Run `cargo update -p ureq --precise 3.6.0`.
3. `git diff Cargo.lock` and verify: exactly three packages change —
   `rustls` 0.23.47 → 0.23.48, `ureq` 3.5.2 → 3.6.0, `ureq-proto` 0.7.1 →
   0.7.2; `aws-lc-sys` stays 0.45.0 and `aws-lc-rs` stays 1.18.1; no new
   `-sys` crate and no package added/removed. Do NOT force any aws-lc bump
   (the mission order's anticipated 0.45 → 0.47 move must NOT happen; its
   absence is recorded in the park). If the diff shows anything else, STOP
   and report `lock-delta-unexpected: <packages>`.
4. Ring evidence, exact strings, all from the worktree root:
   - `cargo tree --workspace -e features` succeeds AND
     `cargo tree --workspace -e features | grep -c 'rustls feature "ring"'`
     prints 0.
   - `cargo tree --workspace --all-features -e features` succeeds AND the
     same `grep -c 'rustls feature "ring"'` prints 0.
   - `cargo tree -p camel-cli -e features` succeeds AND the same
     `grep -c 'rustls feature "ring"'` prints 0.
   - `cargo tree -i rustls -e features | grep -ci ring` prints 0.
   - `cargo tree -i ring | grep -E "rcgen|x509-parser"` shows both names and
     `cargo tree -i ring | grep -c rustls` prints 0 (ring dependents stay the
     two non-TLS roles; no rustls consumer pulls ring).
   - Wasm posture (698 precedent, archive `tls-provider-seam/tasks.md:269`),
     for each of `wasm32-unknown-unknown` and `wasm32-wasip2`:
     `cargo tree -p camel-api --target <t> -e features` exits 0 AND
     `cargo tree -p camel-api --target <t> -e features | grep -c 'rustls feature "ring"'`
     prints 0 AND `cargo tree -p camel-api --target <t> -e features | grep -c rustls`
     prints 0 (baseline 0 and 0 on 2026-12-10: camel-api is TLS-free on both
     targets). `cargo tree --target` needs no installed target and this shell
     has no `rustup`; report `wasm-target-missing: <target>` only when the
     `cargo tree` command itself exits non-zero, and record it in the park.
   - `grep -c` exits 1 when it prints 0: the printed count is the result,
     not the exit code.
   - Diagnostic only: `cargo tree --workspace -e features | grep -c ring`
     (substring count; baseline 56 — record the after value, expected delta 0).
5. Return the evidence block (every command + its output number) in the task
   report — the park needs it verbatim.

**Tests:**
- `lock-delta`: setup = clean tree at blessed base `c13ca5234` → action =
  the two `cargo update --precise` commands → assert `git diff Cargo.lock`
  contains exactly the three version transitions above and nothing else;
  command = `cargo update -p rustls --precise 0.23.48 && cargo update -p ureq
  --precise 3.6.0 && git diff --stat Cargo.lock`; expected = `1 file changed,
  6 insertions(+), 6 deletions(-)` — only the `version` and `checksum` lines of
  `rustls`, `ureq`, `ureq-proto` (no `dependencies` entry names a version, so no
  other line can move). Dry runs re-verified 2026-12-10: no package outside
  those three is listed.
- `lock-consistency`: setup = updated lock → action = resolve check →
  assert exit 0; command = `cargo metadata --locked --format-version 1 >
  /dev/null`; expected = exit 0.

**Acceptance:**
- `git diff Cargo.lock` shows exactly rustls 0.23.48, ureq 3.6.0,
  ureq-proto 0.7.2; `aws-lc-sys` 0.45.0 and `aws-lc-rs` 1.18.1 unchanged.
- All five host exact-string ring checks print 0; the three host trees and
  both wasm-target trees exit 0 and both wasm counts per target
  (`rustls feature "ring"`, `rustls`) print 0.
- Diagnostic substring count recorded (baseline 56).

- [x] 1.1

## xtask

### Task 2.1: Smoke pair + stale comments (production path and explicit-provider path)

**Files:**
- `scripts/xtask/src/main.rs` (modified — one comment)
- `scripts/xtask/tests/tls_seam_smoke.rs` (modified — header only)
- `scripts/xtask/tests/ureq_https_smoke.rs` (new)

All cargo/fmt/clippy invocations use the header env preamble.

**Steps:**
1. In `scripts/xtask/src/main.rs` replace the two stale comment lines
   (`// ADR-0106: xtask's ureq TLS path needs a process default once the ring`
   / `// feature is gone; the ureq flip lands in task 1.8.`) with:
   `// ADR-0106: xtask's ureq TLS path rides the process default installed`
   `// here; rustls 0.23.48 + ureq 3.6.0 landed as tls-pq-pair (bd rc-nzz4t).`
   Do not touch the `install_process_default()` call itself.
2. In `scripts/xtask/tests/tls_seam_smoke.rs` update the stale header
   sentence that says the run belongs to mission 698's "Task 1.8" — replace
   it with: this test is the production-path TLS evidence for the
   `tls-pq-pair` pair (real `xtask` binary, `main` installs through the
   seam, `lint-bridge-versions --check-releases` sends real HTTPS with no
   TLS config). Touch NOTHING else in the file — its body already works.
3. Create `scripts/xtask/tests/ureq_https_smoke.rs` with exactly one test:
   ```rust
   //! Explicit-provider HTTPS smoke for the tls-pq-pair pair: ureq 3.6.0 +
   //! rustls 0.23.48 with the seam's provider passed through ureq's TlsConfig
   //! builder. Run explicitly (network): cargo test -p xtask --test
   //! ureq_https_smoke -- --ignored
   use std::time::Duration;

   #[test]
   #[ignore = "requires network: ureq HTTPS smoke (run explicitly)"]
   fn ureq_https_smoke_crates_io_serde_200() {
       // The test process installs nothing (tls-provider-seam Install rule);
       // the observation_agent builder chain (lint_publish_registration.rs
       // 378-383) is reproduced here with the seam's provider passed
       // explicitly — tests build configs through the seam (ADR-0106 §3).
       let agent = ureq::Agent::config_builder()
           .timeout_global(Some(Duration::from_secs(30)))
           .tls_config(
               ureq::tls::TlsConfig::builder()
                   .provider(ureq::tls::TlsProvider::Rustls)
                   .unversioned_rustls_crypto_provider(
                       camel_component_api::tls_provider::crypto_provider(),
                   )
                   .build(),
           )
           .build()
           .new_agent();
       let response = agent
           .get("https://crates.io/api/v1/crates/serde")
           .call()
           .expect("HTTPS request through the seam provider must succeed");
       let status = response.status().as_u16();
       println!("ureq_https_smoke: GET crates.io/api/v1/crates/serde -> {status}");
       assert_eq!(status, 200, "expected HTTP 200 from crates.io");
   }
   ```
   Adjust only what the compiler proves wrong about ureq 3.6.0 API names
   (the construction itself is expert-verified at the bumped versions,
   round-3 verdict §F1); report any such adjustment.
4. Run the production-path smoke:
   `cargo test -p xtask --test tls_seam_smoke -- --ignored` → expect
   `1 passed` and exit 0. Record the output for the park.
5. Run the explicit-provider smoke:
   `cargo test -p xtask --test ureq_https_smoke -- --ignored` → expect
   `1 passed` and exit 0. Record the output for the park.
6. Verify hermeticity: `cargo test -p xtask --test ureq_https_smoke` (no
   `--ignored`) reports the test as ignored and passes without network.
7. Verify no manifest change: `git diff --stat scripts/xtask/Cargo.toml`
   prints nothing.
8. `cargo fmt --check --all` exits 0 and
   `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.

**Tests:**
- `ureq_https_smoke_crates_io_serde_200`: setup = test process with no
  installed provider; action = build the Layer A agent (seam resolver passed
  via `ureq::tls::TlsConfig`), GET
  `https://crates.io/api/v1/crates/serde` → assert status == 200; command =
  `cargo test -p xtask --test ureq_https_smoke -- --ignored`; expected = 1
  passed (expert-verified HTTP 200 at the bumped versions, round-3 §F1).
- `tls_seam_smoke` (existing, header-only edit): setup = real `xtask`
  binary via its `main` seam install; action = `lint-bridge-versions
  --check-releases` performs real HTTPS requests with NO TLS config →
  assert no provider panic and transport success; command = `cargo test -p
  xtask --test tls_seam_smoke -- --ignored`; expected = 1 passed (passes at
  baseline today, round-3 §F2 probe).

**Acceptance:**
- Both smoke tests pass with output recorded for the park.
- `git diff --stat scripts/xtask/Cargo.toml` is empty (no new dependency).
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- Default `cargo test -p xtask` run does not execute either smoke test.

- [x] 2.1

## camel-component-api

### Task 3.1: Extend the seam handshake test with the version-preferred group assertion

**Files:**
- `crates/components/camel-component-api/src/tls_provider.rs` (modified —
  `#[cfg(test)]` module only)

All cargo/fmt/clippy invocations use the header env preamble.

**Steps:**
1. In the `#[cfg(test)]` module of `tls_provider.rs`, extend
   `pq_handshake_negotiates_x25519mlkem768`: after the existing
   `X25519MLKEM768` assertions on both peers, add an assertion that the
   negotiated group on BOTH peers equals the FIRST entry of the seam
   provider's preference list — compare the negotiated group name against
   `crypto_provider().kx_groups.first()`'s name formatted with the same
   `{:?}` form the existing `negotiated_group` helper produces. Keep the
   existing hardcoded `X25519MLKEM768` assertions (they document the
   expected group). Expert probe (round-3 verdict): under rustls 0.23.48 the
   order is `[X25519MLKEM768, secp384r1, X25519, secp256r1]`, so both
   assertions must agree on `X25519MLKEM768`.
2. Touch nothing outside the `#[cfg(test)]` module; do not modify
   `crypto_provider()` / `install_process_default()` or any public item; do
   not add a child-process mode.
3. Run the full lib test suite:
   `cargo test -p camel-component-api --lib` → all tests pass, including
   `pq_handshake_negotiates_x25519mlkem768`,
   `classical_only_server_negotiates_x25519`, and the four semantics tests.
   Record the `pq_handshake_negotiates_x25519mlkem768` and
   `classical_only_server_negotiates_x25519` result lines for the park
   (order field: the handshake result).
4. `cargo fmt --check --all` exits 0 and
   `cargo clippy -p camel-component-api --all-targets -- -D warnings`
   exits 0.

**Tests:**
- `pq_handshake_negotiates_x25519mlkem768` (extended): setup = seam
  provider resolved (no install in the test process); action = in-memory
  client/server handshake pumped to completion over the existing helpers →
  assert both peers' negotiated group name is `X25519MLKEM768` AND equals
  the name of `crypto_provider().kx_groups[0]`; command = `cargo test -p
  camel-component-api --lib pq_handshake`; expected = passes under rustls
  0.23.48 (probe-verified).
- `classical_only_server_negotiates_x25519` (unchanged): setup = client on
  the seam provider, server restricted to `X25519`; action = handshake →
  assert both peers fall back to `X25519`; command = `cargo test -p
  camel-component-api --lib classical_only`; expected = passes unchanged.

**Acceptance:**
- `cargo test -p camel-component-api --lib` exits 0 with the extended
  assertion in place.
- `git diff` shows changes only inside the `#[cfg(test)]` module.
- `cargo fmt --check --all` and
  `cargo clippy -p camel-component-api --all-targets -- -D warnings` exit 0.

- [x] 3.1

## Repo config

### Task 4.1: Release rustls + ureq from the dependabot ignore list

**Files:**
- `.github/dependabot.yml` (modified)

**Steps:**
1. Delete the two ignore entries `- dependency-name: "ureq"` and
   `- dependency-name: "rustls"` (currently lines 35–36).
2. Replace the pair-hold comment block that explains why they were ignored
   with exactly one line:
   `# rustls + ureq flow again after the ADR-0106 pair landed (bd rc-nzz4t).`
3. Verify the remaining ignore list is exactly `syn`
   (`update-types: ["version-update:semver-major"]`) and `wasmtime*`.
4. Sanity-check structure (pyyaml is NOT installed in the worker shell —
   `ModuleNotFoundError: No module named 'yaml'`, 2026-12-10 — so these two
   checks are the primary evidence): `grep -c -- '- dependency-name:'
   .github/dependabot.yml` prints 2, and `git diff --stat
   .github/dependabot.yml` prints `1 file changed, 1 insertion(+),
   6 deletions(-)`. If pyyaml is available, additionally run
   `python3 -c "import yaml; yaml.safe_load(open('.github/dependabot.yml'))"`
   → exit 0.

**Tests:**
- `dependabot-yaml-parse`: setup = edited file → action = structural count +
  diff shape → assert 2 ignore entries and the 6/1 line diff; command =
  `grep -c -- '- dependency-name:' .github/dependabot.yml && git diff
  --stat .github/dependabot.yml`; expected = `2` and `1 file changed,
  1 insertion(+), 6 deletions(-)`.

**Acceptance:**
- `git diff .github/dependabot.yml` removes exactly the two entries and
  shrinks the comment to one line; `syn` and `wasmtime*` entries untouched.
- `grep -c -- '- dependency-name:' .github/dependabot.yml` prints 2 and
  `git diff --stat .github/dependabot.yml` shows `1 insertion(+),
  6 deletions(-)` (YAML parse only when pyyaml exists).

- [x] 4.1

## camel-cli fixture

### Task 5.1: Regenerate the deptree fixture from the documented pipeline

**Files:**
- `crates/camel-cli/tests/fixtures/default-deptree.txt` (modified)

**Steps:**
1. Run the pipeline documented in the `feature_profiles.rs` header, from
   the worktree root with the env preamble:
   `CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev
   --prefix none --locked | sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s|
   \[\*\]||g' | LC_ALL=C sort -u >
   crates/camel-cli/tests/fixtures/default-deptree.txt`
2. `git diff crates/camel-cli/tests/fixtures/default-deptree.txt` and
   inventory EVERY changed line. Expected (expert probe, round-3 verdict):
   exactly one line, `rustls v0.23.47` → `rustls v0.23.48` (fixture line
   ~1766). If MORE than that one line changed, STOP and report
   `fixture-drift: <full line list>` — do not hand-edit the fixture.
3. Record the one-line inventory for the park.
4. `cargo test -p camel-cli --test feature_profiles` → expect pass
   (the golden comparator canonicalizes versions, so a version-only change
   cannot churn it).

**Tests:**
- `default_closure_matches_golden`: setup = regenerated fixture → action =
  the test walks the default feature closure and compares the canonicalized
  set → assert equality; command = `cargo test -p camel-cli --test
  feature_profiles`; expected = pass.

**Acceptance:**
- Fixture diff is exactly the one version-only line (or the task stopped
  with `fixture-drift` before advancing).
- `cargo test -p camel-cli --test feature_profiles` exits 0.

- [x] 5.1
