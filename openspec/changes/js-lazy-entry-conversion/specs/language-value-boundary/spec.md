## ADDED Requirements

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

## MODIFIED Requirements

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
