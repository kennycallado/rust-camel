# Design: rhai-binding-plan

## Approach

The rhai AST is a **closed universe with one classified exception**: `eval`/
`import` are disabled symbols and the engine is built from `Engine::new_raw()`,
so an identifier the AST never mentions cannot be read at runtime — except
through `is_def_var`, whose argument can be computed, which the walk
classifies explicitly. Readers (`property`, `header`, `has_property`,
`has_header`) are **not** part of the binding analysis at all (AMENDMENT 4):
phase 1 backs them with the pre-run JSON maps, so any invocation — literal,
aliased, computed, or reached through rhai's string→`FnPtr` coercion
(`fn_ptr.rs:667` `impl TryFrom<ImmutableString> for FnPtr`, e.g.
`["k"].map("property")`) — returns the pre-run value regardless of whether
the container is `Skip`, `Pruned`, or `Full`. Reader reachability is not a
binding input; chasing it statically would require banning dynamic strings,
which destroys the win.

The mutating path therefore computes, once at create time, a **binding
plan** from the cached exec AST, from exactly three inputs:

```rust
enum ContainerPlan { Skip, Pruned(BTreeSet<String>), Full }
struct BindingPlan { properties: ContainerPlan, headers: ContainerPlan,
                     body: ContainerPlan, may_mutate: ContainerFlags }
```

1. **`Expr::Variable` nodes carrying the container name** — the only way a
   script can touch the container value. Every such use must be a chain
   whose first link is a literal key READ (no assignment rooted at it, no
   method call anywhere on the chain, no chain suffix passed as a call
   argument, no `for`-in source chain rooted at it) to keep `Pruned`;
   links below the first literal link may be any non-method read shape
   (the value bound for that key is complete). Any other Variable use —
   bare use, write (dot, index chain, op-assign), method-call receiver,
   call argument, dynamic first-link index, iteration source — is `Full`.
2. **Binders of the container name** (`let`/`const`, `for` variable and
   counter, function parameter, closure parameter or capture) — `Full`,
   because today's transaction commits a scope rebinding (`scope_map` +
   `map_deltas`) and an unbound rebinding would silently lose a write.
3. **`is_def_var`** — its argument can be computed, so **any** `is_def_var`
   call forces `Full` for all three containers (it answers
   `scope.contains`, which the plan would change).

`Skip` — no `Expr::Variable` use of the name, no binder of the name, and
no `is_def_var` call anywhere. Anything not expressly classified — unknown
AST shapes — is `Full`. **When in doubt: `Full`.** A wrong `Full` costs
time; a wrong `Skip` breaks user scripts.

Only the map containers `properties` and `headers` can be `Pruned`. `body`
is a single value, not a keyed map: key pruning would change the type the
script observes, so `body` takes `Skip` or `Full` only.

**Pruning is read-only by construction** (AMENDMENT 1): a container the
script can write is never pruned. rhai re-checks the aggregate container
size on map writes into a map target (`chaining.rs:490` → `data_check.rs`
`calc_map_sizes`/`calc_data_sizes`), the aggregate counts nested entries
and string bytes, and a written value is unbounded at runtime — so no
bind-time guard can compensate. Writes force `Full` (they are Variable
uses that are not literal reads). Reads never check sizes, so a read-only
pruned container has no size-limit divergence. Compensating
`set_max_map_size` for written containers is out of scope (bd rc-7md01).

**AST-surface enumeration (AMENDMENT 2, trimmed by AMENDMENT 4).** The
analyzer classifies every AST surface it meets; anything not expressly
classified as a safe read becomes `Full`. Every row carries its own test:

| AST surface | classification |
|---|---|
| variable read, bare (`let p = properties;` right-hand side) | `Full` (exposes the whole container) |
| dot write (`properties.a = 1`, incl. op-assign `+=`) | `Full` |
| index write (`properties["a"] = 1`, dynamic or literal, incl. op-assign) | `Full` |
| method-call receiver (any method on a chain rooted at the container, `keys()`, `clear()`, …) | `Full` |
| call argument (container or any chain rooted at it passed to any call; rhai operators are `FnCall`s, so a container-rooted chain as an operator operand is a call argument) | `Full` |
| `for`-in source chain rooted at the container (iteration aliases elements through shared handles) | `Full` |
| `is_def_var` — ANY call, any argument shape | `Full` for all three containers |
| `let`/`const` binder of a container name (`Stmt::Var`, `ASTFlags::CONSTANT` marks const) | `Full` + `may_mutate = true` |
| `for` loop variable or counter bound to a container name (both `Stmt::For` binds) | `Full` + `may_mutate = true` |
| function parameter named like a container (hoisted fn-def metadata) | `Full` + `may_mutate = true` |
| closure parameter or capture of a container name | `Full` + `may_mutate = true` |
| unknown / unclassified node touching the name (e.g. interpolated strings — deliberately not descended, the fallthrough anchor) | `Full` + `may_mutate = true` |
| literal first-link read (`properties.a`, `properties["a"]`; links below the first literal link any non-method read shape) | the `Pruned` key |
| subscript operand of a chain link (`properties.a[headers.k]`) | visited separately as its own chain (both containers classify independently) |

Reader calls (`property`/`header`/`has_property`/`has_header`) appear in
NO row: they are not binding inputs. The binding decision consumes ONE set
of conservative facts for both the plan and `may_mutate`.

**Application (`eval_mut_sync` and its caller).** The plan travels with the
AST: `RhaiMutatingExpression { ast, plan, limits }`, passed into
`eval_mut_sync` through `spawn_blocking`; an internal test-only variant
accepts a plan override (equivalence oracle).

