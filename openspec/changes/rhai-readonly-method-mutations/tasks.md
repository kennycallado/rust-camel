# Tasks: rhai-readonly-method-mutations

Single-phase change (design.md `## Phases` omitted): one coherent slice in
`camel-language-rhai`. Chain-shape facts referenced below are the
probe-dumped ASTs recorded in `design.md` (rhai 1.27.0, `internals`).

## camel-language-rhai

### Task 1.1: Reject mutating method calls on read-only roots in the create-time walk

**Files:**
- `crates/languages/camel-language-rhai/src/lib.rs` (modified)

**Steps:**
1. Add crate-private const `READ_ONLY_MUTATION_METHODS: [&str; 16]` next to
   `READ_ONLY_MUTATION_ROOTS` (~line 463), sorted, exactly:
   `["append", "clear", "crop", "drain", "fill_with", "make_lower",
   "make_upper", "mixin", "pad", "pop", "remove", "replace", "retain",
   "set", "truncate"]`, with a doc comment stating: these are the
   mutating (non-`pure`, `&mut`-receiver) method names rhai 1.27 registers
   for Map (`set`, `clear`, `remove`, `mixin`, `fill_with`, `drain`,
   `retain`) and string (`append`, `clear`, `remove`, `truncate`,
   `pop`, `make_upper`, `make_lower`, `set`, `crop`, `replace`, `pad`);
   array/blob-exclusive names (`push`, `insert`, `splice`, …) are out of
   scope (a `body` can bind as array/blob — keeps current behavior);
   shared names are rejected regardless of the receiver's runtime type;
   `+=` aliases already parse as assignments covered by the
   `Stmt::Assignment` arm.
2. Add helper `fn mutating_method(name: &str) -> Option<&'static str>`
   mirroring `forbidden_callee` (linear find over the const).
3. Add variant `Method(&'static str, &'static str)` (root, method) to the
   crate-private `enum ReadOnlyMutation` with a doc comment ("a mutating
   method call on a read-only container, e.g. `headers.clear()`"); it is
   `Copy` like the other variants (keep the existing derive list working).
4. Add `fn spine_mutating_method(expr: &rhai::Expr, parent_is_dot: bool)
   -> Option<&'static str>` implementing the link-spine scan. State the
   rule in the PARENT'S kind only: a child's `lhs` is the previous chain
   LINK when the parent is a `Dot`, and a bracket OPERAND when the parent
   is an `Index`; `ASTFlags::BREAK` bounds a node's RIGHT side only (a
   BREAK-flagged node's rhs is the bracket operand — do not scan it — but
   its lhs is still scanned when `parent_is_dot`). Match:
   - `Expr::MethodCall(call, ..)` → `mutating_method(call.name.as_str())`
   - `Expr::Dot(x, opts, ..)`/`Expr::Index(x, opts, ..)` →
     `lhs_scan = if parent_is_dot { spine_mutating_method(&x.lhs, true) }
     else { None }`;
     `rhs_scan = if opts.contains(ASTFlags::BREAK) { None } else {
     spine_mutating_method(&x.rhs, matches!(expr, Expr::Dot(..))) }`;
     return `lhs_scan.or(rhs_scan)`
   - `_ => None` (Property, literals, everything else)
   `rhai::ASTFlags` is available under the `internals` feature but NOT
   currently imported in `lib.rs` (:116-119 import only `AST, Engine,
   OptimizationLevel, Scope, packages::*`) — add the import following the
   crate's existing import style — no glob imports, `cargo xtask
   lint-glob-imports` must stay green.
5. Add `fn read_only_method_mutation(expr: &rhai::Expr,
   parent: Option<&rhai::ASTNode>) -> Option<(&'static str, &'static str)>`
   that: returns `None` unless `expr` is `Expr::Dot`/`Expr::Index`; skips
   (returns `None`) when `expr` is the right-hand side of a non-BREAK
   `Dot`/`Index` parent — merged synthetic node, compare by pointer
   identity against the parent's `rhs` field — its lhs is the parent's
   bracket operand, and the parent's spine scan covers its method;
   resolves the chain root via `assignment_root(&x.lhs)` matched against
   `READ_ONLY_MUTATION_ROOTS`; returns `None` when the node itself carries
   `ASTFlags::BREAK` (terminal bracket link: its rhs is the operand); else
   combines the root with `spine_mutating_method(&x.rhs,
   expr_is_dot)`.
6. Extend `find_read_only_mutation`: change the closure to iterate the
   path with indices (`for (idx, node) in path.iter().enumerate()`),
   keep the existing `FnCall`/`MethodCall` callee arms, `Stmt::FnCall`
   arm, and `Stmt::Assignment` arm unchanged, and add an arm for
   `ASTNode::Expr(expr @ (Expr::Dot(..) | Expr::Index(..)))` that computes
   `let parent = if idx == 0 { None } else { path.get(idx - 1) };` and
   calls `read_only_method_mutation(expr, parent)` — on
   `Some((root, method))` sets
   `found = Some(ReadOnlyMutation::Method(root, method)); return false;`.
7. Extend `read_only_mutation_reason` with the `Method(root, method)` arm:
   `` format!("`{method}()` mutates `{root}` and is not allowed in a
   read-only expression; use a script: step and assign with
   headers[\"k\"] = value, properties[\"k\"] = value, or body = value
   instead") `` — distinct wording from the Callee/Assignment arms, names
   method and root, keeps the `script:` hint.
8. Update the stale gap doc comments in the same file: delete the
   "Method-call mutations ... are the known remaining gap rc-qpjps, not
   covered here" paragraph from `find_read_only_mutation`'s doc comment;
   in `compile_read_only`'s doc comment and the crate-level read-only doc
   (`set_header()`/`set_property()` rejected-at-create-time paragraph),
   add that mutating method calls on those roots are now rejected at
   create time too (naming the method and the root).
9. Run `cargo fmt`, then the task's test command until green.

**Tests:** (in the existing `#[cfg(test)] mod tests`; helper
`exchange_with_body` and `RhaiLanguage::new()` already exist)

