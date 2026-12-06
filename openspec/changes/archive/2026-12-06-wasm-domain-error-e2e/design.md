# Design: wasm-domain-error-e2e

## Approach

Add the missing end-to-end witness for `host.domain-error` (bd rc-iqtf0): a
guest that *crosses the boundary*. No production code changes — the host
wiring from the wasm-guest-error-abi change is trusted; this probe observes
it.

**Guest fixture crate** `tests/fixtures/domain-error-guest/`, mirroring
`conflicting-bind-guest` / `echo-plugin`:

- Standalone workspace (`[workspace]`), `crate-type = ["cdylib"]`,
  `wit-bindgen = "0.58"`, edition 2024, `Cargo.lock` committed, `target/`
  gitignored.
- Binds `world: "plugin"` against the component's `wit/` directory — the
  host's drift-enforced copy of the `camel-wit` canonical contract (kept
  honest by `test_host_wit_matches_canonical`; the canonical source lives in
  `crates/camel-wit`). wit-bindgen resolves the macro's `path` against
  `CARGO_MANIFEST_DIR`, so the crate binds `world: "plugin", path:
  "../../../wit"` (crate root → `fixtures` → `tests` →
  `camel-component-wasm/wit`). Building this crate against the copy is the
  live ADR-0054 WIT-breakage oracle.
- `process` calls `bindings::camel::plugin::host::domain_error` with distinct
  values (`E2E_PROBE_CODE`, `e2e-probe-kind`,
  `e2e probe: domain error crossed the boundary`) and returns the yielded
  `wasm-error` unchanged. `init` returns `Ok(())`.

**Verified boundary chain** (read from the tree, no probe needed):

1. Guest → host: `host_functions.rs::domain_error` returns
   `WasmError::ProcessorError(encode_domain_error(code, kind, message))`
   (reserved prefix `camel.domain-error/v1:`).
2. Guest returns that yielded value from the async `process` export.
3. Host mapping: the producer drives every plugin call through
   `process_streaming_exchange`; the guest's returned WIT error is mapped by
   `map_plugin_guest_error`, and a decodable payload becomes
   `WasmError::Domain` (error.rs).
4. Producer: `Err(e.into())` → `impl From<WasmError> for CamelError` →
   `CamelError::Business { code, kind, message, data: None }`.

**Artifact**: build with
`cargo build --release --target wasm32-wasip2` inside the guest crate
(mission target dir; `wasm32-wasip2` is in this sysroot). The standalone
guest workspace does not inherit the root `debug = 0` profiles, so a dev
build is a ~4 MiB DWARF binary carrying local `/home/` paths; the release
build is ~100 KiB, matching the committed-fixture size range (86–170 KiB).
CI's build loop keeps the dev profile — CI only proves compilation. Copy
`target/wasm32-wasip2/release/domain_error_guest.wasm` →
`tests/fixtures/domain-error-guest.wasm`, commit. The `.wasm` is never
hand-edited.

**Test target** `tests/domain_error_guest.rs` — exactly one
`#[ignore = "requires pre-built guest wasm (see fixtures README)"]`
`#[tokio::test]` named `host_domain_error_crosses_guest_boundary` (the file
may contain only that, per the allowlist contract):

- Arrange: `WasmProducer::new` over
  `CARGO_MANIFEST_DIR/tests/fixtures/domain-error-guest.wasm`
  (path convention of `security_policy_init_config.rs`), `WasmConfig::default()`,
  `NoOpComponentContext`, `NoopRuntimeObservability` (the producer
  legitimately calls `component_metrics()` since dashboard-observability 4.2),
  `poll_ready` then `call` (Tower protocol), mirroring
  `streaming_integration.rs::plugin_return_path_streams_body`. The test
  asserts the artifact file exists first, so a missing fixture fails loudly
  instead of passing vacuously — `#[ignore]` is the only skip mechanism.
- Act: `producer.call(Exchange::new(Message::new(Body::Text(...))))`.
- Assert: the result is exactly
  `Err(CamelError::Business { code, kind, message, data: None })` with
  `code == "E2E_PROBE_CODE"`, `kind == "e2e-probe-kind"`, the probe message
  preserved, and `data == None`; any other result — including
  `ProcessorError`/`GuestPanic`-derived errors — fails the test.

Reviewers must refuse: an assertion that only checks the error variant
without code/kind/data; a test that silently skips when the artifact is
missing (`#[ignore]` is the skip contract, not a runtime fallback); a CI
wiring that omits the allowlist entry.

**Wiring**: guest crate appended to the CI build loop's guest list
(`.github/workflows/ci.yml`, wasm-integration job). After the build loop, the
job checks the committed fixture exists (fails the job otherwise) and copies
the freshly built `domain_error_guest.wasm` over
`tests/fixtures/domain-error-guest.wasm`, so the allowlist-derived
`--ignored` loop runs the guest that CI just compiled against the current
WIT — not only the committed artifact. The test file is appended to
`scripts/xtask/allowlist-ignore.txt` (the `--ignored` CI loop derives its
targets from that file, so the single entry wires the run).

## Affected crates

- `camel-component-wasm`: `tests/fixtures/domain-error-guest/` (new crate),
  `tests/fixtures/domain-error-guest.wasm` (new artifact),
  `tests/domain_error_guest.rs` (new target), plus the two wiring files.
  No `src/` changes.

## Architecture boundaries

Test-fixture-only change inside the Components layer
(`camel-component-wasm`). No Runtime, DSL, Services, Languages or Functions
surface is touched; no data/control-plane movement; no public API change.

## Alternatives considered

- **Bean-world probe** (`invoke` instead of `process`): rejected — the
  plugin `process` path is the primary documented surface and the producer
  path is where `CamelError` surfaces without extra plumbing.
- **Source-world probe** (`source-host.domain-error`): rejected — requires
  listener infrastructure (ports, accept loops) for no extra mapping
  coverage; `map_source_error` is already witnessed at mapping level.
- **CI-only artifact (no committed `.wasm`)**: rejected — the mission
  requires the ignored test to run locally; the committed artifact is the
  repo's fixture convention (`init-check.wasm`, `security-policy-test.wasm`).
- **Asserting on `WasmError::Domain` instead of `CamelError::Business`**:
  rejected — that is the mapping-level assertion `tests/error_abi.rs` already
  makes; the e2e value is the final `CamelError` a route observes.