- `Skip` container: no pre-map conversion, no scope push, no post-eval
  `scope_map` borrow, no deltas; write-back starts from the original map.
  `body` Skip: no `bind_body`, no marker, no stream refusal (the script
  cannot touch the body), `body_change` falls out as `None`.
- `Pruned(keys)`: the pre map, the scope working copy, and the diff contain
  only `keys`; write-back compares and commits only those keys. The script
  cannot add, remove, or write keys outside the literal set — writes force
  `Full` by construction, so the pruned diff can only observe changes the
  script could actually have made through the exposed keys. A pruned
  container behaves exactly like a full map for every key it exposes, and
  every size limit behaves identically because reads do not check sizes.
- `Full`: today's behaviour, unchanged.
- `may_mutate` is consumed by the write-back gate from phase 1 with the
  conservative value `true` (compare always runs).

**JSON-backed readers (pre-run first, retained JSON fallback).** The
mutating path registers `property()`, `header()`, `has_property()`,
`has_header()` backed, per container, by one per-evaluation conversion
view over the pre-run state: the value the bind materialised for the
container — the converted snapshot for `Full`, the converted pruned keys
for `Pruned` — is read **first**, so a key that is also a bound key reuses
the value converted once at bind time; a key the bind did not materialise
converts from the pre-run JSON map (`Arc<HashMap<String, Value>>`) on
demand **and the conversion is retained in the same view for the rest of
the evaluation**. Retained values always come from the pre-run JSON, never
from the post-write scope, so the readers observe exactly the pre-run
snapshot (a write made earlier in the same evaluation is not visible);
each value converts at most once per evaluation **by construction** (canon
"Per-evaluation binding cost does not accumulate", `CONVERT_NODE_VISITS`);
absent and stored `null` both read as unit; `has_*` tests containment on
the pre-run JSON map. `json_to_dynamic` is infallible for `serde_json`
values, so the fallback cannot move or add a failure. Because the readers
are JSON-backed, a `Skip` container's readers still answer from its JSON
map — which is exactly why reader reachability is not a binding input.
The read-only engine keeps its snapshot-map readers untouched.

**Counters (test-only, thread-local):** reuse the canon `CONVERT_NODE_VISITS`
inbound-converter counter, `diff_node_visits`, and `SNAPSHOT_WORKING_COPIES`.
The retained fallback is exercised for real: under a `Skip` plan a
reader-only script reads every entry from JSON through the view, and
repeated reads of the same key assert ONE conversion (the view retains it).

The cost claim is scoped to inbound conversion, scope binding, and the
write-back diff. Caller-side field snapshots in
`RhaiMutatingExpression::evaluate` (`headers`/`properties`/`body` clones)
are unchanged.

## Affected crates

- `camel-language-rhai`: plan computation + application, JSON-backed readers
  with pre-run-first reuse and retained fallback, test counters;
  `docs/src/languages/rhai.md`; spec delta `language-value-boundary`. No
  other crate.

## Architecture boundaries

Languages layer only. No `camel-api` type changes: the plan is crate-private,
`Exchange`/`Body`/`Value` untouched. The sandbox, limits, stream-refusal
surface, read-only surface, and predicate groups stay as they are. Docs and
spec live under the existing `language-value-boundary` domain.

## Phases

### Phase 1 — the plan and the bind (atomic; a partial plan is a semantics bug)

The AST walk and `BindingPlan` (three-input rule + enumeration table), plan
application in `eval_mut_sync` (Skip conversion/bind/diff/write-back;
Pruned key-set bind/diff/write-back for read-only containers; writes and
other non-read Variable uses force `Full`), JSON-backed readers with
pre-run-first reuse and retained fallback, the prescribed tests including
`reader_reachable_from_a_coerced_string_reads_a_skipped_container` (one per
enumeration-table row; written first, verified to fail, then implemented),
docs rewrite of the cost model with the persistent-harness baseline
numbers, spec delta. Exit: full test set green,
`cargo test -p camel-language-rhai` green, fmt/clippy clean, spec
validation clean.

### Phase 2 — write-back skip, measurement

- Strict read-only proof, per container: `may_mutate = false` — and the
  pre/post compare is skipped — only when the walk finds **no** binder of
  the container name, no assignment rooted at it, no method call on any
  chain rooted at it, no chain rooted at it passed to any call, no
  `for`-in source chain rooted at it, and no `is_def_var` call anywhere.
  Any of those — or any doubt — keeps `may_mutate = true` (binders force
  `true`). If this proof cannot be closed, phase 2 is DROPPED per the
  pre-authorized fallback (recorded in the park follow-ups), not stretched
  at the gate.
- Harness measurement with adapted local copies of
  `measure4.py`/`shapes.py`/`readpath.py` against
  `/home/shared/tmp/rhai-ab/plan/camel` (`flavor-regular` release build);
  acceptance classes: A unreferenced 5001-key map (1.71 → ≤0.05 ms), B
  script step reading one key and writing nothing (3.06 → ≤1.90 ms), C
  wide map (5001 separate properties) touched READ-ONLY on two keys
  (3.52 → ≤0.06 ms), C' wide map with two keys WRITTEN — `Full` by design,
  no target, measured and recorded, D one-key read+write no-regression
  (3.31 → ≤3.40 ms); medians of 3, per evaluation; numbers written into
  the doc and the park report.

Exit: classes A–D reported with medians (C' recorded without a target);
classes missing their target parked with numbers and diagnosis, no
redesign.
