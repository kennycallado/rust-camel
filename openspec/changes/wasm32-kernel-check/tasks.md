# Tasks: wasm32-kernel-check

Single delivery phase: `design.md` defines one deliverable (experimental wasm32
kernel compilation evidence plus the mandatory security-evaluation surface),
so there is no phase split. Tasks are ordered so the tree compiles after each
one. The CI workflow edit is human-owned at landing: the worker makes the
edit locally and records it for owner review; never push or merge it.

## Manifests and lockfile

### Task 1: Target-gate the kernel manifests and update the lock edges

**Files:**
- `crates/services/camel-auth/Cargo.toml` (modified)
- `crates/components/camel-component-api/Cargo.toml` (modified)
- `crates/camel-core/Cargo.toml` (modified)
- `crates/camel-core/src/cache/mod.rs` (modified)
- `Cargo.lock` (modified)

**Steps:**
1. Before editing, capture the baseline evidence into a task-report directory
   outside the repository: the native camel-auth jsonwebtoken feature view
   `cargo tree -p camel-auth --no-default-features -e features -i jsonwebtoken`,
   the full native camel-auth feature tree
   `cargo tree -p camel-auth --no-default-features -e features --locked --prefix none`,
   the `camel-cli` default and `flavor-regular,exec` feature trees
   (`cargo tree -p camel-cli -e features,no-dev --locked --prefix none` and
   `cargo tree -p camel-cli --no-default-features --features flavor-regular,exec -e features,no-dev --locked --prefix none`),
   and `git show HEAD:Cargo.lock` as the before-lock file.
2. In `crates/services/camel-auth/Cargo.toml`, remove the top-level
   `jsonwebtoken.workspace = true` line and add two disjoint target tables
   with a comment recording the graph-scoped rule and WASI exclusion:
   `[target.'cfg(not(all(target_arch = "wasm32", target_os = "unknown")))'.dependencies]`
   with `jsonwebtoken.workspace = true`, and
   `[target.'cfg(all(target_arch = "wasm32", target_os = "unknown"))'.dependencies]`
   with `jsonwebtoken = { version = "11", default-features = false, features = ["rust_crypto", "use_pem"] }`
   and `getrandom02 = { package = "getrandom", version = "0.2", features = ["js"] }`.
   The comment must say that WASI keeps the native branch and that target
   tables do not make backend selection exclusive (both jsonwebtoken backends
   unified on one node require explicit `CryptoProvider::install_default`).
3. In `crates/components/camel-component-api/Cargo.toml`, change the base
   `tokio` dependency features from
   `["io-util", "macros", "net", "rt", "sync", "time"]` to
   `["io-util", "macros", "rt", "sync", "time"]` and add the target table
   `[target.'cfg(not(all(target_arch = "wasm32", target_os = "unknown")))'.dependencies]`
   containing `tokio = { workspace = true, features = ["net"] }`.
4. In `crates/camel-core/Cargo.toml`, change the base `tokio` dependency
   features from `["fs", "io-util", "macros", "rt", "sync", "time"]` to
   `["io-util", "macros", "rt", "sync", "time"]` and add the target table
   `[target.'cfg(not(all(target_arch = "wasm32", target_os = "unknown")))'.dependencies]`
   containing `tokio = { workspace = true, features = ["fs"] }`. In
   `crates/camel-core/src/cache/mod.rs`, add
   `#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]` to both
   `pub mod disk_offload;` and `pub use disk_offload::DiskPayloadStore;`.
5. Prepend the verified wasm toolchain to `PATH`:
   `export PATH=/nix/store/vjffq83qbby09mnkcnvwmxs7m07dp2qh-rust-minimal-1.101.0/bin:$PATH`
   (rustc/cargo 1.101.0 with both `lib/rustlib/wasm32-unknown-unknown` and
   `lib/rustlib/wasm32-wasip2` present; use this PATH for all Task 5 wasm
   evidence; if the nix store path was garbage-collected, rebuild it from the
   spike expression with `nix-build --extra-experimental-features 'nix-command flakes' /home/kenny/.local/share/opencode/worktree/c9a990/cf-workers-p4/spikes/cf-workers-p4/scripts/toolchain.nix -o /tmp/rust-wasm-1.101` and prepend `/tmp/rust-wasm-1.101/bin` to `PATH`). Then run
   `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e features -i jsonwebtoken`
   to materialize the target-gated `camel-auth` `getrandom 0.2.17` dependency
   edge, then run `cargo update -p ahash --offline`; inspect
   `git diff Cargo.lock` and confirm only three edges changed: `camel-auth`
   adds `getrandom 0.2.17`; `ahash` 0.8.17 removes `getrandom 0.3.4`;
   `tempfile` 3.27.0 changes `getrandom 0.3.4` to `getrandom 0.4.4`. No
   `[[package]]` block is added or removed. If `cargo update -p ahash
   --offline` yields any different edge diff than these three changes, stop
   and record the output; do not drop `--offline` or use another cargo update
   mode to force the expected diff.
