# Tasks: wasm-guest-error-abi

Single delivery phase. The WIT `types.wasm-error` variant is frozen; the
domain-error ABI is the additive `host.domain-error` / `source-host.domain-error`
function at package `camel:plugin@1.1.0`.

## camel-component-wasm — WIT

### Task 1.1: Add the domain-error host function and bump the host WIT copies to 1.1.0

**Files:**
- `crates/components/camel-component-wasm/wit/camel-plugin.wit` (modified)
- `crates/components/camel-component-wasm/wit/camel-bean.wit` (modified)
- `crates/components/camel-component-wasm/wit/camel-source.wit` (modified)

**Steps:**
1. In all three files change `package camel:plugin@1.0.0;` to
   `package camel:plugin@1.1.0;`.
2. In `camel-plugin.wit` `interface host`, after `host-load`, add:

   ```wit
   /// Report a domain (application) error for the current invocation.
   ///
   /// The guest calls this and returns the yielded `wasm-error` value unchanged
   /// from the world's exported function. The host decodes the payload at the
   /// mapping boundary, so the guest's `code`, `kind` and `message` become a
   /// business error instead of a trap. This function is an additive ABI change
   /// (proven semver-compatible); real traps remain traps. The payload is
   /// guest-authored data and carries no authority.
   @since(version = 1.1.0)
   domain-error: func(code: string, kind: string, message: string) -> wasm-error;
   ```

3. Keep `variant wasm-error` at exactly four cases (`processor-error`,
   `type-conversion`, `io`, `timeout`). Add the comment that the variant is
   frozen because an added case is semver-incompatible (`wasm-tools component
   semver-check` -> "expected 4 cases, found 5") and breaks compiled guests.
4. In `camel-source.wit` `interface source-host`, after `is-cancelled`, add the
   same `@since(version = 1.1.0)` `domain-error` function. Its doc comment says
   a source guest resolves a submitted stream's terminal future with the
   yielded value, and that `configure`/`run` failures keep their existing
   processor-error mapping.
5. In `camel-bean.wit` only the package line changes; `host` is shared from
   `camel-plugin.wit`.

**Tests:**
- `camel-wit` package declaration test (run in Task 1.6): all host copies
  declare `package camel:plugin@1.1.0`.
- `cargo check -p camel-component-wasm`: setup = the three files above;
  action = compile the crate with regenerated bindings; assert = exit 0 and
  no match error on `domain_error`.
- `wasm-tools component semver-check --prev camel:plugin/plugin@1.0.0 --new
  camel:plugin/plugin@1.1.0 <wit-dir>`: setup = old 1.0.0 WIT as a dep and the
  new 1.1.0 files as root; action = run the checker; assert = exit 0 (the
  minimal-world probe in `design.md` already proved the shape; this run guards
  the real files, and is skipped if the CLI lacks component-model-async
  support, recording the skip).

**Acceptance:**
- `cargo check -p camel-component-wasm --all-targets` exits 0.
- `rg -c "package camel:plugin@1.1.0" crates/components/camel-component-wasm/wit/`
  returns 3.
- Sed the `variant wasm-error { ... }` block of
  `crates/components/camel-component-wasm/wit/camel-plugin.wit` and confirm it
  contains exactly the four frozen cases (`processor-error`,
  `type-conversion`, `io`, `timeout`) and no `domain-error` case.

- [x] 1.1

## camel-component-wasm — error core

### Task 1.2: Add WasmError::Domain, the reserved payload codec, and decode it in all three mappers

**Files:**
- `crates/components/camel-component-wasm/src/error.rs` (modified)

**Steps:**
1. Add variant:

   ```rust
   #[error("WASM guest domain error {code} ({kind})")]
   Domain { code: String, kind: String, message: String },
   ```

   `Display` intentionally omits `message` (log-only diagnostics), matching
   `CamelError::Business`.
2. Extend `From<WasmError> for CamelError`:

   ```rust
   WasmError::Domain { code, kind, message } => CamelError::Business {
       code: code.clone(),
       kind: kind.clone(),
       message: message.clone(),
       data: None,
   },
   ```

3. Add the codec, both functions in `error.rs`:

   ```rust
   const DOMAIN_ERROR_PREFIX: &str = "camel.domain-error/v1:";
   pub fn encode_domain_error(code: &str, kind: &str, message: &str) -> String
   fn decode_domain_error(payload: &str) -> Option<WasmError>
   ```

   `encode_domain_error` formats `{prefix}{json}` with
   `serde_json::json!({"code","kind","message"})`. `decode` strips the prefix,
   parses the three string fields, returns `None` on any failure, and returns
   `None` when `code.trim().is_empty()` or `kind.trim().is_empty()` (Business
   requires non-blank code/kind).
