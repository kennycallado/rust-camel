# Design: rhai-readonly-method-mutations

## Approach

Extend the existing create-time read-only walk (`find_read_only_mutation`) in
`crates/languages/camel-language-rhai/src/lib.rs` with a third mutation
shape. No new walk pass, no new engine, no crate-external change.

### Probe findings (rhai 1.27.0, `internals`, empirically verified)

Probe method: scratch crate against rhai 1.27.0 with `internals`,
`OptimizationLevel::None` compile + `AST::walk` debug dump. Shapes below are
dumped, not inferred.

1. **AST shape of a method call.** `receiver.method(args)` parses as
   `Expr::Dot(BinaryExpr { lhs: receiver, rhs: Expr::MethodCall } , ..)`.
   Empirical dump for the canonical shapes:
   - `headers.clear()` → `Dot(Variable(headers), MethodCall(clear))`
   - `headers.get("a").clear()` →
     `Dot(Variable(headers), Dot(MethodCall(get), MethodCall(clear)))` —
     chains are **right-leaning binary trees**: the root variable stays the
     outermost `lhs` and every further link hangs off the `rhs` spine
     (inner spine Dot: `lhs` = previous link, `rhs` = next link).
   - `headers.remove("a")["b"]` →
     `Dot(Variable(headers), Index(BREAK, MethodCall(remove),
     Literal("b")))` — a bracket link AFTER a method puts the METHOD in the
     Index child's `lhs` and flags the child `BREAK`. Adding a trailing
     `.len()` clears the BREAK (re-rooting strips it at the attachment
     point): `Index(∅, MethodCall(remove), Dot(Literal("b"),
     MethodCall(len)))`.
   - `headers["a"].clear()` →
     `Index(Variable(headers), Dot(Literal("a"), MethodCall(clear)))` — a
     method after a bracket link lands under `Index.rhs` with the bracket
     operand and the method merged into one spine Dot.
   - `headers.clear().len()` →
     `Dot(Variable(headers), Dot(MethodCall(clear), MethodCall(len)))` —
     a mutator before the chain tail still appears in the spine.
   - `properties.keys().clear()` → same right-leaning shape, root
     `properties`.
   **Flags (dumped `ASTFlags` on the Dot/Index options):** a TERMINAL
   bracket link carries `ASTFlags::BREAK` — `headers[keys.remove("a")]`
   dumps `Index(opts=BREAK)` whose rhs `Dot(Var(keys), MC(remove))` is the
   bracket OPERAND, an independent chain rooted at `keys`. When a method
   attaches after a bracket, the parser's re-rooting pass strips BREAK from
   the attachment point (`parser.rs:480-512`) and merges operand + method
   into one synthetic node — `local[body].clear()` dumps
   `Index(opts=∅, lhs=Var(local), rhs=Dot(Var(body), MC(clear)))`: the real
   receiver root is `local`; `body` is merely the bracket key. This mirrors
   rhai's own evaluation dispatch (`eval/chaining.rs:164`: a chain
   continuation arm guarded by
   `!parent.options().intersects(ASTFlags::BREAK)`). Detection therefore
   hooks `Expr::Dot` / `Expr::Index` nodes WITH parent context from the
   walk path, not `Expr::MethodCall`.
2. **Receiver-root resolution.** The existing `assignment_root` helper
   descends `lhs` through `Expr::Variable` / `Expr::Index` / `Expr::Dot` —
   exactly the leftmost-base descent for every dumped shape: the root
   variable is the outermost node's `lhs` (or reached by descending lhs
   through Dot/Index). `assignment_root(outer lhs)` returns
   `headers` / `properties` / `body` in all dumped shapes.
3. **Walk coverage.** `Expr::walk` pushes every node (including `Dot` and
   `Index`) onto the path and recurses into lhs and rhs (`ast/expr.rs:737`).
   `Stmt::Expr` walks its inner expression (`ast/stmt.rs:962-966`), so a
   statement-level `headers.clear();` reaches the same arm. `Stmt::FnCall`
   never holds method calls (that variant exists for bare-call statements).
