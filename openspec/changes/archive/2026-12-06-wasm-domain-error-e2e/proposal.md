# Proposal: wasm-domain-error-e2e

## Why

Mission 659 (bd rc-1d1ix) added `host.domain-error(code, kind, message) -> wasm-error`
to the `camel:plugin@1.1.0` host interfaces and maps the yielded reserved
processor-error payload to `CamelError::Business`. Every local witness of that
contract is **mapping-level**: `tests/error_abi.rs` calls `encode_domain_error`
and the `map_*` functions directly in-process. The only guests in the tree are
prebuilt 1.0.0 artifacts that never call the new host function. There is no
proof that a real guest compiled for `wasm32-wasip2` can call
`host.domain-error`, receive the yielded `wasm-error`, return it from
`process`, and surface `CamelError::Business` through the real host runtime.

bd: `rc-iqtf0` (p2, discovered-from rc-1d1ix). Integration proof only — no new
behaviour, no ABI change.

## What Changes

- New guest fixture crate
  `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest/`
  (standalone workspace, mirrors `conflicting-bind-guest`'s layout and
  manifest). Its exported `process` calls `host.domain-error` with distinct
  code/kind/message values and returns the yielded `wasm-error`.
- The built `wasm32-wasip2` artifact is committed at
  `crates/components/camel-component-wasm/tests/fixtures/domain-error-guest.wasm`
  (repo fixture convention; the artifact is the build output, never hand-edited).
- New test target
  `crates/components/camel-component-wasm/tests/domain_error_guest.rs` with a
  single `#[ignore]` test (ADR-0054) that runs the fixture through the real
  host producer (`WasmProducer::call`) and asserts exactly
  `CamelError::Business { code, kind, message, data: None }` with the
  probe's code and kind preserved.
- CI wiring: the guest crate joins the wasm-integration build loop in
  `.github/workflows/ci.yml`; the job then verifies the committed fixture
  exists and copies the freshly built artifact over the fixture path before
  the allowlist-derived `--ignored` loop runs, so CI exercises the guest it
  just built against the current WIT. The new test file joins
  `scripts/xtask/allowlist-ignore.txt` (the `--ignored` run loop derives
  targets from that file, so one entry wires both).

**Excluded**: no WIT world, host-interface or guest-contract changes; no
changes to `tests/error_abi.rs`; no host runtime changes.

**No spec delta**: `skip_specs: true` — the proved behaviour is already
normative from the wasm-guest-error-abi change.

## Acceptance criteria

- `cargo test -p camel-component-wasm --test domain_error_guest -- --ignored`
  passes locally: the test `host_domain_error_crosses_guest_boundary` asserts
  exactly `CamelError::Business` with code `E2E_PROBE_CODE`, kind
  `e2e-probe-kind`, the probe message preserved, and `data: None`; any other
  result (including a missing artifact) fails the test.
- The committed artifact is the `--release` `wasm32-wasip2` build of the
  guest crate (~100 KiB, no DWARF sections — the standalone guest workspace
  does not inherit the root `debug = 0` profiles).
- `cargo xtask lint-ignore` passes (allowlist contract holds).
- CI build loop builds the guest crate; the job fails if the committed fixture
  is missing, copies the fresh build over the fixture path before the
  allowlist-driven run, and the allowlist entry wires the `--ignored` test.
- `cargo test -p camel-component-wasm` (crate lane) and the local quality
  sweep stay green.

## Risk budget

The host wiring is untouched, so blast radius is the fixture crate, one test
file, and two wiring files. The only real risk is a WIT/bindgen generation
mismatch on the async `process` export; that is exactly what the probe exists
to expose, and a failure there blocks acceptance (it is the finding the probe
was commissioned to catch).

## Affected crates

- `camel-component-wasm`: fixture crate + test target under its `tests/`
  tree only. No `src/` changes.