4. In `map_plugin_error`, `map_bean_error`, `map_source_error`, change the
   `ProcessorError(s)` arm to
   `decode_domain_error(&s).unwrap_or(WasmError::GuestPanic(s))`. All other
   arms are untouched (`timeout` stays `GuestPanic("guest timeout")`).
5. Add the two path wrappers used by Task 1.4:

   ```rust
   pub fn map_bean_guest_error(
       wasm_err: crate::bean_bindings::camel::plugin::types::WasmError,
       method: &str,
   ) -> WasmError
   pub fn map_plugin_guest_error(
       wasm_err: crate::bindings::camel::plugin::types::WasmError,
   ) -> WasmError
   ```

   Each returns `WasmError::Domain` only when `ProcessorError(s)` decodes;
   otherwise it returns the historical
   `GuestPanic(format!("bean method '{method}' trapped: {err}"))` or
   `GuestPanic(format!("plugin process trapped: {err}"))`.
6. Update the module doc and the existing tests' expectations if any assert
   exhaustiveness over `WasmError`.

**Tests:**
- `domain_codec_roundtrip`: setup = `encode_domain_error("ORDER_NOT_FOUND",
  "not-found", "m")`; action = feed the string to `decode_domain_error`
  through `map_plugin_error(ProcessorError(s))`; assert = `Domain` with the
  three fields.
- `domain_codec_rejects_malformed_payloads`: setup = `present()` values with
  (a) bad JSON, (b) missing `message`, (c) blank `code`, (d) blank `kind`;
  action = `map_plugin_error(ProcessorError(payload))`; assert = each is
  `GuestPanic`, never `Domain`.
- `wasm_error_domain_maps_to_business`: setup = `WasmError::Domain { code:
  "ORDER_NOT_FOUND", kind: "not-found", message: "m" }`; action =
  `CamelError::from`; assert = `matches!(Business { data: None, .. })` and
  `format!("{camel:?}").contains("data: None")` and does not contain `"Some("`.

**Acceptance:**
- `cargo test -p camel-component-wasm --lib` passes.
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0.
- No `unwrap()` added outside tests (`cargo xtask lint-unwrap`).

- [x] 1.2

## camel-component-wasm — host functions

### Task 1.3: Implement the domain-error host function in every binding module

**Files:**
- `crates/components/camel-component-wasm/src/host_functions.rs` (modified)
- `crates/components/camel-component-wasm/src/source_host.rs` (modified)

**Steps:**
1. In the `impl_host_for_binding!` macro, after the `host_load` impl, add:

   ```rust
   fn domain_error(
       _store: Access<'_, WasmHostState, wasmtime::component::HasSelf<WasmHostState>>,
       code: String, kind: String, message: String,
   ) -> crate::$bindings_mod::camel::plugin::types::WasmError {
       crate::$bindings_mod::camel::plugin::types::WasmError::ProcessorError(
           crate::error::encode_domain_error(&code, &kind, &message),
       )
   }
   ```

   This covers the `bean_bindings`, `security_policy_bindings` and
   `plugin`-shaped modules generated by the macro.
2. Add the same `domain_error` to the hand-written
   `impl host::HostWithStore<WasmHostState> for HasSelf<WasmHostState>` block
   (the plugin bindings are not generated by the macro).
3. In `source_host.rs`, add `fn domain_error(&mut self, code, kind, message) ->
   SourceWasmError` to `impl source_host::Host for SourceHostState`, returning
   `SourceWasmError::ProcessorError(encode_domain_error(...))`.
4. Leave `map_plugin_wasm_error_to` / `FromWasmErrorVariant` untouched: the
   host never originates a domain payload.

**Tests:**
- `cargo check -p camel-component-wasm --all-targets`: asserts every generated
  `HostWithStore`/`Host` impl is complete.
- `domain_host_function_encodes_the_payload` (in the `#[cfg(test)]` module of
  `src/error.rs`, run with
  `cargo test -p camel-component-wasm --lib domain_host_function_encodes_the_payload`):
  setup = call the encoder exactly as the three impls do; action = pass the
  result through `map_bean_guest_error` and `map_plugin_guest_error`; assert =
  both yield `Domain` (the function bodies are one line around the tested
  encoder; the `Access` parameter cannot be constructed in a unit test).

