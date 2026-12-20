# Rhai language

Rhai implementation of the Language SPI. It implements `Expression`,
`Predicate`, and `MutatingExpression` with an unconditional in-process sandbox.

## Trust model

Rhai source is trusted operator configuration. Exchange bodies, headers, and
properties are untrusted data under ADR-0032. The implementation binds exchange
data as Rhai values and never evaluates those values as source code.

## Sandbox posture

The crate closes filesystem, module, and network access through independent
layers:

- The workspace enables Rhai's `no_module` feature.
- Each evaluation uses `Engine::new_raw()` instead of `Engine::new()`.
- `StandardPackage` adds the standard language operations without installing a
  `FileModuleResolver`.
- `disable_symbol("eval")` and `disable_symbol("import")` provide defense in
  depth against later package changes.

The sandbox has no configuration opt-out. Timing functions from
`StandardPackage` remain available. Resource limits, not the sandbox boundary,
bound their use.

## JSON host module

A private `json` module holds a process-wide host `rhai::Module`. Every sandbox
engine registers it globally after `StandardPackage`, so `parse_json` and
`to_json` shadow the stock Rhai built-ins on the read-only, mutating, and
expression engines. The helpers read `max-string-size`, `max-array-size`, and
`max-map-size` from the calling engine.

`parse_json` is strict RFC 8259 and stores exact number tokens. Integer-form
tokens that fit `i64` project to a native `INT`; decimals, exponents, and
out-of-`i64` integers are the `json number` wrapper. Objects keep insertion order
in an `IndexMap`. The wrapper has an `Arc` copy-on-write tree, a depth cap of
128, and no iteration.

`parse_json` accepts a string argument only. Exact-type guard overloads register
the non-string dynamic types, so a call with any of them resolves and raises a
data-type mismatch tagged with a reserved expected label. `map_eval_alt`
rewrites only that partition into
`LanguageError::TypeMismatch { expected: "string", actual, position }`; every
other mismatch keeps its `EvalFailure` mapping. An object-valued `Json` body
(for example `{"a":1}`) therefore reports `actual map`, and a `Bytes` body
reports `actual blob`, at the call position, where 0.60.0 reported
`function-not-found`. The accepted actual labels are pinned
in `PARSE_JSON_GUARD_ACTUALS`.

The body-binding matrix feeds those labels: `Text`/`Xml` bind as string, `Json`
as a native map, array, or scalar subject to the inbound refusals, `Empty` as
unit, `Bytes` as blob, and `Stream` as `StreamBodyRef`. The sandbox has no strict
UTF-8 decode for blobs (`blob.to_string()` is hex, `Blob.as_string()` is lossy
`from_utf8_lossy` and silently replaces malformed UTF-8, so it must not be used
for JSON input). Byte input must be materialized at the route level before the
script step.

`to_json`, `to_string`, and `to_debug` emit compact JSON in stored order with raw
UTF-8 and no `/` escape. Native `Map` keys are sorted.

The outbound converter `dynamic_to_value` refuses `JsonValue` with the stable
label `json value` and refuses `JsonNumber` with `json number`, except when its
token is a plain decimal integer in canonical spelling within (i64::MAX,
u64::MAX]. That exact inbound image converts back to the identical `u64`. Every
other token keeps its typed refusal. Direct outbound wrapper conversion is
otherwise deferred, so persisting parsed JSON uses `to_json` or a native leaf.
The inbound converter binds a JSON integer in `(i64::MAX, u64::MAX]` as the
`json number` wrapper; the `snapshot` and `snapshot_maps` helpers pass wrappers
through unchanged.

Authority: bd rc-qka42. `rc-m01r9`'s eager-per-call overhead is resolved by
`rhai-lazy-property-binding` (native write-back comparison gated by the plan's
`may_mutate`, one snapshot and one working copy per bound container per
evaluation); subtree-level laziness stays deferred to bd rc-telbk.
`rc-141om` is resolved by the `json number` inbound binding, refining owner
decision 2026-10-02 (sealed Q4) without reversing it.

## Resource limits

`[languages.rhai.limits]` configures seven limits. `None` selects the rust-camel
runtime default.