6. Capture the after evidence and compare with step 1: native camel-auth
   jsonwebtoken feature view still shows `aws_lc_rs` + `default` + `use_pem`
   and no `rust_crypto`; the full native camel-auth feature tree equals the
   before capture; wasm32-unknown-unknown feature view shows `rust_crypto` +
   `use_pem` and no `aws_lc_rs`; `cargo tree -p camel-cli` default and
   `flavor-regular,exec` resolved record sets equal the before captures; the
   diff of `git diff Cargo.lock` is only the three edges above.
7. Run `cargo fmt --check --all` and the targeted native compiles:
   `cargo check -p camel-auth --no-default-features --locked`,
   `cargo check -p camel-component-api --no-default-features --locked`,
   `cargo check -p camel-core --locked`.

**Tests:** (executable evidence specs)
- `lockfile_edges_only`: setup — baseline `Cargo.lock` from `git show HEAD:Cargo.lock`; action — diff against the edited `Cargo.lock`; assert — the diff matches exactly the three dependency-edge changes in step 5 and adds/removes zero `[[package]]` headers; command — `git diff -- Cargo.lock`; expected — pass after this task.
- `camel_auth_native_closure_unchanged`: setup — before/after captures from steps 1 and 6; action — compare the full native camel-auth feature tree and inspect the jsonwebtoken inverse view; assert — the full native feature tree is identical to the before capture, the jsonwebtoken view contains `jsonwebtoken feature "aws_lc_rs"`, `"default"`, `"use_pem"` and no `"rust_crypto"`, and no package block was added/removed in `Cargo.lock`; command — `cargo tree -p camel-auth --no-default-features -e features --locked --prefix none` and `cargo tree -p camel-auth --no-default-features -e features -i jsonwebtoken`; expected — pass after this task.
- `camel_auth_wasm_backend_selected`: setup — same tree with wasm target installed; action — run target feature-tree command; assert — output contains only `rust_crypto` and `use_pem` for `jsonwebtoken`, no `aws_lc_rs`, and `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i aws-lc-sys` prints `warning: nothing to print.` (exit 0); command — `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e features -i jsonwebtoken`; expected — pass after this task.
- `camel_cli_closures_stable`: setup — before/after captures from steps 1 and 6; action — compare normalized resolved record sets for default and `flavor-regular,exec` and run `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden -- --exact` and `cargo test -p camel-cli --test feature_profiles regular_closure_satisfies_contract -- --exact`; assert — captures identical, tests pass, golden fixture untouched; expected — pass after this task.
- `native_wasi_retain_baseline_features`: setup — edited manifests and lock; action — run native and WASI feature trees and native tokio feature trees; assert — native and `wasm32-wasip2` `jsonwebtoken` feature trees show `aws_lc_rs` + `default` + `use_pem` and no `rust_crypto`; native `cargo tree -p camel-component-api --no-default-features -e features -i tokio` contains `tokio feature "net"`; native `cargo tree -p camel-core -e features -i tokio` contains `tokio feature "fs"`; `cargo check -p camel-core --locked` compiles the `disk_offload`/`DiskPayloadStore` export; command — `cargo tree -p camel-auth --no-default-features -e features -i jsonwebtoken`, `cargo tree -p camel-auth --no-default-features --target wasm32-wasip2 -e features -i jsonwebtoken`, `cargo tree -p camel-component-api --no-default-features -e features -i tokio`, `cargo tree -p camel-core -e features -i tokio`; expected — pass after this task.

