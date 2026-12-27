# language-value-boundary Specification

## Purpose
The boundary between script languages and the engine value model. Evaluation
failures become typed, matchable route exceptions without exchange data;
structured values round-trip natively; mutating scripts write back only what
they changed; and Rhai JSON helpers follow strict RFC 8259 rules.
## Requirements
### Requirement: Language evaluation errors fail the step

Each step verb that evaluates a language Expression or Predicate SHALL return
`Err(CamelError)` when evaluation returns `Err(LanguageError)`. No verb SHALL
substitute `null`, `false`, an empty string, or `Body::Empty` for an error. The
rule covers at least: `set_property`, `set_header`, `set_header_if_absent`,
`set_body` (dynamic form), `filter`, `choice/when`, `loop while`, `validate`,
catch `when`/`on_when`, finally `on_when`, `split`, `dynamic_router`,
`routing_slip`, `recipient_list`, `idempotent_consumer` message id, `sort` key,
and `claim_check` key. Script SHALL NOT provide a non-mutating fallback;
mutating script evaluation errors SHALL continue to fail the step.

#### Scenario: Mutating verb fails loudly

- **GIVEN** a route with `set_property: {name: x, rhai: '"abc".parse_float()'}`
- **WHEN** the step evaluates the expression and the Language returns an evaluation error
- **THEN** the step SHALL return `Err(CamelError)` and the property `x` SHALL NOT be set on the Exchange

#### Scenario: Predicate verb fails loudly

- **GIVEN** a route whose `filter` predicate raises an evaluation error
- **WHEN** the filter step runs
- **THEN** the step SHALL return `Err(CamelError)` and the Exchange SHALL NOT be dropped silently

#### Scenario: Routing verb fails loudly

- **GIVEN** a `dynamic_router`, `routing_slip`, `recipient_list`, `sort`, `idempotent_consumer`, or `claim_check` step whose language expression raises an evaluation error
- **WHEN** the step runs
- **THEN** the step SHALL return `Err(CamelError)`; the route SHALL NOT continue as if the expression evaluated to `null`

### Requirement: Evaluation errors are route exceptions

A language evaluation error SHALL be visible to `do_try`/`catch` and to
`on_exception` like any other step failure. Exchange mutations from the failed
step SHALL NOT be applied. The rollback semantics that already apply to
`script:` SHALL extend to every verb in this capability.

#### Scenario: do_try catches an expression error

- **GIVEN** a `do_try` block whose guarded step contains a failing language
  expression
- **WHEN** the block runs
- **THEN** the `catch` clause SHALL receive the failure as a catchable
  exception, and the Exchange SHALL keep the state it had before the failed
  step

#### Scenario: on_exception observes the failure

- **GIVEN** a route with `on_exception` and a step whose language expression
  fails
- **WHEN** the step fails
- **THEN** `on_exception` SHALL run with the typed evaluation error as the
  route error

### Requirement: Evaluation errors carry typed diagnostics

A language evaluation error SHALL carry: the language name, the route id, the
step id or verb plus index, the script position (`line:col` where the Language
reports one), and an error class. The class set SHALL include at least:
`runtime`, `arithmetic`, `type-mismatch`, `function-not-found`, `limit`,
`timeout`, `conversion`, `parse`. The xpath language SHALL classify its
failure paths as: input-size failure → `limit`, body coercion failure →
`conversion` (the `Conversion` class covers result conversion and input-body
coercion), malformed XML body → `parse` (the `Parse` class covers expression
and document sources), genuine evaluation failure → `runtime`.
The jsonpath language SHALL classify its failure paths by input branch:
an oversized `Body::Text` SHALL be refused before parsing with class `limit`
and the fixed payload `input exceeds maximum allowed size`; a `Body::Text`
that passes the size check but is not valid JSON SHALL carry class
`conversion` with the fixed payload `body is not valid JSON`; a body that is
neither JSON nor coercible to JSON (for example `Body::Empty`, or
`Body::Bytes` holding non-UTF-8 or non-JSON data, which fail through the
body converter) SHALL carry class `conversion` with the fixed payload
`body is not JSON and cannot be coerced`; a coercion that yields a non-JSON
body SHALL carry class `conversion` with the fixed payload `body coercion
did not produce JSON`; and a genuine query evaluation failure SHALL carry
class `runtime` with a payload-free static detail. A jsonpath query failure
SHALL NOT embed the query text or the engine error text. Already-parsed
`Body::Json` inputs keep their existing depth-check-only coverage, and the
byte-limit and depth-check behavior itself SHALL stay unchanged; this
requirement reclassifies only the error payloads. The minijinja language
SHALL classify its wall-clock execution timeout as `timeout` with the fixed
payload `minijinja execution timeout`, on both the inline
`Expression::evaluate` path and the standalone `render` helper.
When a language error carries a contractually redacted payload
(`EvalFailure.detail`, or the type-name-only `TypeMismatch`/`ConversionError`
payloads), `to_expression_failed` SHALL carry that fixed detail as the
mapped `ExpressionFailed`'s `cause` instead of `None`, wrapped in a
`ProcessorErrorWithSource` carrier with explicit mapper provenance (a
private marker behind its `#[source]`), so the cause renders as
`Processor error: <detail>`. Mapper provenance SHALL be identifiable
exactly — by marker downcast (`is_expression_detail_cause`), never by
variant or string shape.
Free-form payloads (`EvalError`, `ParseError` reason) SHALL keep
`cause: None`. Newly generated language diagnostics SHALL never place the
raw body or provider error text into the cause; an original route error
chained by catch handling keeps its own provenance and is not re-sanitized.
`chain_predicate_error` SHALL replace the cause with the original route
error when it is absent or mapper-generated; any caller-supplied cause
chain arriving through `PredicateSource::Async` SHALL pass through
untouched.

#### Scenario: Error content is complete

- **GIVEN** a route `r1` whose step `s2` evaluates a rhai expression that
  raises `ErrorArithmetic` at a known position
- **WHEN** the step fails
- **THEN** the route error SHALL identify language `rhai`, route `r1`, step
  `s2` with its verb, the position, and class `arithmetic`

#### Scenario: xpath size failure classifies as limit with a fixed cause

- **GIVEN** an xpath expression with `max_input_bytes` configured below the
  body size
- **WHEN** the step evaluates against an oversized well-formed XML body
- **THEN** the mapped `ExpressionFailed` SHALL carry class `limit`, and its
  cause payload SHALL be exactly `input exceeds maximum allowed size`
  (rendered through the carrier as `Processor error: input exceeds maximum
  allowed size`)

#### Scenario: xpath body coercion classifies as conversion

- **GIVEN** an xpath expression and a body that is neither XML nor coercible
  to XML
- **WHEN** the step evaluates
- **THEN** the mapped `ExpressionFailed` SHALL carry class `conversion` and
  the fixed cause payload `body is not XML and cannot be coerced`, with no
  provider error text appended

#### Scenario: malformed XML is distinguishable from a size failure without logs

- **GIVEN** a configured xpath input limit `L` near 100 KB, a well-formed
  XML body of length greater than `L`, and a malformed body of length less
  than `L` (both roughly 100 KB)
- **WHEN** the same xpath configuration evaluates both bodies
- **THEN** the size-rejected failure SHALL carry class `limit` with cause
  payload `input exceeds maximum allowed size`, the malformed failure SHALL
  carry class `parse` with cause payload `body is not valid XML`, and the
  two SHALL be tellable apart by class and cause without enabling `RUST_LOG`

#### Scenario: genuine evaluation failure keeps the runtime class

- **GIVEN** an xpath expression that compiles but fails during sxd evaluation
- **WHEN** the step evaluates against a valid XML body
- **THEN** the mapped `ExpressionFailed` SHALL keep class `runtime`

#### Scenario: jsonpath size failure classifies as limit with the xpath payload

- **GIVEN** a jsonpath expression with `max_input_bytes` configured below the
  body size
- **WHEN** the step evaluates against an oversized text body
- **THEN** the language error SHALL be an `EvalFailure` carrying class
  `limit` with detail exactly `input exceeds maximum allowed size`, and no
  byte-count or body fragment SHALL appear in the error text

#### Scenario: jsonpath body coercion classifies as conversion without provider text

- **GIVEN** a jsonpath expression and a `Body::Empty` body, which the body
  converter refuses to coerce to JSON
- **WHEN** the step evaluates
- **THEN** the language error SHALL be an `EvalFailure` carrying class
  `conversion` with detail exactly `body is not JSON and cannot be coerced`,
  with no converter error text appended

#### Scenario: minijinja timeout classifies as timeout

- **GIVEN** a minijinja expression whose configured `execution_timeout_ms`
  is shorter than the time its render takes to finish — on the standalone
  `render` helper the caller-provided context parks the render past the
  timeout (released at teardown); on the inline `Expression::evaluate` path
  the calibrated CPU-bound fixture outlasts the timeout (that path has no
  object-injection seam)
- **WHEN** the step evaluates (inline path or the standalone `render`
  helper)
- **THEN** the language error SHALL be an `EvalFailure` carrying class
  `timeout`, position `None`, and detail exactly `minijinja execution
  timeout`

#### Scenario: free-form error text keeps an empty cause

- **GIVEN** a language failure carried as a free-form `EvalError` payload
- **WHEN** `to_expression_failed` maps it
- **THEN** the `cause` SHALL remain `None`

#### Scenario: redacted body content never enters the cause

- **GIVEN** a body containing a sentinel string and any reclassified xpath
  failure path triggered on that body
- **WHEN** the mapped `ExpressionFailed` cause is rendered, including through
  `Error::source()` traversal
- **THEN** the sentinel SHALL NOT appear; only the fixed class payloads SHALL

#### Scenario: catch-predicate failure still chains the original route error

- **GIVEN** a doTry route whose doCatch `onWhen` xpath predicate fails to
  evaluate (malformed body)
- **WHEN** the try body raises the original route error and the predicate
  evaluation fails
- **THEN** the surfaced `ExpressionFailed` SHALL carry the predicate's class
  and its `cause` chain SHALL still render the original route error,
  reachable via `Error::source()` traversal

#### Scenario: caller-supplied cause chains pass through untouched

- **GIVEN** a `PredicateSource::Async` closure that fails with an
  `ExpressionFailed` carrying its own non-synthetic cause chain — including
  a hand-built `ProcessorError` or `ProcessorErrorWithSource` without mapper
  provenance
- **WHEN** doTry chains the original route error
- **THEN** the caller-supplied cause SHALL remain unchanged

### Requirement: Evaluation errors are matchable by variant

The engine SHALL expose a dedicated `CamelError` variant for language
evaluation failures (`ExpressionFailed`). Route error matching SHALL select it
by variant, without string matching. No compatibility alias to
`ProcessorError` SHALL exist (owner decision 2026-10-02: pre-1.0 clean break).

#### Scenario: catch matches the variant

- **GIVEN** a `catch: {exception: [ExpressionFailed]}` clause
- **WHEN** a guarded step's expression fails
- **THEN** the clause SHALL match on the error variant

### Requirement: Evaluation error messages exclude exchange data

Error text SHALL NOT contain exchange data: header values, property values,
body content, or strings the script operated on. Every language error class
whose text can embed values SHALL be reduced to class plus position. Script
source excerpts MAY appear in error text, because scripts are trusted operator
configuration (ADR-0032). This rule binds `CamelError` rendering, logs, and
dead-letter-channel payloads (ADR-0051).

#### Scenario: Failing parse input stays out of the error

- **GIVEN** a rhai expression `"SECRET".parse_float()` where `SECRET` came
  from exchange data
- **WHEN** the expression fails and the error is rendered into `CamelError`,
  a log line, or a DLC payload
- **THEN** the output SHALL NOT contain the text `SECRET`; it SHALL name the
  class and position instead

### Requirement: Language crates do not own evaluation-failure log levels

Language crates SHALL NOT choose the log level for evaluation failures
(ADR-0012 handler contract). They MAY emit `debug!` records. The route error
handler owns the operational signal and its level.

#### Scenario: No warn from the language crate

- **GIVEN** a language evaluation error that propagates to the route
- **WHEN** the failure is logged
- **THEN** the language crate SHALL NOT have emitted a `warn!` or `error!`
  record for it; the handler's record is the operational signal

### Requirement: In-script error handling suppresses handled errors

