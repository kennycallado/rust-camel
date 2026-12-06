# Tasks: wasm-domain-error-e2e

Proof-only change (bd rc-iqtf0): guest fixture crate + committed artifact +
one `#[ignore]` e2e test + CI wiring. Host wiring untouched.

## Guest fixture crate

### Task 1.1: Author the `domain-error-guest` crate

**Files:**
- `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest/Cargo.toml` (new)
- `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest/src/lib.rs` (new)
- `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest/.gitignore` (new)

**Steps:**
1. Create `Cargo.toml` mirroring
   `tests/fixtures/conflicting-bind-guest/Cargo.toml`: package name
   `domain-error-guest`, description
   `WASM plugin guest probe — calls host.domain-error and returns the yielded wasm-error (rc-iqtf0)`,
   version `0.8.1`, edition `2024`, empty `[workspace]` table,
   `[lib] crate-type = ["cdylib"]`, dependency `wit-bindgen = "0.58"`.
2. Create `src/lib.rs` with:
   - `mod bindings { wit_bindgen::generate!({ world: "plugin", path: "../../../wit" }); }`
     (wit-bindgen resolves `path` against `CARGO_MANIFEST_DIR`; `../../../wit`
     = crate root → `fixtures` → `tests` →
     `camel-component-wasm/wit`, the host's drift-checked WIT copy).
   - `use bindings::camel::plugin::types::{WasmError, WasmExchange};`
   - struct `DomainErrorProbe`; `impl bindings::Guest for DomainErrorProbe`:
     - `fn init() -> Result<(), String> { Ok(()) }`
     - `async fn process(_exchange: WasmExchange) -> Result<WasmExchange, WasmError>`
       that calls
       `bindings::camel::plugin::host::domain_error("E2E_PROBE_CODE", "e2e-probe-kind", "e2e probe: domain error crossed the boundary")`
       and returns `Err(yielded)` — the yielded `wasm-error` is returned
       unchanged; the exchange argument is ignored.
   - `bindings::export!(DomainErrorProbe with_types_in bindings);`
   - Module doc comment stating the probe's purpose (bd rc-iqtf0: no guest
     in the tree crossed the `host.domain-error` boundary). When mentioning
     `#[ignore]` in comments, keep the literal on `//` comment lines only —
     the `lint-ignore` parser skips `//` lines but not `///` doc lines.
3. Create `.gitignore` containing exactly `target/`.
4. Run `cargo generate-lockfile` inside the guest crate directory so
   `Cargo.lock` exists for the build task (wit-bindgen 0.58 is already in the
   workspace's registry cache; the guest crate is a standalone workspace, so
   the lock is local to it).

**Tests:**
- Compile-level only at this stage: `cargo metadata` inside the guest crate
  directory exits 0 (manifest parses; standalone workspace is valid).
  Runtime proof is Task 1.3's test; the wasm build is Task 1.2.

**Acceptance:**
- `cargo metadata` (cwd: guest crate dir) exits 0.
- `src/lib.rs` contains exactly the three probe values `E2E_PROBE_CODE`,
  `e2e-probe-kind`, `e2e probe: domain error crossed the boundary`.
- `.gitignore` contains `target/`; `Cargo.lock` exists.
- No file outside `tests/fixtures/domain-error-guest/` was touched.

- [x] 1.1

### Task 1.2: Build the wasm32-wasip2 artifact and commit it

**Files:**
- `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest.wasm` (new, build output)
- `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest/Cargo.lock` (new, from Task 1.1)

**Steps:**
1. With `CARGO_TARGET_DIR=/home/shared/tmp/wasm-domain-error-e2e/target`
   exported, run `cargo build --release --target wasm32-wasip2` from inside
   the guest crate directory (the crate is a standalone workspace and does
   NOT inherit the root `debug = 0` profiles — a dev build is a ~4 MiB
   DWARF binary with local `/home/` paths, while release is ~100 KiB; CI's
   build loop keeps the dev profile because CI only proves compilation).
   If the build reports `target 'wasm32-wasip2' not installed`: run
   `rustup target add wasm32-wasip2` if rustup is available (the
   CI-pinned target, not a drift); if rustup is unavailable, STOP and
   escalate instead of improvising.
2. Copy the build output
   `$CARGO_TARGET_DIR/wasm32-wasip2/release/domain_error_guest.wasm` to
   `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest.wasm`.
   Never hand-edit the `.wasm` — the committed file must be exactly the
   build output.
3. Verify the artifact: `file` reports
   `WebAssembly ... (component)`; `! strings -n 6 <artifact> | grep -q '.debug_'`
   exits 0 (no DWARF sections); `test "$(stat -c %s <artifact>)" -lt 524288`
   exits 0 (well under the committed-fixture size range); record
   `sha256sum` of the committed artifact for the park report.