**Acceptance:**
- `git diff -- Cargo.lock` shows only the three edge changes (camel-auth getrandom 0.2.17 edge; ahash drops getrandom 0.3.4; tempfile moves getrandom 0.3.4 to 0.4.4) and no package add/remove; if `cargo update -p ahash --offline` produced a different diff, the task stopped and recorded it without forcing an online update.
- `cargo tree -p camel-auth --no-default-features -e features -i jsonwebtoken` keeps `aws_lc_rs`, `default`, `use_pem` natively; wasm32-unknown-unknown shows `rust_crypto` + `use_pem` and no `aws-lc-sys`.
- `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden -- --exact` and `cargo test -p camel-cli --test feature_profiles regular_closure_satisfies_contract -- --exact` exits 0 with `crates/camel-cli/tests/fixtures/default-deptree.txt` unchanged.
- `cargo check -p camel-auth --no-default-features --locked`, `cargo check -p camel-component-api --no-default-features --locked`, `cargo check -p camel-core --locked` exit 0; `cargo fmt --check --all` exits 0.

- [x] 1

## camel-auth tests

### Task 2: Permanent algorithm-gate and none-header tests

**Files:**
- `crates/services/camel-auth/src/jwt.rs` (modified — add tests inside the existing `#[cfg(test)] mod tests`)

**Steps:**
1. In `crates/services/camel-auth/src/jwt.rs`, inside `mod tests` (below the existing `rejects_wrong_audience` test), add test
   `rejects_non_rs256_at_algorithm_gate` using the existing test helpers
   (`validator(vec!["my-api"], multi_role_mapper(vec![]))`,
   `claims_with_defaults()`, `TEST_RSA_PRIVATE_PEM`,
   `EncodingKey::from_rsa_pem`, `Header`, `encode`, and `base64`'s
   `URL_SAFE_NO_PAD` for header-only ES/Ed tokens).
2. In that test build these tokens: HS256/HS384/HS512 signed with
   `EncodingKey::from_secret(b"a-32-byte-secret-key-for-hs256!!")`; PS256/
   PS384/PS512 and RS384/RS512 signed with the RSA private fixture; ES256/
   ES384/EdDSA header-only tokens with the header JSON
   `{"alg":"ES256","kid":"test-key","typ":"JWT"}` (and corresponding `alg`)
   plus `claims_with_defaults()` and signature segment `"AAAA"`. For every
   token call `v.validate(&token).await`, require `Err(AuthError::TokenInvalid(msg))`
   and assert `msg == "InvalidAlgorithm"` exactly; also assert the valid RS256
   baseline token from `make_token("test-key", &claims_with_defaults())` still
   returns `Ok` with subject `"user-123"`.
3. Add test `rejects_none_at_header_parser`: build a header-only token with
   header JSON `{"alg":"none","kid":"test-key","typ":"JWT"}` and valid claims;
   call `v.validate(&token).await`; assert the result is
   `Err(AuthError::TokenInvalid(msg))` with `msg.starts_with("invalid JWT header:")`.
4. Add a brief comment on both tests recording why the exact-message
   assertion is load-bearing: broadening `Validation::algorithms` makes
   HS*/ES*/EdDSA fail later with `InvalidKeyFormat` (and PS*/RS* with a
   signature/family error), which is also `TokenInvalid`.
5. Create a throwaway copy of the worktree outside the repository (do not
   commit it) and temporarily change ONLY that copy's native jsonwebtoken target
   table to `{ version = "11", default-features = false, features = ["rust_crypto", "use_pem"] }`;
   run `cargo test -p camel-auth --lib` there and record the pass summary and
   the two named test results. Then, in the same throwaway copy, also
   temporarily broaden `validation.algorithms` in `crates/services/camel-auth/src/jwt.rs`
   to all 12 jsonwebtoken algorithms (`RS256`, `RS384`, `RS512`, `PS256`,
   `PS384`, `PS512`, `HS256`, `HS384`, `HS512`, `ES256`, `ES384`, `EdDSA`) and
   run `cargo test -p camel-auth --lib jwt::tests::rejects_non_rs256_at_algorithm_gate`
   and `cargo test -p camel-auth --lib jwt::tests::rejects_none_at_header_parser`:
   expect `rejects_non_rs256_at_algorithm_gate` to FAIL with a wrong-rejection-reason
   mismatch (for example `HS256: left "InvalidKeyFormat", right "InvalidAlgorithm"`)
   and `rejects_none_at_header_parser` to PASS. Record both outputs, restore
   the throwaway files, and delete the copy. Do not change the committed
   native table or the committed allowlist.

