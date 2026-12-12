# Design: builder-error-handler-binding

## Approach

Mission 710's hypothesis (builder drops the route-level handler) was probed
FIRST and disproven. The behavioral probes ran once in the worktree before
any artifact was blessed (scratch test, deleted after recording):

- **Probe A** — builder route (`direct` consumer), failing step
  (`TypeConversionFailed`), `.error_handler(dead_letter_channel("mock:dlc"))`:
  DLC received 1 exchange. **Binding works on the builder surface.**
- **Probe B** — same shape with `log_only().on_exception(match
  TypeConversionFailed).build()`: the record
  "Exchange failed with no error handler configured" (ERROR,
  `camel_processor::error_handler`) fires once; the error still propagates
  to the caller (`send` returns `Err`), identical to the no-handler case.
- **Probe C** — same shape with NO handler: the string never fires; the
  default is the consumer's own record ("direct consumer pipeline error",
  `camel_component_direct`).

### The actual defect

`send_to_handler`'s `None` arm
(`crates/camel-processor/src/error_handler.rs:1028`) logs
"Exchange failed with no error handler configured". Every caller of
`send_to_handler` (step dealer, boundary dealer, `forward_or_propagate`,
shared with `do_try` arms) lives inside dealer machinery constructed ONLY
when a handler IS configured and resolved (`resolve_error_handler` →
`DefaultRouteErrorHandler` → `RouteChannelService`). The `None` producer
means "the configured handler's policy chain produced no delegate for this
error" — e.g. `log_only()` (no DLC, no `handled_by`), matched clause with
default Propagate disposition, or no matched clause with no DLC. The record
text is a fossil that today reads as a binding failure.

**Fix at the report site, not the example:** replace the message with a
truthful one —
`"Exchange failed; the configured error handler has no delegate for this error"` —
keeping the ERROR level, the structured `error = ?exchange.error` field, and
the business-error suppression guard above it byte-identical. Dispositions,
outcomes, retry, DLC dispatch, `use_original_message`: unchanged.

### Three-surface comparison (deliverable 2)

All three authoring surfaces converge on ONE binding point — by
construction, not by patch:

1. **Builder**: `RouteBuilder::error_handler` (builder lib.rs:684) →
   `build()` → `RouteDefinition::with_error_handler` (route_definition.rs:920).
2. **Canonical**: `RouteDefinition::with_error_handler` directly (same fn).
3. **Declarative YAML**: parser lowers `error_handler:` into the same
   `RouteDefinition.error_handler` field.

All three then go through `add_route_definition` → `add_route` →
`build_managed_route` (destructures `error_handler`,
`eh_config = error_handler.or_else(global)`) → `build_eh_config_pipeline`
(`Some` ⇒ `RouteChannelService` + `resolve_error_handler`; `None` ⇒ Tower
layers, the "old path" branch at route_compiler_ext.rs:289). No surface
drops or duplicates the handler; a second binding mechanism is neither
needed nor permitted. The hot-reload compile path reads `def.error_handler`
at route_compiler_ext.rs:801 identically.

### Test placement

`crates/camel-test/tests/error_handler_binding_test.rs` — the log-capture +
`CamelTestContext` harness already supports builder routes
(`h.add_route(builder_definition)`), canonical routes, YAML routes, mock DLC
sinks and fmt-json capture (pattern: `business_error_policy_test.rs`).
Name the tests `builder_dlc`, `canonical_dlc`, `yaml_dlc`,
`log_only_dispatch_record`, and `no_handler_default_record`. Use isolated
contexts without global handlers. Send one exchange after consumer
registration. For YAML, send `Body::Empty` to `convert_body_to: xml`. Assert
one DLC receipt with `TypeConversionFailed` in each DLC test. For log-only,
match the exact message on `camel_processor::error_handler` at ERROR, assert
its `error` field identifies the injected failure, and assert the unchanged
caller error. Run existing declarative and business tests separately.
Capture the log-only failure before changing production code.

## Affected crates

- `camel-processor`: one log-record text change in `send_to_handler`.
- `camel-test`: new integration test file (local, no infra).
- `camel-core`, `camel-builder`, `camel-api`, `examples/*`: untouched.

## Architecture boundaries

Runtime/DSL/Components split respected: the change touches only the
error-dispatch observability record inside `camel-processor` (Services
layer). No new public surface, no port, no adapter, no cross-crate
behavior change. Hexagonal boundary tests stay green.

## Alternatives considered

- **Bind a second mechanism at the builder** (mission 710's implied fix):
  rejected — probes prove binding works; a second mechanism would violate
  single-source binding and the reviewer refuses it.
- **Fix the example** (switch `log_only()` for a DLC): rejected by the
  order; the example's config is legitimate.
- **Demote the producer-less record to WARN/DEBUG**: rejected — changes
  observable severity semantics; the failure is real and unabsorbed, ERROR
  stays. Only the false text changes.
- **Pass "handler configured" context into `send_to_handler`**: rejected —
  every existing caller already implies a configured handler; an extra
  parameter would encode what the call graph already proves.

## Phases

Omitted — single-phase change.
