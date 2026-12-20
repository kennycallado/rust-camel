# Proposal: rhai-readonly-method-mutations

## Why

The rhai read-only walk (change `language-value-boundary`) rejects forbidden
setters and assignments to `body`/`headers`/`properties` at create time, but
**method-call mutations** on those roots (`headers.clear()`,
`headers.remove("x")`, `body.append("x")`) are a recorded known-remaining gap
(rc-qpjps): they compile in read-only mode and then either fail at runtime or
are silently ineffective against the read-only snapshot. The canon spec names
the gap explicitly; this change closes it.

## What Changes

- Extend the create-time read-only walk in `camel-language-rhai` with a
  third mutation shape: a mutating method call whose receiver root is a
  read-only root (`body`, `headers`, `properties`), covering dotted/chained
  receivers.
- Add a denylist of mutating method names taken from rhai 1.27's actual
  registered surface for the Map and string types (headers/properties are
  Maps; `body` binds natively as string/map/array/blob/unit — array/blob
  mutators are out of scope, see Risk budget): `set`, `clear`, `remove`,
  `mixin`, `fill_with`, `drain`, `retain`, `append`, `truncate`, `trim`,
  `pop`, `make_upper`, `make_lower`, `crop`, `replace`, `pad`.
- New distinct diagnostic (new `ReadOnlyMutation::Method` variant) naming the
  method and the root, keeping the `script:` hint.
- Update the canon delta: `language-value-boundary` requirement
  "Read-only expressions cannot mutate the Exchange" — remove the
  known-remaining-gap sentence, add method-call scenarios.
- Out of scope: `camel-language-js` (its runtime traps already refuse
  mutations), mutating `script:` mode, any crate other than
  `camel-language-rhai`.

## Acceptance criteria

- `create_expression("headers.clear()")` and
  `create_expression("headers.remove(\"x\")")` are rejected at create time in
  rhai read-only mode, with an error naming the method and the root.
- Pure calls (`headers.len()`, `headers.get("a")`, `properties.keys()`)
  stay accepted.
- Mutating mode (`script:` step) still accepts `headers.clear()`.
- All existing read-only rejection tests (assignment/callee) stay green.

## Risk budget

- Conservative false positives are acceptable and documented (a chained
  receiver such as `headers.get("a").clear()` is rejected even though `get`
  returns a clone — same philosophy as the existing shadowing-local rule).
- Method names registered only for array/blob containers (`push`, `insert`,
  `splice`) — a `body` variable can also bind as array/blob — are out of
  scope for this change and keep their current behavior; they are NOT
  claimed to fail at runtime.