**Tests:** (executable specs)
- `jwt::tests::rejects_non_rs256_at_algorithm_gate`: setup — the validator and tokens from steps 1-2; action — validate every token and the valid RS256 baseline; assert — each alg-matrix token is `Err(AuthError::TokenInvalid(msg))` with `msg == "InvalidAlgorithm"`, and the RS256 baseline returns `Ok`; command — `cargo test -p camel-auth --lib jwt::tests::rejects_non_rs256_at_algorithm_gate`; expected — pass after test addition (production pin already exists; this is a regression pin, so no red-first state exists without weakening the pin; the probe broadened-allowlist counterfactual in design.md §3(c) is the red proof).
- `jwt::tests::rejects_none_at_header_parser`: setup — the same validator and the `alg: none` token; action — validate the token; assert — `Err(AuthError::TokenInvalid(msg))` where `msg` starts with `"invalid JWT header:"`; command — `cargo test -p camel-auth --lib jwt::tests::rejects_none_at_header_parser`; expected — pass after test addition.
- Retained guarantee suite: setup — existing tests in `jwt::tests`, `token_authenticator::tests`, `authn_cache::tests`, `introspection_auth::tests`; action — run `cargo test -p camel-auth --lib`; assert — all pass, including `validates_valid_token`, `rejects_expired_token`, `rejects_wrong_audience`, `rejects_key_with_alg_mismatch`, `rejects_key_with_use_mismatch`, `issuer_not_accepted_rejects`, `audience_mismatch_rejects`, `empty_constructor_audience_fails_closed`, `empty_constructor_issuer_fails_closed`, `expired_token_not_served_from_cache`, `introspection_rejects_expired_token`, `introspection_rejects_not_yet_valid_token`; command — `cargo test -p camel-auth --lib`; expected — pass.
- Rust_crypto probe: setup — throwaway native-table copy from step 5; action — run `cargo test -p camel-auth --lib` and the two named tests; assert — whole suite passes (227 existing + 2 new = 229) and both new tests pass; command — `cargo test -p camel-auth --lib` in the throwaway copy; expected — pass after this task.
- Broadened-allowlist counterfactual: setup — same throwaway copy with `validation.algorithms` temporarily set to all 12 algorithms; action — run the two named tests; assert — `rejects_non_rs256_at_algorithm_gate` FAILS with a wrong-rejection-reason mismatch (HS256 left `InvalidKeyFormat`, right `InvalidAlgorithm`) and `rejects_none_at_header_parser` PASSES; command — `cargo test -p camel-auth --lib jwt::tests::rejects_non_rs256_at_algorithm_gate` and `cargo test -p camel-auth --lib jwt::tests::rejects_none_at_header_parser` in the throwaway copy; expected — exactly that 1 failure + 1 pass, recorded in the task report, then copy restored/deleted.

