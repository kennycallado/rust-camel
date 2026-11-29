# Proposal: carry-primary-hooks

## Why

`CamelError::WithCleanup` (the cleanup-context carry, bd rc-ngk4e) is a
transparent wrapper: its `primary` field is the failure that stopped the route
and every classifier must resolve it through `primary()`. Two hooks still match
the outer shape, so a carry loses the real failure:

- `DefaultRouteErrorHandler::retry_step` (`crates/camel-processor`) synthesises
  a bare `CamelError::ConsumerStopping` at its dispatch-cancelled hooks. A carry
  over a technical primary (for example `ProcessorError`) reaches those hooks —
  the post-invoke short-circuit deliberately lets a non-graceful primary
  through, and `is_business` does not catch it — and comes back as a bare stop,
  losing the real primary and the cleanup context (bd `rc-ddw4c`). A carried
  graceful stop with no live dispatch marker is also redelivered, both as the
  initial error and when a retry attempt returns it.
- `project_failure` (`crates/components/camel-component-mcp/src/consumer.rs`)
  matches `CamelError::Business` directly, so a carry-wrapped business error
  collapses to `{"error":"Internal Server Error"}` instead of the ADR-0097
  envelope (bd `rc-6vsyd`).

The same defect class was fixed for the route-compiler post-invoke branch at
`a173ce5d9` (bd `rc-bwvyt`); these are the remaining reachable sites.

## What changes

- `retry_step` resolves a carry through `primary()`: a carried
  `ConsumerStopping` is never redelivered (as the initial error or from a retry
  attempt) and is returned with its cleanup context intact; a carried
  non-stop error follows the ordinary retry / business rule. Bare errors keep
  their existing behaviour exactly.
- The dispatch-cancelled hooks preserve an incoming carry instead of replacing
  it with a fresh `ConsumerStopping`.
- MCP tool/resource failure projection resolves the primary before selecting
  the business envelope, keeping `message`/`data` log-only.
- The audit's one additional reachable site,
  `camel_component_seda::is_direct_startup_race`, resolves the primary before
  classifying an endpoint-creation race.
- A workspace-wide audit of `CamelError` shape matches, with a ruling per site
  (fixed or unreachable), recorded as the design's audit table.
- Spec deltas: `error-taxonomy` (hooks classify a carry on its primary) and
  `mcp-component` (projection reads the primary).

Explicitly excluded: no new `CamelError` variant, no new public API, no
behaviour change for bare errors, no new dependency, no archived-spec edit.
bd: `rc-ddw4c`, `rc-6vsyd` (both discovered from `rc-bwvyt`).

## Acceptance criteria

- `retry_step_does_not_retry_a_carried_graceful_stop`,
  `retry_step_does_not_redeliver_a_carried_graceful_stop_from_an_attempt` and
  `retry_step_still_retries_a_carried_business_error` pass in
  `camel-processor`.
- `mcp_projects_a_carried_business_error_as_the_business_envelope` and
  `mcp_projects_a_bare_business_error_unchanged` pass in
  `camel-component-mcp`; `is_direct_startup_race_sees_the_primary_of_a_carry`
  passes in `camel-component-seda`.
- Every audited `CamelError` shape-match site has a ruling: fixed, or
  justified unreachable with a reason (design table).
- `openspec validate carry-primary-hooks --type change` passes; the AGENTS.md
  gate registry and the conductor's local additions pass.

## Risk budget

Behaviour risk is confined to carries: the graceful-stop rule is scoped to
`WithCleanup` inputs and the MCP/seda changes only unwrap the wrapper before
the same match, so a bare error takes the identical branch. Accepted risk: a
carry over a non-stop technical primary under a cancelled dispatch is returned
to the handler path instead of being reported as a stop — that is the point of
the fix and follows the async-lifecycle-correctness contract ("a carry whose
primary is not a graceful stop SHALL follow the ordinary retry/error-handler
path"). That path is not new for bare errors either: a bare non-stop error
with no matching retry policy already reaches `handle_step` today. Out of
bounds: changing bare-error retry behaviour, touching the carry's shape, or
adding a public helper.