**Acceptance:**
- `cargo check -p camel-component-wasm --all-targets` exits 0.
- `rg "fn domain_error" crates/components/camel-component-wasm/src/`
  returns 3 sites (macro, plugin impl, source impl).

- [x] 1.3

## camel-component-wasm — path wiring

### Task 1.4: Keep the guest error class on the bean and streaming plugin paths

**Files:**
- `crates/components/camel-component-wasm/src/bean.rs` (modified)
- `crates/components/camel-component-wasm/src/runtime.rs` (modified)

**Steps:**
1. In `bean.rs`, change the `run_concurrent` closure to
   `async |accessor| -> Result<(), WasmError>`.
2. Clone the method name before `call_invoke` consumes it
   (`let method_ctx = method_for_drain.clone();`). Map every host-side
   wasmtime error inside the block with
   `WasmError::GuestPanic(format!("bean method '{method_ctx}' trapped: {e}"))`
   (the `assemble_stream_body_bean` call, the `call_invoke` trappable `?`, and
   the "stream body already consumed" return).
3. Replace the guest-error branch
   `wasmtime::Error::msg(format!("{e}"))` with
   `return Err(crate::error::map_bean_guest_error(e, &method_ctx));`.
4. Change `peel_concurrent`'s inner closure to `|e| e` (the block already
   produces crate `WasmError`); keep the outer `classify_error` closure.
5. In `runtime.rs` `process_streaming_exchange`, apply the same restructure:
   closure returns `Result<(), WasmError>`; hoist
   `let trap_ctx = |e: wasmtime::Error| WasmError::GuestPanic(format!("plugin process trapped: {e}"));`;
   use it for `assemble_stream_body`, the `call_process` trappable `?`, and the
   stream-consumed return; map the `exchange_to_wasm_with_body` error to
   `GuestPanic("plugin process trapped: {e}")`; replace the guest-error branch
   with `map_plugin_guest_error(e)`; inner peel closure `|e| e`.
6. Do not change `call_process` (non-streaming): it already carries the WIT
   error to `map_plugin_error`.

**Tests:**
- `bean_streaming_propagates_guest_error` (existing): setup = prebuilt 1.0.0
  `text_utils.wasm`; action = call the `fail` method; assert = the error
  string still contains the guest's "failure" message (historical rendering
  preserved).
- `streaming_mid_stream_error_propagates` (existing): setup = prebuilt plugin
  guest; action = fail mid-stream; assert = the same error class as before
  (`ProcessorError`).
- `map_bean_guest_error_keeps_historical_rendering` (in the `#[cfg(test)]`
  module of `src/error.rs`, run with
  `cargo test -p camel-component-wasm --lib map_bean_guest_error_keeps_historical_rendering`):
  setup = `ProcessorError("plain failure")`; action =
  `map_bean_guest_error(e, "fail")`; assert = exactly
  `GuestPanic("bean method 'fail' trapped: plain failure")`, not
  `TypeConversion`/`Io`.

**Acceptance:**
- `cargo test -p camel-component-wasm --test bean_streaming_integration`
  passes 6/6.
- `cargo test -p camel-component-wasm --test streaming_integration`
  passes 9/9.
- `rg "wasmtime::Error::msg\(format!" crates/components/camel-component-wasm/src/bean.rs crates/components/camel-component-wasm/src/runtime.rs`
  returns 0 hits for guest-error sites.

- [x] 1.4

## camel-component-wasm — tests

### Task 1.5: Add the prescribed error-ABI integration tests

**Files:**
- `crates/components/camel-component-wasm/tests/error_abi.rs` (new)

**Steps:**
1. Import `camel_component_wasm::error::{encode_domain_error, map_bean_error,
   map_bean_guest_error, map_plugin_error, map_plugin_guest_error,
   map_source_error}`, the three WIT `WasmError` namespaces, and
   `camel_api::{CamelError, business_status, is_mapped_status}`.
2. Write the six tests below. For the three mappers, build the WIT value as
   `WasmError::ProcessorError(encode_domain_error(code, kind, message))`.
3. For the trap test use an inline `wat::parse_str` core module with an
   exported `run` that executes `unreachable`, exactly as `tests/hardening.rs`
   does; downcast the call error to `wasmtime::Trap`, run
   `WasmError::classify_trap`, and assert `TrapReason::Unreachable`.

**Tests:**
- `guest_domain_error_becomes_the_business_variant`: setup = encoded payload
  in the plugin, bean and source WIT error types; action = map each through
  `map_plugin_error`, `map_bean_error`, `map_source_error` and through the two
  path wrappers `map_plugin_guest_error` / `map_bean_guest_error`, then
  convert via `CamelError::from`; assert = each is
  `CamelError::Business { data: None, .. }` (never `ProcessorError`).