**Acceptance:**
- `cargo test -p camel-auth --lib jwt::tests::rejects_non_rs256_at_algorithm_gate` exits 0.
- `cargo test -p camel-auth --lib jwt::tests::rejects_none_at_header_parser` exits 0.
- `cargo test -p camel-auth --lib` exits 0 on the committed tree.
- Throwaway native `rust_crypto` probe run passes with the same suite; the broadened-allowlist counterfactual shows `rejects_non_rs256_at_algorithm_gate` failing with `InvalidKeyFormat` versus `InvalidAlgorithm` while `rejects_none_at_header_parser` passes; both transcripts are in the task report and no probe file is committed.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-auth --all-targets -- -D warnings` exits 0.

- [x] 2

## Audit rationale

### Task 3: Rewrite the three reached RUSTSEC exceptions in `.cargo/audit.toml`

**Files:**
- `.cargo/audit.toml` (modified)

**Steps:**
1. Rewrite the `RUSTSEC-2023-0071` comment block: remove the false sentence "rust-camel does not call the affected `rsa` crate"; state that camel-auth's wasm32-unknown-unknown graph reaches `rsa 0.9.10` via `jsonwebtoken 11.1.0` `rust_crypto`, cite the measured `cargo tree -i rsa` path and the public-key RS256 verification finding (no private-key/signing path; `EncodingKey`/`encode` test-only); keep the SurrealDB paragraph; update the removal condition to require both SurrealDB's wasm web-token pin stopping AND camel-auth's wasm32 backend no longer pulling `rsa`, verified by `cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown` failing with no match, plus no affected `rsa` in `Cargo.lock`.
2. Rewrite the `RUSTSEC-2026-0387` comment block to the measured lock chain: `jsonwebtoken 11.1.0 -> p256 0.13.2 / p384 0.13.1 -> ecdsa 0.16.9 / primeorder 0.13.6 -> elliptic-curve 0.13.8 -> crypto-bigint 0.5.5`; name both sources (`camel-auth` wasm32 `rust_crypto` graph and `surrealdb-core`/`surrealdb-expr 4.1.0`); remove "so it never reaches this crate"; state that camel-auth pins RS256 so ES/P-384 is rejected before backend selection and no P-384 private scalar/signing exists; keep the SurrealDB rationale and upgrade-path note; update the removal condition to both chains no longer reaching `crypto-bigint 0.5.5` / reaching `>= 0.7.6`, verified by `cargo tree -i crypto-bigint@0.5.5 --workspace --target wasm32-unknown-unknown` no match.
3. Rewrite the `RUSTSEC-2026-0620` comment block: record camel-auth wasm32 graph reachability `camel-auth -> jsonwebtoken 11.1.0 -> ed25519-dalek 2.2.0 -> curve25519-dalek 4.1.3` alongside the SurrealDB chain, correcting the stale `jsonwebtoken 10.4.0` to measured `11.1.0`; state that camel-auth rejects EdDSA via its RS256 pin and has no Ed25519 key material, and the AVX-512 backend cannot be selected on wasm32 / is not set by this repo's stable toolchain, RUSTFLAGS, or target-cpu; update the removal condition to neither chain reaching `curve25519-dalek 4.x`, verified by the versioned `cargo tree -i curve25519-dalek@4.1.3 --workspace --target wasm32-unknown-unknown` no-match check.
4. Add the graph-scoped provider sentence to the rewritten entries: target tables are per-dependency declarations, not global exclusivity; a graph (native or wasm32) that also enables `jsonwebtoken/rust_crypto` unifies both features on the jsonwebtoken node and requires an explicit `CryptoProvider::install_default` before verification; the justification rests on camel-auth's RS256 pin and public-key-only operations.
5. Leave the `RUSTSEC-2026-0249` (`smartstring`) and `RUSTSEC-2026-0459` (`libsqlite3-sys`) blocks unchanged; they are not reached by any kernel wasm32 crate graph (only unrelated workspace crates `rhai` and `sqlx`).
6. Run `cargo audit` and the grep checks below.

**Tests:** (executable checks)
- `audit_toml_entries_rewritten`: setup — original file for the pre-edit baseline and edited `.cargo/audit.toml` for the post-edit check; action — search for the three RUSTSEC IDs, `camel-auth`, `rust_crypto`, `CryptoProvider::install_default`, and each versioned removal-condition command; normalize the comment wrapping with `sed -e 's/^[[:space:]]*#\{1,\}[[:space:]]*//' .cargo/audit.toml | tr '\n' ' ' | tr -s '[:space:]' ' ' > /tmp/audit-normalized.txt` and search that one-line text for the two stale sentences; assert — required items are present, and on the pre-edit file both stale sentences DO match (so the check fails on current main), while on the edited file neither stale sentence matches; command — `grep -nE 'RUSTSEC-2023-0071|RUSTSEC-2026-0387|RUSTSEC-2026-0620|camel-auth|CryptoProvider::install_default' .cargo/audit.toml`; `sed -e 's/^[[:space:]]*#\{1,\}[[:space:]]*//' .cargo/audit.toml | tr '\n' ' ' | tr -s '[:space:]' ' ' > /tmp/audit-normalized.txt`; `! grep -Eq 'rust-camel does not call the affected' /tmp/audit-normalized.txt`; `! grep -Eq 'so it never reaches this crate' /tmp/audit-normalized.txt`; expected — the two stale-sentence greps match on current main (check fails) and do not match after the rewrite (check passes).
- `cargo_audit_green`: setup — edited ignore rationale with unchanged ignore list; action — run cargo audit; assert — exits 0 with 0 vulnerabilities (allowed unmaintained warnings only); command — `cargo audit`; expected — pass after this task.

**Acceptance:**
- `cargo audit` exits 0.
- The three rewritten entries each name `camel-auth` wasm32 reachability, the measured chain, the public-key/RS256/no-private-operation justification, the graph-scoped `CryptoProvider::install_default` caveat, and a removal condition containing the `camel-auth` wasm32 backend and its versioned check: `cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown`, `cargo tree -i crypto-bigint@0.5.5 --workspace --target wasm32-unknown-unknown`, and `cargo tree -i curve25519-dalek@4.1.3 --workspace --target wasm32-unknown-unknown`.
- No stale original false statements remain; `smartstring` and `libsqlite3-sys` entries are byte-identical to `HEAD`.

- [x] 3

## Contributor docs and CI

### Task 4: Document the kernel check and add the CI job (human-owned workflow)

**Files:**
- `CONTRIBUTING.md` (modified)
- `.github/workflows/ci.yml` (modified — human-owned at landing)

**Steps:**
1. In `CONTRIBUTING.md`, add a section titled `## Experimental wasm32 kernel compilation check` after the `## Build & test` section. State explicitly that this is compile-only, experimental portability evidence and makes no supported-platform claim; give the target install command `rustup target add wasm32-unknown-unknown wasm32-wasip2`; list these exact commands individually:
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-api --target wasm32-unknown-unknown`;
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-processor --target wasm32-unknown-unknown`;
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-core --target wasm32-unknown-unknown`;
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-dsl --target wasm32-unknown-unknown`;
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-builder --target wasm32-unknown-unknown`;
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-auth --no-default-features --target wasm32-unknown-unknown`;
   `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-component-api --no-default-features --target wasm32-unknown-unknown`;
   `cargo check -p camel-api --target wasm32-wasip2`.
   Note that `camel-auth` and `camel-component-api` use `--no-default-features` because their defaults pull reqwest/tokio-net and rustls/aws-lc-sys, and that the wasip2 command does not use the wasm-js RUSTFLAGS.
