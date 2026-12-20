# Rhai

A Rhai implementation of the Language SPI. It provides `Expression`, `Predicate`, and `MutatingExpression` with an unconditional in-process sandbox and Rust-native type safety.

```rust,ignore
{{#include ../../../examples/language-rhai/src/main.rs:setup}}
```

```rust,ignore
{{#include ../../../examples/language-rhai/src/main.rs:route}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
- id: language-rhai-demo
  from: timer:tick?period=900&repeatCount=6
  steps:
    - set_header:
        key: priority
        value: high
    - set_header:
        key: amount
        value: 200
    - set_body:
        value: "order #1"
    - script:
        language: rhai
        source: |
          headers["processed"] = true;
          let status = if headers["priority"] == "high" { "PRIORITY" } else { "STANDARD" };
          body = body + " [" + status + "]";
    - to: log:all-orders?showBody=true&showHeaders=true
    - filter:
        rhai: 'header("amount") > 100'
        steps:
          - to: log:high-value-alert?showBody=true
```

</details>

You register `rhai` into `CamelContext` by name, then build expressions and predicates up front. The included example constructs two expressions and one predicate before the route.

Rhai integrates with Rust types without a foreign-function boundary. Exchange values bind directly as Rhai values, and the engine has no external runtime dependency. The sandbox closes filesystem, module, and network access through independent layers. The workspace enables Rhai's `no_module` feature, each evaluation uses `Engine::new_raw()`, and `disable_symbol` blocks `eval` and `import`. The sandbox has no configuration opt-out. Rhai source is trusted operator configuration. Exchange data is untrusted under ADR-0032 and never evaluated as source code.

Resource limits bound CPU and memory use. Defaults are 100,000 max operations, 1 MiB max string size, 10,000 max array elements, 10,000 max map entries, 64 max expression depth, 32 max function-expression depth, 64 max call levels, and a 5,000 ms execution timeout. The timeout wraps synchronous evaluation in `spawn_blocking`. It returns control to the route after five seconds but cannot cancel the blocking task. The operation limit eventually stops a CPU-bound script.

The caps are deliberate. Change them in `[languages.rhai.limits]`; the Rhai crate CONTEXT owns the limit table. The word `match` is reserved by the Rhai engine itself: a script cannot declare or call a function named `match`.

## Scripts from files

A `source_file` field loads the Rhai source from a file. A `.rhai` extension infers the language, so `language:` is optional:

```yaml
- script:
    source_file: scripts/enrich.rhai
```

The path resolves against the directory of the route file. The loader reads the contents verbatim, with no interpolation or templating. A real extension gives the editor highlighting, lint, format, and go-to-definition. See [Scripts from files](../eip/script.md) for the inference table and the error cases.

## Grouped predicate evaluation

When a Choice has two or more `when` clauses that all use Rhai, rust-camel compiles them into one predicate group and evaluates the group once per message. For eager (non-stream) bodies, the group builds one engine and one exchange snapshot per message, while stream-marker bodies keep per-clause markers so refusal accounting stays per predicate; it then evaluates the clauses in declaration order until one matches. Each clause keeps its own operation budget and execution timeout, so budgets never accumulate across clauses. Clauses after the first match, and skipped clauses, never run. A failed clause reports its position in the `EvalMeta` verb as `choice/when[<index>]`. Choices that mix script languages, and choices with a single `when` clause, evaluate each predicate in sequence. No user-facing configuration enables or disables grouping.

## Read surface