An in-script error-handling construct that handles an error SHALL suppress it.
Only uncaught errors reach the route. EXCEPTION (boundary refusal): a
stream-body read refusal on an operation OUTSIDE the language's registered
guard surface (in rhai: not `to_string`, `to_debug`, or the operators `==`,
`!=`, `<`, `>`, `+`, `-`, `*`, `/`) is a boundary refusal, not a script
error; in-script handling SHALL NOT suppress it. An outside-surface
operation that fails BEFORE materializing the value (in rhai: indexing a
stream body raises the engine's indexing error without cloning it) is an
ordinary script error and in-script handling SHALL suppress it. For rhai,
the statement form is the documented in-script error-handling construct; a
custom expression form SHALL NOT be added for it.

#### Scenario: rhai try statement handles the failure

- **GIVEN** a rhai script that wraps a failing call in a
  `try { ... } catch (err) { ... }` statement and returns a fallback value
- **WHEN** the step evaluates the script
- **THEN** the step SHALL succeed with the fallback value; no route error
  SHALL be raised

### Requirement: Structured values round-trip natively

For every value `v` composed of strings, booleans, integers, finite floats,
unit/null, arrays, and objects (recursively), storing `v` through the boundary
and reading it back in a later evaluation of the same Language SHALL return an
equal value with its type preserved. The same SHALL hold for converting any
JSON value into the Language and back, except JSON integers greater than
`i64::MAX`, which the inbound conversion SHALL refuse with a typed error
(owner decision 2026-10-02, sealed Q4: no lossy float conversion) — in every
language except rhai, whose refinement follows this paragraph, and
JavaScript, whose threshold refinement follows the rhai refinement and
narrows the threshold below.

Rhai refinement (bd rc-141om; refines owner decision 2026-10-02, sealed Q4 —
it does not reverse it): a JSON integer in `(i64::MAX, u64::MAX]` SHALL bind
on every rhai inbound path (body, headers, properties, nested) as the
`json number` wrapper carrying its exact decimal token. The inbound conversion
SHALL NOT refuse such an integer, SHALL NOT convert it to float, and SHALL NOT
convert it to string. A header or property the script never reads SHALL NOT
cause a failure on any eval path (`snapshot`, `snapshot_maps`,
`eval_mut_sync`). The explicit lossy path SHALL remain `x.to_float()`.
Comparisons against `i64`, `f64`, `String`, or `bool` SHALL keep refusing with
the `type-mismatch` class; no implicit coercion SHALL exist.

Rhai binding refinement (bd rc-nw8ly, AMENDMENTS 1-2, 4): on the mutating
path (script steps), the values bound into one evaluation SHALL be
determined by a binding plan computed once at create time from the script
AST. The plan is computed from exactly three inputs: every `Expr::Variable`
node carrying a container name, every binder of that name, and every
`is_def_var` call. The map containers (`properties`, `headers`) that no
`Expr::Variable` reaches, that no binder names, and that no `is_def_var`
call co-occurs with SHALL NOT be converted, bound, or compared for
write-back (`Skip`); the `body` value under the same condition SHALL NOT be
converted, bound, or compared either. A map container whose every
`Expr::Variable` use is a chain whose first link is a literal key READ —
with no assignment rooted at it, no method call on any chain rooted at it,
no chain rooted at it passed to a call, and no `for`-in source chain rooted
at it — SHALL convert, bind, and compare only its literal keys (`Pruned`);
links below the first literal link may be any non-method read shape,
because the value bound for a key is complete. Every other `Expr::Variable`
use SHALL bind the full container (`Full`): any write to the container, any
method call on a chain rooted at it, any chain rooted at it passed to a
call, any binder of its name, and any `is_def_var` call (whose argument can
be computed, so every `is_def_var` call forces `Full` for all three
containers) each force `Full`, because rhai re-checks the aggregate
container size on map writes and no bind-time guard can reproduce that
check for omitted data, and because today's transaction commits a scope
rebinding, so an unbound rebinding would silently lose a write. The
analyzer classifies every AST surface it meets, and any surface not
expressly classified as a safe read forces `Full`. Reader reachability is
NOT a binding input (AMENDMENT 4): the script-step readers read the
pre-run state through the conversion view, so any invocation of
`property()`, `header()`, `has_property()`, or `has_header()` — literal,
aliased, computed, or reached through rhai's string-to-`FnPtr` coercion —
returns the pre-run value regardless of the container's plan, and an
evaluation whose only container access is such a reader invocation keeps
the container `Skip`. A pruned container SHALL behave exactly like the
full map for every key it exposes, the exchange mutation SHALL be identical
to the `Full` result, and every size limit SHALL behave identically to
full binding. An entry a script cannot reach SHALL NOT cause an
inbound-conversion failure, and SHALL keep its stored value bit-identical.
These guarantees apply to the mutating path only; read-only expressions,
predicates, and predicate groups keep snapshot binding.

JavaScript threshold refinement (bd rc-97et2; refines owner decision
2026-10-02, sealed Q4 — it does not reverse it): for JavaScript the
exact-representation threshold is the JS safe integer range ±(2^53−1), not
`i64::MAX`. An inbound header or property entry whose JSON integer has
absolute value above ±(2^53−1) — signed or unsigned, at any nesting depth
inside the entry — SHALL refuse with the typed `conversion` error when that
entry is read; JavaScript SHALL NOT degrade such an integer to `f64`,
on top-level entries or inside nested containers. The eager map-entry
conversion detects the refusal and installs the entry as a pending
accessor instead of failing the install; the pending getter raises the
typed refusal when the entry is read, and an entry the script never reads
SHALL NOT cause a failure on any evaluation path (per the dedicated
laziness requirement). Map-entry conversion gains an explicit
unsigned-range check for this refinement — the current converter falls
unsigned integers above `i64::MAX` through to `f64` (value.rs) — while the
body conversion keeps its current fall-through unchanged.

#### Scenario: Map survives a property round-trip

- **GIVEN** a rhai script step that stores `#{"a": 1, "b": [2, 3]}` into a
  property
- **WHEN** a later rhai script reads that property and reports its type
- **THEN** the later script SHALL see a map equal to the stored value, and the
  reported type SHALL be `map`

#### Scenario: Large unsigned integer is refused

- **GIVEN** an exchange property holding a JSON integer greater than
  `i64::MAX`
- **WHEN** a language other than rhai reads that property
- **THEN** the evaluation SHALL fail with a typed conversion error; the engine
  SHALL NOT store a lossy float

#### Scenario: Large unsigned integer binds as json number

- **GIVEN** an exchange property holding a JSON integer greater than
  `i64::MAX` and at most `u64::MAX`
- **WHEN** a rhai script reads that property
- **THEN** the value SHALL bind as `json number` (`type_of(x)` is
  `json number`), `x.to_string()` SHALL yield the exact decimal token, the
  evaluation SHALL NOT fail, and the engine SHALL NOT store a float or a
  string

#### Scenario: Untouched large header does not fail a later step

- **GIVEN** an exchange header holding `u64::MAX`
- **WHEN** a first rhai script step assigns another header and a second rhai
  script step assigns the body, neither step reading `big`
- **THEN** both steps SHALL succeed, the `big` header SHALL keep its original
  bit-identical `u64` value, and the assigned header SHALL hold the new value

#### Scenario: Comparison with a native scalar refuses

- **GIVEN** a `json number` header holding a value above `i64::MAX`
- **WHEN** a rhai script evaluates `header("big") == 1`
- **THEN** the evaluation SHALL fail with the `type-mismatch` class; no
  implicit coercion SHALL exist

#### Scenario: An unreferenced container is not bound

- **GIVEN** a rhai script step that assigns a header and never mentions
  `properties`, while the exchange holds a property map with thousands of
  entries
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and the untouched property SHALL keep its
  stored value bit-identical

#### Scenario: A read-only pruned container behaves like the full map on its keys

- **GIVEN** a rhai script step that reads `properties.a` and `properties.b`,
  writing nothing, where `properties` holds many other entries
- **WHEN** the step evaluates
- **THEN** the script SHALL observe the stored values of `properties.a` and
  `properties.b`, every other entry SHALL keep its stored value
  bit-identical, and the exchange SHALL be unchanged

#### Scenario: A written container binds in full

- **GIVEN** a rhai script step whose `properties` hold `kept` with the value
  `"old"`, and the script assigns `properties.replaced = "new"`
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and the exchange SHALL hold `kept` equal to
  `"old"` and `replaced` equal to `"new"` exactly as under full binding
- **AND** each other write-capable or name-binding surface — a method call on
  the container, the container passed to a call, `is_def_var`, a binder of
  the name — preserves its own full-binding-equivalent exchange outcome

#### Scenario: Size limits behave identically on written containers

- **GIVEN** a rhai script step configured with `max_map_size = 4`, whose
  `properties` hold one unmentioned entry whose value is a nested map of four
  entries, and whose script contains the dot write `properties.b = 2` (rhai
  1.27 rejects this dot write on the fixture while accepting the index write
  `properties["b"] = 2`; this scenario pins the dot shape)
- **WHEN** the step evaluates
- **THEN** the evaluation SHALL fail with the same data-too-large error it
  would fail with under full binding, and the exchange SHALL be left
  unchanged; pruning SHALL NOT let a write pass a limit that full binding
  refuses

#### Scenario: A reader reached through a coerced string reads a skipped container

- **GIVEN** a rhai script step whose `properties` hold `k` with the value
  `100`, and whose script's only container access is
  `["k"].map("property")` (rhai coerces the string to the reader's
  `FnPtr`)
- **WHEN** the step evaluates
- **THEN** the step SHALL return `[100]` and the exchange SHALL be
  unchanged

#### Scenario: JS signed beyond-safe integer read refuses

- **GIVEN** an exchange header holding the JSON integer
  `9007199254740993` (2^53 + 1, within `i64` range)
- **WHEN** a `js` script step reads that header
- **THEN** the evaluation SHALL fail with the typed `conversion` error; the
  engine SHALL NOT store a lossy float

#### Scenario: JS unsigned beyond-i64 integer read refuses without f64 degradation

- **GIVEN** an exchange header holding the JSON integer `u64::MAX`
- **WHEN** a `js` script step reads that header
- **THEN** the evaluation SHALL fail with the typed `conversion` error; the
  engine SHALL NOT store the value as a float or a string

#### Scenario: JS nested map-entry integer read refuses

- **GIVEN** an exchange property `obj` holding the JSON object
  `{"inner": 9007199254740993}` and a `js` script step whose source is
  `camel.properties.get('obj')`
- **WHEN** the step evaluates
- **THEN** the step SHALL fail with the typed `conversion` error at the
  entry read: converting the entry recursively refuses before any nested
  access (such as `obj.inner`) can run; the parent entry itself being an
  object SHALL NOT bypass the nested integer threshold

#### Scenario: JS body conversion is unchanged

- **GIVEN** an exchange whose body holds the JSON integer
  `9007199254740993` and a `js` script step that reads the body
- **WHEN** the step evaluates
- **THEN** the existing eager body conversion SHALL refuse with the typed
  `conversion` error exactly as before this change (laziness applies to
  header and property entries only); the body conversion's current handling
  of unsigned integers above `i64::MAX` is likewise unchanged by this
  change

### Requirement: Unrepresentable values are refused

Conversion from a Language value to an engine value SHALL be fallible. Values
the engine cannot represent — not-a-number, positive or negative infinity,
function pointers, closures, timestamps, and custom types — SHALL yield a
typed `conversion` error that names the source type and the target (property
name, header name, or body). A `to_string()` fallback SHALL NOT be used as a
conversion.

Exception (XPath number projection): where the unrepresentable value is a
non-finite XPath number (`+Inf`, `-Inf`, `NaN`) produced by an XPath
expression or predicate, the refusal SHALL instead use the `arithmetic` class
with a payload-free detail naming the non-finite class, per the "XPath number
projection refuses non-finite values" requirement. Every other refusal
follows the `conversion` rule above.

#### Scenario: NaN property is refused

- **GIVEN** a rhai script step whose result is `0.0/0.0`
- **WHEN** the engine converts the result into a property
- **THEN** the step SHALL fail with a `conversion` error naming the type and
  target; the property SHALL NOT hold `null` or a string

#### Scenario: No debug-string fallback

- **GIVEN** a rhai value of a custom or function type returned at the boundary
- **WHEN** the engine converts it
- **THEN** the engine SHALL NOT store the value's `Display` or `Debug` text

### Requirement: char and Blob are documented one-way conversions

A single-character value SHALL convert to a one-character JSON string. A byte
sequence value SHALL convert to a JSON array of integers 0-255. Both are
one-way type changes and SHALL be documented in the Language user docs.

#### Scenario: Blob becomes a byte array

- **GIVEN** a rhai `Blob` of bytes `[104, 105]` returned by a script step
- **WHEN** the engine converts it into a property
- **THEN** the property SHALL hold the JSON array `[104, 105]`

### Requirement: Absent keys and null values are distinguishable

Reading a property or header SHALL return the Language's unit/null value for
both an absent key and a stored `null`. A `has_property(name)` and a
`has_header(name)` function SHALL exist wherever the language exposes header or
property data, so scripts can tell the two states apart. Presence SHALL be
tested by key containment, not by comparing the read value to unit/null; a
stored `Value::Null` is therefore present. Each language tests presence on the
same view its value readers use: Rhai is snapshot-backed (read-only engines
use the pre-evaluation snapshot maps; script-step readers read the pre-run
state through one conversion view per container — the values the bind
materialised first, and the pre-run JSON maps for a key the bind did not
materialise, converted on demand and retained in the view for the rest of the
evaluation — the readers therefore always observe the pre-run snapshot and
each value converts at most once per evaluation, regardless of the
container's binding plan),
JavaScript is live (the current `camel.headers`/`camel.properties` maps,
matching `camel.headers.has`), and Simple and MiniJinja read the
per-evaluation exchange view they already expose.

The surface is per language:

- Simple: `has_header("k")` and `has_property("k")`.
- Rhai: `has_header("k")` and `has_property("k")` on read-only and script-step
  engines. Presence is tested on the pre-evaluation state: read-only engines
  keep the snapshot maps; on script steps the presence readers test containment
  on the pre-run JSON maps and the value readers (`header()`, `property()`)
  read the same pre-run state — the materialised bind value first, the JSON
  map for keys the bind did not materialise, retained for the evaluation —
  so an absent key and a stored `null` both read as unit and a write made
  earlier in the same evaluation is not visible through a reader.
- JavaScript: `camel.has_header("k")` and `camel.has_property("k")` (the
  existing `camel.headers.has`/`camel.properties.has` map methods remain).
- MiniJinja: `has_header("k")` and `has_property("k")` callable values.
- JSONPath and XPath: not applicable; both are body-only languages (see the
  body-only requirement).

#### Scenario: has_property separates absent from null

- **GIVEN** no property `p` set, and a property `q` explicitly set to `null`
- **WHEN** a script evaluates `has_property("p")` and `has_property("q")`
- **THEN** both `property("p")` and `property("q")` SHALL return the unit
  value, while `has_property("p")` SHALL return `false` and
  `has_property("q")` SHALL return `true`

#### Scenario: has_header separates absent from null in every key language

- **GIVEN** a Simple expression, a Rhai expression, a JavaScript expression,
  and a MiniJinja template, each reading the key `flag`, where header `flag`
  is absent
- **WHEN** each evaluates its `has_header("flag")`
- **THEN** each SHALL return `false`
- **AND GIVEN** header `flag` is then set to `null`
- **THEN** each `has_header("flag")` SHALL return `true` while the value read
  remains unit/null

#### Scenario: Script-step readers see the pre-run state

- **GIVEN** a rhai script step whose `properties` hold `k0` with the value
  `100`, and the script assigns `properties.k0 = 1` and then evaluates
  `property("k0")`, `has_property("k0")`, and `has_property("absent")`
- **WHEN** the step evaluates
- **THEN** `property("k0")` SHALL return the pre-run value `100`,
  `has_property("k0")` SHALL return `true`, `has_property("absent")` SHALL
  return `false`, and after the step the exchange SHALL hold the committed
  value `1` for `k0`

### Requirement: Read-only verb results map to native targets

A read-only verb result SHALL map to its target without degradation: a
property or header target receives the JSON value as-is (an object stays an
object); a body target receives `Text` for a string result, `Empty` for a
unit/null result, and `Json` for object, array, number, or boolean results.

#### Scenario: Map result stays an object property

- **GIVEN** a `set_property` step whose rhai expression evaluates to
  `#{ "k": 42 }`
- **WHEN** the step succeeds
- **THEN** the property SHALL hold the JSON object `{"k": 42}`, not a string

### Requirement: Body exposure is native and non-destructive

For script evaluation surfaces (Simple, Rhai, JavaScript) the `body` value
exposed to scripts SHALL be native: `Text` and `Xml` as a string, `Json` as the
native structured value, and `Empty` as the unit/null value. `Bytes` SHALL be a
byte-sequence value; in the JSON-valued surfaces (Simple, JavaScript) that is
the JSON array of integers 0-255, and in Rhai it is a Blob. MiniJinja is a
template surface, not a script surface: its context keeps the recorded template
projections (`Empty` as the empty string, `Text`/`Xml` as a string, `Json`
structured), for the inline MiniJinja language, `Bytes` is presented as UTF-8 text and SHALL
be refused with a conversion error when the bytes are not valid UTF-8 (never
lossy decoding in the language evaluation), and `Stream` is refused lazily per
the access-aware requirement. The external template component (`camel-template`,
ADR-0047) keeps its documented lossy byte projection and is not bound by this
language requirement.

In Simple template interpolation — any template whose result is a concatenation
of literal text and slot renderings rather than a single whole-slot source — a
Bytes-backed body slot SHALL render as UTF-8 text when the bytes are valid
UTF-8, and SHALL fail with a `conversion` error when they are not. The
interpolation rendering SHALL NEVER be lossy (no U+FFFD replacement) and SHALL
NEVER render the byte-sequence array. The bare-access projection is unchanged:
a whole-slot `${body}` source and every non-template read keep the byte-sequence
array, and nested field access on a Bytes body (`${body.<path>}`) keeps its
existing behavior. This rule applies to the Simple string surface only; Rhai,
JavaScript, and MiniJinja bindings are unchanged.

For every surface, `Stream` SHALL NOT be materialized implicitly: reading the
stream body's VALUE through `body` SHALL fail, and the refusal SHALL happen
only when the expression actually reads the body (see the access-aware refusal
requirement).
An access that materializes the value before failing (for example an
unsupported operator with a marker operand) is a boundary refusal and SHALL
fail the step even when handled in-script; a failure the script handles with
in-script error handling before materializing a value SHALL be suppressed per
the in-script error-handling requirement. Static type introspection and no-op
accesses that materialize no value MAY be exempt (rhai `type_of(body)` returns
`"StreamBodyRef"`; a bare discarded `body;` is optimized away).

#### Scenario: JSON body reads as a map

- **GIVEN** an exchange whose body is `Body::Json` holding `{"n": 1}`
- **WHEN** a rhai script reads `body`
- **THEN** it SHALL see a map, not an empty string, and `type_of(body)` SHALL
  be `map`

#### Scenario: Simple JSON body reads as a map

- **GIVEN** an exchange whose body is `Body::Json` holding `{"n": 1}` and a
  Simple expression `${body}`
- **WHEN** the expression evaluates
- **THEN** the result SHALL be the native JSON object `{"n": 1}`, not the
  string `{"n":1}`

#### Scenario: JavaScript JSON body reads as an object

- **GIVEN** an exchange whose body is `Body::Json` holding `{"n": 1}` and a
  JavaScript expression `camel.body.n`
- **WHEN** the expression evaluates
- **THEN** the result SHALL be the native number `1`

#### Scenario: Bytes read as a byte-sequence array

- **GIVEN** an exchange whose body is `Body::Bytes` holding `[0, 128, 255]`
  and a Simple `${body}` expression and a JavaScript `camel.body` expression
- **WHEN** each evaluates
- **THEN** each SHALL produce the JSON array `[0, 128, 255]`, with no lossy
  UTF-8 decoding

#### Scenario: Bytes embedded in an interpolated template render as UTF-8 text

- **GIVEN** an exchange whose body is `Body::Bytes` holding `hello` (valid
  UTF-8) and a Simple template `pre${body}post`
- **WHEN** the template evaluates
- **THEN** the result SHALL be the string `prehellopost`, with no brackets,
  no byte list, and exactly one concatenation of the slot rendering
- **AND GIVEN** a template `status=${header.code} body=${body}` with header
  `code` = `200` and a body holding `ok`
- **WHEN** the template evaluates
- **THEN** the result SHALL be the string `status=200 body=ok`

#### Scenario: MiniJinja refuses non-UTF-8 Bytes instead of lossy text

- **GIVEN** an exchange whose body is `Body::Bytes` holding invalid UTF-8 and
  a MiniJinja template that renders `{{ body }}`
- **WHEN** the template renders
- **THEN** rendering SHALL fail with a `conversion` error; the bytes SHALL NOT
  be silently replaced with U+FFFD

#### Scenario: Simple interpolation refuses non-UTF-8 Bytes with a typed conversion error

- **GIVEN** an exchange whose body is `Body::Bytes` holding bytes that are not
  valid UTF-8 and a Simple template `body=${body}`
- **WHEN** the template evaluates
- **THEN** the evaluation SHALL fail with a `conversion` error; the result
  SHALL NOT contain U+FFFD replacement characters and SHALL NOT be a byte list

#### Scenario: Stream body fails loudly

- **GIVEN** an exchange whose body is `Body::Stream`
- **WHEN** an expression consumes the stream body's value through `body`
  (method call, indexing, materializing capture into a variable in Simple or
  Rhai, function argument, result position, or a MiniJinja consuming operation)
- **THEN** the evaluation SHALL fail with a `conversion` error for Simple and
  Rhai, and with the language's existing payload-free refusal for JavaScript
  and MiniJinja; the stream SHALL NOT be silently read as null, an empty
  string, or lossy text

#### Scenario: Stream type introspection is exempt

- **GIVEN** an exchange whose body is `Body::Stream`
- **WHEN** a rhai script evaluates `type_of(body)` without reading the value
- **THEN** the script SHALL succeed, returning the static marker name
  `"StreamBodyRef"`; the stream SHALL NOT be consumed or changed

#### Scenario: Handled stream-read guard is suppressed

- **GIVEN** an exchange whose body is `Body::Stream` and a script that wraps
  a stream-read guard failure in in-script error handling and returns a
  fallback value
- **WHEN** the step evaluates the script
- **THEN** the step SHALL succeed with the fallback value; the handled read
  SHALL NOT fail the step

#### Scenario: Handled indexing error is suppressed

- **GIVEN** an exchange whose body is `Body::Stream` and a script that wraps
  an indexing access (`body[0]`, which the engine rejects before reading the
  value) in in-script error handling and returns a fallback value
- **WHEN** the step evaluates the script
- **THEN** the step SHALL succeed with the fallback value; the stream SHALL
  be unconsumed

#### Scenario: Discarded statement read is a no-op

- **GIVEN** an exchange whose body is `Body::Stream` and a rhai script whose
  only body access is a bare discarded statement expression (`body;`)
- **WHEN** the step evaluates the script on the engine's default optimization
  level
- **THEN** the step SHALL succeed; no value SHALL be materialized and the
  stream SHALL NOT be consumed

### Requirement: Mutating scripts write back the body only when assigned

A mutating script step SHALL write the body back only if the post-evaluation
body is **observably changed after normalization** relative to the normalized
pre-run snapshot. The body is observably changed after normalization when the
normalized post-run body differs from the normalized pre-run snapshot, with the
same value conversion applied to both sides BEFORE converting to a `Body`; an
unchanged value that changes representation (for example JSON `10.0` surviving
as an integral number through JavaScript) SHALL therefore compare equal and
SHALL NOT be written back. For JavaScript, the snapshot SHALL be captured
inside the same worker evaluation job that runs the script, immediately before
execution, ONLY for mutating evaluation (`sentinel.is_none()`); read-only
evaluation does not capture it and sets the field to the inbound body. The
snapshot is carried on the existing `JsEvalResult`; no separate blocking job
and no new `JsEngine` trait method SHALL be added. Rhai already captures its
pre-evaluation snapshot inside its mutating evaluation (`eval_mut_sync`); this
change does not alter that mechanism. The body assign-only detection binds
every mutating language, including `rhai` and `js`. A script that only sets
headers or properties SHALL leave the body bit-identical, variant included
(`Json`, `Xml`, `Bytes`, `Stream`, `Empty`). A JavaScript `Body::Stream` that
is neither read nor replaced SHALL remain the original `Body::Stream`; a
replacement of the `camel.body` property SHALL write the replacement value.

For JavaScript, assigning `null` to the body SHALL make it `Body::Empty`. A
`null` assignment on a JavaScript `Body::Empty` body SHALL be a no-op (the
normalized snapshot is also null). A JavaScript `Body::Bytes` body is exposed
as an integer array, so a `null` assignment on it SHALL be a real change and
SHALL make it `Body::Empty`. For Rhai, `Bytes` is exposed as a Blob, so
`body = ()` on a Rhai `Bytes` body is a real assignment and SHALL make it
`Body::Empty`; a Rhai `Empty` body is already unit, so `body = ()` SHALL leave
it `Body::Empty`.

#### Scenario: Header-only script preserves a JSON body

- **GIVEN** an exchange with a `Body::Json` body and a `script:` step that
  only sets one header
- **WHEN** the step succeeds
- **THEN** the body SHALL still be `Body::Json` and bit-identical to the input

#### Scenario: Header-only script preserves an XML body variant

- **GIVEN** an exchange with a `Body::Xml` body and a `script:` step that
  only sets one header
- **WHEN** the step succeeds
- **THEN** the body SHALL still be `Body::Xml`; exposing it to the script as
  a string SHALL NOT change its variant

#### Scenario: JS header-only script preserves an XML body

- **GIVEN** an exchange with a `Body::Xml` body and a `js` `script:` step that
  only sets one header
- **WHEN** the step succeeds
- **THEN** the body SHALL still be `Body::Xml`, so a later HTTP reply keeps its
  `application/xml` content type

#### Scenario: JS header-only script preserves an integral-float JSON body

- **GIVEN** an exchange with a `Body::Json` body containing the number `10.0`
  and a `js` `script:` step that only sets one header
- **WHEN** the step succeeds
- **THEN** the body SHALL still be `Body::Json` with the original `10.0` value

#### Scenario: Same-value assignment writes nothing

- **GIVEN** a property holding the integer `1` and a **rhai** `script:` step
  that assigns the same value `1` to it again
- **WHEN** the step succeeds
- **THEN** the property SHALL keep its original stored value handle; the
  re-assignment SHALL be detected as a no-op. Assigning a value of a
  DIFFERENT type with the same numeric meaning (for example `1.0` where `1`
  was stored) SHALL be detected as a change and written back with the new
  type.

#### Scenario: JS null body assignment yields Empty

- **GIVEN** an exchange with a `Body::Text` body and a `js` `script:` step
  that assigns `camel.body = null`
- **WHEN** the step succeeds
- **THEN** the body SHALL be `Body::Empty`, not `Body::Json(Null)`

#### Scenario: JS null on Bytes or Empty is a no-op

- **GIVEN** an exchange with a `Body::Bytes` body and a `js` `script:` step
  that assigns `camel.body = null`
- **WHEN** the step succeeds
- **THEN** the body SHALL remain `Body::Bytes`; a null assignment on a JS
  `Body::Empty` body SHALL likewise remain `Body::Empty` (JS exposes both as
  `null`)

#### Scenario: JS null on Bytes is a change

- **GIVEN** an exchange with a `Body::Bytes` body and a `js` `script:` step
  that assigns `camel.body = null`
- **WHEN** the step succeeds
- **THEN** the body SHALL be `Body::Empty` (JavaScript Bytes are exposed as an
  integer array, so null is a real change); a null assignment on a JavaScript
  `Body::Empty` body SHALL remain `Body::Empty`

#### Scenario: Rhai unit assignment on Bytes is a change

- **GIVEN** an exchange with a `Body::Bytes` body and a rhai `script:` step
  that assigns `body = ()`
- **WHEN** the step succeeds
- **THEN** the body SHALL become `Body::Empty` (Rhai exposes `Bytes` as a Blob,
  so the unit assignment is a real change)

#### Scenario: Rhai unit assignment on Empty is unchanged

- **GIVEN** an exchange with a `Body::Empty` body and a rhai `script:` step
  that assigns `body = ()`
- **WHEN** the step succeeds
- **THEN** the body SHALL remain `Body::Empty`

### Requirement: Mutating scripts write back only changed entries

A mutating script step SHALL write back only the header and property entries
whose values the script changed. Unchanged entries SHALL keep their original
JSON value and type. Keys the script removed SHALL be removed from the
Exchange. The step SHALL validate every pending change, body included, before
committing any of them; a conversion failure SHALL leave the Exchange with no
partial mutation.

For JavaScript, the comparison SHALL use the same value conversion on both
sides, so an unchanged value whose representation changed through the
JavaScript round-trip (an integral `f64` such as `10.0` becoming the integer
`10`, recursively inside arrays and objects) compares equal and SHALL NOT be
written back. Untouched entries SHALL keep their original JSON number form.

#### Scenario: Untouched map property stays an object

- **GIVEN** a property holding `{"a": [1,2]}` and a `script:` step that
  modifies a different property
- **WHEN** the step succeeds
- **THEN** the untouched property SHALL still hold the JSON object `{"a": [1,2]}`

#### Scenario: Untouched JS float header keeps its representation

- **GIVEN** a header `n` holding the JSON number `10.0` and a `js` `script:`
  step that modifies a different header
- **WHEN** the step succeeds
- **THEN** header `n` SHALL still hold `10.0` (not the integer `10`)

#### Scenario: Conversion failure commits nothing

- **GIVEN** a `script:` step that changes one property to a valid value and
  another to a value the engine cannot represent
- **WHEN** the write-back conversion fails
- **THEN** neither change SHALL be applied; the Exchange SHALL keep its
  pre-step state

### Requirement: Read-only expressions cannot mutate the Exchange

In Rhai read-only expressions and predicates, Exchange-mutating script calls
(`set_header()`, `set_property()`), any assignment or update to a root
variable named `body`, `headers`, or `properties` (direct, dotted,
computed/index, or nested), and a **mutating method call** on one of those
roots — where the method name is one of the mutating methods rhai registers
for the Map type (`set`, `clear`, `remove`, `mixin`, `fill_with`, `drain`,
`retain`) or for the string type (`append`, `clear`, `remove`, `truncate`,
`pop`, `make_upper`, `make_lower`, `set`, `crop`, `replace`, `pad`) —
SHALL be rejected at expression compilation time. `trim` is excluded: the engine shadows it to a pure by-value function, so `body.trim()` stays accepted. The check covers chains:
the receiver may be dotted (`headers.get("a").clear()`), indexed
(`headers["a"].clear()`), or leave the mutator mid-chain (`headers.remove("x").len()`) or followed by a
bracket link (`headers.remove("a")["b"]`, with or without a trailing
pure link). Computed index receivers are decided
precisely: a bracket operand is an independent chain resolved at its own
root, so an operand chain on a local variable
(`headers[keys.remove("a")]`, `local[body].clear()`) is NOT rejected via
the outer root, while an operand chain that mutates a read-only root is
rejected naming the operand's own root
(`headers[properties.remove("key")]` names `properties`, not `headers`).
The check is **conservative**: a local
variable that shadows one of those names SHALL also be rejected, and a
dot-chain rooted at one of those names whose spine contains a mutating
method SHALL be rejected even when an intermediate call returns a clone (for
example `headers.get("a").clear()`). Method names registered only for
array/blob containers (which a `body` variable can also bind as:
`push`, `insert`, `splice`, …) are OUT OF SCOPE of this change and keep
their current behavior; pure method calls (`headers.len()`,
`headers.get("a")`, `properties.keys()`) SHALL remain accepted. A local
JavaScript variable named `body`/`headers`/`properties` is NOT rejected;
JavaScript's compile-time walk covers only the statically-decidable `camel.*`
mutation surface (`camel-language-js/src/expression.rs::
reject_read_only_mutation`: `camel.body = ...` including compound assignment
and update, `delete camel.body`, `camel.set_property(...)`,
`camel.set_header(...)`, `camel.headers.set/remove`,
`camel.properties.set/remove`, static computed
members, and destructuring targets). JavaScript's UNDECIDABLE dynamic forms
(`camel[expr]`, an aliased method
reference, host-style `Object.defineProperty` / `Reflect.set`) stay refused
at RUNTIME by the read-only snapshot's throwing traps, never silently
discarded; a read-only `camel.set_header(...)` call that reaches runtime
through an undecidable dynamic form is refused by the same read-only
sentinel as `camel.set_property(...)`, with the same typed error and
`script:` hint.
Rhai also seeds read-only evaluation with owned working-copy
snapshots, but it has no JavaScript-style throwing mutation traps over them,
so the create-time walk is Rhai's only rejection mechanism for these forms.
This change closes the former known-remaining gap of Rhai method-call
mutations (rc-qpjps). The Rhai error SHALL point the author to a mutating
surface that exists: a `script:` step assigning `headers["k"] = value`,
`properties["k"] = value`, or `body = value`. The rejection is immediate: no
deprecation period (owner decision 2026-10-02).

#### Scenario: set_property in a read-only expression is a compile error

- **GIVEN** a `set_property` step whose rhai expression contains
  `set_property("k", 1)`
- **WHEN** the route is added
- **THEN** route addition SHALL fail with a compile error naming the call and
  pointing to the mutating map-assignment surface

#### Scenario: index assignment to headers is a compile error

- **GIVEN** a `set_property` step whose rhai expression contains
  `headers["x"] = "1"`
- **WHEN** the route is added
- **THEN** route addition SHALL fail with a compile error; the write SHALL NOT
  be silently discarded

#### Scenario: body assignment is a compile error

- **GIVEN** a `set_property` step whose rhai expression contains
  `body = "changed"`
- **WHEN** the route is added
- **THEN** route addition SHALL fail with a compile error

#### Scenario: nested computed assignment is a compile error

- **GIVEN** a `set_property` step whose rhai expression contains
  `properties["a"]["b"] = "c"`
- **WHEN** the route is added
- **THEN** route addition SHALL fail with a compile error

#### Scenario: compound update is a compile error

- **GIVEN** a `set_property` step whose rhai expression contains
  `headers["x"] += 1`
- **WHEN** the route is added
- **THEN** route addition SHALL fail with a compile error

#### Scenario: a shadowing local name is rejected conservatively

- **GIVEN** a rhai expression `let headers = #{}; headers["x"] = 1`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with the same compile error (documented
  conservative false-positive)

#### Scenario: mutating method call on headers is a compile error

- **GIVEN** a rhai read-only expression containing `headers.clear()`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`clear`) and the root (`headers`) and pointing to the `script:` step

#### Scenario: mutating method call with arguments is a compile error

- **GIVEN** a rhai read-only expression containing
  `headers.remove("x")`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`remove`) and the root (`headers`)