2. In `.github/workflows/ci.yml`, add a job `wasm32-kernel-check` (name `wasm32 kernel check (compile-only evidence, no support claim)`, `runs-on: ubuntu-latest`, `timeout-minutes: 40`) using the same pinned actions and disk-space step as `wasm-integration`: checkout pin, then a step `name: Maximize disk space` with the exact `run` block `sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup /usr/local/share/boost /opt/google/chrome /opt/hostedtoolcache/CodeQL`, `sudo docker image prune -af || true`, `sudo apt-get clean`, `df -h /`; then `dtolnay/rust-toolchain` stable with `targets: wasm32-unknown-unknown` and `wasm32-wasip2`, and `Swatinem/rust-cache` with `save-if: false`. Add one step `name: wasm32 kernel check (compile-only evidence, no support claim)` whose `run` block contains the same eight per-command commands from step 1, each prefixed with its own `RUSTFLAGS` where specified (do not export RUSTFLAGS globally over the wasip2 command).
3. Add a comment on the job noting that compile-only evidence makes no support claim and that workflow changes are human-owned at landing. Do not push or merge; record the workflow edit for owner review.
4. Run `cargo xtask lint-gate-parity` and the grep checks below.

**Tests:** (executable checks)
- `contributing_lists_wasm_kernel_check`: setup — edited `CONTRIBUTING.md`; action — grep the section heading, the phrase `no supported-platform claim` (or equivalent exact statement), all seven wasm32 crate commands plus the wasip2 command, and the `--no-default-features` note; assert — every item is present; command — `grep -nE 'Experimental wasm32 kernel compilation check|camel-auth --no-default-features|camel-component-api --no-default-features|camel-api --target wasm32-wasip2|no supported-platform claim' CONTRIBUTING.md`; expected — pass after this task.
- `ci_wasm_job_present`: setup — edited `.github/workflows/ci.yml`; action — grep for job id `wasm32-kernel-check`, `timeout-minutes: 40`, the `Maximize disk space` step, both targets, and each of the eight commands; assert — all present exactly once (except shared target strings) in the job; command — `grep -nE 'wasm32-kernel-check|timeout-minutes: 40|Maximize disk space|wasm32-unknown-unknown|wasm32-wasip2|camel-builder --target wasm32-unknown-unknown' .github/workflows/ci.yml`; expected — pass after this task (local workflow execution remains CI/human-owned and unverified locally).
- `gate_parity_green`: setup — edited workflow; action — run `cargo xtask lint-gate-parity`; assert — exit 0; expected — pass after this task.