Read-only expressions and predicates expose `body`, `headers`, and `properties` variables plus the `header()`, `property()`, `has_header()`, and `has_property()` readers. A `MutatingExpression` (a `script:` step) exposes `body`, `headers`, and `properties` as mutable scope variables and also provides the same four readers. Its write-back is a validate-all-then-commit transaction: only changed entries and an assigned body are written, and the Exchange is untouched unless the whole evaluation succeeds. Each evaluation converts each bound value once; per-evaluation cost is proportional to the values the script binds, not to how many times the same exchange is evaluated. See [Evaluation cost](#evaluation-cost) for the measured cost of that binding.

Both modes expose the same names. The `script:` readers differ in freshness:

- Read-only mode rejects mutation at create time (see [Read-only mutation rejection](#read-only-mutation-rejection)).
- Script-step `header(name)` and `property(name)` read the **pre-run snapshot** of the maps. After `headers["k"] = "new"`, a later `header("k")` still returns the pre-run value, while the mutated map propagates back to the Exchange. The same holds for `properties`: after `properties["k"] = "v"`, a later `property("k")` in the same evaluation still returns the pre-run value. JavaScript is different: `camel.headers.get("k")` observes the live mutated map.
- `has_header(name)` and `has_property(name)` test key containment, not value truthiness: a key whose stored value is `null` is present. In a script step they read the same pre-run snapshot as `header(name)` and `property(name)`; in read-only mode they read the current Exchange.

### Read-only mutation rejection

A read-only expression or predicate rejects mutation at create time, before the route builds:

- `set_header()` and `set_property()` calls.
- Any assignment whose root variable is `body`, `headers`, or `properties`, including index and dot targets and compound operators: `headers["x"] = "1"`, `body = "changed"`, `properties["a"]["b"] = "c"`, `headers["x"] += 1`, `headers.foo = "1"`.

The rejection is conservative. No scope analysis runs, so a local that shadows one of those names is rejected too: `let headers = #{}; headers["x"] = 1` fails at create time. A read-only local cannot affect the Exchange, so this is a documented false positive. Reading is unrestricted: `headers["x"]`, `body.len`, and `let x = headers; x` all compile. The read-only engine never registers `set_header()`/`set_property()`, so a dynamic call cannot slip through; the rhai hint names the working map-assignment surface for a `script:` step.

Mutating method calls on those roots are rejected at create time. The denylist covers rhai's registered Map/string mutators (`clear`, `remove`, `set`, `mixin`, `fill_with`, `drain`, `retain`, `append`, `truncate`, `pop`, `make_upper`, `make_lower`, `crop`, `replace`, `pad`). `trim()` is not on the list: the engine shadows it into a pure call that returns the trimmed string (`let y = x.trim();`), so it stays accepted. Chains are covered: dotted receivers, indexed receivers, mutators mid-chain, and mutators followed by a bracket link. Pure readers (`len`, `get`, `keys`, `contains`, `is_empty`, `sub_string`, …) stay accepted. Bracket operands resolve at their own root, so `headers[properties.remove("key")]` names `properties`, while operand chains on locals are accepted. The rejection names the method and the root and points to the `script:` surface. Array/blob-exclusive names (`push`, `insert`, `splice`) are not part of the create-time check.

## Evaluation cost

The cost of a `script:` step is proportional to what its script can reach. Inbound conversion, scope binding, and the write-back diff all follow a binding plan computed from the script AST once, at create time. A script step moves the exchange containers into the evaluation dispatch rather than cloning them at the call site, and restores or commits them without a whole-container copy on the completed path. A timeout or cancellation restore can still deep-clone a container from its `Arc` while the evaluation worker holds a handle.

The plan reads three inputs.

- **Container variables.** A `properties`, `headers`, or `body` variable that the script never reads as a variable is not converted, bound, or compared (`Skip`). A map container whose every use is a literal-key read binds only those keys (`Pruned`). That holds only with no assignment rooted at the container, no method call on a chain rooted at it, no chain rooted at it passed to a call, and no `for`-in source chain rooted at it. Every other use binds the full container: any write, any method call, any chain passed as a call argument, any dynamic first-link index, any iteration source.
- **Binders.** A `let` or `const` of a container name binds it in full. So do a loop variable or loop counter of that name, a function or closure parameter of that name, a closure capture, a `share`, and a `catch` binder.
- **`is_def_var`.** Any call to it, with any argument shape, binds every container in full. The argument can be computed, and the answer depends on the scope contents.

Any node shape the analysis does not recognise binds in full.

Reader calls are not binding inputs. `property()`, `header()`, `has_property()`, and `has_header()` read the pre-run state through on-demand conversions retained for the rest of the evaluation. They answer the same way whatever the plan says. A script that only calls readers keeps its containers unbound. That holds for a literal name, an aliased name, a computed name, and a name reached through Rhai's string-to-`FnPtr` coercion, as in `["k"].map("property")`. `has_property()` and `has_header()` test containment on the pre-run map and need no binding at all. A value the script writes into `headers` or `properties` during an evaluation is not visible through those readers in that evaluation.

Read-only expressions and predicates keep full binding on every evaluation. The plan applies to `script:` steps only.

### Move the loop into the script

The two routes below compute the same total. The first runs one Rhai evaluation per element (plus one for each `while` check). The second runs one evaluation in total. The example assumes `properties.buf` holds the map, `properties.cursor` starts at 0, `properties.size` holds its length, and `properties.total` starts at 0.

One route step per iteration (slow):

```yaml
- loop:
    while:
      rhai: 'property("cursor") < property("size")'
    steps:
      - script:
          language: rhai
          source: |
            let buf = properties["buf"];
            let i = properties["cursor"];
            let key = buf.keys()[i];
            properties["total"] = properties["total"] + buf[key];
            properties["cursor"] = i + 1;
```

One step whose script iterates internally (fast):

```yaml
- script:
    language: rhai
    source: |
      let buf = properties["buf"];
      let total = 0;
      for k in buf.keys() {
          total += buf[k];
      }
      properties["total"] = total;
```

At thousands of entries the difference is orders of magnitude. The loop-in-script shape converts the bound maps once; the step-per-element shape converts them once per element and multiplies by the iteration count.

Splitting steps by reach also pays. A step whose script never mentions the big buffer avoids the buffer's inbound conversion, scope binding, and write-back diff. The step now moves the exchange containers into the evaluation dispatch and restores or commits them without a whole-container copy on the completed path, so the saving covers the caller-side clone as well as conversion, binding, and diff. A timeout or cancellation restore can still deep-clone a container from its `Arc` while the evaluation worker holds a handle.

### Big buffers as JSON-string properties

A property that holds a JSON document *as a string* binds as one native string:
no per-entry conversion, no scope map, no write-back diff. When a step needs only
part of the data, keep the buffer as a string between steps and call `parse_json`
inside the script only on the evaluations that need it, writing the buffer back
with `to_json` once at the end. Use this shape when a buffer is too large to
split by reach, or when the same buffer is read and written on every iteration.
JSON-string properties and scalars always bind eagerly.

### Limits a loop script needs

A script that iterates over a large map usually needs both limits raised. Set them in `[languages.rhai.limits]`:

- `max_operations` (default 100,000). A loop over thousands of entries exceeds the default operation budget. The step fails with a `limit` error whose detail names the configured bound, for example `max-operations 100000 exceeded`.
- `execution_timeout_ms` (default 5,000). One evaluation gets five seconds of wall time. The timeout fails the step with a `timeout` error (`execution-timeout 5000 exceeded`). Control returns to the route at the timeout, but the engine cannot cancel the blocking task.

Raising a limit lets one evaluation run longer. Move work out of the route loop before raising limits far.

### Measured cost

The numbers below come from a measurement harness, not a production workload. One message stays in one exchange for every iteration of a fixed-count `loop: { count: R }`, so each row measures persistent-exchange evaluation. Every row except the first carries 5001 bound entries. Published binaries v0.56.0, v0.57.0, and v0.71.0 ran on the same machine. Milliseconds per evaluation:

#### Historical baseline

| Shape | v0.56.0 | v0.57.0 | v0.71.0 |
|---|---|---|---|
| no payload | 0.143 | 0.177 | 0.015 |
| 5001-key map present, script never references `properties` | 0.158 | 5.94 | 1.71 |
| one 5001-key map, read and write one key | — | — | 3.04 |
| one 5001-element array, untouched | — | — | 0.43 |
| 5001 separate properties, one touched | — | — | 3.52 |

Each row is a different shape. The first is the fixed per-evaluation overhead with no payload. The second binds a large map the script never mentions: the releases above convert, bind, and compare it anyway, so the row tracks map size. The third is the same full binding plus one key read and one key written. The fourth measures an untouched 5001-element array. The fifth puts the 5001 entries at the top level of `properties`, as separate properties, and touches one.

The previous table measured a different shape: the script built its map inside the script on every message, so its numbers tracked map construction rather than evaluation over a persistent exchange. The rows above are not comparable to those numbers.

This is a family of shapes, not a general benchmark. The pattern is stable across the three versions: cost tracks how many entries are bound, not what the script does with them.

#### v0.72.0 binding plan

The binding plan (proportional binding plus the unmutated-container skip) shipped in v0.72.0. It ran the same harness as v0.71.0 on the same machine, interleaved. Each endpoint is the median of three valid runs; `n_small = 4` and `n_big = 12` run against the same fixture, so the fixture build cancels. Milliseconds per evaluation:

| Shape | v0.71.0 (rerun) | Plan build | Target | Verdict |
|---|---|---|---|---|
| A: 5001-key map present, loop body `1 + 1` | 1.68 | 0.16 | ≤0.05 | miss |
| B: 5001-key map, loop body reads one key | 1.72 | 1.17 | ≤1.90 | pass |
| C: 5001 separate properties, loop body reads two keys | 2.19 | 0.15 | ≤0.06 | miss |
| C': 5001 separate properties, loop body writes two keys | 2.21 | 2.30 | no target | recorded |
| D: 5001-key map, loop body reads and writes one key | 1.90 | 1.93 | ≤3.40 | pass |

The plan rows use different loop bodies from the historical table (B and C read without a property write), so compare rows only within one table. A and C miss their targets. Their residual is about the same 0.15 ms in both rows, although A skips the binding entirely and C binds two keys. That residual was the unconditional pre-evaluation deep clone of the whole `properties` map in the mutating-expression transaction wrapper, taken before the binding plan was consulted; the targets assumed the clone was not charged. The completed path no longer charges it: a script step moves the containers into the dispatch and restores or commits them without a whole-container copy. The deep clone now happens only on the timeout or cancellation restore path, while the evaluation worker still holds a handle. The skip still removes the conversion: 1.68 to 0.16 on A and 2.19 to 0.15 on C. D stays within its no-regression target, and C' is recorded without a target.

The table is the v0.72.0 measurement; the historical table is the pre-change baseline. The clone-free handoff described above is on main and unreleased, so A and C are expected to fall further, but no numbers are published for it.

## Wall clock

`now_ms()` returns wall-clock epoch milliseconds as an `i64`. The function is always registered; adoption is opt-in at the call site. Its result crosses the boundary as a number, so it can be stored:

```rhai
headers["processedAt"] = now_ms();
```

`now_ms()` reads wall-clock time. It can step backward when the system clock is adjusted (NTP), so do not assume two calls are ordered.

`timestamp()` is different: it returns a monotonic `Instant`, not wall-clock time, and the outbound converter refuses it because it has no JSON representation. Use `timestamp()` for elapsed-time measurement inside one evaluation, and `now_ms()` when a value must be stored or compared with exchange data.

Scripts under test should not assert on `now_ms()` values. Assert a plausible window around the call, not equality, and never sleep to advance the clock.

## Values across the boundary

Values cross the Rhai boundary through two conversions. The inbound conversion turns exchange JSON values into Rhai values before evaluation. The outbound conversion turns the script result and the mutated scope maps back into JSON values after evaluation. Both conversions are fallible and typed. A value the engine cannot represent fails the step with a `conversion` error that names the source type and the target. There is no `to_string()` fallback. No value is ever converted to its display text.

### Exchange body variants

The `body` variable binds per body variant:

| Body variant | Rhai binding |
|---|---|
| `Text` / `Xml` | string |
| `Json` | native object, array, or scalar (`map`, `array`, `i64`, `f64`, `bool`, string, or unit), subject to the conversion refusals below |
| `Empty` | unit `()` |
| `Bytes` | blob |
| `Stream` | access-aware reference described under [Stream bodies](#stream-bodies) |

An `Empty` body stays `Empty` on write-back.

### Round-trip matrix

These types round-trip natively. Storing a value through the boundary and reading it back in a later evaluation returns an equal value with its type preserved:

| Rhai type | JSON type | Notes |
|---|---|---|
| `String` | string | |
| `bool` | boolean | |
| `INT` (`i64`) | number | |
| finite `FLOAT` (`f64`) | number | |
| unit `()` | null | |
| Map (`#{}`) | object | Recursed element by element |
| Array | array | Recursed element by element |

### Refused values

These values have no native JSON representation. The step fails with a typed `conversion` error:

- Not-a-number and ±infinity (`float (non-finite)`)
- Function pointers and closures (`FnPtr`)
- Timestamps (`timestamp`)
- Any other custom type (reported by its Rhai type name)

On the inbound side, a JSON integer in `(i64::MAX, u64::MAX]` binds as `json number` with its exact decimal token. This holds uniformly for body, headers, and properties, nested or not. Detect it with `type_of(x) == "json number"`, read the exact decimal with `x.to_string()`, and take the lossy path only explicitly with `x.to_float()`. Every other unrepresentable value keeps its typed refusal. The error target still names the exchange slot: the property key, the header key, or `body`. Keys inside a map value are runtime data and never appear in the error target.

### One-way conversions

Two Rhai types change type on the way out. The conversion is one-way and lossless:

| Rhai type | JSON result |
|---|---|
| `char` | one-character string |
| Blob | array of integers 0–255 |

### Stream bodies

A `Stream` body is not copied into the script. Both read-only expressions and predicates and mutating expressions bind `body` as an access-aware reference. Any value read through `body` on a Stream body fails the step with a `conversion` error that names `Body::Stream`; the stream itself is never touched, so an untouched stream body stays identical and unconsumed. A header-only filter or script therefore passes a stream body unconsumed, and only a value read refuses. The registered guard surface is `to_string`, `to_debug`, and the operators `==`, `!=`, `<`, `>`, `+`, `-`, `*`, `/`. What the guard surface determines is suppressibility: a failure on the registered guard surface is an ordinary suppressible script error, while a materializing operation outside the guard set is a boundary refusal that still fails the step even when caught in-script. Two exceptions are documented: `type_of(body)` does not count as a read and returns exactly the string `"StreamBodyRef"`, and a bare discarded `body;` statement is optimized away. In a mutating expression, `body = "replacement"` is allowed without reading the marker: assignment replaces the reference without materializing it, so a read later in the same script sees the replacement value. The residue split after `try`/`catch`: a caught materializing operation outside the guard set still fails the step; a caught pre-clone failure, such as indexing, is an ordinary suppressible script error.

### Two-AST compile discipline

Read-only expressions and predicates compile twice. The first compilation uses `OptimizationLevel::None`. The AST walk rejects `set_header()` and `set_property()` calls, and assignments whose root variable is `body`, `headers`, or `properties`, in read-only expressions at create time; that AST is discarded after the check. The second compilation uses `OptimizationLevel::Simple`. Its AST is cached and evaluated. Constant folding at this level can optimize away a discarded statement, which the stream-body rules account for.

Use Rhai for complex logic in pipeline steps: branching, computation, and multi-step mutation. For flat header and body access, [Simple](simple.md) is lighter and needs no engine. For JavaScript-syntax scripting, use [JavaScript](js.md).

## JSON helpers

`parse_json` and `to_json` are host functions. A shared host module registers
them on every sandbox engine after the standard package, so they shadow the
stock Rhai JSON built-ins on the read-only, mutating, and expression engines. The
two wrapper types use the stable labels `json value` and `json number`.

### Parsing

`parse_json` accepts the full RFC 8259 grammar for any JSON value (object,
array, or scalar). It accepts the `\/` escape and refuses an unpaired surrogate
escape. A malformed input fails with a redacted `parse` error. That error holds
only the class and the script call position. It holds no input text and no parser
line or column.

`parse_json` stores every number as its exact source token. It does not convert a
number to `f64`. An integer-form token (no fraction and no exponent) that fits in
`i64` projects to a native `INT`, and `-0` normalizes to `0`. A decimal, an
exponent, and an integer outside the `i64` range each become a `json number`
wrapper. That wrapper keeps the exact token, so a large magnitude round-trips
without `f64` rounding.

`JsonNumber.to_float()` is the only number conversion. It returns a finite
`f64`, or an `arithmetic` error when the result is not finite (for example
`1e400`).

Object keys keep their authored insertion order. A duplicate key takes the last
value and keeps the position of its first occurrence. Replacing the value at an
existing key retains that key's position. `remove` shifts, so the remaining keys
keep their relative order.

### Parsing JSON bodies

`parse_json` accepts only a string argument: JSON text. A non-string argument
still resolves, then fails with a typed `type-mismatch` error that names the
actual type. The script `let data = parse_json(body);` fails on a `Bytes` body
with `type mismatch: expected string, actual blob at 1:12`. An object-valued
`Json` body (for example `{"a":1}`) binds as a map and fails the same script
with `actual map` at the same position. The error never reports
function-not-found; on 0.60.0 the same script failed as
`function-not-found ... at 1:12`.

The sandbox has no strict UTF-8 decode for blobs. `blob.to_string()` renders
hex, and `Blob.as_string()` is lossy (`from_utf8_lossy`): it silently replaces
malformed UTF-8, so it must not be used for JSON input. Do not decode bytes
inside the sandbox.

To parse byte input, materialize it at the route level: convert the body to
text before the script step, for example with a `set_body` conversion or a
marshal step. A native `Json` body needs no parsing; bind it directly.

### Serializing

`to_json` accepts a wrapper, a native `Map`, a native `Array`, a string, a
`bool`, an `i64`, a finite `f64`, and unit. The method form `value.to_json()`
matches the function form `to_json(value)`. `to_string` and `to_debug` on a
wrapper return the same compact JSON, and for a `json number` they return the
number token.

Output is compact JSON with raw UTF-8 (non-ASCII bytes are emitted directly). It
does not escape `/`. It escapes control characters. It emits keys in stored
order. Native `Map` keys are sorted, and a wrapper nested inside a native `Map`
or `Array` is inlined.

An unsupported value (function pointer, closure, timestamp, custom type) and a
non-finite float each fail with a `type-mismatch` error. That error does not use a
`Debug`/`Display` fallback and does not include the value.

### Wrapper surface

A wrapper supports string-key and integer-index get and set, including chained
assignment. Dot-property access falls back to string-key indexing. A negative
array index counts from the end, and an out-of-range index raises
`ErrorArrayBounds`. The helper surface is `len`, `contains`, `keys`, `remove`,
and `push`. `contains` accepts a string key on an object; a call on an array
fails with `type-mismatch`. `push` only appends and rechecks the array cap.
`remove` returns the removed value, or unit when the key or index is absent.
Assigning unit stores JSON `null`. A missing key and a JSON `null` both read as
unit. `contains` and the `in` operator distinguish a present key from an absent
one.

The wrapper has no iteration. A `for` loop over a wrapper fails with a `runtime`
error. Arithmetic (`+`, `+=`) and the container helpers `values` and `merge`
fail with `function-not-found`.

Every registered comparison between a wrapper and a native `i64`, `f64`,
`String`, or `bool`, in both operand orders, and between two wrappers, fails with
`type-mismatch`. There is no exact numeric comparison engine. Call `to_float()`
for an explicit lossy comparison. JSON `null` projects to unit, so
`parse_json("null") == ()` is true. Comparisons outside the registered set keep
Rhai builtin behavior.

### Bounds

Parsing enforces `max-string-size` on the input before descent. It enforces
`max-array-size` and `max-map-size` on each container. A cap of `0` keeps the
Rhai unlimited meaning for that cap.

The depth cap is 128. A top-level scalar has depth 0, and a top-level container
has depth 1. Depth 128 is accepted, and depth 129 fails with a `limit` error.
The cap is invariant across parsing, mutation, and serialization. Every set,
push, conversion, and `to_json` of a native container checks the depth of the
target path plus the depth of the inserted value. It fails with `limit` before
it applies when the total would exceed 128. A self-assignment such as
`j["a"] = j` that would exceed the cap is refused. A mutation that would exceed
`max-string-size` fails with `limit` before it applies. A bound violation
commits no Exchange change.

### Compatibility break

Decimal and exponent JSON numbers are now `json number`, not `f64`. A script that
did arithmetic on them, or that expected `f64`, breaks. Use `to_float()` for an
explicit lossy comparison.

Direct outbound conversion of a wrapper is deferred. Assigning a wrapper to a
body fails as an explicit compatibility break: `body = parse_json(...)` (or
`set_body(parse_json(...))`) does not work. The exception is a `json number`
whose token is a plain decimal integer in canonical spelling within
`(i64::MAX, u64::MAX]`, which converts to the identical `u64`. Persist parsed
JSON with `to_json` or a native leaf. `body = to_json(j)` yields a text body
that holds valid JSON.

`to_json(parse_json(s))` is semantically equivalent, not byte-for-byte identical.
It preserves the value, the numeric magnitude, and the key order. It does not
preserve whitespace, indentation, or escape spelling. Wrapped number tokens stay
exact, and a native `i64` spelling may normalize, including `-0` to `0`.

The inbound exchange conversion binds a JSON integer in `(i64::MAX, u64::MAX]` as
`json number` (bd rc-141om, refining the no-lossy-float owner decision). It no
longer refuses such a value.

## Emitting a literal `${...}`

To emit a literal `${...}` that must not be parsed as a [Simple](simple.md) template slot, use an explicit `language:` and `source:` value with a quoted rhai or JavaScript string. Escape environment and job-argument tokens as `$$`:

```yaml
- set_body:
    language: rhai
    source: '"$${env:X}"'    # literal ${env:X}
- set_body:
    language: rhai
    source: '"${header.h}"'  # literal ${header.h}; no escape needed
```

`$$` is not a Simple-template escape. At the Simple source level, `$${header.h}` is a literal `$` followed by a live slot. In a route file, the environment pass runs first and turns each `$$` into `$`, so `$${header.h}` reaches Simple as the whole slot `${header.h}` and keeps its native value. Write `$$$${header.h}` in a route file for a literal `$` plus a slot. See [Environment variable interpolation](../configuration/env-interpolation.md).

## String methods: mutation and pure alternatives

`trim()` is **pure**: it returns the trimmed string and leaves the subject
unchanged. Write `let trimmed = text.trim();`.

```rhai
let text = "  hello  ";
let trimmed = text.trim();   // "hello"
// text is still "  hello  "
```

This is a **breaking change** for scripts written against stock Rhai, where
`trim()` was an in-place method returning unit `()` (so `let x = "   ";
x.trim() != ""` was always true). rust-camel registers a pure `trim()` after
the standard package, which shadows the mutating one in both read-only
expressions and script steps.

The remaining string methods still mutate the subject in place and return unit
`()`. They do not return a new string. This differs from JavaScript, Python,
and Rust.

| In-place method | Effect | Pure alternative |
| --- | --- | --- |
| `make_upper()` | Upper-cases the subject | `to_upper()` returns a new string |
| `make_lower()` | Lower-cases the subject | `to_lower()` returns a new string |
| `crop(...)` | Cuts the subject to a range | `sub_string(...)` returns a new string |
| `truncate(len)` | Cuts the subject to `len` chars | `sub_string(0, len)` |
| `replace(from, to)` | Replaces occurrences | none — copy then mutate |
| `pad(len, ch)` | Pads the subject | none — copy then mutate |
| `remove(sub)` | Removes occurrences of a substring | none — copy then mutate |
| `clear()` | Empties the subject | none — assign `""` |

For the methods with no pure alternative, copy the subject first and mutate the
copy:

```rhai
let source = headers["url"];
let y = source;
y.replace(",", "%2C");
headers["url"] = y;
```

Call an in-place method as a bare statement so the mutation lands on the
subject:

```rhai
body.replace(",", "%2C");
```

Never write `body = body.replace(...)`. The right-hand side is unit, so the
assignment stores unit: the body is cleared to `Empty` (unit maps back to the
empty body). The same applies to headers: `headers["k"] = headers["k"].replace(...)` writes unit into the map entry, and the value becomes `Null`. The failure is silent. No error is raised.

The `trim_start`/`trim_end` methods and the `*_ascii` and `trim_to_string`
variants are **not present** in the Rhai 1.26.1 `StandardPackage`, so there is
nothing to shadow for those names.

The `rhai_replace_*` characterization tests in the Rhai crate pin the in-place
behavior.

See [Value boundaries across languages](value-boundary.md) for missing-value and null-versus-empty semantics across all languages.

## Unit-tier documents

`camel test` unit documents boot the closed lean component set (`direct`, `log`, `mock`, `seda`, `timer`) with `direct:` stimulus only. They read no `Camel.toml` ([ADR-0064](../adr/0064-two-tier-testing-contract.md)). A `[languages.rhai.limits]` block in the project's `Camel.toml` therefore never reaches a unit document; the lean boot evaluates Rhai with the rust-camel runtime defaults. A route that needs configured limits or a component outside the lean set runs in the integration tier. See [Declarative camel test](../testing/camel-test.md) for the tier contract and the thin-adapter pattern.

**Reference**: [Language SPI](https://github.com/kennycallado/rust-camel/blob/main/crates/languages/camel-language-api/CONTEXT.md) · [Rhai crate](https://github.com/kennycallado/rust-camel/blob/main/crates/languages/camel-language-rhai/CONTEXT.md)
