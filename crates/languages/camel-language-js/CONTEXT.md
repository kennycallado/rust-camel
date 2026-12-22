# JavaScript language

Boa-backed JavaScript implementation of the Language SPI. It implements
`Expression`, `Predicate`, and `MutatingExpression` for the synchronous
`script:` path defined by ADR-0006.

## Trust model

- Script source is trusted operator configuration.
- Exchange bodies, headers, and properties are untrusted data under ADR-0032.
- The implementation converts exchange data to JavaScript values. It does not
  concatenate exchange data into script source or evaluate exchange data as code.
- Untrusted JavaScript must run through the out-of-process `function:` path from
  ADR-0005.

## Sandbox posture

Boa receives no filesystem, network, environment, stdio, or WASI
capability. The only host bindings are the exchange snapshot under `camel`
and a tracing-backed `console`.

Isolation contract per evaluation:

- Each evaluation receives fresh `camel` and `console` bindings and a fresh
  declarative environment for lexical declarations.
- Configurable global additions (top-level `var`/`function`/`async function`,
  undeclared assignment) are removed between evaluations WITHOUT triggering a
  recycle; a non-configurable addition, a vanished baseline key, or an
  unreadable added-global descriptor does. The named intrinsic roots and the
  `eval` identity are verified between evaluations.
- JavaScript evaluations do not receive realm isolation: global properties,
  intrinsic state outside the named integrity set, heap state, and
  engine-internal state may survive across exchanges and routes until realm
  recycling or process termination.
- Route reload and route restart do not reset this state.
- Script source must be trusted operator configuration; untrusted or
  mutually distrustful code must use `function:` per ADR-0005.

The named integrity set is the `globalThis` baseline own keys, the `eval`
function, and the prototypes of `Object`, `Array`, and `Function`, verified
after every evaluation on the worker thread. The `String`/`Number`/`Boolean`
prototype trio was the declared shrink reserve and has been dropped after
measurement: the full-set detector cost ~47 µs per check in the release
profile, 1.9× the entire 25 µs per-eval budget. The per-eval reinstalled
bindings `camel` and `console` are excluded from value-identity comparison
(their object identity changes each eval by design); their presence and
value identity against the freshly installed bindings are enforced by
install verification. On any drift the worker recycles the whole realm — a
fresh realm, a fresh baseline, and a dropped wrapper cache. The worker never
attempts restoration of drifted state. Recycle triggers are not limited to
global keys: `eval` identity drift (or a missing `eval` baseline) and
descriptor/prototype drift in the named `Object`/`Array`/`Function` roots also
recycle, enforced by the protected-invariant install-verify plus the integrity
check. Promise jobs enqueued by `script:` evaluation are discarded at enqueue
and never retained: `script:` is synchronous (ADR-0006) and their callbacks do
not run. Persistence non-guarantee: a script that now scrubs-and-reuses instead
of recycling keeps its untracked state within the realm generation, exactly as
existing `camel.body`-style scripts already do.

All host-created JavaScript objects in `bindings.rs` use
`JsObject::with_null_proto()`. This includes `camel`, `console`, map wrappers,
and their backing data objects. The null prototypes prevent inherited prototype
members from affecting host-bound exchange data.

## `camel` global

| Member | Behavior |
|---|---|
| `camel.headers` | Map-like exchange header view with `get`, `set`, `has`, `remove`, and `keys` |
| `camel.properties` | Map-like exchange property view with the same operations |
| `camel.body` | Exchange body value; writable in a `MutatingExpression` |
| `camel.property(name)` | Reads an exchange property |
| `camel.set_property(name, value)` | Writes an exchange property |
| `camel.set_header(name, value)` | Writes an exchange header |

Read-only expressions and predicates run against a read-only snapshot whose
mutating surface throws; they never silently discard a write. A
`MutatingExpression` writes body, header, and property changes back only after
successful evaluation. Failure leaves the Exchange unchanged.

## Pending entries

Map entries that cannot be represented as exact JavaScript numbers — a value
beyond the JS safe integer range (±2^53-1) at any nesting depth — still
install successfully. Eager installation detects the beyond-safe-range refusal
and installs an accessor property for that key instead of a data property. The
getter always refuses (native-or-refuse, owner decision 2026-10-02) with an
operand-free `TypeConversion` refusal and never materializes a rounded value.
The setter redefines `__data[k]` as a data property, so facade writes, mutator
aliases, and direct `__data` assignments commit. An untouched pending entry
passes write-back bit-identically from the registered raw JSON, without
invoking the getter. `Object.getOwnPropertyDescriptor` shows an accessor for
pending keys. Whole-map enumeration refuses when any entry is pending (enumerating
a pending key invokes its refusing getter). Full per-entry laziness is out of
scope; see bd rc-97et2 and rc-cyoda.

The read-only paths (`create_expression`, `create_predicate`) compile-reject
exchange mutations at creation time: the raw source is parsed and walked for
the `camel.*` mutation surface — mutating method calls
(`camel.headers.set`, `camel.properties.remove`, `camel.set_property`,
`camel.set_header`), assignment including compound assignment
(`camel.body = ...`), update (`camel.body++`, `++camel.body`), and
`delete camel.body` — and resolves STATIC computed member names to the same
surface (`camel["set_property"]`, `camel.headers["set"]`, and the assignment
`camel["body"] = ...`). Destructuring-pattern assignment targets that name a
`camel` member (`[camel.body] = [...]`, `({ body: camel.body } = ...)`) are
rejected too.

