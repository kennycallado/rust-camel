# language-value-boundary — rhai-binding-plan delta

## MODIFIED Requirements

### Requirement: Structured values round-trip natively

For every value `v` composed of strings, booleans, integers, finite floats,
unit/null, arrays, and objects (recursively), storing `v` through the boundary
and reading it back in a later evaluation of the same Language SHALL return an
equal value with its type preserved. The same SHALL hold for converting any
JSON value into the Language and back, except JSON integers greater than
`i64::MAX`, which the inbound conversion SHALL refuse with a typed error
(owner decision 2026-10-02, sealed Q4: no lossy float conversion) — in every
language except rhai, whose refinement follows.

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