4. **Mutating surface (denylist source).** rhai 1.27 registers methods via
   `#[rhai_fn]` in `src/packages/`; the purity marker `#[rhai_fn(pure)]` is
   authoritative. Mutating methods (non-pure, `&mut` receiver) verified for
   the two container types this change covers:
   - **Map** (`headers`, `properties`; `map_basic.rs`): `set`, `clear`,
     `remove`, `mixin` (+ `+=` alias), `fill_with`, `drain`, `retain`
   - **string** (`body` as a string; `string_more.rs`): `append`
     (+ `+=` alias), `remove`, `clear`, `truncate`, `trim` (in-place!),
     `pop`, `make_upper`, `make_lower`, `set` (indexed char), `crop`,
     `replace`, `pad`
   - Pure readers stay allowed: `len`, `is_empty`, `contains`, `get`,
     `keys`, `values`, `map`, `filter`, `merge`, `sub_string`, `split`,
     `index_of`, `to_upper`/`to_lower` (by-value), `to_json`, …
   - `+=` method aliases (`headers += m`) already parse as assignments and
     are covered by the existing `Stmt::Assignment` check.
5. **Non-goal: array/blob-exclusive mutators.** `body` binds natively as
   string / map / array / blob / unit (`CONTEXT.md` body exposure section),
   and rhai registers array/blob mutators for those shapes. Names that
   exist ONLY for array/blob (`push`, `insert`, `splice`, `shift`, `sort`,
   `reverse`, `dedup`, `chop`, …) are NOT in this change's denylist and
   keep their current behavior; the spec delta scopes coverage to the
   verified Map/string registrations and does not claim they fail at
   runtime. Shared names that rhai registers for strings TOO (`pad`,
   `clear`, `remove`, `truncate`, `pop`, `append`, …) stay denylisted and
   are rejected regardless of the receiver's runtime type. A follow-up can
   extend the denylist to the array/blob-exclusive set.
6. **Known conservative false positives (documented).** A chain whose tail
   is a mutating method on a CLONED value is still rejected:
   `headers.get("a").clear()` and `properties.keys().clear()` mutate only a
   temporary clone (`Map::get`/`keys` return clones), but the chain check
   cannot see clone boundaries. Same philosophy as the existing
   shadowing-local rule: reject, document, keep the walk simple. Computed
   index receivers are handled PRECISELY (probe-asserted, no false
   positives): an operand chain on a local (`headers[keys.remove("a")]`,
   `local[body].clear()`) is accepted, and an operand chain that mutates a
   root (`headers[properties.remove("key")]`) is rejected naming the
   operand's root.

### Implementation shape

```rust
/// Method-call mutations on read-only roots (`headers.clear()`).
Method(&'static str, &'static str), // (root, method)
```

- New const `READ_ONLY_MUTATION_METHODS` (16 sorted names, union above) +
  `mutating_method(name)` helper mirroring `forbidden_callee`.
