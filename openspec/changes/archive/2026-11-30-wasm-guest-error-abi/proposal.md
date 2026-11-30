# Proposal: wasm-guest-error-abi

## Why

A WASM guest that returns an ordinary application error is reported as a trap
(bd `rc-1d1ix`, verified on `0.66.0` and still true on `main`). The WIT
`types.wasm-error` variant has no way to express a domain fault, so every guest
`Err` collapses into `WasmError::GuestPanic`, which `From<WasmError> for
CamelError` renders as `CamelError::ProcessorError` — HTTP 500, and a failure
class the retry and circuit-breaker machinery treats as infrastructure. The
guest's `code`, `kind` and `message` are destroyed, so a route cannot catch the
error by code/kind even though `CamelError::Business` (landed in `c0eb7053c`)
exists for exactly this.

## What Changes

- Add the host function
  `domain-error(code: string, kind: string, message: string) -> wasm-error` to
  the `host` interface (plugin, bean, authorization-policy worlds) and to
  `source-host` (source world). A guest raises the domain error by returning
  the yielded value. The `types.wasm-error` variant stays frozen: an added
  case is semver-incompatible with compiled guests (probe evidence in
  `design.md`).
- Add `WasmError::Domain { code, kind, message }`; the host function encodes
  the payload in a reserved `processor-error` string and the three mappers
  (`map_plugin_error`, `map_bean_error`, `map_source_error`) decode it into
  `CamelError::Business { code, kind, message, data: None }`.
- Bump the WIT package from `camel:plugin@1.0.0` to `@1.1.0` per ADR-0053
  (proven compatible addition), syncing canonical, host and example copies.
- Stop erasing the guest error before the mapper on the two paths that
  stringify it today: the bean `invoke` path and the streaming plugin path.
- Sync every WIT copy (canonical `camel-wit`, host copy, example copies) in the
  same change, per ADR-0053 rule 8, and delta `wit-versioning`.

Explicitly excluded: no new `camel-component-api` port, no guest crate outside
the workspace, no change to the HTTP reply seam (`pipeline_error_to_reply`),
no promotion of the `timeout` case, no new dependency.

## Acceptance criteria

- The five prescribed tests pass: `guest_domain_error_becomes_the_business_variant`,
  `guest_domain_error_code_and_kind_survive_the_boundary`,
  `guest_trap_still_becomes_a_processor_error`,
  `guest_timeout_keeps_its_current_mapping`, `domain_error_never_answers_2xx`.
- A guest domain error becomes `CamelError::Business` with `data: None` and
  the guest's `code`/`kind` preserved; it is not a trap and is not redelivered
  by the declarative error handler.
- A real trap (wasmtime trap, guest panic, epoch timeout, OOM) still maps to
  `WasmError::GuestPanic` → `CamelError::ProcessorError`; the WIT `timeout`
  case still maps to `GuestPanic("guest timeout")`.
- `business_status` resolves every business code/kind to a 400-599 status; the
  new path never answers 2xx.
- A prebuilt guest compiled against the 1.0.0 four-case ABI still instantiates
  and runs against the 1.1.0 host (compatibility probe recorded in
  `design.md`; it is the existing bean fixture test).
- `openspec validate`, the four clippy legs, `cargo test -p
  camel-component-wasm`, `cargo test --workspace --lib`, `bash
  scripts/gates-local.sh` all pass.

## Risk budget

Acceptable: a new typed host function and a new `WasmError` variant (additive,
semver-checked, no existing caller changes behaviour), edits to all 15 WIT
files (4 canonical, 3 host copies, 8 example copies).

Out of bounds: changing the frozen `wasm-error` variant (adding a case
included), changing the `timeout` mapping, touching the HTTP seam, a WIT
package major bump that would break existing compiled guests, any new
dependency, any crate outside
`crates/components/camel-component-wasm` + `crates/camel-wit` + WIT text copies
in `examples/`. If the compatibility probe fails, stop and park with a proposed
split rather than growing the change.