What the walk cannot decide — dynamic dispatch (`camel[expr]`), an aliased
method reference (`const m = camel.headers.set; m(...)`), method
destructuring (`const { set } = camel.headers`), and host-style
`Object.defineProperty(camel, ...)` / `Reflect.set(camel, ...)` — is refused at
RUNTIME by the read-only snapshot, never discarded:

- Every snapshot object (`camel`, the header/property maps, their `__data`
  backing objects, the body, and nested objects/arrays) is wrapped in a
  `Proxy` whose `set`, `deleteProperty`, `defineProperty`, `setPrototypeOf`,
  and `preventExtensions` traps throw a private per-evaluation sentinel. The
  `preventExtensions` trap makes `Object.preventExtensions`, `Object.seal`,
  and `Object.freeze` on a snapshot fail loudly instead of silently locking
  it.
- The `camel` mutator functions (`set_property`, `set_header`, `headers.set`,
  `headers.remove`, `properties.set`, `properties.remove`) are installed as
  throwing host functions, so an alias captured before the call still refuses.
- An uncaught refusal maps to a redacted `EvalFailure` of class `runtime`
  whose static detail points at `script:`; an in-script `try`/`catch` handles
  it like any other script error. Same-value writes and write-then-restore are
  refused too (refusal does not compare the final snapshot), which is why
  `Object.freeze`, strict-mode writes, and snapshot diffing are not used.

Independently created local objects stay mutable, and ordinary `camel` reads
keep working. The sentinel is compared by object identity, never by message
text, so exchange data cannot spoof a refusal.

A read-only proxy wrapping an array reports `false` to Boa's vtable
`JsObject::is_array` check, so conversion identifies it through the abstract
`IsArray` operation. Boa 0.22 does not expose that operation publicly, so the
worker captures the pristine `Array.isArray` builtin from the realm's
intrinsic `Array` constructor BEFORE any script runs and retains it privately
on the host. Script code can replace the writable global `Array.isArray`
without affecting the retained handle, so a hostile override cannot make an
array look like a plain object or throw into the conversion path. A missing
detector or a failed call is a typed, redacted conversion error — never a
silent `false` fallback.

## Resource limits

`[languages.js.limits]` configures four limits. `None` selects the rust-camel
runtime default.

| Limit | Default | Enforcement |
|---|---:|---|
| `execution-timeout-ms` | 5,000 ms | `tokio::time::timeout` around `spawn_blocking` |
| `max-loop-iterations` | 100,000 | Boa runtime limit |
| `max-recursion-depth` | 512 | Boa runtime limit |
| `max-stack-size` | 10,240 slots | Boa runtime limit |
| Source size | 1 MiB | Fixed pre-evaluation byte bound |

Value conversion also rejects nesting deeper than 128 levels. The timeout
returns control to the route, but it cannot cancel a running blocking task. That
task continues until a Boa limit trips or the script finishes.

Boa 0.22 has no heap-size limit. The source-size bound does not prevent a small
script from allocating a large object graph. Route authors must not run
untrusted JavaScript in-process.

## Boa boundary

Direct Boa use is confined to six implementation files:

- `src/engines/boa.rs`
- `src/engines/worker.rs`
- `src/engines/integrity.rs`
- `src/bindings.rs`
- `src/value.rs`
- `src/readonly.rs`

The public API exposes rust-camel types such as `JsEngine`, `JsExchange`, and
`JsEvalResult`. No public signature exposes a Boa type. A future engine can
implement `JsEngine` without changing Language SPI consumers.

Engine failures cross the boundary by structured kind, never by message scrape.
`worker.rs` classifies a Boa `JsError` before rendering: the uncatchable
`EngineError::RuntimeLimit` family (loop iteration, recursion, stack size) maps
to the `limit` class, and a native `JsNativeErrorKind::Type` maps to
`type-mismatch`. Opaque user throws stay `runtime`; their rendered engine
message is discarded at the `LanguageError` boundary in `expression.rs`. This
closes rc-6e66r (quota trips were previously misclassified as `runtime`).

`JsEngine::eval_read_only` is FAIL-CLOSED by default: a custom engine that
implements only the writable path returns a typed read-only error
(`JsLanguageError::ReadOnlyUnsupported`, mapped to a redacted `runtime`
`EvalFailure` whose static detail points at `script:`) and `eval` is never
called. An engine must override `eval_read_only` to opt in. The Boa engine
overrides it with the throwing read-only snapshot.

## API evolution

ADR-0049 applies `#[non_exhaustive]` by default to contract enums in
`camel-language-api`, not to enums in leaf implementation crates. Therefore
`JsLanguageError` is intentionally outside that policy. Any future promotion of
this error enum into the shared Language SPI requires a separate contract review.

## Authority

- ADR-0005: out-of-process `function:` execution
- ADR-0006: synchronous `script:` execution
- ADR-0032: exchange-data trust boundary
- ADR-0049: workspace `#[non_exhaustive]` policy