- New arm in `find_read_only_mutation` over
  `ASTNode::Expr(Expr::Dot(..) | Expr::Index(..))`, with the walk path's
  parent node passed in. Probe-validated decision procedure (32/32 probe
  cases pass, including computed-index receivers):
  1. **Merged synthetic nodes are skipped.** A Dot/Index that is the
     right-hand side of a non-BREAK Dot/Index parent is the merged
     operand+method node: its lhs is the parent's bracket operand, not a
     receiver. The standalone visit is skipped (pointer-identity against
     `parent.rhs`); the parent's spine scan already covers its method.
     This is what keeps `local[body].clear()` from mis-rooting at `body`.
  2. **Chain root.** `assignment_root(node.lhs)` matched against
     `READ_ONLY_MUTATION_ROOTS`; a node whose lhs descent does not reach a
     read-only root is accepted. A node that itself carries
     `ASTFlags::BREAK` is a terminal bracket link: its rhs is the bracket
     operand, so its spine is not scanned (`headers[keys.remove("a")]`
     stays accepted; the operand chain gets its own visit with root
     `keys`).
  3. **Link-spine scan** of `node.rhs` (`spine_mutating_method`), where a
     child's `lhs` meaning comes from the PARENT'S kind (rhai's own
     evaluation dispatch: a Dot parent's child lhs is the previous chain
     LINK, an Index parent's child lhs is the bracket OPERAND):
     - `MethodCall` children check `mutating_method(name)`;
     - a Dot child scans both sides (lhs = previous link, rhs = next);
     - an Index child scans rhs only (lhs = that link's bracket operand);
     - a child reached as the merged node of an Index parent is entered
       rhs-only (its lhs is the operand);
     - a `BREAK`-flagged node bounds its RIGHT side only: its rhs is the
       bracket operand (not scanned), but its lhs is still scanned when the
       parent is a Dot — this is what catches the mutator in
       `headers.remove("a")["b"]`
       (`Dot(headers, Index(BREAK, MC(remove), "b"))`) and its
       `.len()`-suffixed form (BREAK stripped by re-rooting);
     - anything else (`Property`, literals) yields `None`.
  4. Both root and method present → `ReadOnlyMutation::Method(root,
     method)`. Pure links yield `None` and stay accepted. A bracket
     operand that itself mutates a root is rejected at the operand's own
     visit with the OPERAND's root: `headers[properties.remove("key")]`
     names `properties`, never `headers` (probe-asserted). The corrected
     scan passes a 40-case probe matrix: all round-2 cases plus
     mutator-followed-by-index (`headers.remove("a")["b"]`,
     `headers.remove("a")["b"].len()`), bracket-first mutator
     (`headers[k].remove("x")`), deep bracket composites
     (`headers[k][0].clear()`, `headers.get("a")[0][1].clear()`), and
     operand attribution (`headers[properties.clear()].len()` →
     `properties`) — zero false positives.
- New text in `read_only_mutation_reason`:
  `` "`{method}()` mutates `{root}` and is not allowed in a read-only
  expression; use a script: step and assign with headers[\"k\"] = value,
  properties[\"k\"] = value, or body = value instead" `` — distinct from the
  callee/assignment texts, names method + root, keeps the `script:` hint.
- Rejection stays create-time in `compile_read_only`, which both
  `create_expression` and `create_predicate` (and `create_predicate_group`)
  already route through — no create-path change.
- Regression tests pin the dumped shapes: direct call, chained call,
  indexed receiver, mutator followed by a bracket link
  (`headers.remove("a")["b"]` and `headers.remove("a")["b"].len()`),
  non-final mutator, pure calls accepted, mutating mode unaffected,
  statement-level form — plus the computed-index receiver regressions:
  `headers[keys.remove("a")]` accepted (operand on a local),
  `local[body].clear()` accepted (merged node does not re-root at `body`),
  and `headers[properties.remove("key")]` rejected naming `properties`.
- Doc updates: drop the rc-qpjps "known remaining gap" text from the
  `find_read_only_mutation` / `compile_read_only` / crate-level doc
  comments AND from `crates/languages/camel-language-rhai/CONTEXT.md`
  (the "rc-qpjps are deferred" sentence) and
  `docs/src/languages/rhai.md` (the "known remaining gap (rc-qpjps)"
  sentence, extended with the new method-call rejection rule).

## Affected crates

- `camel-language-rhai`: production walk + denylist + diagnostics + tests.
  No other crate. (`camel-language-js` untouched — runtime traps already
  refuse its mutations, per AC.)

## Architecture boundaries

Languages layer only: the check lives inside the rhai language crate's
compile path, behind the existing `camel-language-api` `LanguageError::
ParseError` surface. No DSL/component/service changes, no new public API
(the new enum variant and const are crate-private).

## Alternatives considered

- **Hook `Expr::MethodCall` and read `args[0]` as receiver** — rejected:
  probe shows the receiver is the Dot lhs, not `args[0]`; this would miss
  every dotted call.
- **Allowlist pure methods instead of denying mutators** — rejected: an
  allowlist breaks on legitimate unknown/custom methods and any future rhai
  pure addition until bumped; the denylist keeps false positives near zero
  and matches the existing callee-denylist pattern.
- **Runtime enforcement (clone-on-write guards)** — rejected: rhai DOES seed
  read-only evaluation with owned working-copy snapshots, but unlike
  JavaScript it has no throwing mutation traps over them, so a mutation that
  survives the walk cannot be refused at runtime; create-time rejection is
  the crate's established mechanism.
- **Reject ALL method calls on the roots** — rejected: violates the AC that
  pure calls (`headers.len()`) stay accepted.

## Phases (optional)

Single-phase change: one coherent slice (denylist + walk arm + tests + spec
delta) in one crate.