4. Commit the entire guest fixture in one `test(wasm):` commit: Task 1.1's
   manifest, source, `.gitignore` and lockfile, plus the built `.wasm`.
   Verify `git status` is clean for those paths afterwards (OpenSpec
   checkbox updates stay with the conductor).

**Tests:**
- Build-level only: the `cargo build --release --target wasm32-wasip2` in
  step 1 is the executable check (a WIT/bindgen mismatch on the async
  `process` export fails here — that is the ADR-0054 oracle property).

**Acceptance:**
- `cargo build --release --target wasm32-wasip2` (cwd: guest crate dir)
  exits 0.
- `file crates/components/camel-component-wasm/tests/fixtures/domain-error-guest.wasm`
  reports `WebAssembly` with `(component)` and the file is non-empty.
- `! strings -n 6 <artifact> | grep -q '.debug_'` exits 0.
- `test "$(stat -c %s <artifact>)" -lt 524288` exits 0.
- Artifact sha256 recorded in the task report.
- `git status` is clean for the guest-fixture paths after step 4 (the
  conductor owns OpenSpec checkbox updates).

- [x] 1.2

## Test target

### Task 1.3: Author `tests/domain_error_guest.rs` (single #[ignore] test)

**Files:**
- `crates/components/camel-component-wasm/tests/domain_error_guest.rs` (new)

**Steps:**
1. Create the file with a module doc: end-to-end probe for
   `host.domain-error` (bd rc-iqtf0); the guest calls the host function and
   returns the yielded `wasm-error`; the host must surface
   `CamelError::Business` through `WasmProducer::call`. Note the ADR-0054
   contract: this file may contain only `#[ignore]` tests.
2. Add `fn fixture_path() -> PathBuf` returning
   `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("domain-error-guest.wasm")`
   (convention of `security_policy_init_config.rs`).
3. Add exactly one test:
   `#[ignore = "requires pre-built guest wasm (see fixtures README)"]`
   `#[tokio::test] async fn host_domain_error_crosses_guest_boundary()`.
   Imports needed: `std::path::PathBuf`, `std::sync::Arc`,
   `camel_api::{Body, CamelError, Exchange, Message}`,
   `camel_component_api::NoOpComponentContext`,
   `camel_component_api::test_support::NoopRuntimeObservability`,
   `camel_component_wasm::WasmConfig`,
   `camel_component_wasm::producer::WasmProducer`,
   `futures::future::poll_fn`, `tower::Service` (all already dev-deps of the
   crate — see `tests/streaming_integration.rs`).
4. Test body:
   - Arrange: assert `fixture_path().exists()` with a message naming the
     build recipe (missing artifact fails loudly; `#[ignore]` is the only
     skip mechanism — no silent pass). Build `WasmProducer::new(fixture_path(),
     Arc::new(NoOpComponentContext), WasmConfig::default(),
     Arc::new(NoopRuntimeObservability))`; `poll_fn(|cx|
     producer.poll_ready(cx)).await` expecting success (Tower protocol,
     mirroring `plugin_return_path_streams_body`).
   - Act: `producer.call(Exchange::new(Message::new(Body::Text("probe".into())))).await`.
   - Assert: the result matches exactly
     `Err(CamelError::Business { code, kind, message, data: None })` with
     `code == "E2E_PROBE_CODE"`, `kind == "e2e-probe-kind"`,
     `message == "e2e probe: domain error crossed the boundary"`,
     `data == None`. Any other shape — `Ok`, `ProcessorError`,
     `GuestPanic`-derived text — panics with the error's `Debug` rendering.
     Do not assert the variant alone.
5. Run `cargo fmt --check -p camel-component-wasm` (or `cargo fmt` then
   verify) so the file is formatt-clean.

**Tests:**
- `host_domain_error_crosses_guest_boundary`:
  - setup: committed build output at
    `tests/fixtures/domain-error-guest.wasm` (Task 1.2).
  - action: `WasmProducer::call` with a `Body::Text` exchange.
  - assert: `Err(CamelError::Business { code: "E2E_PROBE_CODE", kind:
    "e2e-probe-kind", message: "e2e probe: domain error crossed the
    boundary", data: None })`; anything else fails.
  - command: `cargo test -p camel-component-wasm --test domain_error_guest -- --ignored`
  - expected: passes after Tasks 1.1–1.2; the negative case is exercised
    explicitly in Acceptance below (no second Rust test).

**Acceptance:**
- Positive: `cargo test -p camel-component-wasm --test domain_error_guest
  -- --ignored` exits 0 with the test passing.