#### Scenario: mutating method call on properties is a compile error

- **GIVEN** a rhai read-only expression containing `properties.clear()`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method and the
  root (`properties`)

#### Scenario: mutating method call on body is a compile error

- **GIVEN** a rhai read-only expression containing `body.append("x")`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`append`) and the root (`body`)

#### Scenario: chained receiver ending in a mutating method is a compile error

- **GIVEN** a rhai read-only expression containing
  `headers.get("a").clear()`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method and the
  root (documented conservative false-positive: `get` returns a clone, the
  descent cannot see clone boundaries)

#### Scenario: statement-level mutating method call is a compile error

- **GIVEN** a rhai read-only expression containing the statement
  `headers.clear();`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with the same compile error

#### Scenario: indexed receiver ending in a mutating method is a compile error

- **GIVEN** a rhai read-only expression containing
  `headers["a"].clear()`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`clear`) and the root (`headers`)

#### Scenario: mutator mid-chain is a compile error

- **GIVEN** a rhai read-only expression containing
  `headers.remove("x").len()`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`remove`) and the root (`headers`)

#### Scenario: bracket operand on a local is not rejected via the outer root

- **GIVEN** a rhai read-only expression containing
  `let keys = #{a: "x"}; headers[keys.remove("a")]`
- **WHEN** the expression is created
- **THEN** creation SHALL succeed: the bracket operand is an independent
  chain rooted at the local `keys`, not at `headers`

#### Scenario: merged bracket-and-method node does not re-root at the key

- **GIVEN** a rhai read-only expression containing
  `let local = #{a: #{}}; local[body].clear()`
- **WHEN** the expression is created
- **THEN** creation SHALL succeed: the receiver is the local `local`; the
  bracket key `body` SHALL NOT be treated as the receiver root

#### Scenario: bracket operand mutation is attributed to the operand root

- **GIVEN** a rhai read-only expression containing
  `headers[properties.remove("key")]`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`remove`) and the root (`properties`), not `headers`

#### Scenario: mutator followed by a bracket link is a compile error

- **GIVEN** a rhai read-only expression containing
  `headers.remove("a")["b"]`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`remove`) and the root (`headers`)

#### Scenario: mutator followed by a bracket link and a trailing pure link is a compile error

- **GIVEN** a rhai read-only expression containing
  `headers.remove("a")["b"].len()`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a compile error naming the method
  (`remove`) and the root (`headers`)

#### Scenario: pure method calls stay accepted

- **GIVEN** rhai read-only expressions containing `headers.len()`,
  `headers.get("a")`, `properties.keys()`, and `properties.is_empty()`
- **WHEN** each expression is created
- **THEN** creation SHALL succeed for each of them

#### Scenario: mutating script step still accepts method calls

- **GIVEN** a mutating `script:` step (non-read-only rhai) containing
  `headers.clear()`
- **WHEN** the script is created
- **THEN** creation SHALL succeed; the create-time read-only walk SHALL NOT
  apply to mutating mode

#### Scenario: read-only camel.set_header is rejected at create time

- **GIVEN** a read-only js expression whose source calls
  `camel.set_header("k", "v")`
- **WHEN** the expression is created
- **THEN** creation SHALL fail via the existing compile-time walk (the
  `set_header` name is already in the rejected mutator set)

#### Scenario: read-only camel.set_header throws at runtime like set_property

- **GIVEN** a read-only js expression whose source is
  `const m = camel.set_header; m("k", "v"); true` (an undecidable dynamic
  form, so creation succeeds)
- **WHEN** the expression evaluates against an exchange without header `k`
- **THEN** evaluation SHALL fail with the same typed read-only error and
  `script:` hint that an aliased `camel.set_property("k", "v")` call
  produces, and the header SHALL remain absent

### Requirement: Read surface parity across evaluation modes

Read-only and mutating evaluation SHALL expose the same read surface within
each language's native data model: a body view, header and property views, and
the reader and key-presence functions the language supports. The Rhai
read-only scope SHALL include the `properties` variable, and the Rhai script-step (mutating) engine
SHALL register `header()`, `property()`, `has_header()`, and `has_property()`
backed by the pre-evaluation snapshot maps. JavaScript SHALL expose
`camel.header(name)`, `camel.property(name)`, `camel.has_header(name)`, and
`camel.has_property(name)`, and SHALL expose `camel.set_header(name, value)`
as a mutator mirroring `camel.set_property(name, value)` against the live
headers view. MiniJinja SHALL expose `header(name)`,
`property(name)`, `has_header(name)`, and `has_property(name)` beside its
`body`, `headers`, and `exchangeProperty` context entries, plus a
`properties` context entry that resolves to the same Exchange property map as
`exchangeProperty` — a second template name for the same map, not a new data
source; `exchangeProperty` remains for back-compat. The `properties` entry
counts toward `max-context-size` exactly as every other context entry does.
Simple SHALL expose
`has_header(name)` and `has_property(name)` beside its `header.<name>` and
`exchangeProperty.<name>` accessors.

#### Scenario: property() works in a filter predicate

- **GIVEN** a route whose `filter` predicate reads `property("level")`
- **WHEN** the predicate evaluates
- **THEN** the read SHALL succeed with the same value a `script:` step would
  see

#### Scenario: property() works in a rhai script step

- **GIVEN** a rhai `script:` step whose source is `property("level")`
- **WHEN** the step evaluates
- **THEN** the read SHALL succeed with the same value the read-only predicate
  would see

#### Scenario: properties map is readable in a rhai read-only expression

- **GIVEN** a rhai expression `properties["level"]` and an exchange with
  property `level` set
- **WHEN** the expression evaluates
- **THEN** the read SHALL succeed with the property value

#### Scenario: rhai script readers see the pre-run snapshot

- **GIVEN** a rhai `script:` step with source
  `headers["k"] = "new"; header("k")` and an exchange whose header `k` is
  `"old"`
- **WHEN** the step evaluates
- **THEN** `header("k")` SHALL return `"old"` (the pre-evaluation snapshot),
  while the assigned map write is still propagated; this differs from
  JavaScript, whose `camel.headers.get("k")` observes the live mutated map

#### Scenario: key-presence readers work in read-only and mutating modes

- **GIVEN** an exchange with property `level` set and no header `level`
- **WHEN** a read-only predicate and a mutating script each evaluate
  `has_property("level")` and `has_header("level")`
- **THEN** both SHALL return `true` for the property and `false` for the
  header in both modes

#### Scenario: JS readers see live mutations

- **GIVEN** a js `script:` step with source
  `camel.headers.set("k", "new"); camel.headers.get("k")` and an exchange whose
  header `k` is `"old"`
- **WHEN** the step evaluates
- **THEN** `camel.headers.get("k")` SHALL return `"new"` (live behavior,
  unchanged)

#### Scenario: minijinja properties alias resolves the same map as exchangeProperty

- **GIVEN** an exchange with property `k` set to `"v"`
- **WHEN** `{{ properties.k }}` and `{{ exchangeProperty.k }}` are each
  rendered by a MiniJinja expression against that exchange
- **THEN** both renderings SHALL produce `"v"` (identical output)

#### Scenario: minijinja exchangeProperty stays available

- **GIVEN** an existing template using `{{ exchangeProperty.k }}`
- **WHEN** it renders against an exchange with property `k` set
- **THEN** the rendering SHALL succeed unchanged (back-compat)

#### Scenario: minijinja properties alias respects strict undefined

- **GIVEN** an exchange without property `missing`
- **WHEN** `{{ properties.missing }}` renders under strict-undefined (S2)
- **THEN** rendering SHALL fail with the same undefined-path error class
  `{{ exchangeProperty.missing }}` produces

#### Scenario: minijinja properties entry counts toward max-context-size

- **GIVEN** an exchange with an empty body, no headers, and only property
  `k` = `"v"`
- **WHEN** the bounded context build runs with `max-context-size` = `76`
- **THEN** the build SHALL succeed (the serialized context is 76 bytes with
  both `exchangeProperty` and `properties` present); with `max-context-size`
  = `75` the build SHALL fail with the context-size error

#### Scenario: camel.set_header writes back to exchange headers

- **GIVEN** a js `script:` step with source
  `camel.set_header("k", "v"); camel.headers.get("k")`
- **WHEN** the step evaluates against an exchange without header `k`
- **THEN** the script result SHALL be `"v"` (live view observes the write)
  and the Exchange SHALL carry header `k` = `"v"` after the step

### Requirement: Predicate results are strictly boolean

A predicate result SHALL be a boolean. A non-boolean result SHALL be a
`type-mismatch` error. Truthiness coercion SHALL NOT be applied (owner
decision 2026-10-02: strict, no staging).

JSONPath predicates SHALL additionally support an explicit `predicate_mode`
with values `strict` and `matches`; `strict` SHALL be the default and SHALL
behave exactly as above. In `matches` mode, evaluation SHALL inspect the raw
match sequence before value-source normalization: zero matches (including a
missing path) SHALL produce `false`; exactly one boolean match SHALL produce
that boolean (a literal `false` SHALL stay `false`); every other non-empty
match sequence SHALL produce `true`. `matches` mode SHALL NOT import XPath
`boolean()` value rules: an empty string and `0` SHALL produce `true`.
JSONPath value-source (expression) typing SHALL remain unchanged in both
modes, and XPath behavior SHALL remain unchanged. Evaluation failures SHALL
remain typed errors in every mode and SHALL NOT be coerced to `false`.
Error messages SHALL name the expression and the value kind only, never
payload values.

#### Scenario: Non-boolean predicate result fails

- **GIVEN** a `filter` predicate whose script returns the string `"false"`
- **WHEN** the predicate evaluates
- **THEN** the step SHALL fail with a `type-mismatch` error; the string SHALL
  NOT be coerced to a boolean

#### Scenario: Explicit JSONPath matches mode coerces by cardinality

- **GIVEN** a JSONPath predicate created with `predicate_mode: matches`
- **WHEN** it evaluates a query returning, in turn: an object match, a
  multi-match sequence, a single empty string, the string `"false"`, the
  number `0`, an existing `null` value, a missing path, and a literal
  `false` boolean
- **THEN** the result SHALL be `true` for every non-empty match sequence
  (including the empty string, `"false"`, `0`, and the existing `null`),
  `false` for the missing path, and `false` for the sole literal `false`
  boolean

#### Scenario: Matches mode parity with XPath boolean()

- **GIVEN** equivalent JSON and XML fixtures with zero, one, and multiple
  item matches
- **WHEN** a `matches`-mode JSONPath predicate and an XPath
  `boolean(/order/items/item[price>10])` predicate evaluate the same fixture
  set
- **THEN** both SHALL return the same boolean for every fixture, including
  a sole `false` boolean equal to `boolean(false())`

### Requirement: Predicate errors propagate

A predicate evaluation error SHALL propagate per the error requirements of
this capability for `filter`, `choice/when`, `loop while`, `validate`, catch
`when`/`on_when`, and finally `on_when`. For catch `when`, the predicate error
SHALL replace the original error, and the original error SHALL be preserved as
its cause.

#### Scenario: catch-when failure chains the cause

- **GIVEN** a `do_try` block that fails with error A, and a `catch` clause
  whose `when` predicate itself fails
- **WHEN** the clause evaluates
- **THEN** the resulting route error SHALL be the predicate error, and error A
  SHALL be retrievable as its cause

### Requirement: Evaluation failure metrics

Each language evaluation failure SHALL increment a counter metric labeled with
at least `{language, route, verb, class}`, per the project's metric label
rules. The counter SHALL be named `language_eval_failures_total` (exported as
`camel_language_eval_failures_total`) and SHALL increment exactly once per
top-level `CamelError::ExpressionFailed` surfaced by the route step loop. The
`class` label value SHALL come from the typed `ExpressionErrorClass` stable
name (`runtime`, `arithmetic`, `type-mismatch`, `function-not-found`, `limit`,
`timeout`, `conversion`, `parse`), never from message text. The `route` label
SHALL carry the route id. Label values SHALL be limited to the language, the
route id, the verb and the class; the cause, the conversion detail, the
position and any exchange data SHALL NOT be used as label values. A failure
that a route error handler recovers after the step failed SHALL still be
counted, because the evaluation failed. Retries performed inside the route
error handler SHALL NOT increment the counter again: one exhausted retry
sequence counts once. An `ExpressionFailed` wrapped inside
another error's cause chain SHALL NOT be counted. An `ExpressionFailed`
raised by the error handler itself (a catch or onWhen predicate failure) is
outside this requirement and SHALL NOT be counted. Emission SHALL use the
existing `MetricsCollector` counter surface and SHALL NOT require a new trait
method, so every existing collector implementation keeps compiling. The
counter SHALL NOT be gated by a metric-family lever, matching the
non-disableable error family.

#### Scenario: Metric records class and verb

- **GIVEN** a route whose `set_property` rhai expression fails with class
  `arithmetic`
- **WHEN** the step fails
- **THEN** the evaluation-failure metric SHALL increment with labels language
  `rhai`, the route id, verb `set_property`, class `arithmetic`

#### Scenario: Handler-recovered failure still counts

- **GIVEN** a route whose language step fails and whose error handler handles
  the failure so the exchange continues
- **WHEN** the step fails
- **THEN** the evaluation-failure metric SHALL increment once for that step

#### Scenario: Segment predicate failure is counted

- **GIVEN** a `filter` step whose predicate language fails to evaluate
- **WHEN** the segment step fails
- **THEN** the evaluation-failure metric SHALL increment with the filter verb
  and the typed class, exactly once

#### Scenario: Retry does not double count

- **GIVEN** a route with a retry policy whose language step fails on every
  attempt
- **WHEN** the retry sequence is exhausted
- **THEN** the evaluation-failure metric SHALL increment once, not once per
  attempt

#### Scenario: Label values exclude exchange data

- **GIVEN** a language expression that fails while operating on a body
  containing a sentinel string
- **WHEN** the metric is emitted
- **THEN** no label value SHALL contain the sentinel, the cause text, the
  conversion detail, or the script position

### Requirement: Evaluation failure span attributes

The failing step's span SHALL record the error class and the script position as
span attributes. The class attribute SHALL be `camel.expression.class` carrying
the typed class's stable lowercase name. The position attribute SHALL be
`camel.expression.position` carrying the `line:column` rendering of the
1-based script position. The position attribute SHALL be absent when the
language reports no position; no empty or zero placeholder SHALL be written.
The local `tracing` step span SHALL expose the same values through the
`expression_class` and `expression_position` fields. The attributes SHALL ride
the existing step span; no parallel span tree SHALL be created.

#### Scenario: Span carries class and position

- **GIVEN** tracing enabled and a step whose expression fails at line 3,
  column 8
- **WHEN** the step fails
- **THEN** the step span SHALL carry the class and position `3:8` as
  attributes

#### Scenario: No position attribute when the language reports none

- **GIVEN** tracing enabled and a step whose language error carries no position
- **WHEN** the step fails
- **THEN** the step span SHALL carry the class attribute and SHALL NOT carry a
  position attribute

#### Scenario: Segment step span carries the attributes

- **GIVEN** tracing enabled and a `filter` predicate that fails at a known
  position
- **WHEN** the segment step fails
- **THEN** the segment step span SHALL carry the class and position attributes

### Requirement: camel test shows typed evaluation errors

`camel test` output for a failed exchange SHALL show the full typed evaluation
error: class, position, and step identification, not a generic failure line. A
propagated evaluation failure SHALL render through the typed `CamelError`
`Display`, naming the class, language, verb, step id, route id and position
when the language reports one. The change
SHALL NOT alter assertion verdicts or the exit-code precedence. Rendered output
SHALL NOT contain exchange data.

#### Scenario: Test output names the failing expression

- **GIVEN** a test route whose `filter` expression fails at a known position
- **WHEN** `camel test` runs the route
- **THEN** the failure output SHALL include the class, the position, and the
  step id

#### Scenario: Output stays redacted

- **GIVEN** a failing language expression whose input body contains a sentinel
  string
- **WHEN** `camel test` renders the failure
- **THEN** the rendered output SHALL NOT contain the sentinel

### Requirement: A value-source mapping is never a literal

A YAML or JSON mapping directly under `set_body` or `transform` SHALL be treated
as value-source configuration, never as an implicit literal object. A mapping
that fails `SetBodyConfig` deserialization SHALL produce
`Err(CamelError::RouteError)` during shared route lowering. Explicit
`value: {...}` objects SHALL remain literal bodies. Existing valid configs,
scalars, arrays, null and bare `${...}` string behavior SHALL remain unchanged.
Existing exactly-one-source validation SHALL remain unchanged.

The failure message SHALL begin with the verb followed by `:`; it SHALL include
the alternatives `` `value`, `language`+`source`, `simple`, `rhai`, `jsonpath`, `xpath` ``
in that order and the hint `To set an object literal body, wrap it:` followed by
`{verb}: { value: { ... } }`. Messages SHALL NOT include map values or raw serde
error details. Unknown keys SHALL be listed lexicographically, backticked,
separated by `, `, after `unknown key(s)`, before `in value-source mapping`.
When there are no unknown keys, a wrong-type field SHALL be identified by fixed
text `wrong type for key` followed by its backticked name. If several fields have
wrong types, the first in declaration order (`language`, `source`, `simple`,
`rhai`, `jsonpath`, `xpath`) SHALL be reported. Unknown keys SHALL take priority.
An unexpected object failure SHALL still be rejected without echoing values.

The generated JSON schema SHALL restrict the literal alternative to string,
number, boolean, array and null. Objects SHALL validate only as `SetBodyConfig`.
Both generated schema copies SHALL agree; camel-lint's container-key derivation
SHALL remain unchanged. The broad TS binding SHALL remain advisory; JSON schema
SHALL be documented as the enforcement artifact.

