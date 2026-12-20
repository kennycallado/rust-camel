## MODIFIED Requirements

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
`camel.headers.set/remove`, `camel.properties.set/remove`, static computed
members, and destructuring targets) and is unchanged by this change.
JavaScript's UNDECIDABLE dynamic forms (`camel[expr]`, an aliased method
reference, host-style `Object.defineProperty` / `Reflect.set`) stay refused
at RUNTIME by the read-only snapshot's throwing traps, never silently
discarded. Rhai also seeds read-only evaluation with owned working-copy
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