| Limit | Default |
|---|---:|
| `max-operations` | 100,000 |
| `max-string-size` | 1 MiB |
| `max-array-size` | 10,000 elements |
| `max-map-size` | 10,000 entries |
| `max-expression-depth` | 64 |
| `max-function-expression-depth` | 32 |
| `execution-timeout-ms` | 5,000 ms |

The timeout wraps synchronous evaluation in `spawn_blocking`. It returns control
to the route after five seconds by default, but it does not cancel the blocking
task. The operation limit eventually stops a CPU-bound task.

`max_call_levels` is exposed in `RhaiLimitsConfig` (default 64). This pins a
single value and removes the upstream `Engine::new_raw()` asymmetry (8 levels
in debug, 64 in release) — rc-dip6.

## Mutation model

Read-only expressions and predicates expose `body`, `headers`, and `properties`
variables plus the `header()` and `property()` readers. `set_header()` and
`set_property()` calls, and assignments whose root variable is `body`,
`headers`, or `properties`, are rejected at create time (the parse error names a
`script:` step as the alternative). The rejection is conservative: no scope
analysis runs, so a local that shadows one of those names is rejected too. The
read-only engine never registers the setters, so a dynamic call cannot slip
through.

A `MutatingExpression` exposes only the **bound** containers as mutable scope
variables and also provides `header()`/`property()`. The binding plan is
computed once per mutating expression from the exec AST and has three inputs:
`Expr::Variable` uses of a container name, binders of a container name
(`let`/`const`, loop variables and counters, function and closure parameters,
captures, `share`, and `catch`), and any `is_def_var` call. `Skip` means the
container is not converted, not bound into the scope, and not compared — it is
absent from the scope. `Pruned` binds only the literal first-link keys the
script reads and is read-only by construction (any write forces `Full`). When
a container is bound, its write-back is a validate-all-then-commit transaction:
the post-eval scope is compared with the pre-eval snapshot only when the
container's `may_mutate` gate is on (the compare is skipped for provably
unmutated containers); only changed entries and an assigned body are converted,
and the Exchange is untouched unless the whole evaluation succeeds. An error
leaves the Exchange unchanged.

The script-step `header()`/`property()` readers are backed by the **pre-run**
snapshot: after `headers["k"] = "new"` a reader still returns the pre-run value,
while the mutated map propagates back. All four script-step readers —
`property()`, `header()`, `has_property()`, `has_header()` — are JSON-backed on
the pre-run state, retain each on-demand conversion for the rest of the
evaluation, and are not binding inputs: a reader-only script keeps its
containers unbound. JavaScript differs: `camel.headers.get` observes the live
mutated map.

`has_header()`/`has_property()` are implemented as JSON-backed presence readers
over the pre-run map (rc-w1mds). Mutating method calls on the read-only roots
(`headers.clear()`, `headers.remove("x")`, …) are rejected at create time
(rc-qpjps) using rhai's chain AST: a chain whose root is
`body`/`headers`/`properties` and whose links contain a mutating method (denylist
over rhai's registered Map/string mutators) fails compilation; bracket operands
resolve at their own root, so `headers[properties.remove("key")]` names
`properties` while operand chains on locals are accepted.

## Literal `${...}`

To emit a literal `${...}` that must not be parsed as a Simple template slot,
use an explicit `language:` and `source:` with a quoted rhai or JavaScript
string, escaping environment and argument tokens as `$$`. `$$` is not a
Simple-template escape: the route environment pass turns `$$` into `$` before
Simple parses the source. See `docs/src/languages/rhai.md` for examples.

## Rhai boundary

Direct Rhai use is confined to `src/lib.rs` and its private `converter`,
`stream_body`, and `transaction` modules. Public constructors accept
`RhaiLimitsConfig` from `camel-language-api`, and Language factory methods return
SPI trait objects. No public signature exposes a Rhai type.

## Authority

- ADR-0012: handler-owned log levels
- ADR-0032: exchange-data trust boundary
- ADR-0033: security defaults
- ADR-0051: credential redaction at diagnostic boundaries
- bd rc-dip6: expose the Rhai call-level limit
- bd rc-qka42: strict bounded Rhai JSON host helpers
