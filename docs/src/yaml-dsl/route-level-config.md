# Route-level config
These objects attach to a route. See [Route structure](route-structure.md) for
where each one goes.

## Error handler config
| Field | Type | Required | Default | Description |
|---|---|---|---|---|
| `dead_letter_channel` | string | no | — | DLC endpoint URI |
| `retry` | object | no | — | Redelivery policy |
| `on_exceptions` | list | no | — | Per-exception clauses |
| `use_original_message` | bool | no | `false` | Use original message in DLC |

## Redelivery policy
| Field | Type | Required | Default | Description |
|---|---|---|---|---|
| `max_attempts` | integer | yes | — | Max retry attempts (must be greater than 0; a value of 0 fails validation) |
| `initial_delay_ms` | integer | no | `100` | Initial delay in ms |
| `multiplier` | float | no | `2.0` | Backoff multiplier |
| `max_delay_ms` | integer | no | `10000` | Max delay in ms |
| `jitter_factor` | float | no | `0.0` | Jitter factor (0.0-1.0) |

The retry block carries redelivery parameters only. It rejects unknown
fields. `handled_by` is not a retry field; it lives on the clause.

Retry runs `max_attempts` retries after the initial attempt whether or not
`dead_letter_channel` is configured. When retries are exhausted, the exchange
is delivered once to the dead-letter channel or the clause handler, if
configured. The error still propagates unless the matched clause sets
`handled: true` (or `continued: true`). If the delivery itself fails, the
original error propagates.

## OnException clause
| Field | Type | Required | Description |
|---|---|---|---|
| `code` | string | no | Restricts the clause to a business error whose `code` equals this value |
| `kind` | string | no | Error variant name to match |
| `message_contains` | string | no | Substring match on error message |
| `status_range` | string | no | Inclusive HTTP status range `"LO-HI"` or single status (`"503"`); matches only `HttpOperationFailed` in range (100-599, rejected at load otherwise) |
| `retry` | object | no | Per-clause redelivery policy |
| `steps` | list | no | Handler steps |
| `handled` | bool | no | Absorb the error |
| `continued` | bool | no | Clear error and continue the pipeline |
| `handled_by` | string | no | Delegate endpoint URI. Runs after retries are exhausted |

`retry` and `handled_by` compose: the failing step is retried first, and
the delegate runs once retries are exhausted. A clause without its own
`retry` block inherits the route-level `retry` block entirely
(no field-wise merge). With no `retry` block in the clause and no route-level
`retry` block, the step runs once and then delegates; no `CamelRedelivered`
header is set.
`handled_by` without `handled` or `continued` is a tap: the delegate
receives the failed exchange, and the original error propagates.

Two clause shapes are load errors:

- `handled_by` inside the `retry` block. Unknown fields are rejected, so
  the legacy `retry: {handled_by: ...}` layout fails to load. Use
  `dead_letter_channel` for a route-level catch-all delegate.
- `steps` and `handled_by` on one clause. Loading fails with the typed
  `ConfigValidationError::OnExceptionStepsHandledByConflict`.

## Circuit breaker config
| Field | Type | Required | Default | Description |
|---|---|---|---|---|
| `failure_threshold` | integer | no | `5` | Failures before opening |
| `open_duration_ms` | integer | no | `30000` | Duration in the open state |
| `fallback` | list | no | — | Sub-pipeline executed while the circuit is open |

The `fallback` list holds a sub-pipeline of steps. The breaker runs it instead of
rejecting the exchange while the circuit is open. See
[Circuit breaker](route-structure.md#circuit-breaker) for the full surface.

## Security policy config
Choose exactly one form: `roles`, `scopes`, `ref`, `wasm`, or `permission`.

| Field | Type | Required | Description |
|---|---|---|---|
| `roles` | list | no | Required roles |
| `scopes` | list | no | Required scopes |
| `all_required` | bool | no | All roles/scopes required |
| `audiences` | list | no | Accepted audience values. See [Authentication and authorization](../services/auth.md). |
| `credential_sources` | list | no | Where the credential is read from. Same forms as route-level `credential_sources`. |
| `provider` | string | no | Auth provider selection |
| `ref` | string | no | Reference to a policy |
| `wasm` | string | no | WASM policy source |
| `config` | map | no | Policy-specific config |
| `permission` | object | no | Permission-based policy |

Per-transport `credential_sources` restrictions are rejected at route
load: `ws:` and `mcp:` reject `query_param`; `grpc:` rejects `query_param`
and `cookie`; `http:` and `wasm:` source routes with an HTTP listener accept all four. On
server-mode `ws:`/`wss:` paths an `Authorized` plan evaluates its policy
once at the upgrade handshake against an empty-body admission Exchange; a
`roles` or `scopes` denial returns `403` at the upgrade (`Authenticated`
and `Public` plans do not evaluate policy at upgrade).

## Trace config
| Field | Type | Required | Description |
|---|---|---|---|
| `trace.attributes` | map | no | Static operator config: literal key/value pairs validated at route load and stored on the route definition |

`trace` accepts only the `attributes` key. Unknown keys (`name`, `scope`,
`events`, and any other field) fail at load. The `attributes` map holds
static operator config, not runtime data: entries are validated at route
load and stored on the route definition. This change does not yet attach
them to spans (root-span attachment is Follow-up B).

Keys use a lowercase dotted grammar. Each dot-separated segment matches
`[a-z][a-z0-9_-]*`, the key has at least two segments, and it is at most
64 characters. Values are scalars: string, boolean, or number. String
values are at most 256 characters. A route declares at most 16 entries.

These keys are reserved for runtime and span-owned metadata and are
rejected in `trace.attributes`: `messaging.system`, `route_id`,
`correlation_id`, `step_index`, `duration_ms`,
`camel.expression.class`, `camel.expression.position`, and any key under
`exception.`.

`${env:NAME}` placeholders expand before validation runs. A string value
that still contains `${` or `#{` after expansion is rejected.

Errors split by kind:

- Shape errors return `CamelError::RouteError` and name the route and the
  document path, e.g. `route \`r\`: unknown field \`name\` at
  \`trace.name\` (only \`attributes\` is accepted)`. This covers a
  non-map `trace`, an unknown `trace` key, a non-map `trace.attributes`, a
  non-scalar attribute value (`trace.attributes.<key>`), and an explicit
  `trace: null`.
- Semantic errors return `CamelError::TraceAttribute` (`TraceAttributeError`)
  and name the route and attribute path. Entry errors use
  `trace.attributes.<key>`; the count error uses `trace.attributes`. This
  covers reserved keys, invalid key grammar, expression markers in string
  values, overlong strings, and more than 16 entries.

Duplicate keys follow the loader's last-wins semantics; validation applies
to the effective map. An omitted `trace` or an empty `trace.attributes` adds
no attributes.

Canonical/hot-reload path: a non-empty `trace.attributes` declaration is
rejected on the strict canonical path with an error naming `trace`; a lossy
conversion reports dropped field `"trace"`. Empty declarations (`trace: {}`
or an empty `attributes` map, normalized to no declaration) do not trigger
the restriction.