- Negative (executable, proves no silent pass on a missing artifact): move
  the committed fixture aside
  (`mv tests/fixtures/domain-error-guest.wasm{,.aside}` from the
  camel-component-wasm crate), run the same `--ignored` command, and require
  a NON-ZERO exit whose output contains the missing-fixture diagnostic;
  then restore the fixture immediately
  (`mv tests/fixtures/domain-error-guest.wasm{.aside,}`) and re-run the
  positive command to confirm the tree is intact. The restore is mandatory
  even if the negative run fails in an unexpected way.
- `cargo test -p camel-component-wasm --test domain_error_guest` (without
  `--ignored`) reports `1 ignored`, `0 failed` — the ignore contract holds.
- `cargo fmt --check --all` exits 0.
- The file contains exactly one `#[test]`/`#[tokio::test]` function and it
  is `#[ignore]`-gated.

- [x] 1.3

## CI wiring

### Task 1.4: Wire guest crate + test target into CI and the allowlist

**Files:**
- `.github/workflows/ci.yml` (modified)
- `scripts/xtask/allowlist-ignore.txt` (modified)

**Steps:**
1. In the `wasm-integration` job's "Build WASM guest crates" step, append
   `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest`
   to the guest list, after
   `crates/components/camel-component-wasm/tests/fixtures/conflicting-bind-guest`.
2. Immediately after that build loop, add a step (before the
   "WASM integration tests (per-target, --ignored)" step) that:
   - asserts the committed fixture exists:
     `test -f crates/components/camel-component-wasm/tests/fixtures/domain-error-guest.wasm`
     (fail the job with a clear message otherwise), and
   - copies the fresh build over the fixture path:
     `cp crates/components/camel-component-wasm/tests/fixtures/domain-error-guest/target/wasm32-wasip2/debug/domain_error_guest.wasm crates/components/camel-component-wasm/tests/fixtures/domain-error-guest.wasm`
     (CI has no `CARGO_TARGET_DIR` override, so the guest build lands in the
     crate-local `target/`; CI's build loop keeps the dev profile because it
     only proves compilation — the copy source stays on `debug/`) — so the
     allowlist-derived `--ignored` loop runs the guest CI just compiled
     against the current WIT.
3. Append
   `crates/components/camel-component-wasm/tests/domain_error_guest.rs` to
   `scripts/xtask/allowlist-ignore.txt` (the CI `--ignored` loop derives its
   targets from this file; the `cargo xtask lint-ignore` contract requires
   the entry).

**Tests:**
- No Rust test. Machine-checkable wiring checks:
  - `grep -F "fixtures/domain-error-guest" .github/workflows/ci.yml` shows
    both the build-loop entry and the copy step.
  - `grep -F "tests/domain_error_guest.rs" scripts/xtask/allowlist-ignore.txt`
    exits 0.

**Acceptance:**
- `cargo xtask lint-ignore` exits 0 (allowlist contract bidirectional).
- The CI YAML still parses:
  `nix-shell -p python3Packages.pyyaml --run 'python3 -c "import yaml,sys; yaml.safe_load(open(sys.argv[1])); print(\"YAML OK\")" .github/workflows/ci.yml'`
  exits 0 (no PyYAML in the bare environment).
- The allowlist file contains the new entry exactly once.
- No other CI jobs or allowlist entries were modified.

- [x] 1.4

## Verification

### Task 1.5: Run the local proof + gate sweep, record evidence

**Files:**
- none (verification only; no repo files change)

**Steps:**
1. Run
   `cargo test -p camel-component-wasm --test domain_error_guest -- --ignored`
   and capture the output verbatim (park-report evidence).
2. Run `cargo test -p camel-component-wasm` (crate lane) and record the
   per-target suite counts.
3. Run the remaining mission gates, recording exit codes:
   `cargo xtask lint-ignore`; `cargo fmt --check --all`;
   `cargo clippy -p camel-component-wasm --all-targets -- -D warnings`;
   `systemd-run --user --scope --collect --unit=gates-wasm-domain-error-e2e --
   bash scripts/gates-local.sh` from the worktree root (the `--scope` run is
   synchronous — record its exit status directly);
   `openspec validate wasm-domain-error-e2e --type change --json`.
4. Commit all remaining changes in the conventional split so the tree is
   clean before parking, keeping the allowlist entry with its test file for
   bisect hygiene (`lint-ignore` is bidirectional):
   - `test(wasm): ...` — the test target file AND the
     `scripts/xtask/allowlist-ignore.txt` entry together;
   - `ci(wasm): ...` — the `.github/workflows/ci.yml` wiring.
5. Report each gate's exit code in the task result (conductor folds them
   into the park's gate table).

**Tests:**
- All gates in step 3 are the executable checks; step 1's output is the
  proof evidence.

**Acceptance:**
- Every listed gate exits 0; any failure loops back to the owning task
  before this task is marked done.
- The `--ignored` run's output is captured verbatim for the park report.

- [x] 1.5