**Acceptance:**
- `CONTRIBUTING.md` contains the exact eight commands (seven `wasm32-unknown-unknown` with per-command `RUSTFLAGS` and `--no-default-features` on `camel-auth` and `camel-component-api`, plus `cargo check -p camel-api --target wasm32-wasip2`) and states experimental compile-only evidence with no supported-platform claim.
- `.github/workflows/ci.yml` contains job `wasm32-kernel-check` with `timeout-minutes: 40`, the same `Maximize disk space` step as `wasm-integration`, both targets, and the same eight commands; the task report records that `ci.yml` is human-owned at landing and was not pushed.
- `cargo xtask lint-gate-parity` exits 0; `cargo fmt --check --all` exits 0.

- [x] 4

## Wasm verification evidence

### Task 5: Run each kernel wasm check independently and the wasip2 check

**Files:** (no committed file changes; evidence goes in the task report)

**Steps:**
1. Prepend the verified wasm toolchain to `PATH`: `export PATH=/nix/store/vjffq83qbby09mnkcnvwmxs7m07dp2qh-rust-minimal-1.101.0/bin:$PATH`. This path exists on this host and its rustc/cargo 1.101.0 has both `lib/rustlib/wasm32-unknown-unknown` and `lib/rustlib/wasm32-wasip2`; use it for all Task 5 evidence. If the nix store path was garbage-collected, rebuild it from the spike expression: `nix-build --extra-experimental-features 'nix-command flakes' /home/kenny/.local/share/opencode/worktree/c9a990/cf-workers-p4/spikes/cf-workers-p4/scripts/toolchain.nix -o /tmp/rust-wasm-1.101`, then prepend `/tmp/rust-wasm-1.101/bin` to `PATH`.
2. Run each of the seven `camel-api`, `camel-processor`, `camel-core`, `camel-dsl`, `camel-builder`, `camel-auth --no-default-features`, and `camel-component-api --no-default-features` commands from design.md §2 step 5 individually with `RUSTFLAGS='--cfg getrandom_backend="wasm_js"'` and `--target wasm32-unknown-unknown`; never use `--workspace` and never export `RUSTFLAGS` into the wasip2 check.
3. Run `cargo check -p camel-api --target wasm32-wasip2` without the wasm-js RUSTFLAGS.
4. Run the feature/graph assertions for the target gates: `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e features -i jsonwebtoken` (only `rust_crypto` + `use_pem`; no `aws_lc_rs`/`aws-lc-sys`), `cargo tree -p camel-auth --no-default-features --target wasm32-wasip2 -e features -i jsonwebtoken` (still `aws_lc_rs` + `default` + `use_pem`), `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i rsa` (contains `camel-auth`), `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i crypto-bigint` (contains `camel-auth`), `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i curve25519-dalek` (contains `camel-auth`), `cargo tree -p camel-component-api --no-default-features --target wasm32-unknown-unknown -e features -i tokio` (no `tokio feature "net"`), and `cargo tree -p camel-core --target wasm32-unknown-unknown -e features -i tokio` (no `tokio feature "fs"`).
5. Record every command, exit code, and any graph output in the task report; mark the target matrix as compile-only evidence with no runtime or support claim.

**Tests:** (executable commands)
- `camel_api_wasm32_unknown`: setup — verified toolchain PATH prepended; action — `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-api --target wasm32-unknown-unknown`; assert — exit 0.
- `camel_processor_wasm32_unknown`: same shape for `camel-processor`; assert exit 0.
- `camel_core_wasm32_unknown`: same shape for `camel-core`; assert exit 0.
- `camel_dsl_wasm32_unknown`: same shape for `camel-dsl`; assert exit 0.
- `camel_builder_wasm32_unknown`: same shape for `camel-builder`; assert exit 0.
- `camel_auth_wasm32_unknown`: `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-auth --no-default-features --target wasm32-unknown-unknown`; assert exit 0.
- `camel_component_api_wasm32_unknown`: `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-component-api --no-default-features --target wasm32-unknown-unknown`; assert exit 0.
- `camel_api_wasm32_wasip2`: `cargo check -p camel-api --target wasm32-wasip2`; assert exit 0.
- `wasm32_graph_gates`: setup — verified toolchain PATH prepended; action — run the step 4 tree commands; assert — `camel-auth` wasm32-unknown-unknown graph shows only `rust_crypto` + `use_pem` (no `aws_lc_rs`/`aws-lc-sys`), `camel-auth` wasm32-wasip2 graph still shows `aws_lc_rs` + `default` + `use_pem`, `rsa`/`crypto-bigint`/`curve25519-dalek` inverse trees on wasm32-unknown-unknown include `camel-auth`, component-api tokio features omit `net`, and camel-core tokio features omit `fs`; command — `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e features -i jsonwebtoken`; `cargo tree -p camel-auth --no-default-features --target wasm32-wasip2 -e features -i jsonwebtoken`; `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i rsa`; `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i crypto-bigint`; `cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i curve25519-dalek`; `cargo tree -p camel-component-api --no-default-features --target wasm32-unknown-unknown -e features -i tokio`; `cargo tree -p camel-core --target wasm32-unknown-unknown -e features -i tokio`; expected — pass after Task 1.