- `guest_domain_error_code_and_kind_survive_the_boundary`: setup = code
  `ORDER_NOT_FOUND`, kind `not-found`, message `lookup failed`, all three
  mappers; action = map + convert; assert = `code`/`kind`/`message` equal the
  guest values, `data` is `None`, and `format!("{camel:?}")` contains
  `data: None` and no `Some(`.
- `guest_trap_still_becomes_a_processor_error`: setup = inline WAT
  `(module (func (export "run") (unreachable)))`; action = instantiate and
  call, classify the trap, build `WasmError::Trap { plugin: "p", reason }` and
  convert; assert = `TrapReason::Unreachable` and
  `matches!(CamelError::ProcessorError(_))`, not `Business`.
- `guest_timeout_keeps_its_current_mapping`: setup =
  `plugin::WasmError::Timeout`; action = `map_plugin_error` + `CamelError::from`;
  assert = `WasmError::GuestPanic("guest timeout")` and `ProcessorError`, not
  `Business`.
- `domain_error_never_answers_2xx`: setup = the decoded business error's
  `code`/`kind` plus the five built-in kinds (`invalid-argument`, `forbidden`,
  `not-found`, `conflict`, `failed`) and an unknown kind; action =
  `business_status(None, code, kind)`; assert = `is_mapped_status(status)`,
  `status >= 400`, and `!(200..300).contains(&status)` for every case.
- `guest_domain_error_malformed_payload_keeps_path_mapping`: setup = payloads
  (a) `camel.domain-error/v1:not-json`, (b)
  `camel.domain-error/v1:{"code":"X","kind":"k"}` (missing message), (c) blank
  code, (d) blank kind; action = `map_plugin_error`, `map_plugin_guest_error`
  and `map_bean_guest_error` on each; assert = all yield `GuestPanic` (the
  bean wrapper keeps `bean method '<m>' trapped:`), never `Domain`/`Business`.

**Acceptance:**
- `cargo test -p camel-component-wasm --test error_abi` passes 6/6.
- `cargo fmt --check --all` exits 0 for the new file.
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0.

- [x] 1.5

## camel-wit + examples + docs

### Task 1.6: Sync the canonical and example WIT copies and document the new variant

**Files:**
- `crates/camel-wit/wit/camel-plugin.wit` (modified)
- `crates/camel-wit/wit/camel-bean.wit` (modified)
- `crates/camel-wit/wit/camel-source.wit` (modified)
- `crates/camel-wit/wit/camel-all.wit` (modified)
- `crates/camel-wit/src/lib.rs` (modified)
- `crates/camel-wit/README.md` (modified)
- `crates/camel-wit/CONTEXT.md` (modified)
- `examples/security-wasm-policy/guest/wit/camel-plugin.wit` (modified)
- `examples/security-wasm-policy/guest-init-check/wit/camel-plugin.wit` (modified)
- `examples/wasm-bean-example/wit/camel-plugin.wit` (modified)
- `examples/wasm-bean-example/wit/camel-bean.wit` (modified)
- `examples/wasm-example/guest/wit/camel-plugin.wit` (modified)
- `examples/wasm-source-webhook/wit/camel-plugin.wit` (modified)
- `examples/wasm-source-webhook/wit/camel-source.wit` (modified)
- `examples/wasm-streaming-plugin/guest/wit/camel-plugin.wit` (modified)
- `docs/src/components/wasm.md` (modified)

**Steps:**
1. Copy the three host-copy WIT files over their canonical counterparts in
   `crates/camel-wit/wit/` (they are byte-identical before the change and the
   comparison test requires equality after it).
2. Apply the same package-string bump, frozen-variant comment and
   `domain-error` function to `camel-all.wit` (merged document: `host` after
   `host-load`, `source-host` after `is-cancelled`).
3. Copy the canonical `camel-plugin.wit`, `camel-bean.wit` and
   `camel-source.wit` over the same-named example copies listed above (all
   eight were byte-identical to the canonical files before the change).
4. In `crates/camel-wit/src/lib.rs` change the four
   `contains("package camel:plugin@1.0.0")` assertions to `@1.1.0` and the
   module doc/comment mention.
5. In `crates/camel-wit/README.md` and `CONTEXT.md` change the
   current-package references from 1.0.0 to 1.1.0 (leave ADR text and archived
   changes untouched; `CONTEXT-MAP.md:101` describes ADR-0053 history and keeps
   1.0.0).