- `read_only_method_call_is_compile_error`: no setup → for each script in
  `["headers.clear()", "headers.remove(\"x\")", "properties.clear()",
  "body.append(\"x\")",
  "headers.get(\"a\").clear()", "headers[\"a\"].clear()",
  "headers.remove(\"x\").len()", "headers.remove(\"a\")[\"b\"]",
  "headers.remove(\"a\")[\"b\"].len()", "headers[k].remove(\"x\")",
  "headers[0].get(\"b\").clear()", "headers[k][0].clear()",
  "headers.get(\"a\")[0][1].clear()", "properties.keys().clear()",
  "if true { headers.clear() }", "headers.clear(); headers.len()"] (with
  `let k = 0;` declared first where `k` is used — prefix the script as
  `let k = 0; <script>` for those) → `lang.create_expression(script)` →
  assert `Err(LanguageError::ParseError { reason, .. })` AND for EVERY
  script `reason` contains the EXACT fragment
  `` "`{method}()` mutates `{root}`" `` (each script's expected fragment:
  `` `clear()` mutates `headers` ``; `` `remove()` mutates `headers` ``;
  `` `clear()` mutates `properties` ``;
  `` `append()` mutates `body` ``; `` `clear()` mutates `headers` ``;
  `` `clear()` mutates `headers` ``; `` `remove()` mutates `headers` ``;
  `` `remove()` mutates `headers` ``; `` `remove()` mutates `headers` ``;
  `` `remove()` mutates `headers` ``; `` `clear()` mutates `headers` ``;
  `` `clear()` mutates `headers` ``; `` `clear()` mutates `headers` ``;
  `` `clear()` mutates `properties` ``; `` `clear()` mutates `headers` ``;
  `` `clear()` mutates `headers` ``) and contains `script:`. Do NOT assert
  bare substring containment of the root name alone — the help text lists
  every root, so only the full `` `clear()` mutates `headers` ``-style
  fragment pins the diagnostic. Expected to FAIL before step 4-6 exist
  (the method call forms compile today), PASS after.
- `read_only_method_call_predicate_is_compile_error`: no setup →
  `lang.create_predicate("headers.clear()")` and
  `lang.create_predicate("headers.remove(\"x\")")` → both return
  `Err(LanguageError::ParseError { reason, .. })` with `reason` containing
  `` `clear()` mutates `headers` `` (resp. `` `remove()` mutates
  `headers` ``) and `script:`. Same pre/post expectation.
- `read_only_operand_mutation_names_operand_root`: no setup →
  `lang.create_expression("headers[properties.remove(\"key\")]")` →
  assert create-time `ParseError` whose `reason` contains the exact
  fragment `` `remove()` mutates `properties` `` and does NOT contain
  `` mutates `headers` ``. PASS after; before the change this compiles.
- `read_only_computed_index_on_local_accepted`: no setup →
  `lang.create_expression("let keys = #{a: \"x\"};
  headers[keys.remove(\"a\")]")` and
  `lang.create_expression("let local = #{a: #{}}; local[body].clear()")`
  → both return `Ok(_)` (creation succeeds). PASS before AND after (no
  false positives introduced).
- `read_only_pure_method_calls_accepted`: no setup → for each script in
  `["headers.len()", "headers.get(\"a\")", "properties.keys()",
  "properties.is_empty()", "body.len", "body.trim()", "headers.len().to_string()",
  "headers[\"k\"]", "headers.filter(|k, v| true)"]` →
  `lang.create_expression(script)` returns `Ok(_)`. PASS before AND
  after.
- `mutating_mode_accepts_method_calls`: no setup →
  `lang.create_mutating_expression("headers.clear()")` (exact existing
  signature at `lib.rs:2023-2026`) → returns `Ok(_)`. PASS before AND
  after.
- `read_only_assignment_and_callee_rejections_still_green`: no setup →
  re-run the exact scripts from the existing
  `read_only_set_property_is_compile_error` and
  `nested_read_only_setter_is_compile_error` tests → still create-time
  `ParseError`. (The existing tests themselves must also stay green —
  do not modify them.)

**Acceptance:**
- `nix develop -c cargo test -p camel-language-rhai` exits 0 — the
  crate's full lane (AGENTS.md COMPONENT LANES row, no `--lib`): covers
  `tests/read_only_surface.rs`, which owns the retained delta scenarios
  (`read_only_index_assignment_rejected`, `read_only_body_assignment_rejected`,
  `read_only_nested_assignment_rejected`, `read_only_compound_update_rejected`,
  `read_only_shadowing_local_rejected`, `read_only_pure_method_ok`, …)
  and must stay green with the new walk arm.
- `nix develop -c cargo clippy -p camel-language-rhai --all-targets
  -- -D warnings` exits 0.
- `nix develop -c cargo fmt --check --all` exits 0.
- `nix develop -c cargo xtask lint-glob-imports` exits 0.
- No `unwrap()`/`expect(` without a reason string introduced
  (`cargo xtask lint-unwrap` stays green).

- [x] 1.1

### Task 1.2: Update the two stale gap notices outside lib.rs

**Files:**
- `crates/languages/camel-language-rhai/CONTEXT.md` (modified)
- `docs/src/languages/rhai.md` (modified)

**Steps:**
1. In `crates/languages/camel-language-rhai/CONTEXT.md` (~line 140-142),
   replace the sentence "`has_header()`/`has_property()` are implemented
   as JSON-backed presence readers over the pre-run map (rc-w1mds).
   Method-call mutations on the read-only roots (rc-qpjps) are deferred."
   — keep the first sentence, replace the second with: "Mutating method
   calls on the read-only roots (`headers.clear()`,
   `headers.remove("x")`, …) are rejected at create time (rc-qpjps) using
   rhai's chain AST: a chain whose root is `body`/`headers`/`properties`
   and whose links contain a mutating method (denylist over rhai's
   registered Map/string mutators) fails compilation; bracket operands
   resolve at their own root, so `headers[properties.remove("key")]`
   names `properties` while operand chains on locals are accepted."
2. In `docs/src/languages/rhai.md` (~line 83, the "Read-only mutation
   rejection" section): keep the conservative-false-positive paragraph up
   to "...names the working map-assignment surface for a `script:` step."
   and replace the final sentence ("Method-call mutations on those roots
   (`headers.clear()`, `headers.remove(x)`) are a known remaining gap
   (rc-qpjps), not caught by the create-time walk.") with a
   method-call-rejection paragraph: mutating method calls on the roots
   are rejected at create time; the denylist covers rhai's registered
   Map/string mutators (`clear`, `remove`, `set`, `mixin`, `fill_with`,
   `drain`, `retain`, `append`, `truncate`, `pop`, `make_upper`,
   `make_lower`, `crop`, `replace`, `pad`); chains are covered
   (dotted receivers, indexed receivers, mutators mid-chain or followed
   by a bracket link); pure readers (`len`, `get`, `keys`, `contains`,
   `is_empty`, `sub_string`, …) stay accepted; bracket operands resolve
   at their own root (`headers[properties.remove("key")]` names
   `properties`; operand chains on locals are accepted); the rejection
   names the method and the root and points to the `script:` surface;
   array/blob-exclusive names (`push`, `insert`, `splice`) are not part
   of the create-time check.
3. Do not touch any other sentence in either file.

**Tests:** (docs — verified by grep, not cargo)

- `docs_disposition_grep`: no setup → run
  `grep -rn "rc-qpjps" crates/languages/camel-language-rhai/CONTEXT.md
  docs/src/languages/rhai.md` → every hit is inside a sentence that
  describes the rejection as IMPLEMENTED (no "deferred"/"known remaining
  gap" phrasing remains); run
  `grep -rn "known remaining gap\|are deferred"
  crates/languages/camel-language-rhai/CONTEXT.md
  docs/src/languages/rhai.md` → zero hits.

**Acceptance:**
- Both greps in the test spec return the expected results.
- `nix develop -c cargo doc -p camel-language-rhai --no-deps` exits 0
  (intra-doc links in the touched files' neighborhood stay resolvable).
- `nix develop -c cargo xtask lint-doc-links` exits 0 (the touched
  `docs/src/**` arms CI's link gate).
- No code files modified and Task 1.1's files untouched: for THIS task's
  diff only, `git diff --name-only` (staged for this task's commit or
  `git diff` at task time) shows exactly the two `.md` files.

- [x] 1.2