#### Scenario: Unknown map key is rejected on both verbs and formats

- **GIVEN** YAML or JSON containing `set_body: {constant: ok}` or its `transform` equivalent
- **WHEN** the route is parsed and lowered
- **THEN** it SHALL fail with `RouteError`, its verb prefix, offending key `constant`, all valid alternatives and a `value: {` hint; the invalid route SHALL NOT reach registration

#### Scenario: Mixed keys and sorted unknown keys

- **GIVEN** a value-source map with valid `simple` and unknown `zeta`, `alpha`, whose values contain secrets
- **WHEN** YAML or JSON lowering rejects it
- **THEN** the offending-key list SHALL be `` `alpha`, `zeta` `` and SHALL NOT include `simple` or any values; `simple` SHALL still appear in the valid-alternatives list

#### Scenario: Wrong type does not disclose its value

- **GIVEN** `set_body: {simple: 123}` or its JSON or `transform` equivalent
- **WHEN** the route is lowered
- **THEN** the message SHALL contain ``wrong type for key `simple` ``, valid alternatives and the wrapper hint, and SHALL NOT contain `123`

#### Scenario: Wrapped object and existing non-object literals remain valid

- **GIVEN** either verb in either format with `{value: {constant: ok}}`, or a scalar, array (including nested objects), null or bare `${body}` string
- **WHEN** the route is lowered
- **THEN** the wrapped object SHALL become `ValueSourceDef::Literal` with the original object; all other forms SHALL retain their existing literal or Simple-expression behavior

#### Scenario: Schema rejects bare maps and preserves containers

- **GIVEN** regenerated DSL and lint schema copies
- **WHEN** schema validation checks a bare `{constant: ok}` mapping, a wrapped object and valid configs for both verbs
- **THEN** the bare map SHALL fail, wrapped objects and valid configs SHALL pass, the copies SHALL agree and the lint container-key set SHALL remain unchanged

### Requirement: script requires a mutating expression

A script step SHALL require its registered Language to support
`create_mutating_expression`. This policy SHALL apply identically to YAML,
JSON, Rust builder, canonical/runtime commands and hot-reload DryCompile.
Compilation SHALL NOT replace a script with read-only body evaluation.

For `LanguageError::NotSupported`, both builder variants SHALL return
`CamelError::RouteError` with this byte-identical message (substituting the
requested registered language name for `{lang}`):

```
script: language '{lang}' does not support mutating expressions; a `script` step requires a language that implements MutatingExpression. To replace the body with a read-only expression, use a `set_body`/`transform` step with this language instead
```

The message SHALL NOT list built-in language names or source values. Unknown
language resolution errors and other mutating-expression creation errors SHALL
retain existing handling. Languages that support mutation SHALL retain existing
script behavior and error propagation, including custom registered Languages.
Malformed script syntax SHALL remain a hard parse failure; improving the opaque
untagged error is outside this requirement.

#### Scenario: Read-only scripts fail before execution on all surfaces

- **GIVEN** equivalent scripts using simple or jsonpath in YAML, JSON, builder, canonical/runtime commands or hot-reload DryCompile
- **WHEN** the route is compiled for add or replacement
- **THEN** compilation SHALL fail with the shared capability message, no fallback step SHALL execute and no body SHALL be replaced; a rejected replacement SHALL NOT replace the previously valid route

#### Scenario: Both builder variants produce identical errors

- **GIVEN** `BuilderStep::Script` and `BuilderStep::DeclarativeScript` with the same read-only language and source
- **WHEN** both are compiled with the same registry
- **THEN** both SHALL return `RouteError` with byte-identical messages

#### Scenario: Mutating scripts remain supported

- **GIVEN** a registered rhai, js or custom Language supporting `MutatingExpression`
- **WHEN** a script is compiled and executed
- **THEN** it SHALL execute the mutating expression with existing eval metadata and SHALL propagate failures without using `SetBody`

### Requirement: Breaking route examples preserve semantics and coverage

All current in-repository bare-map and non-mutating script examples identified
by the accepted inventory SHALL be migrated. Object fixtures SHALL use explicit
`value:` wrappers without changing their current literal JSON objects. Read-only
script examples SHALL use `transform: {language, source}` to retain body-evaluation
behavior. Parser-only script samples SHALL represent valid mutating scripts.
Foreign Apache Camel syntax and historical change archives SHALL NOT be migrated.

The basic and transformation docs SHALL include the proposal's migration text.
Related README, EIP, OpenSearch, minijinja, AST comments, route-definition comments
and DSL glossary SHALL match the policy. The glossary gate SHALL be marked
BREAKING. Tests removing `script_readonly` rows SHALL retain a surviving
`secret=abc` redaction seed and its redaction assertions.

#### Scenario: Inventory migrations include newly discovered sites

- **GIVEN** B1-B3, S1, T1-T4, four `camel-test/tests/cxf_test.rs` constant-map routes and `camel-dsl/README.md`'s simple script example
- **WHEN** the change is implemented
- **THEN** all SHALL be migrated and a per-site post-change DSL parser sweep of route files and extracted route examples under `examples/`, `benchmarks/scenarios/` and `docs/` SHALL report zero failures caused by this change; incomplete-fragment exclusions and unrelated failures SHALL be recorded

#### Scenario: Redaction coverage survives fallback removal

- **GIVEN** the expression-failure suite no longer includes read-only script rows
- **WHEN** the surviving error cases execute
- **THEN** at least one SHALL carry the `secret=abc` seed and existing redaction assertions SHALL verify that the secret is absent from the exposed diagnostics

### Requirement: Simple template expressions preserve literal text

`SimpleLanguage::create_expression` SHALL parse its source in TEMPLATE mode.
In template mode the source is literal text plus `${...}` interpolation slots
only. Characters and words outside a slot — including `=`, `<`, `>`, `!`,
`&&`, `||`, `contains`, `null`, `true`, `false`, single and double quotes, and
whitespace — SHALL be preserved verbatim (except for the two template escapes
defined below) and SHALL NOT be re-parsed as
predicate grammar. The whole source SHALL be outer-trimmed first so a YAML
block scalar's trailing newline is absorbed; whitespace inside the source SHALL
be preserved. An empty (after trim) source SHALL be a parse error. The
unclosed-`${` rule takes precedence over the raw-literal rule: a source
whose scan recognizes an unescaped `${` that is never closed is governed by
the unclosed rule, not classified as a raw literal. An unclosed `${` (an
unescaped opener recognized by the scan) SHALL always be a parse error:
creation
SHALL fail with a message naming the construct (`unclosed interpolation`) and
the byte offset of the `${` in the trimmed source. An empty (or
whitespace-only) slot (`${}`) SHALL be a parse error naming the empty
interpolation. A `${` inside slot content (nested interpolation) SHALL be a
parse error. Literal `$`, `{`, and `}` outside a `${` remain verbatim text.