**Acceptance:**
- All seven independent `wasm32-unknown-unknown` checks and the `camel-api` `wasm32-wasip2` check exit 0 individually.
- The graph assertions in step 4/5 pass and are recorded in the task report; no `--workspace` wasm check was used.
- No runtime execution or supported-platform claim is made or reported.

- [x] 5

## Required lanes and gates

### Task 6: Run required component lanes, publish lints, and closure/audit gates

**Files:** (no committed file changes; evidence goes in the task report)

**Steps:**
1. Run the `camel-auth` COMPONENT LANE row: `cargo test -p camel-auth`.
2. Run the `camel-component-api` COMPONENT LANE row: `cargo test -p camel-component-api`.
3. Run all three unconditional `camel-core` AGENTS.md COMPONENT LANE rows exactly: `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`; `cargo test -p camel-core --lib --features test-support`; `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`.
4. Run the three publish/dependency lints: `cargo xtask lint-publish-registration`; `cargo xtask lint-publish-cycles`; `cargo xtask lint-component-deps`.
5. Run `cargo audit`, `cargo fmt --check --all`, and `cargo clippy -p camel-auth -p camel-component-api -p camel-core --all-targets -- -D warnings`; confirm `crates/camel-cli/tests/fixtures/default-deptree.txt` is unchanged (`git diff --quiet -- crates/camel-cli/tests/fixtures/default-deptree.txt` exits 0) and `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden -- --exact` and `cargo test -p camel-cli --test feature_profiles regular_closure_satisfies_contract -- --exact` passes.
6. Record all commands and exit codes in the task report; verify no untracked probe files were committed (`git status --short` shows only the intended task files).

**Tests:** (executable commands)
- `camel_auth_lane`: `cargo test -p camel-auth` -> exit 0.
- `camel_component_api_lane`: `cargo test -p camel-component-api` -> exit 0.
- `camel_core_boundary_lane`: `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` -> exit 0.
- `camel_core_lib_test_support_lane`: `cargo test -p camel-core --lib --features test-support` -> exit 0.
- `camel_core_sql_deadline_lane`: `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` -> exit 0.
- `publish_dependency_lints`: the three `cargo xtask lint-publish-registration`, `lint-publish-cycles`, `lint-component-deps` commands -> each exit 0.
- `final_quality_gates`: `cargo audit` -> exit 0; `cargo fmt --check --all` -> exit 0; `cargo clippy -p camel-auth -p camel-component-api -p camel-core --all-targets -- -D warnings` -> exit 0; `git diff --quiet -- crates/camel-cli/tests/fixtures/default-deptree.txt` -> exit 0; `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden -- --exact` and `cargo test -p camel-cli --test feature_profiles regular_closure_satisfies_contract -- --exact` -> exit 0.

**Acceptance:**
- `cargo test -p camel-auth` exits 0.
- `cargo test -p camel-component-api` exits 0.
- All three `camel-core` lane commands from step 3 exit 0.
- `cargo xtask lint-publish-registration`, `cargo xtask lint-publish-cycles`, and `cargo xtask lint-component-deps` exit 0.
- `cargo audit`, `cargo fmt --check --all`, and the targeted clippy command exit 0; `crates/camel-cli/tests/fixtures/default-deptree.txt` is unchanged; `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden -- --exact` and `cargo test -p camel-cli --test feature_profiles regular_closure_satisfies_contract -- --exact` exits 0.
- `git status --short` shows no probe/throwaway files; the task report lists each command and result.

- [x] 6
