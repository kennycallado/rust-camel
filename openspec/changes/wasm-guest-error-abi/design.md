# Design: wasm-guest-error-abi

## Approach

The WIT `types.wasm-error` variant is **frozen**. A guest raises a domain
error through a new host function instead, and the host decodes it at the
existing mapping boundary.

### ABI addition

Add to the `host` interface (plugin, bean, authorization-policy worlds) and to
the `source-host` interface (source world), annotated `@since(version = 1.1.0)`:

```wit
domain-error: func(code: string, kind: string, message: string) -> wasm-error;
```

The host implementation returns
`processor-error("camel.domain-error/v1:{code,kind,message-json}")`. The guest
returns that yielded value unchanged from the world's exported function; a
source guest resolves a submitted stream's terminal future with it. Wrapping or
reformatting the value falls back to the ordinary trap mapping.

`encode_domain_error` / `decode_domain_error` live in
`camel-component-wasm/src/error.rs`. Decoding accepts only a well-formed
payload with non-blank `code` and `kind` (`CamelError::Business`'s documented
constructor contract); anything else falls back to the path's pre-change
mapping. The payload is guest-authored data, not an authenticated channel —
any guest can put any code/kind/message on the wire.

`WasmError::Domain { code, kind, message }` is introduced; `From<WasmError>
for CamelError` maps it to
`CamelError::Business { code, kind, message, data: None }`. Because the
encoding is self-contained in the error value, it reaches the exchange-scoped
sites: non-streaming and streaming plugin `process`, bean `invoke`, and guest
stream terminals through `drain_guest_stream<E: Into<CamelError>>`.

### Path mapping (before/after)

| Site | Outcome | Before | After |
|---|---|---|---|
| plugin `process` (non-streaming) | `processor-error(s)` / `type-conversion(s)` / `io(s)` / `timeout` | `GuestPanic` / `TypeConversion` / `Io` / `GuestPanic` | unchanged |
| plugin `process` (non-streaming) | domain payload | n/a | `Domain` → `Business { data: None }` |
| plugin `process` (streaming) | `processor-error` / `type-conversion` / `io` / `timeout` | all `GuestPanic("plugin process trapped: …")` | unchanged (historical rendering kept) |
| plugin `process` (streaming) | domain payload | n/a | `Domain` → `Business` |
| bean `invoke` | `processor-error` / `type-conversion` / `io` / `timeout` | all `GuestPanic("bean method '<m>' trapped: …")` | unchanged (historical rendering kept) |
| bean `invoke` | domain payload | n/a | `Domain` → `Business` |
| guest stream terminal (all worlds) | `processor-error` / `type-conversion` / `io` / `timeout` | `GuestPanic` / `TypeConversion` / `Io` / `GuestPanic` | unchanged |
| guest stream terminal (all worlds) | domain payload | n/a | `Domain` → `Business` |
| `init` / `configure` / `run` | any guest error | consumer-lifecycle `ProcessorError` | unchanged (no exchange to attach a business error to) |
| any site | wasmtime trap / epoch / OOM | `classify_error` → `Trap`/`Timeout`/`OutOfMemory`/`GuestPanic` → `ProcessorError` | unchanged |

The two paths that currently erase the guest error before the mapper — the
bean `invoke` block and the streaming plugin block, both
`wasmtime::Error::msg(format!("{e}"))` — now keep the WIT error in a local
`map_*_guest_error` wrapper that lets **only** a decodable domain payload
escape as `Domain`; every other case keeps the historical
`GuestPanic("… trapped: …")` class and context prefix (the detail text now
renders the variant payload instead of the generated WIT `Display`), including
for host-side wasmtime errors inside the block (context string restored via `map_err`).

`Business` is already redelivery-free and breaker-neutral in
`camel-processor::error_handler` (`is_business`), and its `Debug` redacts
`data` (`RedactedJson`); the new path passes `data: None`. `business_status`
maps every code/kind to `400..=599` by construction.

### Compatibility statement

Per ADR-0053 a compatible contract addition increments the minor version:
`package camel:plugin@1.0.0` becomes `@1.1.0` in all 15 WIT files (4 canonical,
3 host copies, 8 example copies), and `camel-wit`'s constants/tests/docs move
with them. `@since(version = 1.1.0)` is accepted by the toolchain (wit-bindgen
builds; `wasm-tools component semver-check` passes).