Template mode has exactly two escapes. The escapes are recognized ONLY during
a single left-to-right pass over the outer-trimmed source, in literal text
outside slots, checked backslash-first, and only as non-overlapping matches
at the current cursor; text already emitted by an escape is never rescanned.
The sequence `\\` SHALL collapse to a single literal `\`;
this is a deliberate compatibility break: a template that authored `\\`
intending two literal backslashes now renders one. The 3-character sequence
`\${` SHALL render the two characters `${` as literal text — it SHALL NOT
open a slot and SHALL NOT trigger the unclosed-`${` error. A single `\`
before any other character SHALL stay verbatim and SHALL NOT consume or
protect the character after it, so that character is processed normally:
`\\${header.h}` renders a literal `\` followed by a live `header.h` slot,
while `\${header.h}` renders the literal text `${header.h}`. A trailing `\`
SHALL stay verbatim. The escape product is literal text, never a template
slot. An unclosed interpolation is defined as an UNESCAPED `${` recognized by
the scan whose slot is never closed; an escaped `\${` is never an unclosed
interpolation. The unclosed error's byte offset SHALL be the offset of the
`${` in the trimmed, undecoded source (offsets do not account for escape
collapse). The whole-slot rule is unchanged: a source that is exactly one
UNESCAPED `${...}` slot spanning the trimmed source keeps its native value;
`\${header.h}` is literal text and `\\${header.h}` is a mixed template, and
neither takes the whole-slot path. The new template-mode escapes apply only
to the template-mode literal scan: slot content and predicate mode do NOT
gain them, and predicate mode keeps its own existing quoted-string escape
conventions (a `\\` inside a predicate double-quoted string still decodes to
a single `\`). `$$` SHALL remain a non-escape.
"Simple
template mode" is Simple's own literal-plus-`${}` grammar; it is NOT the
MiniJinja template engine (ADR-0047) and NOT RouteTemplate JSON-tree
substitution (ADR-0008).

#### Scenario: Operator-looking text stays literal

- **GIVEN** an expression created from `Got -> ${header.h}` with header `h`
  equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `Got -> B`; no numeric comparison
  SHALL be attempted

#### Scenario: Keyword-looking text stays literal

- **GIVEN** an expression created from `value is null: ${header.h}` with
  header `h` equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `value is null: B`, preserving the
  word `null`

#### Scenario: Whitespace and quoting in literal text are preserved

- **GIVEN** an expression created from `${header.h} 3 items` with header `h`
  equal to `B`, and an expression created from `literal 'quoted' text`
- **WHEN** each expression is evaluated
- **THEN** the results SHALL be `B 3 items` and `literal 'quoted' text`
  respectively

#### Scenario: Angle-bracket literals do not fail

- **GIVEN** an expression created from `<order>${header.h}</order>` with header
  `h` equal to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `<order>B</order>` and no parse error SHALL be
  raised

#### Scenario: Outer trim absorbs a block-final newline

- **GIVEN** an expression source `"Got ${header.h}\n"` with header `h` equal to
  `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `Got B`, with no trailing newline, and the
  internal space of `Got ` SHALL be preserved

#### Scenario: Empty template is a parse error

- **GIVEN** an expression source `""` or `"   "`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a parse error

<!-- openspec-scenario-ops
renamed: Unclosed slot after a valid slot is a parse error -> Unclosed slot is always a parse error
-->

#### Scenario: Unclosed slot is always a parse error

- **GIVEN** expression sources `Got ${body`, `${header.h} ${`, and `${`
- **WHEN** each expression is created
- **THEN** creation SHALL fail with a parse error whose message names
  `unclosed interpolation` and the byte offset of the offending `${` in the
  trimmed source (4, 12, and 0 respectively); an unclosed `${` SHALL NOT be
  treated as literal text in any position

#### Scenario: Empty slot is a parse error

- **GIVEN** expression sources `${}` and `${   }`
- **WHEN** each expression is created
- **THEN** creation SHALL fail with a parse error whose message names the
  empty interpolation

#### Scenario: Nested interpolation is a parse error

- **GIVEN** expression sources `${${header.a}}` and `${header.a${b}`
- **WHEN** each expression is created
- **THEN** creation SHALL fail with a parse error

#### Scenario: Double backslash collapses to one literal backslash

- **GIVEN** an expression created from `C:\\tmp\\out` (template mode, no
  slot), evaluated with any exchange
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `C:\tmp\out`; an authored `\\` in a
  template SHALL collapse to a single `\` (compatibility break)

#### Scenario: Escaped dollar-brace renders a literal slot token

- **GIVEN** an expression created from `\${header.h}` with header `h` equal to
  `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the literal string `${header.h}`; no slot SHALL
  be opened and no lookup SHALL be performed

#### Scenario: Escaped dollar-brace never opens a slot and never errors

- **GIVEN** expression sources `\${}`, `\${`, and `pre \${ post`
- **WHEN** each expression is created and evaluated
- **THEN** no creation error SHALL occur (no empty-slot error, no
  unclosed-interpolation error) and the results SHALL be the literal strings
  `${}`, `${`, and `pre ${ post`

#### Scenario: Doubled backslash before a slot keeps the slot live

- **GIVEN** an expression created from `\\${header.h}` with header `h` equal
  to `B`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `\B` — a literal `\` rendered from
  the `\\` escape followed by the LIVE `header.h` slot value

#### Scenario: Lone backslash before any other character stays verbatim

- **GIVEN** expression sources `\x`, `\$`, `\{`, `a\ b`, and `x\`
- **WHEN** each expression is created and evaluated
- **THEN** the results SHALL contain the backslash verbatim and the next
  character processed normally: `\x` SHALL be `\x`, `\$` SHALL be `\$`, `\{`
  SHALL be `\{`, `a\ b` SHALL be `a\ b` (the interior space survives the
  outer trim), and `x\` SHALL be `x\` (the trailing backslash stays)

#### Scenario: Unclosed slot after a double-backslash escape is a parse error at the raw offset

- **GIVEN** an expression source `é\\${` (the `é` is two bytes; the trimmed,
  undecoded source is six bytes)
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a parse error naming
  `unclosed interpolation` at byte offset `4` — the offset of the unescaped
  `${` in the trimmed, undecoded source; the preceding `\\` escape emits one
  literal `\` and does not protect the slot opener

#### Scenario: Triple backslash before a slot token composes the two escapes

- **GIVEN** an expression source `\\\${x` (three backslashes, then `${`,
  then `x`)
- **WHEN** the expression is created and evaluated
- **THEN** the result SHALL be the literal string `\${x` — the scan consumes
  `\\` (rendering one `\`) and then `\${` (rendering `${`) as non-overlapping
  matches at the cursor, with no rescanning; no slot SHALL be opened and no
  unclosed error SHALL occur

#### Scenario: Escaped literal text between live slots

- **GIVEN** an expression created from `${header.a} \${b} ${header.c}` with
  header `a` equal to `1` and header `c` equal to `2`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `1 ${b} 2` — the escaped token
  renders literally between the two live slots

### Requirement: Simple expressions treat whole literals as raw text

An expression source with no `${...}` slot SHALL evaluate to the raw source
text, after template-mode escape processing: the value is the source with the
two template escapes already applied — each `\\` and `\${` match consumed by
the scan (non-overlapping matches at the current cursor) applies once: a
consumed `\\` renders one `\` and a consumed `\${` renders `${`; with three
backslashes before `${`, the scan consumes `\\` and then `\${` and renders
`\${` without rescanning. Quoting, boolean words, numbers, and `null` SHALL NOT be
interpreted as literals of another type. This is a deliberate value-expression
semantic; the predicate grammar is unchanged. `$$` is NOT a Simple-template
escape:
At the Simple source level, after substitution, `$${header.h}` is a literal
`$` followed by the live `${header.h}` slot, not a literal `${header.h}`.
In a route file, the env pass first turns `$$` into `$`: `$${header.h}`
reaches Simple as the whole slot `${header.h}` and retains its native value.
To render `$` plus a slot from a route file, write `$$$${header.h}`.
A literal `${...}` is produced by the template-mode `\${` escape, or through a
path that does not run the template gate — a nested literal (not gated) or an
explicit script string.

#### Scenario: Quoted text keeps its quotes

- **GIVEN** an expression created from `'abc'`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `'abc'`, quotes included

#### Scenario: Boolean, number, and null words are raw text

- **GIVEN** expressions created from `true`, `42`, and `null`
- **WHEN** each is evaluated
- **THEN** the results SHALL be the strings `true`, `42`, and `null`
  respectively — not `Value::Bool`, `Value::Number`, or `Value::Null`

#### Scenario: Escapes are raw text

- **GIVEN** an expression created from `"a\n"`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the five-character source text `"a\n"`, not a
  string containing a newline

### Requirement: Whole-slot expressions return the slot value

When the outer-trimmed source is exactly one `${...}` slot and nothing else,
the expression SHALL evaluate to the slot's value using the EXISTING Simple
evaluator semantics for that atom, with no added stringification. In
particular, `${body}` on a `Body::Json` body SHALL return the serialized JSON
string (existing `evaluator.rs` behavior for `Expr::Body`), while a body-field
slot `${body.items}` SHALL return the native JSON array (existing
`Expr::BodyField` behavior). A missing/absent slot value SHALL render as
`Value::Null`. In a mixed template (literal text and/or multiple slots), a
missing slot SHALL render as the empty string instead.

#### Scenario: Whole header slot returns its native value

- **GIVEN** an expression `${header.n}` and header `n` holding the JSON number
  `7`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `Value::Number` `7`, not the string `7`

#### Scenario: Whole body slot keeps existing stringification

- **GIVEN** an expression `${body}` and a `Body::Json` body `{"a":1}`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the serialized JSON string `{"a":1}` (existing
  `Expr::Body` semantics), not a native object

#### Scenario: Whole body-field slot keeps an array

- **GIVEN** an expression `${body.items}` and a JSON body `{"items":[1,2]}`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the JSON array `[1,2]`, not a string

#### Scenario: Whole missing slot returns Null

- **GIVEN** an expression `${header.missing}` with no such header
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `Value::Null`

#### Scenario: Mixed missing slot renders empty

- **GIVEN** an expression `prefix-${header.missing}-suffix`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string `prefix--suffix`

### Requirement: Bare top-level string value sources interpolate consistently

In a declarative route, a bare **top-level** string value source that contains a
`${...}` slot SHALL be compiled as a Simple template expression, whichever verb
carries it (`log:`, `set_body:`, `set_header.value`,
`set_header_if_absent.value`, `set_property.value`, `transform:`). A `${...}`
in such a bare string SHALL NOT reach the Exchange as
literal text. `set_header_if_absent` shares `SetHeaderStep` and
`parse_value_source` but is produced by REST lowering, not authored directly
(`#[serde(skip_deserializing)]`); its `value` is gated through the same helper. This covers both the bare scalar form
(`set_body: "Got ${header.h}"`) and the object `value:` form
(`set_body: {value: "Got ${header.h}"}`); both SHALL compile through one shared
helper, used by the bare body and transform arms and by `parse_value_source`
for the header/property/log value forms. A top-level bare string without a
`${...}` slot SHALL remain a literal value. A string **nested inside an object
or array literal** SHALL remain literal, gate or no gate. The same helper SHALL
serve both the YAML and JSON route compilers, and `log:` SHALL keep compiling
its bare string to a Simple expression.

#### Scenario: bare log interpolates

- **GIVEN** a step `log: "Got ${header.h}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the message SHALL be `Got B`

#### Scenario: bare set_body interpolates

- **GIVEN** a step `set_body: "Got ${header.h}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the body SHALL be the text `Got B`

#### Scenario: object value form interpolates

- **GIVEN** a step `set_body: {value: "Got ${header.h}"}` with header `h`
  equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the body SHALL be the text `Got B`, compiled through the same
  shared helper as the bare scalar form

#### Scenario: bare set_header value interpolates

- **GIVEN** `set_header: {key: x, value: "Got ${header.h}"}` with header `h`
  equal to `B` and no explicit `simple:`
- **WHEN** the route is compiled and the step runs
- **THEN** header `x` SHALL be the string `Got B`

#### Scenario: plain literal is unchanged

- **GIVEN** a step `set_body: "order"` with no `${...}`
- **WHEN** the route is compiled
- **THEN** the value source SHALL remain a literal string `order`

#### Scenario: a formerly-literal template-looking string now fails to compile

- **GIVEN** a step `set_body: "echo ${HOME}"` (or a JS template payload such as
  `` set_body: "`${name}`" ``) intended as a literal string
- **WHEN** the route is compiled
- **THEN** compilation SHALL fail with an `unrecognized token` parse error
  (the top-level string is now gated and `${HOME}` is not a valid Simple atom).
  This is a BREAKING change; the commit carries `!:` or `BREAKING CHANGE:`

#### Scenario: nested literal is not gated

- **GIVEN** a step `set_body: {value: {nested: "${header.h}"}}` (or an
  equivalent JSON object literal)
- **WHEN** the route is compiled
- **THEN** the nested string SHALL remain the literal `"${header.h}"`; only a
  top-level string SHALL be gated

#### Scenario: JSON and YAML agree

- **GIVEN** the same route authored once in YAML and once in JSON, each with a
  bare top-level `set_body: "Got ${header.h}"`
- **WHEN** both are compiled to declarative routes
- **THEN** both SHALL produce a Simple template expression with the same source

### Requirement: Environment and job-argument substitutions are trusted
Route-source substitution SHALL handle `${env:NAME}` ONLY and SHALL fail
closed for an unescaped `${arg:NAME}`. `${arg:NAME}` is NOT substituted on the
route path: the tree walk passes an empty argument lookup and fails closed
(`camel-dsl/src/env_interpolation.rs`,
`interpolate_env_tree_with_provenance` calls `interpolate_value(..., &|_| None,
...)`), so an unescaped `${arg:NAME}` in a route source SHALL fail to load. Job
arguments SHALL be substituted only on the `camel-cli` job execution/send path
(`crates/camel-cli/src/commands/job/document.rs`, `interpolate_with_args`).
Substituted text is trusted operator configuration (ADR-0032); a `${...}` token
it introduces MAY be interpreted as a template slot. The `$${...}` escape form
(`$${env:X}` / `$${arg:X}`) emits the literal text `${...}`, which the template
gate then treats as a `lang:` slot.

Substitution SHALL NOT carry provenance into the template gate: substituted
text is template-active and SHALL be handled byte-identically to authored text
at the same position. To keep a literal `${...}` in a template-gated position,
the text the gate sees SHALL carry the Simple template escape `\${`: in a route
file the author writes `\$${env:NAME}` (the env pass yields `\${env:NAME}`;
Simple renders the literal `${env:NAME}`), and inside an environment value or
job argument the value author writes `\${...}`. In a double-quoted YAML scalar
the backslash is written `\\`. Positions outside the template gate (endpoint
URIs, route ids, `simple:` selectors) are verbatim: there `$${env:NAME}` already
yields the literal `${env:NAME}`, and an added `\` stays in the value.

#### Scenario: env value equal to a slot becomes a slot
- **GIVEN** an environment variable `NAME` whose value is `${header.h}`, and a
  step `set_body: "Hello ${env:NAME}"` with header `h` equal to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the compiled value source SHALL be a Simple template
  `Hello ${header.h}` and the body SHALL be `Hello B`
#### Scenario: plain env value stays literal
- **GIVEN** an environment variable `NAME` whose value is `B`, and a step
  `set_body: "Hello ${env:NAME}"`
- **WHEN** the route is compiled
- **THEN** the compiled value source SHALL be the literal string `Hello B`
  (no `${` remains, so no template)
#### Scenario: unescaped route arg fails to load
- **GIVEN** a route source containing `set_body: "Hello ${arg:NAME}"`
- **WHEN** the route is loaded
- **THEN** loading SHALL fail with an unresolved `NAME` error; `${arg:NAME}` is
  substituted only on the `camel-cli` job path
#### Scenario: escaped env literal becomes a slot and fails at runtime
- **GIVEN** a route source containing `set_body: "$${env:NAME}"` with `NAME`
  set to `B`
- **WHEN** the route is compiled and the step runs
- **THEN** the escape SHALL yield the literal text `${env:NAME}`, the template
  gate SHALL treat it as a `lang:expr` slot, the route SHALL compile, and at
  runtime the step SHALL fail with `Language 'env' not found` (use \$${env:NAME} for a literal)
#### Scenario: author escape keeps an env token literal
- **GIVEN** an environment variable `NAME` whose value is `B`, and a
  single-quoted step `set_body: '\$${env:NAME}'`
- **WHEN** the route is compiled and the step runs
- **THEN** the substituted scalar SHALL be `\${env:NAME}` and the body
  SHALL be the literal `${env:NAME}`
#### Scenario: env value with a Simple escape stays literal
- **GIVEN** an environment variable `NAME` whose value is `x\${foo}y`, and a
  step `set_body: '${env:NAME}'`
- **WHEN** the route is compiled and the step runs
- **THEN** the route SHALL load without an `unrecognized token` error and
  the body SHALL be the literal `x${foo}y`

### Requirement: Boolean language conditions use predicate evaluation

A language completion condition in the aggregator SHALL compile through the
language `Predicate` contract and evaluate with `Predicate::matches`, so a
non-boolean script result SHALL be a type error and every evaluation error
SHALL propagate. An `Expression` result SHALL NOT be coerced with `as_bool`.
When route provenance is attached by the constructing compiler, the
evaluation failure SHALL surface as `ExpressionFailed` per the "Aggregator
completion-predicate errors carry trusted diagnostics" requirement in this
capability; without route provenance (direct `AggregatorService::new` /
`try_new` callers outside route compilation) the failure SHALL keep the
legacy `ProcessorError` shape.

#### Scenario: completion predicate is strict

- **GIVEN** an aggregator `PredicateExpr` whose Simple source is
  `${body} == 'DONE'`
- **WHEN** the predicate evaluates against an exchange
- **THEN** it SHALL compile as a predicate and match only when the comparison
  is true

#### Scenario: non-boolean predicate result errors

- **GIVEN** an aggregator `PredicateExpr` whose source evaluates to a string
- **WHEN** the predicate evaluates
- **THEN** the step SHALL return `Err` — `CamelError::ExpressionFailed`
  carrying the condition's language, the owning route id, the
  `aggregate#{index}` step id, verb `aggregate`, and class `type-mismatch`
  when route provenance is attached; the legacy
  `Err(CamelError::ProcessorError)` carrying the language's type-mismatch
  text remains the shape on the no-provenance fallback path. In neither case
  SHALL the result be `Ok(false)`

### Requirement: Rhai string methods have explicit purity semantics

The Rhai sandbox SHALL register a pure `trim()` that returns a string,
shadowing the `StandardPackage` in-place method that mutates its subject and
returns unit. No `_inplace` alias SHALL be added. The remaining
`StandardPackage` string methods that mutate in place and return unit SHALL be
documented with their pure alternatives. The shadow SHALL apply to the
read-only and mutating engines alike.

#### Scenario: trim returns a string

- **GIVEN** a rhai expression `let x = "  a  "; x.trim() == "a"`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `true`

#### Scenario: blank check is correct

- **GIVEN** a rhai expression `let x = "   "; x.trim() == ""`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `true`, and `let x = "   "; x.trim() != ""`
  SHALL be `false`

#### Scenario: shadow applies in a script step

- **GIVEN** a rhai `script:` step whose source is
  `let x = "  a  "; x.trim() == "a"`
- **WHEN** the step evaluates
- **THEN** the result SHALL be boolean `true`

### Requirement: Rhai JSON helpers shadow the stock built-ins from a shared module

The Rhai sandbox SHALL build one process-wide host module containing the JSON
wrapper type, functions, and indexers, and SHALL register it globally on every
engine it builds after the standard package, so its functions take precedence
over the engine's stock `parse_json` and `to_json`. The host functions SHALL
read `max-string-size`, `max-array-size`, and `max-map-size` from the calling
engine, not from captured state.

#### Scenario: Host helpers win on every engine

- **GIVEN** an engine built by the rhai sandbox
- **WHEN** a script calls `parse_json` or `to_json`
- **THEN** the host implementation SHALL run, not the stock built-in, on the
  read-only, mutating, and expression engines alike

### Requirement: Rhai JSON parsing is strict RFC 8259

`parse_json` SHALL accept the full RFC 8259 grammar for any JSON value (object,
array, or scalar), including the `\/` escape, EXCEPT that an unpaired surrogate
escape SHALL be refused. Malformed input, including unpaired surrogates, SHALL
fail with a typed `parse` error that contains no parsed input text and no
parser line or column; the error SHALL carry the script call position instead.

#### Scenario: Escaped solidus is accepted

- **GIVEN** the JSON text `{"path":"a\/b"}`
- **WHEN** a script evaluates `parse_json` on it
- **THEN** parsing SHALL succeed and the `path` value SHALL be `a/b`

#### Scenario: Unpaired surrogate is refused

- **GIVEN** JSON text containing the escape `"\uD800"` with no low surrogate
- **WHEN** a script calls `parse_json`
- **THEN** the step SHALL fail with a `parse` error naming the script call
  position, with no input text and no parser line or column

### Requirement: Rhai JSON number projection is integer-form only

`parse_json` SHALL store each number as its exact source token and SHALL NOT
convert any number to `f64`. A token SHALL project to a native Rhai `INT` only
when it is an integer form with no fraction and no exponent and its
`parse::<i64>()` fits; `-0` MAY normalize. Every other token, including any
decimal or exponent form and any integer outside the `i64` range, SHALL be a
`JsonNumber` holding the raw token. The only conversion SHALL be an explicit
`JsonNumber.to_float()`, which returns a finite `f64` or an `arithmetic` error.

#### Scenario: Integer forms project, decimals and exponents wrap

- **GIVEN** the JSON numbers `9223372036854775807`, `-0`, `1.0`, `1e2`, and
  `18446744073709551615`
- **WHEN** a script reads them after `parse_json`
- **THEN** `9223372036854775807` (and the normalized `-0`) SHALL be native
  integers, while `1.0`, `1e2`, and `18446744073709551615` SHALL each be a
  `JsonNumber`

#### Scenario: Large magnitude round-trips exactly

- **GIVEN** the JSON numbers `18446744073709551615`,
  `123456789012345678901234567890`, and `1e400`
- **WHEN** a script converts `parse_json` output back with `to_json`
- **THEN** each number SHALL re-emit with its exact source token and no `f64`
  rounding

#### Scenario: to_float is explicit and checked

- **GIVEN** the `JsonNumber` for `1e400`
- **WHEN** a script calls `to_float()` on it
- **THEN** the step SHALL fail with an `arithmetic` error because the result is
  not finite

### Requirement: Rhai JSON objects preserve insertion order and duplicate semantics

`parse_json` SHALL retain object keys in authored insertion order in an
`IndexMap`. A JSON duplicate key SHALL take the last value while keeping the
position of its first occurrence. Replacing the value at an existing key SHALL
retain that key's position. `remove` SHALL use shift semantics (remaining keys
keep their relative order) and re-inserting a removed key SHALL place it at the
end. `to_json` SHALL emit keys in stored order.

#### Scenario: Authored order is retained

- **GIVEN** the JSON text `{"z":1,"a":2,"m":3}`
- **WHEN** a script re-emits it with `to_json`
- **THEN** the keys SHALL appear in the order `z`, `a`, `m`

#### Scenario: Duplicate key keeps first position, last value

- **GIVEN** the JSON text `{"b":1,"a":2,"b":3}`
- **WHEN** a script re-emits it with `to_json`
- **THEN** the output SHALL be `{"b":3,"a":2}` in that key order

#### Scenario: Removing a keeps the order of the rest

- **GIVEN** a parsed object `{"a":1,"b":2,"c":3}`
- **WHEN** a script removes `a` and re-emits the object
- **THEN** the output SHALL contain `b` then `c` in that order

### Requirement: Rhai parsed JSON uses an Arc copy-on-write wrapper with a minimal surface

`parse_json` SHALL use the same projection at the root and on indexed reads:
objects/arrays become `JsonValue`, strings/bools/integer-form i64 become native,
other numbers become `JsonNumber`, and null becomes unit. Containers are backed
by an `Arc` tree. Reading a wrapper SHALL clone the `Arc`
(O(1)); mutating a value reached by a bare read SHALL NOT affect its source.
The wrapper SHALL expose only: string-key and integer-index get and set
(including chained assignment), dot-property fallback, `len`, `contains`,
`keys`, `remove`, and `push`. Public `type_of` names SHALL be exactly
`json value` and `json number`; outbound errors SHALL use these stable labels,
never Rust type paths.

#### Scenario: Bare read is isolated

- **GIVEN** a parsed object `{"a":{"b":1}}`
- **WHEN** a script evaluates `let x = j["a"]; x["b"] = 9;` and then
  `to_json(j)`
- **THEN** the output SHALL still contain `"b":1`

#### Scenario: type_of uses stable labels

- **GIVEN** a parsed object and a parsed `JsonNumber`
- **WHEN** a script evaluates `type_of` on each
- **THEN** the results SHALL be `json value` and `json number` respectively

### Requirement: Rhai JSON wrapper indexing, assignment, and mutation semantics

The wrapper SHALL use one projection everywhere: object or array SHALL read as a
`JsonValue`; string, bool, and unit SHALL read natively; an `i64` number SHALL
read as native `INT`; any other number SHALL read as `JsonNumber`. A missing key
and a JSON `null` SHALL both read as unit; `contains` and the `in` operator
SHALL distinguish a present key from an absent one. `contains` SHALL accept a
string key on an object; calling it on an array SHALL fail with `type-mismatch`.
Dot access on an object SHALL fall back to string-key indexing. A negative array
index SHALL count from the end; an out-of-range index SHALL raise
`ErrorArrayBounds`. `push` SHALL only append and SHALL recheck the array cap.
`remove` SHALL return the removed value, or unit when the key or index is
absent. Assigning unit SHALL store JSON `null`.

Accepting setters SHALL be: unit, bool, `i64`, finite `f64`, `String`,
`JsonNumber`, `JsonValue`, native `Map`, and native `Array`. Index and helper
setters SHALL be registered as single `Dynamic`-accepting functions that
validate the value type internally, so Rhai never fails to resolve an overload
and raises a discarded `ErrorIndexingType`. A setter with a wrong-container
target SHALL fail with a `type-mismatch` error.

#### Scenario: Chained, dot, and negative-index access

- **GIVEN** a parsed object `{"a":[{"b":1}]}`
- **WHEN** a script evaluates `j["a"][0]["b"] = 2`, then `j.a[-1].b = 3`
- **THEN** `to_json(j)` SHALL contain the updated nested value, and an
  out-of-range index SHALL fail with `ErrorArrayBounds`

#### Scenario: Missing key versus null

- **GIVEN** a parsed object `{"n":null}` with no key `m`
- **WHEN** a script evaluates `j["n"]`, `j["m"]`, `contains("n")`,
  `contains("m")`, and `"m" in j`
- **THEN** both reads SHALL return unit, `contains("n")` SHALL be `true`,
  `contains("m")` SHALL be `false`, and `"m" in j` SHALL be `false`

#### Scenario: Contains on an array fails typed

- **GIVEN** a parsed array
- **WHEN** a script calls `contains("k")` on it
- **THEN** the step SHALL fail with a `type-mismatch` error

#### Scenario: Push grows and remove returns

- **GIVEN** a parsed array `[1,2]`
- **WHEN** a script calls `push(3)`, then `remove(0)`
- **THEN** the array SHALL grow to `[1,2,3]`, and `remove(0)` SHALL return `1`

#### Scenario: Unit assignment stores null

- **GIVEN** a parsed object
- **WHEN** a script assigns `j["k"] = ()` and re-emits it
- **THEN** the output SHALL contain `"k":null`

#### Scenario: Nested setter failure rolls back

- **GIVEN** a parsed object
- **WHEN** a chained assignment fails on a nested wrong-typed setter
- **THEN** no part of the wrapper SHALL be mutated

### Requirement: Rhai JSON wrapper comparisons refuse implicit coercion

`==`, `!=`, `<`, `>`, `<=`, and `>=` SHALL be registered between
`JsonNumber`/`JsonValue` and native `i64`, `f64`, `String`, and `bool`, and
between wrappers, in both operand orders. All these comparisons SHALL fail with
`type-mismatch`; no exact-number comparison engine SHALL be added. Scripts MAY
explicitly call `to_float()` for lossy comparisons. Pairs outside the registered
set retain Rhai builtin behavior, including comparisons with unit. JSON null
projects to unit, so its equality with unit is true.

#### Scenario: Mixed numeric comparison refuses implicit coercion

- **GIVEN** a `JsonNumber` holding `18446744073709551615`
- **WHEN** a script evaluates `j == 2` or `j < 3`
- **THEN** each SHALL fail with `type-mismatch`

#### Scenario: Null compares with unit

- **GIVEN** a parsed JSON `null`
- **WHEN** a script evaluates the parsed value `== ()`
- **THEN** the comparison SHALL be `true`

### Requirement: Rhai JSON serialization is faithful and compatible

`to_json` SHALL be registered for `Map`, `Array`, `JsonValue`, `JsonNumber`,
and the scalar types `String`, `bool`, `i64`, `f64`, and unit, in both function
and method form. `to_string` and `to_debug` on a wrapper SHALL return the same
compact JSON (for `JsonNumber`, the number token). Native `Map` keys SHALL be
emitted sorted; a wrapper nested inside a native `Map` or `Array` SHALL be
inlined. Output SHALL be raw UTF-8 (non-ASCII emitted directly), SHALL NOT
escape `/`, and SHALL escape control characters. Unsupported values (function
pointers, closures, timestamps, custom types) and non-finite floats SHALL fail
with a `type-mismatch` error and SHALL NOT use a `Debug`/`Display` fallback or
include the value in the error. Serializing a native container SHALL apply the
same depth invariant as parsing.

#### Scenario: Native containers serialize sorted with nested wrappers

- **GIVEN** a native Rhai `Map` `#{"b":1,"a":<parsed value>}`
- **WHEN** a script calls `to_json` on it
- **THEN** the output SHALL order keys `a` then `b` and inline the parsed value

#### Scenario: Function and method forms

- **GIVEN** a parsed value
- **WHEN** a script evaluates `to_json(j)` and `j.to_json()`
- **THEN** both SHALL return the same compact JSON

#### Scenario: Raw UTF-8 and no slash escaping

- **GIVEN** a parsed value containing `café` and `a/b`
- **WHEN** a script calls `to_json`
- **THEN** the output SHALL contain the literal UTF-8 text and the literal `/`

#### Scenario: Non-finite float is refused

- **GIVEN** a Rhai `Map` whose value is `0.0/0.0`
- **WHEN** a script calls `to_json` on it
- **THEN** the step SHALL fail with a `type-mismatch` error and SHALL NOT emit
  `NaN` or a debug string

### Requirement: Rhai JSON wrappers are bounded by the sandbox limits

Parsing SHALL descend the input level at a time using
`serde_json::value::RawValue` and validate iteratively with an owned depth
counter. A top-level scalar SHALL have depth 0 and a top-level container depth
1; depth 128 SHALL be accepted and depth 129 SHALL fail with `limit`. Input
`max-string-size` SHALL be enforced before descent, and total parse cost SHALL
be bounded by 128 × the input byte length. The implementation SHALL NOT enable
`arbitrary_precision` or `unbounded_depth`. Parsing SHALL enforce
`max-array-size` and `max-map-size` per container and fail with `limit` when
either cap is exceeded.

The depth cap SHALL be invariant across parsing and mutation. Every set, push,
and conversion, and every `to_json` of a native container, SHALL check the
depth of the target path plus the depth of the inserted value and SHALL fail
with `limit` before applying when the total would exceed 128; a self-assignment
such as `j["a"] = j` that would exceed the cap SHALL be refused to avoid a stack
crash. Array and map caps and a total serialized-size estimate SHALL be
rechecked on every mutation, and a mutation that would exceed `max-string-size`
SHALL fail with `limit` before being applied. The serializer SHALL be bounded
and SHALL stop at the limit with a `limit` error rather than truncating. These
limits SHALL be read from the calling engine. A size limit configured as `0`
SHALL keep Rhai's unlimited meaning for that cap; the owned depth cap of 128
and the 128 × input-byte parse cost bound SHALL still apply. Exceeding any bound SHALL NOT
commit any Exchange change.

#### Scenario: Depth boundary

- **GIVEN** JSON text whose top-level container has depth 128
- **WHEN** a script calls `parse_json`
- **THEN** parsing SHALL succeed; one more level SHALL fail with a `limit` error

#### Scenario: Mutation depth and cap are rechecked

- **GIVEN** a wrapper at depth 128
- **WHEN** a script assigns a nested value that would deepen it, or pushes
  beyond `max-array-size`
- **THEN** the step SHALL fail with a `limit` error and the wrapper SHALL be
  unchanged

#### Scenario: Self-assignment at the cap is refused

- **GIVEN** a wrapper at depth 128
- **WHEN** a script evaluates `j["a"] = j`
- **THEN** the step SHALL fail with a `limit` error before a stack crash

### Requirement: Rhai JSON errors follow the existing classifier

An unavailable operation SHALL be classified by the engine's existing
classifier. `JsonNumber` arithmetic (`+`, `+=`) SHALL fail as
`function-not-found`; `values` and `merge` SHALL fail as `function-not-found`;
an unsupported `for` iteration SHALL fail as `runtime` (ErrorFor). Every
registered wrapper comparison SHALL fail as `type-mismatch`.

A `parse_json` call whose argument is not a string SHALL resolve and SHALL fail
as `type-mismatch`, naming `string` as the expected type and the argument's
static Rhai type name (`blob`, `map`, `array`, `json value`, `json number`,
`i64`, `f64`, `bool`, `()`, `char`, `FnPtr`, `Instant`) as the actual type, at
the script call position. Such a call SHALL NEVER be classified as
`function-not-found`. The `parse_json` exact-type guards and the wrapper
comparisons are the only failing overloads added.

A size or depth violation SHALL be `limit`. A malformed parse
SHALL be `parse` with no input text and no parser line or column. A setter type
failure SHALL be `type-mismatch` and SHALL NEVER be `ErrorIndexingType`, because
Rhai silently discards indexing errors during index-chain write-back. No error
SHALL contain exchange data.

#### Scenario: Arithmetic and container helpers are function-not-found

- **GIVEN** a `JsonNumber` and a parsed object
- **WHEN** a script evaluates `j + 1`, `j += 1`, `obj.values()`, or
  `obj.merge(x)`
- **THEN** each SHALL fail with a `function-not-found` error

#### Scenario: Non-string parse_json input is a typed mismatch

- **GIVEN** a script step `let data = parse_json(body)` where `body` binds to a
  `Body::Bytes` (Rhai `Blob`) or a `Body::Json` object (native map)
- **WHEN** the step evaluates
- **THEN** it SHALL fail with `expected string, actual blob` or
  `expected string, actual map` at the position of the `parse_json` call
- **AND** the error SHALL NEVER be `function-not-found`
- **AND** the error text SHALL contain no body bytes, no parsed values, and no
  blob hex

#### Scenario: Iteration is a runtime error

- **GIVEN** a parsed object
- **WHEN** a script iterates it with `for`
- **THEN** the step SHALL fail with a `runtime` error (ErrorFor)

#### Scenario: Setter failure propagates

- **GIVEN** a parsed object
- **WHEN** a script assigns a function pointer to a key
- **THEN** the step SHALL fail with a `type-mismatch` error; the failure SHALL
  NOT be an `ErrorIndexingType` and SHALL NOT be discarded

#### Scenario: Parse error is redacted

- **GIVEN** a script that calls `parse_json` on malformed text holding secret
  data
- **WHEN** the script runs
- **THEN** the error SHALL NOT contain the input text or a parser line/column;
  it SHALL carry only the class and the script call position

### Requirement: Rhai host JSON helpers leave the exchange converter unchanged

`parse_json` and `to_json` SHALL be script-local host helpers. Their own
contracts SHALL NOT change: `to_json(parse_json(s))` keeps its semantic
round-trip and the rc-qka42 deferral stays (direct outbound conversion of a
wrapper other than the exact inbound image SHALL remain refused, so
persisting a parsed wrapper SHALL require `to_json` or a native leaf — except
a `json number` whose token is a plain decimal integer in canonical spelling
without leading zeros, in `(i64::MAX, u64::MAX]`, which this change permits
outbound). The exchange
converter SHALL change exactly as the rc-141om refinement requires: the
inbound conversion binds a JSON integer in `(i64::MAX, u64::MAX]` as the
`json number` wrapper with its exact decimal token (refining owner decision
2026-10-02, sealed Q4 — no lossy float), and the outbound
`dynamic_to_value` converter SHALL convert a `json number` back to
`Value::Number(u64)` only when its token is a plain decimal integer in
canonical spelling (no leading zeros) within
`(i64::MAX, u64::MAX]` — the exact inbound image, so untouched values
round-trip bit-identically. Every other `json number` SHALL refuse with the
stable label `json number`, and `JsonValue` SHALL refuse with `json value`.
The transaction diff SHALL compare `json number` values by token: an untouched
entry SHALL produce no delta and SHALL keep its original value handle.

#### Scenario: Exchange inbound behavior is unchanged

- **GIVEN** an exchange property holding a JSON integer at or below
  `i64::MAX`, and any `parse_json`-produced wrapper
- **WHEN** a Rhai script reads those values
- **THEN** they SHALL bind exactly as before this change; the rc-141om
  interval is the only inbound behavior that moved

#### Scenario: Exchange inbound behavior binds large integers as json number

- **GIVEN** an exchange property holding a JSON integer greater than
  `i64::MAX` and at most `u64::MAX`
- **WHEN** a rhai script reads that property
- **THEN** the value SHALL bind as `json number` with its exact decimal
  token, and the evaluation SHALL NOT fail

#### Scenario: Outbound refusal uses stable labels

- **GIVEN** a Rhai script whose expression result is a `JsonValue`, or a
  `JsonNumber` whose token is not a plain decimal integer in
  `(i64::MAX, u64::MAX]`
- **WHEN** the outbound conversion runs
- **THEN** it SHALL refuse with a conversion error whose source label is
  `json value` (respectively `json number`) and no Rust type path

#### Scenario: Explicit serialization yields a text body

- **GIVEN** a script that parses JSON and assigns `body = to_json(j)`
- **WHEN** the script runs
- **THEN** the body SHALL be a text body holding valid JSON

#### Scenario: Exact inbound image round-trips bit-identically

- **GIVEN** an exchange header holding a JSON integer greater than
  `i64::MAX` and at most `u64::MAX`, bound inbound as `json number`
- **WHEN** a mutating rhai script that never touches that header commits
- **THEN** the committed header SHALL hold the identical `u64` value with no
  delta applied to the entry

#### Scenario: Changed entry converts to the exact u64

- **GIVEN** an exchange property `big` holding a `json number` above
  `i64::MAX`
- **WHEN** a mutating rhai script copies that value into a new property with
  `properties.copy = property("big")`
- **THEN** the transaction SHALL convert the changed entry through the
  outbound converter, and the committed `copy` property SHALL hold the exact
  `Value::Number(u64)` image

#### Scenario: Untouched json number entry keeps its value handle

- **GIVEN** a mutating rhai script whose header map contains a `json number`
  entry and which mutates only a different entry of the same map
- **WHEN** the transaction diff compares the entry by token
- **THEN** the `json number` entry SHALL produce no delta and SHALL keep its
  original value handle

### Requirement: Rhai JSON round-trip is semantic, not textual

`to_json(parse_json(s))` SHALL re-emit JSON with the same value, numeric
magnitude, and key order as `s`. Wrapped number tokens SHALL remain exact;
native i64 spelling MAY normalize, including `-0` to `0`.
Whitespace, indentation, and escape spelling
SHALL NOT be preserved and no byte-for-byte guarantee SHALL be made.

#### Scenario: Equivalent, not byte-identical

- **GIVEN** the JSON text `{ "a" : 1 , "b" : "x\/y" }`
- **WHEN** a script re-emits it with `to_json`
- **THEN** the output SHALL be valid JSON with the same value and key order,
  with different whitespace permitted

### Requirement: Simple predicates reject malformed interpolation

`SimpleLanguage::create_predicate` SHALL apply the same unclosed-`${` rule as
template mode: a `${` with no closing `}` in predicate source SHALL be a
compile-time parse error naming `unclosed interpolation` and the byte offset
of the `${` in the trimmed source — never literal text. Single- and
double-quoted strings in predicate source SHALL continue to protect `${` from
slot parsing. Literal `$`, `{`, and `}` outside a `${` SHALL remain literal.

#### Scenario: Unclosed slot after literal text is a parse error

- **GIVEN** a predicate source `Got ${name`
- **WHEN** the predicate is created
- **THEN** creation SHALL fail with a parse error whose message names
  `unclosed interpolation` and `byte offset 4`

#### Scenario: Quoted strings still protect a dollar-brace

- **GIVEN** a predicate source `'Got ${name'`
- **WHEN** the predicate is created
- **THEN** creation SHALL succeed and the parsed string SHALL include
  `${name` verbatim

#### Scenario: Literal dollar and braces stay literal

- **GIVEN** a predicate source `Got $100 from ACME`
- **WHEN** the predicate is created
- **THEN** creation SHALL succeed

### Requirement: Simple bounded scalar expression grammar

The Simple predicate grammar SHALL parse bounded scalar expressions with the
precedence chain `||` < `&&` < comparison < sum < product < unary minus <
atom. Comparison operators are `==`, `!=`, `>`, `<`, `>=`, `<=`, `contains`;
a comparison SHALL NOT chain (at most one comparison per level). Sum
operators are `+` and `-` (left-associative); the product operator is `*`;
unary minus negates its operand; parentheses group sub-expressions. Atoms
are the existing literals, lookups (`header.x`, `property.x`,
`exchangeProperty.x`, `body`, `body.<path>`, `exception`,
`exception.message`),
`${language:expr}` delegation, and calls to exactly `int`, `string`,
`default`, `min`, `max`, `has_header`, `has_property`. A bare identifier that
names no lookup and no accepted call SHALL be a parse error; in particular
`now()` SHALL be a parse error — callers inject timestamps through the
Exchange (`CamelMessageTimestamp` -> `nowMs`). Integer literals SHALL be
accepted in u64 range; a unary minus whose operand is the literal
`9223372036854775808` SHALL produce i64::MIN, and any other literal outside
i64 range SHALL be a parse error. Float literals, `/`, `%`, string
concatenation with `+`, ternary conditionals, `in`, `??`, exponentiation,
shifts, and JSON or map construction SHALL be parse errors.

#### Scenario: Precedence and parentheses

- **GIVEN** the predicate
  `int(header.a) + 2 * 3 >= int(header.b) - 1 && property.c || property.d`
- **WHEN** the predicate is created
- **THEN** creation SHALL succeed and the AST SHALL group `2 * 3` before the
  sum, the sums before the comparison, the comparison before `&&`, and `&&`
  before `||`
- **AND** `(int(header.a) + 2) * 3` SHALL change the grouping accordingly

#### Scenario: Comparison does not chain

- **GIVEN** the predicate `1 < 2 < 3`
- **WHEN** the predicate is created
- **THEN** creation SHALL fail with a parse error

#### Scenario: Deferred constructs are parse errors

- **GIVEN** predicates using `1.5`, `7 / 2`, `10 % 3`, `'a' + 'b'`,
  `x ? y : z`, `n in (1, 2)`, `a ?? b`, or `2 ** 3`
- **WHEN** each predicate is created
- **THEN** each creation SHALL fail with a parse error naming the deferred
  construct

#### Scenario: Bare identifier and clock call are rejected

- **GIVEN** the predicates `x == 1` and `now() > 1000`
- **WHEN** each predicate is created
- **THEN** each creation SHALL fail with a parse error
- **AND** `property.x == 1` SHALL still parse

#### Scenario: Accepted calls parse

- **GIVEN** the predicate
  `min(int(header.base), int(header.cap)) <= int(property.nowMs) && default(property.giveUpAt, '0') != 'null'`
- **WHEN** the predicate is created
- **THEN** creation SHALL succeed

#### Scenario: Integer literal range boundaries

- **GIVEN** the literals `9223372036854775807`, `-9223372036854775808`,
  `9223372036854775808`, and `99999999999999999999`
- **WHEN** predicates using each literal are created
- **THEN** `9223372036854775807` SHALL parse to i64::MAX
- **AND** `-9223372036854775808` SHALL parse to i64::MIN via unary minus
- **AND** `9223372036854775808` outside a unary minus SHALL be a parse error
- **AND** `99999999999999999999` SHALL be a parse error
- **WHEN** the predicates `9223372036854775807 + 1` and
  `-9223372036854775808 - 1` evaluate
- **THEN** both SHALL fail with `EvalFailure(Arithmetic)`

#### Scenario: Exception atom renders kind-prefixed message

- **GIVEN** an expression `${exception}` and the exchange carries an
  `HttpOperationFailed` error whose Display text is
  `HTTP GET http://svc/api failed: 500 Internal Server Error`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be the string
  `HttpOperationFailed: HTTP GET http://svc/api failed: 500 Internal Server Error`
- **AND** the result SHALL NOT contain the error's response body payload or any
  Debug formatting

### Requirement: Simple integer coercion and arithmetic semantics

The `int(E)` call SHALL return the operand when it is an i64, a u64 that
fits i64, or a string matching `[+-]?[0-9]+` with no whitespace; it SHALL
fail with `ConversionError` for floats, booleans, containers, malformed
strings, and integers outside i64 range (including u64 values above
i64::MAX), and SHALL NEVER substitute a silent 0. The `string(E)` call
SHALL return strings unchanged, SHALL serialize numbers and booleans to
their decimal and `true`/`false` forms, SHALL map null to `""`, and SHALL
fail with `ConversionError` for containers. The `default(a, b)` call SHALL
evaluate `b` lazily — only when `a` yields null, `""`, or `"null"` — SHALL
propagate errors from `a`, and SHALL treat `false` and `0` as present
values. The `min(E, E)` and `max(E, E)` calls and the `+`, `-`, `*`, and
unary `-` operators SHALL operate on i64 with checked arithmetic; overflow
or underflow SHALL fail with `EvalFailure(Arithmetic)`. Arithmetic,
unary minus, `min`, and `max` operands SHALL accept exactly the `int()`
representations (i64, fitting u64, strict integer strings); every other
operand SHALL fail with `TypeMismatch`. String concatenation with `+` is
deferred: when both `+` operands are string literals this SHALL be a parse
error; dynamic operands are validated at evaluation by the operand rule
above, which still admits strict integer strings (numeric-string
arithmetic).

#### Scenario: Integer conversion from numeric strings

- **GIVEN** header `count` with value `"42"` and property `nowMs` with the
  epoch-ms string `"1750000000000"`
- **WHEN** `int(header.count)` and `int(property.nowMs)` evaluate
- **THEN** both SHALL return the exact i64 values 42 and 1750000000000

#### Scenario: Malformed and out-of-range conversion is a catchable error

- **GIVEN** header `v` with value `"abc"`, `" 7"`, or `"1.5"`, header `u`
  with value `"18446744073709551615"`, property `b` with boolean value
  `true`, and property `u64val` holding a native u64 number value above
  i64::MAX
- **WHEN** `int(...)` evaluates each operand
- **THEN** each evaluation SHALL fail with `ConversionError`
- **AND** no evaluation SHALL return 0

#### Scenario: Checked arithmetic catches overflow

- **GIVEN** property `n` with value `"9223372036854775807"`
- **WHEN** `int(property.n) + 1` evaluates
- **THEN** the evaluation SHALL fail with `EvalFailure(Arithmetic)`

#### Scenario: Arithmetic rejects non-integer operands

- **GIVEN** header `f` with value `"1.5"` and property `flag` with boolean
  value `true`
- **WHEN** `header.f * 2` and `property.flag + 1` evaluate
- **THEN** both SHALL fail with `TypeMismatch`

#### Scenario: String conversion rules

- **GIVEN** header `h` with string value `"x"`, header `n` with numeric
  value `42`, property `flag` with boolean value `true`, an unset header,
  and property `arr` holding a JSON array value
- **WHEN** `string(...)` evaluates each
- **THEN** the results SHALL be `"x"`, `"42"`, `"true"`, `""`, and a
  `ConversionError` respectively

#### Scenario: Default is lazy and treats null-like values as missing

- **GIVEN** property `giveUpAt` unset, and header `flag` with value `""`,
  `"null"`, `"0"`, and `false` in turn, and header `bad` = `"abc"`
- **WHEN** `default(property.giveUpAt, '100')` evaluates, the unset case
  SHALL evaluate to `"100"`
- **AND** `default(header.flag, 'x')` SHALL select `'x'` for `""` and
  `"null"`, and SHALL select the operand for `"0"` and `false`
- **AND** `default(header.flag, int(header.bad))` SHALL succeed while `flag`
  is present (the fallback is not evaluated) and SHALL fail with
  `ConversionError` when `flag` is unset
- **AND** an erroring first operand SHALL propagate its error

#### Scenario: Min and max select on i64

- **GIVEN** headers `base` = `"500"` and `cap` = `"3000"`
- **WHEN** `min(int(header.base) * 2, int(header.cap))` evaluates
- **THEN** the result SHALL be the i64 value 1000
- **WHEN** `max(int(header.base), int(header.cap))` evaluates
- **THEN** the result SHALL be the i64 value 3000

### Requirement: Simple comparison and ordering semantics

Equality SHALL keep the existing rules: null equals null; values of
incompatible types compare unequal without an error; a numeric string
coerces to a number for comparison with exact integer equality; `!=` SHALL
be the exact complement of `==`. Unset (null) SHALL NOT equal the empty
string. Ordering comparisons (`>`, `<`, `>=`, `<=`) with a null operand
SHALL return false. Two strings that both parse as strict integers SHALL
compare numerically; any other two strings SHALL compare lexicographically.
A numeric string and a number SHALL compare as exact integers; incompatible
operand types or non-integer numeric strings in mixed comparisons SHALL
fail with `TypeMismatch`. Strict boolean predicate results and
short-circuit truthiness for `&&` and `||` SHALL stay unchanged.

#### Scenario: Equality never throws on type mismatch

- **GIVEN** property `flag` with boolean value `true` and header `ok` with
  string value `"true"`
- **WHEN** `property.flag == header.ok` evaluates
- **THEN** the result SHALL be false with no error
- **AND** `property.flag != header.ok` SHALL be true

#### Scenario: Null equality and the unset-vs-empty distinction

- **GIVEN** header `a` unset and header `b` with value `""`
- **WHEN** `header.a == header.a`, `header.a == header.b`, and
  `header.a != header.b` evaluate
- **THEN** the results SHALL be true, false, and true respectively

#### Scenario: Numeric string coercion is exact beyond float precision

- **GIVEN** header `big` with value `"9007199254740993"` and header `n` with
  value `"42"`
- **WHEN** `header.big == 9007199254740993` and `header.n == 43` evaluate
- **THEN** the results SHALL be true and false respectively
- **AND** `header.big == 9007199254740992` SHALL be false — the comparison
  SHALL NOT round through f64

#### Scenario: Ordering rules

- **GIVEN** header `n` unset, headers `a` = `"10"` and `b` = `"9"`, headers
  `w` = `"apple"` and `v` = `"9"`, header `dec` = `"1.5"`, and header
  `flag` = `true`
- **WHEN** `header.n > 1`, `header.a > header.b`, `header.w > header.v`,
  `header.dec > 1`, and `header.flag > 0` evaluate
- **THEN** the results SHALL be false (null), true (numeric strings compare
  numerically), true (non-numeric strings compare lexicographically), a
  `TypeMismatch` error (non-integer string against a number), and a
  `TypeMismatch` error (boolean against a number) respectively

#### Scenario: Strict boolean results stay

- **GIVEN** the predicate `int(header.n) + 1` with header `n` = `"41"`
- **WHEN** the predicate is evaluated
- **THEN** evaluation SHALL fail with a type-mismatch error because the
  result is a number, not a boolean
- **AND** the predicate `false && header.missing > 1` SHALL return false
  without evaluating the right side

### Requirement: Simple evaluation resource limits

Simple SHALL enforce parse-time limits: source at most 16 KiB, at most 512
AST nodes, and parse-time nesting depth at most 64 with parentheses counted
toward the nesting bound; violations SHALL be parse errors. Simple SHALL
enforce evaluation-time limits with one shared budget per source
evaluation: charged work of one unit per evaluated AST node, one unit per
template slot, and one unit per language delegation, capped at 4096 units;
and produced output capped at 1 MiB. Because the grammar has no repetition
construct, the work ceiling is defense in depth; a source at the 512-node
limit SHALL evaluate within the budget. Limit violations SHALL fail with
`EvalFailure(Limit)`. All Simple diagnostics — parse, conversion,
arithmetic, type-mismatch, limit, and delegation failures — SHALL be
payload-free: they SHALL carry counts, kinds, and positions, never exchange
values.

#### Scenario: Parse-time limits

- **GIVEN** a predicate source larger than 16 KiB, an AST larger than 512
  nodes, and an expression with 65 nested parentheses in turn
- **WHEN** each is created
- **THEN** each creation SHALL fail with a parse error naming the limit
- **AND** an expression with 64 nested parentheses SHALL parse successfully

#### Scenario: Output limit at evaluation

- **GIVEN** a header `big` whose value is larger than 1 MiB
- **WHEN** the template `x${header.big}` evaluates
- **THEN** the evaluation SHALL fail with `EvalFailure(Limit)`
- **AND** the error detail SHALL contain no exchange data

#### Scenario: Node-limited source evaluates within the work budget

- **GIVEN** a valid template whose AST has close to 512 nodes (including
  slot and delegation units in the charge)
- **WHEN** the template evaluates
- **THEN** evaluation SHALL succeed with charged work under the 4096-unit
  ceiling

### Requirement: Template slots parse bounded expressions and unknown languages fail at evaluation

A `${...}` slot SHALL parse with the atom grammar (`body`, `header.`,
`body.<path>`, `exchangeProperty.`, `exception`, `exception.message`, `${language:expr}`
delegation) AND with the bounded scalar expression grammar (`int`,
`string`, `default`, `min`, `max`, arithmetic, comparisons, logical
operators, parentheses). Slots SHALL NOT nest. A slot that names nothing
SHALL be a compile-time parse error. A slot with a valid lowercase language
prefix whose language is not registered SHALL be created successfully and
SHALL fail at evaluation time with an evaluation error, not at compile
time. Existing slot escaping and whole-slot native-value semantics SHALL
stay unchanged. The `date:` prefix SHALL be reserved as the native
wall-clock sub-language and SHALL NOT take the delegate path: `date:` slots
SHALL be fully validated at compile time per the "Simple date sub-language"
and "Unsupported date patterns" requirements, even though a literal delegate
language named `date` is not registered.

#### Scenario: Unrecognized slot is a compile error

- **GIVEN** an expression `${unknown}`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a parse error

#### Scenario: Unknown language is an evaluation failure

- **GIVEN** an expression `${nope:x}` where `nope` is not a registered
  language and is not the reserved `date:` prefix
- **WHEN** the expression is created
- **THEN** creation SHALL succeed
- **WHEN** the expression is evaluated
- **THEN** evaluation SHALL fail with an evaluation error

#### Scenario: Slot expression evaluates

- **GIVEN** property `nowMs` = `"1750000000000"` and header `delay` = `"500"`
- **WHEN** the template
  `retry-at-${int(property.nowMs) + int(header.delay)}` evaluates
- **THEN** the result SHALL be the string `retry-at-1750000000500`

#### Scenario: Nested slots are a parse error

- **GIVEN** the template `${default(header.x, '${header.y}')}`
- **WHEN** the template is created
- **THEN** creation SHALL fail with a parse error

#### Scenario: Whole-slot expressions keep native results

- **GIVEN** the source `${int(header.n) * 2}` with header `n` = `"21"`
- **WHEN** the source is evaluated as a whole-slot expression
- **THEN** the result SHALL be the number 42, not the string `"42"`

#### Scenario: Exception slot without an error is null

- **GIVEN** an expression `${exception}` and the exchange carries no error
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `Value::Null`

#### Scenario: Reserved date prefix is the compile-time exception

- **GIVEN** an expression `${date:now:yyyy-MM-dd}`
- **WHEN** the expression is created
- **THEN** creation SHALL NOT defer to the delegate path
- **AND** the slot SHALL compile as a native `date` sub-language expression
- **AND** an invalid `date:` payload SHALL be a compile-time parse error, not an
  evaluation-time unknown-language failure

### Requirement: XPath number projection refuses non-finite values

An XPath expression result of `+Inf`, `-Inf`, or `NaN` SHALL fail the step
with a typed `EvalFailure` carrying class `arithmetic` and a payload-free
detail naming the non-finite class. The conversion SHALL NOT emit
`JsonValue::Null` for a non-finite number and SHALL NOT stringify the value.

#### Scenario: Positive infinity from division is refused

- **GIVEN** an XML body and the XPath expression `1 div 0`
- **WHEN** the expression is evaluated
- **THEN** the result is an `EvalFailure` with class `arithmetic` whose
  detail names `+Inf`, and no `JsonValue::Null` is produced

#### Scenario: Negative infinity from division is refused

- **GIVEN** an XML body and the XPath expression `-1 div 0`
- **WHEN** the expression is evaluated
- **THEN** the result is an `EvalFailure` with class `arithmetic` whose
  detail names `-Inf`

#### Scenario: NaN is refused

- **GIVEN** an XML body and the XPath expression `0 div 0`
- **WHEN** the expression is evaluated
- **THEN** the result is an `EvalFailure` with class `arithmetic` whose
  detail names `NaN`

#### Scenario: Predicate verb refuses a non-finite result

- **GIVEN** an XML body and an XPath predicate whose result is `1 div 0`
- **WHEN** the predicate is matched
- **THEN** the match fails with the same typed `arithmetic` refusal and no
  `false` is returned in its place

### Requirement: XPath number projection preserves integral fidelity

Finite XPath numbers SHALL project to JSON preserving their integral form:
an integral value exactly representable as a 64-bit integer SHALL project to
JSON integer form (never a degraded float form), using exactness-checked
intervals only; fractional values and integral values outside the exact
64-bit integer intervals SHALL project to float form. The rule SHALL be
documented next to the conversion. No lossy integer cast is permitted.

#### Scenario: count yields integer form

- **GIVEN** an XML body with two matching nodes and the XPath expression
  `count(/root/item)`
- **WHEN** the expression is evaluated
- **THEN** the result is the JSON number `2` in integer form

#### Scenario: Fractional value stays float form

- **GIVEN** an XPath expression whose result is `2.5`
- **WHEN** the expression is evaluated
- **THEN** the result is the JSON number `2.5` in float form

#### Scenario: Integral value outside the exact 64-bit intervals stays float form

- **GIVEN** an XPath expression whose result is an integral value of
  magnitude `2^64` or larger (outside both the exact signed and unsigned
  64-bit intervals)
- **WHEN** the expression is evaluated
- **THEN** the result is the JSON number in float form with the same
  mathematical value, never a saturated or truncated integer

### Requirement: XPath boundary regression kit pins the audit findings

The XPath language crate SHALL carry a deterministic, bounded regression kit:
a depth-bounded roundtrip property test over the conversion surface, and a
per-verb conformance harness seeded from the language-boundary audit
repros R1, R2, R4, and R5 where they apply to XPath. The kit SHALL NOT
introduce new dependencies, sleeps, or unbounded inputs.

#### Scenario: Audit R2 refusal is pinned on both verbs

- **GIVEN** the conformance harness entry seeded from audit repro R2
- **WHEN** the harness runs the non-finite cases against the expression and
  predicate verbs
- **THEN** both verbs produce the typed `arithmetic` refusal

#### Scenario: Audit R1 predicate errors propagate

- **GIVEN** the conformance harness entry seeded from audit repro R1
- **WHEN** a predicate evaluation fails (for example, a body that is not
  parseable XML)
- **THEN** the predicate returns the typed error and not `false`

#### Scenario: Audit R4 strict bool has no truthiness

- **GIVEN** the conformance harness entry seeded from audit repro R4
- **WHEN** a predicate whose result is a number or string is matched
- **THEN** the result is a `TypeMismatch` error, never a truthiness coercion

#### Scenario: Audit R5 refusal text excludes document content

- **GIVEN** the conformance harness entry seeded from audit repro R5 with a
  body containing a sentinel string
- **WHEN** a non-finite or coercion refusal is produced
- **THEN** the error text does not contain the sentinel

#### Scenario: Property roundtrip stays bounded and deterministic

- **GIVEN** the depth-bounded property test with its fixed seed, fixed
  iteration count, and bounded generator
- **WHEN** the property test runs
- **THEN** finite values convert successfully and roundtrip, non-finite
  values are refused, and generated XML content roundtrips through
  document, nodeset, and string-value forms unchanged

### Requirement: Simple date sub-language provides UTC wall-clock formatting

The system SHALL parse `${date:now:<pattern>}`, `${date:now}`, and
`${date:header.<name>:<pattern>}` as native Simple slots using a documented Java
`SimpleDateFormat` subset (`y`, `M`, `d`, `H`, `m`, `s`, `S`, `X`, `'` quoting). The clock SHALL
be UTC. `${date:now}` without a pattern SHALL use the ISO-8601 default
`yyyy-MM-dd'T'HH:mm:ss.SSSX`. The special payload `${date:now:millis}` SHALL evaluate to epoch
milliseconds as a number. `date:` slots SHALL be usable in template slots and predicates alike.
The `S` field SHALL follow Java minimum-width integer milliseconds (count = minimum digits,
zero-padded, never truncated), and every `X` count (1–3) SHALL render `Z` for the UTC clock,
matching the JDK's zero-offset ISO-8601 rendering.

#### Scenario: ISO-8601 default formats a fixed instant

- **GIVEN** the pattern compiler and a fixed instant at epoch millisecond `1700000123456`
- **WHEN** the default pattern formats that instant
- **THEN** the output SHALL be `2023-11-14T22:15:23.456Z`

#### Scenario: Pattern matrix formats a fixed instant

- **GIVEN** the fixed instant at epoch millisecond `1700000123456` (wall time
  `2023-11-14T22:15:23.456Z`)
- **WHEN** the patterns `yyyy-MM-dd`, `HH:mm:ss`, `yyyy-MM-dd HH:mm:ss.SSS`, `yy`,
  `HH:mm:ssXXX`, and `'T'HH` are applied
- **THEN** the outputs SHALL be `2023-11-14`, `22:15:23`, `2023-11-14 22:15:23.456`, `23`,
  `22:15:23Z`, and `T22` respectively

#### Scenario: Millis width follows Java minimum-width semantics

- **GIVEN** the fixed instant at epoch millisecond `1700000123045` (millisecond field `45`)
- **WHEN** the patterns `S`, `SS`, and `SSS` are applied to the `HH:mm:ss.SSS`-style fraction
  position
- **THEN** the millisecond rendering SHALL be `45`, `45`, and `045` respectively
- **AND** for the fixed instant `1700000123004` (millisecond field `4`) the pattern `SS` SHALL
  render `04`

#### Scenario: millis payload evaluates to a number

- **GIVEN** a compiled expression `${date:now:millis}`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be a `Value::Number` whose magnitude is within the plausible
  epoch-millisecond window around evaluation time

#### Scenario: Live now output has the ISO shape

- **GIVEN** a compiled expression `${date:now}`
- **WHEN** the expression is evaluated twice
- **THEN** each output SHALL match the ISO-8601 UTC shape
  `^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$`
- **AND** no assertion SHALL compare raw wall-clock values for equality or order, and no test
  SHALL sleep

#### Scenario: Date header variant formats an epoch-millis header

- **GIVEN** a header `ts` holding the number `1700000123456` and the expression
  `${date:header.ts:yyyy-MM-dd}`
- **WHEN** the expression is evaluated
- **THEN** the result SHALL be `2023-11-14`
- **AND** a missing header SHALL evaluate to `null`
- **AND** a non-numeric header value SHALL fail with a conversion error that excludes the value

### Requirement: Unsupported date patterns are rejected at compile time

The system SHALL validate `date:` pattern text at expression creation time. An unsupported
pattern letter or construct SHALL fail `create_expression`/`create_predicate` with a
`LanguageError::ParseError` naming the offending construct, and format characters SHALL never be
silently dropped. `date:` SHALL NOT travel the language-delegate path, so rejection is a compile
error, not an evaluation-time unknown-language failure. An unknown `date:` command SHALL fail at
creation with a diagnostic naming the accepted commands (`now`, `header.<name>`).

#### Scenario: Unsupported pattern letters fail at creation through the SPI

- **GIVEN** the expressions `${date:now:yyyy-MM-dd G}` and `${date:now:yyyy-MM-dd z}`
- **WHEN** each expression is created through `create_expression`
- **THEN** each creation SHALL fail with a parse error naming the unsupported letter
- **AND** no expression object SHALL be returned

#### Scenario: Unterminated quote fails at creation through the SPI

- **GIVEN** the expression `${date:now:yyyy-MM-dd'THH:mm}`
- **WHEN** the expression is created through `create_expression`
- **THEN** creation SHALL fail with a parse error about the unterminated quote

#### Scenario: Unknown date command diagnostic names the accepted commands

- **GIVEN** the expression `${date:week:yyyy-MM-dd}`
- **WHEN** the expression is created
- **THEN** creation SHALL fail with a parse error whose message names `now` and `header.` as
  the accepted commands

#### Scenario: Bad pattern in a predicate fails at creation

- **GIVEN** the predicate `${date:now:yyyy-MM-dd G} > ${header.low}`
- **WHEN** the predicate is created through `create_predicate`
- **THEN** creation SHALL fail with a parse error naming `G`

#### Scenario: Bare now() call stays rejected

- **GIVEN** the predicate `now() > 1000`
- **WHEN** the predicate is created
- **THEN** creation SHALL still fail with a parse error — the `date:` sub-language does not add a
  `now()` function to the scalar grammar (ADR-0092, as amended by mission 469)

### Requirement: Rhai now_ms is the explicit wall-clock accessor

The system SHALL register a `now_ms()` function on every Rhai engine that returns wall-clock epoch
milliseconds as `i64`. The value SHALL be storable to exchange slots (unlike `timestamp()`, whose
`Instant` result the outbound converter refuses). The function SHALL always be registered;
adoption is opt-in at the call site. `timestamp()` SHALL keep its monotonic `Instant` semantics,
and documentation SHALL distinguish the two, noting that `now_ms()` is wall clock and may step
backward on clock adjustments (NTP). Existing scripts that never call `now_ms()` SHALL keep
deterministic behavior.

#### Scenario: now_ms returns a plausible epoch millisecond count

- **GIVEN** a Rhai expression `now_ms()`
- **WHEN** it is evaluated twice
- **THEN** each result SHALL be an integer within the plausible epoch-millisecond window captured
  around the two evaluations (with bounded scheduling slack)
- **AND** no assertion SHALL require the second value to be greater than or equal to the first

#### Scenario: now_ms is storable outbound

- **GIVEN** a mutating script `headers["t"] = now_ms();`
- **WHEN** the script is evaluated
- **THEN** the header `t` SHALL hold a number and no outbound refusal SHALL fire

### Requirement: MiniJinja templates have no wall-clock access

The system SHALL NOT expose wall-clock time to MiniJinja templates. Templates SHALL render only
exchange-derived context; a route needing a timestamp SHALL compute it with Simple `date:` or
Rhai `now_ms()` and pass it as a header or property. The sandbox surface SHALL not grow.

#### Scenario: No now function or value exists in templates

- **GIVEN** a template `<p>{{ now() }}</p>` (autoescape-wrapped as the engine requires)
- **WHEN** the expression is created and then evaluated against an empty exchange
- **THEN** creation SHALL succeed and evaluation SHALL fail
- **AND** the failure SHALL classify as `EvalFailure` with the existing unknown-function class
  (function-not-found) and a payload-free diagnostic that does not echo template content
- **AND** the documented alternative is passing a computed timestamp via a header or property

### Requirement: Missing-value semantics follow a per-language contract

A value that is absent at evaluation time (a missing header, property, or body field)
SHALL behave per language as follows, and each behavior SHALL be pinned by a test in the
owning language crate:

- **MiniJinja (strict undefined, fail-closed)**: interpolation (`{{ headers.missing }}`)
  and conditional use (`{% if headers.missing %}`) of a missing path SHALL fail the
  render with a redacted evaluation error naming the undefined path or the undefined
  kind. Strict undefined SHALL NOT be silently relaxed; the documented opt-out SHALL be
  an explicit `default` filter or `is defined` test inside the template (verified against
  the pinned MiniJinja version).
- **Simple (lenient print, strict bool)**: a whole missing slot SHALL evaluate to
  `Value::Null`; a missing slot in a mixed template SHALL render as the empty string. A
  bare predicate on a missing value SHALL fail with a `bool` type mismatch — Simple SHALL
  NOT apply truthiness at the predicate boundary (truthiness applies only to `&&`/`||`
  operands, where null and empty-string are false).
- **Rhai (unit for absent reads, strict bool)**: `header("missing")` and
  `headers["missing"]` SHALL return Rhai UNIT, which SHALL land as `Value::Null` on the
  camel `Value` boundary. A predicate resolving to UNIT SHALL fail with a `bool` type
  mismatch, and an `if` whose condition is UNIT SHALL fail with a Rhai runtime error.

No language SHALL silently change an absent value into a non-empty substitution, and
MiniJinja SHALL remain the only language whose missing-value read fails the whole
evaluation.

#### Scenario: minijinja interpolation of a missing path fails the render

- **GIVEN** a template `{% autoescape "none" %}x{{ headers.missing }}x{% endautoescape %}`
  and an exchange with no `missing` header
- **WHEN** the expression is evaluated
- **THEN** the evaluation SHALL fail, and the error text SHALL reference the undefined
  path or undefined value without quoting exchange data

#### Scenario: minijinja conditional on a missing path fails the render

- **GIVEN** a template whose `{% if headers.missing %}` branch references a missing header
- **WHEN** the expression is evaluated
- **THEN** the evaluation SHALL fail with the same strict-undefined error shape as
  interpolation

#### Scenario: minijinja explicit opt-out renders without failing

- **GIVEN** a template that guards or defaults the read explicitly
  (`{{ headers.missing | default('') }}` and/or `{% if headers.missing is defined %}`)
- **WHEN** the expression is evaluated against an exchange with no `missing` header
- **THEN** the render SHALL succeed with the explicitly authored fallback output (pinned
  only if the pinned MiniJinja version supports it under strict undefined; otherwise the
  docs SHALL state that no opt-out exists)

#### Scenario: simple whole-slot and mixed-template missing values stay lenient

- **GIVEN** the expressions `${header.missing}` and `prefix-${header.missing}-suffix`
- **WHEN** each is evaluated against an exchange with no `missing` header
- **THEN** the whole slot SHALL evaluate to `Value::Null` and the mixed template SHALL
  render `prefix--suffix`

#### Scenario: simple bare predicate on a missing value is a type mismatch

- **GIVEN** a predicate `${header.missing}` created with `create_predicate`
- **WHEN** it is matched against an exchange with no `missing` header
- **THEN** the match SHALL fail with `LanguageError::TypeMismatch` naming `expected bool`,
  and SHALL NOT coerce to false

#### Scenario: rhai missing reads return unit and land as null

- **GIVEN** a read-only expression `header("missing")` and one `headers["missing"]`
- **WHEN** each is evaluated against an exchange with no `missing` header
- **THEN** each evaluation SHALL succeed and the value SHALL be `Value::Null` on the
  camel `Value` boundary (Rhai UNIT)

#### Scenario: rhai predicate on a missing value is a type mismatch

- **GIVEN** a bare predicate `header("missing")` (not an explicit `== null` comparison)
- **WHEN** it is matched against an exchange with no `missing` header
- **THEN** the match SHALL fail with `LanguageError::TypeMismatch` naming `expected bool`

#### Scenario: rhai if on a missing value fails with a runtime error

- **GIVEN** a read-only expression `if header("missing") { "yes" } else { "no" }`
- **WHEN** it is evaluated against an exchange with no `missing` header
- **THEN** the evaluation SHALL fail with a Rhai runtime error (UNIT is not a valid `if`
  condition), not silently take the else branch

### Requirement: Streaming body refusal is access-aware

Refusing a `Body::Stream` SHALL depend on whether the expression actually reads
the body, not on the body variant alone. An expression that never reads the
body (for example a header-only filter) SHALL evaluate successfully against a
`Body::Stream` in Simple, Rhai, JavaScript, and MiniJinja, and SHALL leave the
stream unconsumed. An expression that reads the body SHALL refuse per the body
exposure requirement. Static reference to `body` in an unexecuted branch is not
a read in any of the four languages.

What counts as a read is per engine. In Simple and Rhai it is any
materialization of the value. In JavaScript it is any access to the `camel.body`
property (a getter); an assignment replaces the body without reading it, and a
caught getter exception is a handled read. In MiniJinja it is any variable
lookup of the `body` name or any consuming operation on the value: rendering,
filter or function coercion, comparison, iteration, member access, a `{% set %}`
capture, or a truth test. MiniJinja validates an invalid value at lookup, so a
capture and a truth test refuse immediately; a reference inside an unexecuted
branch is never looked up and does not refuse.

#### Scenario: Header-only Simple filter passes a stream body

- **GIVEN** an exchange with a `Body::Stream` body and header `type` set to
  `order`, and a Simple filter `${header.type} == 'order'`
- **WHEN** the predicate evaluates
- **THEN** it SHALL return `true`; the stream SHALL be unconsumed

#### Scenario: Header-only Rhai filter passes a stream body

- **GIVEN** the same exchange and a rhai filter `header("type") == "order"`
- **WHEN** the predicate evaluates
- **THEN** it SHALL return `true`; the stream SHALL be unconsumed

#### Scenario: Header-only JavaScript filter passes a stream body

- **GIVEN** the same exchange and a JavaScript filter
  `camel.header("type") === "order"`
- **WHEN** the predicate evaluates
- **THEN** it SHALL return `true`; the stream SHALL be unconsumed

#### Scenario: Header-only MiniJinja render passes a stream body

- **GIVEN** the same exchange and a MiniJinja template that reads only a
  header
- **WHEN** the template renders
- **THEN** rendering SHALL succeed; the stream SHALL be unconsumed

#### Scenario: MiniJinja unexecuted body branch does not read the stream

- **GIVEN** an exchange with a `Body::Stream` body and a template whose
  `body` reference is inside a branch that does not execute
- **WHEN** the template renders
- **THEN** rendering SHALL succeed; the stream SHALL be unconsumed

#### Scenario: MiniJinja capture and truth test refuse a stream body

- **GIVEN** an exchange with a `Body::Stream` body and a template
  `{% set captured = body %}ok`
- **WHEN** the template renders
- **THEN** rendering SHALL fail with the stream refusal (lookup validates the
  value), not render `"ok"`
- **AND GIVEN** a template `{% if body %}x{% endif %}`
- **THEN** rendering SHALL fail with the stream refusal

#### Scenario: JavaScript replaced stream body needs no read

- **GIVEN** an exchange with a `Body::Stream` body and a JavaScript mutating
  step that assigns `camel.body = "done"` without reading it
- **WHEN** the step succeeds
- **THEN** the body SHALL be `Body::Text("done")`

### Requirement: JSONPath and XPath are body-only languages

JSONPath and XPath SHALL expose only the body. They SHALL NOT expose header or
property variables, nor `header()`, `property()`, `has_header()`, or
`has_property()`. This is a deliberate boundary decision (audit matrix section
4): both languages address a document body and have no key-addressed input
surface. Their key-presence behavior is therefore not applicable and the
absent-vs-null requirement does not bind them.

#### Scenario: JSONPath and XPath do not expose key readers

- **GIVEN** a JSONPath expression or predicate and an XPath expression or
  predicate
- **WHEN** the expression is created and evaluated
- **THEN** neither SHALL resolve a header or property reader; the only input
  SHALL be the body, and a header-only filter is not a supported form for these
  languages

### Requirement: Rhai limit and timeout details name the tripped limit and its configured bound

The rhai language SHALL attach to every limit-class `EvalFailure.detail`
a stable, operand-free string of the form `<limit-name> <bound>
exceeded`, where `<limit-name>` is lowercase-kebab and matches the
`RhaiLimitsConfig` config key, and `<bound>` is the resolved configured
value (rust-camel default when unconfigured). The mapping SHALL be:
`ErrorTooManyOperations` → `max-operations {max_operations} exceeded`;
`ErrorDataTooLarge` → by exact engine label (the label SHALL be used for
classification only and never rendered): `Length of string` →
`max-string-size {max_string_size} exceeded`; `Size of array/BLOB` or
`Size of BLOB` → `max-array-size {max_array_size} exceeded`;
`Size of object map` → `max-map-size {max_map_size} exceeded`; `ErrorStackOverflow` → `max-call-levels {max_call_levels}
exceeded`. The execution-timeout `Elapsed` mapping SHALL attach
`execution-timeout {execution_timeout_ms}ms exceeded` (class `Timeout`
unchanged); this exact-detail and unchanged-class assertion SHALL cover
all three `Elapsed` mapping sites: ordinary expression and predicate
evaluation, grouped predicate `first_match`, and mutating `evaluate`.
When rhai cannot distinguish which of two depth limits tripped at
compile time, the `ParseError.reason` SHALL name both candidate limits
and both resolved bounds — `max-expression-depth {d} or
max-function-expression-depth {f} exceeded` — listing the configured
candidates without claiming both tripped. When a parse-time literal
trips `ParseErrorType::LiteralTooLarge` at compile time, the
`ParseError.reason` SHALL follow the same shape with the resolved
configured bound: `Size of array literal` →
`max-array-size {max_array_size} exceeded`; `Number of properties in
object map literal` → `max-map-size {max_map_size} exceeded`;
`Length of string` → `max-string-size {max_string_size} exceeded`; for
a recognized label, the engine label SHALL be used for classification
only and never rendered, the error SHALL remain a `ParseError`, and an
unconfigured size limit SHALL name the rust-camel runtime default
bound. An unrecognized `LiteralTooLarge` label SHALL keep rhai's own
text verbatim, like any other unmapped parse error. When a variant
carries no mappable bound (unconfigured variables/modules limits,
unrecognized data-too-large label), the detail SHALL name the limit
only and SHALL NOT invent a number: all other `ErrorDataTooLarge`
labels SHALL produce exactly `data-size limit exceeded`; defensive
variants SHALL produce exactly `max-variables exceeded` and
`max-modules exceeded`. The rhai engine label on `ErrorDataTooLarge`
SHALL be used for classification only and never rendered. Error classes
and public error enums SHALL NOT change; details SHALL contain no
exchange data, no script-operated values, and no raw rhai payload text.

#### Scenario: Operations trip names the limit and the custom bound

- **GIVEN** a rhai expression configured with `max_operations: Some(500)`
- **WHEN** a loop script exhausts the operations budget and the error is mapped
- **THEN** the `EvalFailure.detail` SHALL be exactly
  `max-operations 500 exceeded` and the class SHALL be `Limit`

#### Scenario: Data-too-large trips map the label to the config key

- **GIVEN** a rhai expression configured with `max_map_size: Some(50)`
  (and separately `max_array_size` / `max_string_size`)
- **WHEN** a script trips the respective size check
- **THEN** the detail SHALL be exactly `max-map-size 50 exceeded`,
  `max-array-size {n} exceeded`, or `max-string-size {n} exceeded`,
  matching the tripped check, with class `Limit`

#### Scenario: Call levels trip names the bound

- **GIVEN** a rhai expression configured with `max_call_levels: Some(8)`
- **WHEN** a recursive script function exceeds the call-level budget
- **THEN** the `EvalFailure.detail` SHALL be exactly
  `max-call-levels 8 exceeded` with class `Limit`

#### Scenario: Timeout names the configured duration

- **GIVEN** a rhai expression configured with `execution_timeout_ms: Some(50)`
  and an operations budget high enough that the timeout wins
- **WHEN** an infinite loop script is evaluated
- **THEN** the error SHALL keep class `Timeout` and carry detail exactly
  `execution-timeout 50ms exceeded`

#### Scenario: Default bound appears in the detail

- **GIVEN** a rhai language with default limits (`RhaiLanguage::new()`)
- **WHEN** a script exhausts the default operations budget
- **THEN** the detail SHALL be exactly `max-operations 100000 exceeded`

#### Scenario: Compile-time depth failures are exact and independently tested

- **GIVEN** a rhai expression configured with `max_expression_depth:
  Some(4)` (function depth left non-binding at its default), and
  separately a script whose function body trips
  `max_function_expression_depth: Some(3)` (top-level depth left
  non-binding)
- **WHEN** each script is compiled (create time)
- **THEN** each compilation SHALL return a `ParseError` whose reason is
  exactly `max-expression-depth {d} or max-function-expression-depth
  {f} exceeded` with the resolved values of both settings, and the
  error SHALL remain a `ParseError`

#### Scenario: Unrecognized labels and defensive variants stay name-only

- **GIVEN** the label mapper is exercised with the four recognized
  labels (`Length of string`, `Size of array/BLOB`, `Size of BLOB`,
  `Size of object map`), unknown labels containing category keywords
  plus a secret sentinel, and the defensive variables/modules variants
- **WHEN** each is mapped
- **THEN** recognized labels SHALL produce the contracted
  `<limit-name> {bound} exceeded` string; unknown labels SHALL produce
  exactly `data-size limit exceeded`; defensive variants SHALL produce
  exactly `max-variables exceeded` and `max-modules exceeded`; every
  mapped error SHALL keep class `Limit` and none SHALL contain the
  sentinel or the raw label text

#### Scenario: Details stay operand-free

- **GIVEN** a script whose tripped values (map keys, loop counters)
  contain distinctive text
- **WHEN** any covered limit trips
- **THEN** the rendered detail SHALL equal the contracted string exactly
  (exact-equality asserts no exchange data, script source, or rhai
  payload text is appended)

#### Scenario: Parse-time array literal names the configured bound

- **GIVEN** a rhai expression configured with `max_array_size: Some(4)`
- **WHEN** a script whose array literal has five elements is created
- **THEN** creation SHALL return a `LanguageError::ParseError` whose
  reason is exactly `max-array-size 4 exceeded`, and the failure SHALL
  surface from `create_expression`, not from `evaluate`

#### Scenario: Parse-time map and string literals name the configured bound

- **GIVEN** a rhai expression configured with `max_map_size: Some(3)`
  and, separately, one configured with `max_string_size: Some(8)`
- **WHEN** a script whose object-map literal has four properties, and
  separately a script with a nine-byte ASCII string literal, are created
- **THEN** each creation SHALL return a `ParseError` whose reason is
  exactly `max-map-size 3 exceeded` or `max-string-size 8 exceeded`,
  matching the tripped guard

#### Scenario: Parse-time unrecognized label keeps rhai's text verbatim

- **GIVEN** the compile-error mapper is called with a constructed
  `ParseErrorType::LiteralTooLarge` carrying an unrecognized label and
  a bound
- **WHEN** it is mapped
- **THEN** the `ParseError.reason` SHALL equal rhai's Display text
  `<label> exceeds the maximum limit (<bound>)` exactly, and the error
  SHALL remain a `ParseError`

#### Scenario: Parse-time literal size trips name the default bound when unconfigured

- **GIVEN** a rhai language with default limits (`RhaiLanguage::new()`)
- **WHEN** a script whose array literal has more than 10 000 elements is
  created
- **THEN** creation SHALL return a `ParseError` whose reason is exactly
  `max-array-size 10000 exceeded` with the resolved rust-camel default
  bound

### Requirement: Per-evaluation binding cost does not accumulate

Each rhai evaluation SHALL convert each bound header, property, and body
value at most once. Binding traversals SHALL be bounded by the size of the
bound values and SHALL NOT grow across repeated evaluations of the same
exchange. Write-back change detection SHALL compare values natively and
SHALL NOT compile or evaluate script expressions. Each evaluation SHALL
hold at most one working copy and one pre-run snapshot of each container.
The inbound JSON converter SHALL carry a test-only thread-local node-visit
counter (`CONVERT_NODE_VISITS`), the write-back diff SHALL carry a
test-only engine-evaluation counter (`DIFF_ENGINE_EVALS`), and the working
copy producer SHALL carry a test-only copy counter (`SNAPSHOT_WORKING_COPIES`);
no counter exists in non-test builds. The node counter measures the JSON
inbound converter only; fixtures pin `Body::Json` bodies and JSON-map
containers, and expected counts are computed from fixture node counts.

#### Scenario: write-back diff never evaluates script code

- **GIVEN** a mutating script that writes one key of a property holding
  10,000 scalar leaves
- **WHEN** the script is evaluated and the write-back diff runs
- **THEN** the `DIFF_ENGINE_EVALS` counter SHALL be `0`; change detection
  SHALL NOT compile or evaluate any script expression

#### Scenario: each evaluation converts each bound value exactly once

- **GIVEN** an exchange with a `Body::Json` body and JSON-map headers and
  properties of known node counts
- **WHEN** a read-only evaluation and a mutating evaluation each run with
  the `CONVERT_NODE_VISITS` counter active
- **THEN** each evaluation's counter delta SHALL equal the total node count
  of the bound values exactly once per node, not a multiple of it

#### Scenario: repeated evaluations do not accumulate copies

- **GIVEN** the same unchanged exchange evaluated N=5 times with the
  `CONVERT_NODE_VISITS` and `SNAPSHOT_WORKING_COPIES` counters active
- **WHEN** all five evaluations complete
- **THEN** the node counter SHALL be exactly 5 times the single-evaluation
  node count, and each evaluation SHALL hold at most one working copy and
  one pre-run snapshot per container (`SNAPSHOT_WORKING_COPIES` at most one
  per container per evaluation, reader registration contributing zero deep
  copies)

### Requirement: Aggregator completion-predicate errors carry trusted diagnostics

An aggregator `PredicateExpr` completion-condition evaluation failure SHALL
surface as `CamelError::ExpressionFailed` — carrying the condition's language,
the owning route id, the `aggregate#{index}` step id, the `aggregate` verb, and
the language error's `ExpressionErrorClass` — by mapping through the trusted
`EvalMeta` path (`to_expression_failed`) whenever the constructing compiler
provided route provenance.

On the embedded path (the aggregator is a route pipeline step) the failure
SHALL behave like any other route exception for `do_try`/`on_exception`
matching. On the split-processing path (a top-level aggregate served by the
split forward loop) the typed failure SHALL be delivered verbatim through the
envelope reply path (the existing `send_reply_or_b_prime` sites); the owning
route's error-handler matching SHALL NOT be introduced there, and this
requirement SHALL NOT modify the existing split-path transport semantics.

No exchange payload value SHALL appear in any rendered detail of the MAPPED
`ExpressionFailed` (existing language-error redaction rules apply). The
no-provenance fallback (direct `AggregatorService::new` / `try_new` callers
outside route compilation) SHALL keep the legacy `ProcessorError` behavior,
including its existing message shape, unchanged.

The language evaluation-failure counter SHALL count an aggregator
completion-predicate `ExpressionFailed` exactly once when it surfaces at the
route step loop's failure arm — the canonical surfacing semantics apply, and
the two recovery shapes are distinguished: a failure caught and handled by an
enclosing `do_try` BEFORE reaching that arm is not counted; a failure that
reaches the arm IS counted there (the record happens before route-level
`on_exception` handler recovery is invoked), so handler recovery afterwards
never re-counts it. On the embedded path that arm is the existing counting
site (unchanged). On the split-processing path the failure never enters a
step loop, so the split forward loop's submission-failure site counts it
once — recording before the reply is delivered — labeled with the owning
route id.

Non-predicate completion failures (`Size`, `Timeout`, closure `Predicate`)
and aggregator bucket/dedup/ordering semantics SHALL NOT change.

#### Scenario: Non-boolean completion predicate fails with typed diagnostics

- **GIVEN** an aggregate step whose completion predicate evaluates a
  non-boolean result (strict-bool type mismatch) on a route with an id
- **WHEN** an exchange is submitted to the aggregator
- **THEN** the surfaced error SHALL be the `ExpressionFailed` variant with the
  route id, the `aggregate#{index}` step id, verb `aggregate`, the condition's
  language, and class `type-mismatch`; the rendered error SHALL NOT contain
  the exchange body value

#### Scenario: Split-pipeline aggregate shares the diagnostics and counts once

- **GIVEN** a started route whose top-level aggregate step is served through
  the split-processing pipeline, with a capturing metrics collector attached
- **WHEN** an exchange is dispatched into the route and the aggregator's
  completion predicate evaluates a non-boolean result (evaluation failure)
- **THEN** `language_eval_failures_total` SHALL have been recorded exactly
  once, labeled with the owning route id, the condition's language, verb
  `aggregate`, and class `type-mismatch`

#### Scenario: No route provenance keeps the legacy fallback

- **GIVEN** an aggregator service constructed directly without route
  provenance (bench/test caller) whose completion predicate evaluates a
  non-boolean result
- **WHEN** the predicate fails evaluation
- **THEN** the failure SHALL remain `ProcessorError` and SHALL name the
  type-mismatch in its message

### Requirement: JS pending entries convert lazily and refuse at read

For JavaScript, the header and property view install keeps the eager
conversion attempt for every entry. Only an entry whose conversion refuses
with the `conversion` class becomes a *pending* entry — for example a JSON
integer beyond the JS safe range, signed or unsigned, at the entry's top
level or at any nesting depth inside it (the examples are not exhaustive;
the conversion recurses through the entry's value). Such an entry installs
as a configurable, enumerable
accessor on the `__data` backing object whose host getter ALWAYS throws the
identity-marked refusal (it never materializes a value) and whose host
setter redefines `__data[key]` as a writable, enumerable, configurable data
property holding the assigned value, redefining through the captured
backing object rather than the receiver. A conversion error of any other
class still fails the install as today, and every representable entry
installs as a data property exactly as today. An entry the script never
reads and never writes SHALL NOT cause a failure on any evaluation path
(mutating script step, read-only expression, or predicate) and SHALL keep
its stored value bit-identical. Reading a pending entry — `camel.headers.
get`, `camel.header`, the property counterparts, or whole-map value
enumeration of the backing object (spread, `JSON.stringify`) — SHALL refuse
at read time with the `conversion` class and an operand-free public
rendering; an uncaught refusal SHALL fail the step with the Exchange
unchanged, a refusal caught by the script's own `try/catch` SHALL stay
handled. Writing a pending key without reading it SHALL succeed and commit
the written value through the host setter (facade method, reader alias
mutator, or direct backing assignment alike); removing a pending key SHALL
succeed and commit the removal; remove-then-reinsert SHALL commit the new
value. Untouched pending entries SHALL pass through write-back as their
original raw JSON (never written back), classified against the live
descriptor by installed-accessor identity; a pending key replaced by a
script-authored accessor or data property SHALL be extracted through the
existing outbound conversion and committed. The refusal SHALL classify as
`conversion` wherever it escapes — script evaluation or post-run
extraction. Presence and key reads (`camel.has_header`,
`camel.has_property`, `camel.headers.has`, `camel.properties.has`,
`keys()`, `Object.keys` of the backing object) SHALL NOT refuse. Read-only
evaluation SHALL behave identically: untouched pending entries pass, and a
pending read through the read-only proxy refuses. Pending state SHALL live
for one evaluation only.

Documented limitations (advisory): laziness is per top-level entry (a map
entry holding an oversized integer inside is pending as a whole);
representable entries still convert eagerly (no per-entry performance
laziness); `Object.getOwnPropertyDescriptor` shows an accessor for pending
keys; whole-map value enumeration refuses when any entry is pending; no
round-trip-faithful raw baseline exists and none is needed (raw JSON is
compared only against raw passthrough or against a deliberately written
value). Full per-entry laziness is out of scope (bd rc-cyoda).

#### Scenario: Untouched beyond-safe-integer header does not fail a JS step

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step that assigns a different header and never reads `big`
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed, the assigned header SHALL hold the new
  value, and `big` SHALL keep its original bit-identical JSON integer value

#### Scenario: Untouched beyond-safe-integer property does not fail a JS step

- **GIVEN** a property `big` holding the JSON integer `9007199254740993` and
  a `js` `script:` step that assigns the body and never reads `big`
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and `big` SHALL keep its original
  bit-identical JSON integer value

#### Scenario: Reading the entry refuses at read time and again on repeat reads

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step whose source is `camel.headers.get('big')`, then a
  second `js` `script:` step with the same source over the same exchange
- **WHEN** each step evaluates
- **THEN** each SHALL fail with the `conversion` class, the public error
  rendering SHALL NOT echo `9007199254740993`, no header SHALL be mutated,
  and the second step SHALL refuse identically (the pending entry never
  materializes)

#### Scenario: Reader aliases refuse the same way

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and
  the parallel property `pbig` holding the same value, with `js` `script:`
  steps `camel.header('big')` and `camel.property('pbig')`
- **WHEN** each step evaluates
- **THEN** each SHALL fail with the `conversion` class and the Exchange
  SHALL be unchanged

#### Scenario: A caught refusal stays handled

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step whose source wraps `camel.headers.get('big')` in
  `try/catch` and returns a constant
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed with the returned constant and `big`
  SHALL keep its stored value

#### Scenario: Staged writes before an uncaught refusal roll back fully

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step that first assigns header `h` and the body, then reads
  `camel.headers.get('big')` outside any `try/catch`
- **WHEN** the step fails
- **THEN** the Exchange SHALL keep its full pre-step state: `big`,
  `h`, and the body all unchanged

#### Scenario: Extraction-classified refusal rolls back staged writes

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step that assigns header `h`, replaces the body, defines
  its own accessor on the backing object with
  `Object.defineProperty(camel.headers.__data, 'spy', { get() { return
  camel.headers.__data.big; }, configurable: true, enumerable: true })`,
  never invoking it, and completes with a primitive value
- **WHEN** the step runs — the evaluation itself succeeds, but post-run
  extraction reads `spy`, the script accessor reads the pending key, and
  the pending getter's refusal escapes during extraction
- **THEN** the step SHALL fail with a typed `ConversionError` carrying the
  `conversion` class and an operand-free public rendering, and the Exchange
  SHALL keep its full pre-step state: `big`, `h`, and the body all unchanged

#### Scenario: A read-but-unmodified float keeps its representation

- **GIVEN** a header `n` holding the JSON number `10.0` and a `js` `script:`
  step that reads `camel.headers.get('n')` and assigns a different header
- **WHEN** the step succeeds
- **THEN** header `n` SHALL still hold `10.0` (not the integer `10`)

#### Scenario: Deep mutation of a read entry is detected

- **GIVEN** a property `obj` holding `{"a": 1}` and a `js` `script:` step
  that reads `camel.properties.__data.obj` and then sets `.a = 2` on the
  returned object
- **WHEN** the step succeeds
- **THEN** the property SHALL hold `{"a": 2}` after the step

#### Scenario: Overwrite before read with an equivalent value is not written back

- **GIVEN** a header `n` holding the JSON number `10.0` and a `js` `script:`
  step whose only access is `camel.headers.set('n', 10)` (no read of `n`)
- **WHEN** the step succeeds
- **THEN** header `n` SHALL still hold `10.0` (the equivalent replacement is
  skipped)

#### Scenario: Overwrite before read with a changed value is written back

- **GIVEN** a header `h` holding `"old"` and a `js` `script:` step whose
  only access is `camel.headers.set('h', "new")` (no read of `h`)
- **WHEN** the step succeeds
- **THEN** header `h` SHALL hold `"new"`

#### Scenario: Facade set on a pending key commits the value

- **GIVEN** a fresh header `big` holding the JSON integer `9007199254740993`
  and a `js` `script:` step whose only access is `camel.headers.set('big',
  1)` (no read of `big`)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and header `big` SHALL hold `1` afterwards

#### Scenario: Mutator alias on a pending key commits the value

- **GIVEN** a fresh header `big` holding the JSON integer `9007199254740993`
  and a `js` `script:` step whose only access is
  `camel.set_header('big', 1)` (no read of `big`)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and header `big` SHALL hold `1` afterwards

#### Scenario: Direct backing assignment on a pending key commits the value

- **GIVEN** a fresh header `big` holding the JSON integer `9007199254740993`
  and a `js` `script:` step whose only access is
  `camel.headers.__data.big = 1` (no read of `big`)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and header `big` SHALL hold `1` afterwards

#### Scenario: Properties facade write on a pending key commits

- **GIVEN** a fresh property `big` holding the JSON integer
  `9007199254740993` and a `js` `script:` step whose only access is
  `camel.properties.set('big', 1)` (no read of `big`)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and property `big` SHALL hold `1`
  afterwards

#### Scenario: Properties mutator alias on a pending key commits

- **GIVEN** a fresh property `big` holding the JSON integer
  `9007199254740993` and a `js` `script:` step whose only access is
  `camel.set_property('big', 1)` (no read of `big`)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and property `big` SHALL hold `1`
  afterwards

#### Scenario: defineProperty data replacement of a pending key commits

- **GIVEN** a fresh header `big` holding the JSON integer `9007199254740993`
  and a `js` `script:` step whose only access is
  `Object.defineProperty(camel.headers.__data, 'big', { value: 7, writable:
  true, enumerable: true, configurable: true })` (no read of `big`)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and header `big` SHALL hold `7` afterwards

#### Scenario: defineProperty getter replacement of a pending key commits

- **GIVEN** a fresh header `big` holding the JSON integer `9007199254740993`
  and a `js` `script:` step whose only access is
  `Object.defineProperty(camel.headers.__data, 'big', { get() { return 9; },
  configurable: true, enumerable: true })` (the pending getter is never
  invoked)
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and header `big` SHALL hold `9` afterwards
  (the script-authored accessor is extracted through the outbound
  conversion)

#### Scenario: Removing an untouched pending entry succeeds

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step whose only access is `camel.headers.remove('big')`
- **WHEN** the step evaluates
- **THEN** the step SHALL succeed and the header `big` SHALL be absent from
  the Exchange afterwards

#### Scenario: Remove then reinsert commits the new value

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step that calls `camel.headers.remove('big')` then
  `camel.headers.set('big', 1)` (no read of `big`)
- **WHEN** the step succeeds
- **THEN** header `big` SHALL hold `1` after the step

#### Scenario: Whole-map value enumeration of the backing object reads every entry

- **GIVEN** a header map holding the untouched pending entry
  `big` and `js` `script:` steps `({...camel.headers.__data})` and
  `JSON.stringify(camel.headers.__data)`
- **WHEN** each step evaluates
- **THEN** each SHALL fail with the `conversion` class and no header SHALL
  be mutated

#### Scenario: Presence and key reads do not refuse

- **GIVEN** a header map holding the pending entry `big` and a `js`
  `script:` step that evaluates `camel.has_header('big')`,
  `camel.headers.has('big')`, `camel.headers.keys().includes('big')`, and
  `Object.keys(camel.headers.__data).includes('big')`
- **WHEN** the step evaluates
- **THEN** all four reads SHALL succeed (`true` in all four cases) without
  any conversion refusal

#### Scenario: Repeat reads of a converted entry return equal values

- **GIVEN** a header `n` holding the JSON number `10.0` and a `js` `script:`
  step that reads `camel.headers.get('n')` twice and compares the results
- **WHEN** the step evaluates
- **THEN** the comparison SHALL hold (both reads return the same value)

#### Scenario: Script-authored replacement of a pending entry commits

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` `script:` step whose only access is
  `delete camel.headers.__data.big; camel.headers.__data.big = 7` (no read
  of `big`)
- **WHEN** the step succeeds
- **THEN** header `big` SHALL hold `7` after the step (the script-authored
  replacement is committed; the raw original is not passed through)

#### Scenario: Read-only evaluation passes an untouched pending entry

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` read-only expression that never reads `big`
- **WHEN** the expression evaluates
- **THEN** the evaluation SHALL succeed and `big` SHALL keep its stored
  value bit-identical

#### Scenario: Read-only evaluation passes an untouched pending property

- **GIVEN** a property `big` holding the JSON integer `9007199254740993` and
  a `js` read-only expression that never reads `big`
- **WHEN** the expression evaluates
- **THEN** the evaluation SHALL succeed and `big` SHALL keep its stored
  value bit-identical

#### Scenario: Read-only evaluation refuses on read

- **GIVEN** a header `big` holding the JSON integer `9007199254740993` and a
  `js` read-only expression `camel.header('big')`
- **WHEN** the expression evaluates
- **THEN** the evaluation SHALL fail with the `conversion` class

#### Scenario: A refused evaluation leaves no state on a recycled engine

- **GIVEN** an engine that first evaluated a `js` step whose script read a
  beyond-safe-integer header inside `try/catch` (handled refusal), and the
  same engine is reused for a second step over a different exchange whose
  headers are all representable
- **WHEN** the second step evaluates
- **THEN** it SHALL behave as on a fresh engine (fresh bindings, no
  residual pending state)