6. In `docs/src/components/wasm.md` add a row to the `WasmError` table:
   `WasmError::Domain` — guest domain error raised through
   `host.domain-error`; maps to `CamelError::Business` (not a trap).

**Tests:**
- `test_host_wit_matches_canonical` (existing): setup = canonical and host
  copies; action = `cargo test -p camel-wit`; assert = all three files equal.
- `test_wit_constants_contain_package_declaration` (existing): assert = the
  four embedded strings contain `package camel:plugin@1.1.0`.
- Version-count check: setup = the tree; action =
  `rg -l "package camel:plugin@1.1.0" --glob '*.wit'`; assert = 15 files.
- Stale-version check: action =
  `rg -l "package camel:plugin@1.0.0" --glob '*.wit' --glob '!openspec/changes/archive/**'`;
  assert = 0 files.

**Acceptance:**
- `cargo test -p camel-wit` passes.
- `cargo check -p camel-component-wasm --all-targets` exits 0.
- `rg "camel:plugin@1.0.0" crates/camel-wit/` returns only ADR/historical
  references, no live package declaration (`CONTEXT-MAP.md:101` keeps its
  ADR-0053 reference).
- `cd docs && mdbook build && mdbook test` exit 0.

- [x] 1.6

## Verification

### Task 1.7: Run the change's verification sweep

**Files:**
- none (verification only; record results in the task's report)

**Steps:**
1. Run the crate lane: `cargo test -p camel-component-wasm`.
2. Run the compatibility canaries explicitly:
   `cargo test -p camel-component-wasm --test bean_streaming_integration`,
   `--test streaming_integration`, `--test producer_emission_test`,
   `--test return_stream_integration`, `--test security_policy`.
3. Run the no-retry guarantee and the breaker half of the same spec
   scenario:
   `cargo test -p camel-processor error_handler` (includes
   `retry_step_still_retries_a_carried_business_error`, which asserts
   "business errors are never redelivered") and
   `cargo test -p camel-processor circuit_breaker` (includes
   `business_under_a_carry_is_breaker_neutral`, which asserts the breaker is
   neutral to business failures).
4. Run `cargo test -p camel-wit`, `cargo fmt --check --all`,
   `cargo clippy -p camel-component-wasm --all-targets -- -D warnings`,
   `cargo xtask lint-unwrap`, and
   `openspec validate wasm-guest-error-abi --type change --json`.
5. Record every command and its exit code in the task report; the conductor
   re-runs the full gate registry from `AGENTS.md` at STAGE 4.
6. Record the source-world compatibility gap: the repository has no prebuilt
   1.0.0 source-world guest, so `source@1.0.0` linking is covered by the
   semver rule and the source suites only, not by a compiled 1.0.0 fixture.
7. Record bd `rc-iqtf0`: the end-to-end wasm32-wasip2 guest probe that
   actually calls `domain-error` is CI-owned and deferred.

**Tests:**
- All commands above are the executable checks; expected exit code 0.
- If `producer_emission_test` requires a fixture not present locally, record
  it as an explicit skip with the reason (do not silently pass).

**Acceptance:**
- Every listed command exits 0 or has a recorded, justified skip.
- No new `#[ignore]` test is introduced by this change.

- [x] 1.7

## Spec coverage

| Spec requirement / scenario | Owning task |
|---|---|
| Domain error becomes Business (`component-error-semantics`) | 1.2, 1.5 |
| Domain error survives a guest stream terminal | 1.2 (`map_source_error`), 1.5 (source mapper case) |
| Code and kind survive the boundary | 1.2, 1.5 |
| Malformed/blank payload falls back | 1.2, 1.5 |
| Non-domain guest errors keep their path mapping | 1.4, 1.5 |
| Lifecycle calls keep their mapping | 1.4 (no wiring change for init/configure/run), 1.7 (source suites) |
| Domain errors not retried by default | 1.5 (Business variant), 1.7 (`camel-processor` no-redelivery + breaker-neutral tests) |
| Business error never answers 2xx | 1.5 |
| Debug does not disclose business data | 1.2, 1.5 |
| Traps remain processor errors | 1.2, 1.4, 1.5 |
| Guest timeout keeps its current mapping | 1.2, 1.5 |
| 1.0.0 guests link on the 1.1.0 host (`wit-versioning`) | 1.1, 1.6, 1.7 (canaries; source-world gap and bd `rc-iqtf0` recorded) |
| Four-case variant unchanged | 1.1, 1.6 |
| Package version 1.1.0 in all 15 WIT files | 1.1, 1.6 |