Probes run in this worktree (2026-11-30, wasmtime 49.0.7, wasm-tools 1.248.0):

1. **Variant case addition is not additive.** With the `domain-error` case
   appended to `wasm-error` and the package kept at 1.0.0,
   `wasm-tools component semver-check --prev camel:plugin/plugin@1.0.0
   --new camel:plugin/plugin@1.1.0` reports
   `type mismatch in instance export wasm-error: expected 4 cases, found 5`,
   and the prebuilt 1.0.0 guest
   `examples/wasm-bean-example/fixtures/text_utils.wasm` fails to instantiate:
   `component imports instance camel:plugin/host@1.0.0, but a matching
   implementation was not found in the linker`. The host is a producer of
   `wasm-error` (host functions return it), so a wider variant is not a
   subtype of the guest's expected four-case type. Rejected.
2. **Host function addition is additive.** `semver-check` on a minimal world
   with the extra `@since`-annotated `host` function passes, and the same
   prebuilt 1.0.0 guest runs green against the 1.1.0 host. Existing local
   prebuilt-1.0.0 canaries: `streaming_integration` and
   `producer_emission_test` (plugin), `bean_streaming_integration` and
   `return_stream_integration` (bean), `security_policy` (authorization
   policy). The source world has no prebuilt 1.0.0 guest in the repo — an
   accepted gap, recorded here.

No local test has a real guest calling `domain-error` (no wasm32-wasip2 build
in this worktree); tests 1, 2, 4 and 5 are mapping-level and test 3 uses the
core-WAT trap fixture from `tests/hardening.rs`. A CI wasm32-wasip2 guest
probe is filed as bd `rc-iqtf0` so the function-call wiring has an end-to-end
witness.

## Affected crates

- `camel-component-wasm`: WIT copies (3), `error.rs` (domain variant, codec,
  three mappers, two path wrappers), `host_functions.rs` (host-function impl
  in the plugin binding and the per-binding macro), `source_host.rs`,
  `bean.rs`, `runtime.rs`, tests.
- `camel-wit`: canonical WIT (4 files), package-version constants/tests,
  README/CONTEXT.
- `examples/*`: WIT copies (8 files, text sync only; fixtures stay 1.0.0 and
  are the compatibility canary).
- `docs/src/components/wasm.md`: one row for `WasmError::Domain` in the error
  table.
- `openspec/specs/wit-versioning`: MODIFIED version requirement + ADDED
  compatibility requirement.
- `openspec/specs/component-error-semantics`: ADDED error-mapping requirement.

No dependency, no new crate, no `camel-component-api` port, no HTTP seam
change.

## Architecture boundaries

Stays inside the Component layer (`camel-component-wasm`) and the Contract
layer (`camel-wit` WIT text). `camel-api`'s `Business` variant and
`business_status` are consumed, not modified; `camel-core`/`camel-processor`
business-error policy is reused unchanged.

## Alternatives considered

- **Variant case** (`domain-error` on `wasm-error`): rejected by the
  toolchain and the prebuilt-guest probe (above).
- **Dual-version bindings** (ship a legacy 1.0.0 package plus a 1.1.0 package,
  dispatch at runtime): satisfies the letter of the change but needs a second
  bindgen world per binding module plus version detection — outside this
  change's size envelope; a candidate split if typed variant payloads are ever
  required.
- **Host-state slot without the encoded value**: cannot reach
  `drain_guest_stream`, whose conversion is generic over `E: Into<CamelError>`
  with no store access.
- **Unstructured `processor-error` convention without a typed function**:
  rejected; the typed host function documents the contract and is the
  additive, semver-checked ABI surface.
- **Authorization-policy/security-policy `evaluate` domain errors**: out of
  scope; those paths map to `AuthError` by design and are not camel route
  errors.

## Spec ownership

Neither `wasm-sandbox-hardening` (sandbox limits/stdio/bind governance) nor
`component-error-semantics` (error counters) owns component error *mapping*.
`component-error-semantics` is the closest existing owner: it covers which
component failures count as errors versus breaker-neutral business failures,
and already carries a wasm-registry requirement. This change deltas it instead
of inventing a third spec. The version bump and the 1.0.0-guest compatibility
contract delta `wit-versioning`.
