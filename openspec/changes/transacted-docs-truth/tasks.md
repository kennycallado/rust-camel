# Tasks: transacted-docs-truth

## camel-core doc comment (Finding A, bd `rc-8hp2y`)

### Task 1.1: Replace the false Buffer mechanism sentence in the `join_scope_baked` module doc

**Files:**
- `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` (modified — doc comment only)

**Steps:**
1. In the `//! # Placement: at the producer, inside any layer` section,
   replace the `LayeredTo` bullet's three-line mechanism claim
   (`//!   tower::buffer::Buffer worker task calls the wrapper on its own
   task` / `//!   and the task-local install happens there — the scope still
   lands;`) with the after text from `design.md §Finding A`:
   `tower::buffer::Buffer` worker runs the wrapper's synchronous `call` on
   its own task but returns the inner response future to the caller, which
   polls it; [`JoinScope::set`] installs the scope while that future is
   polled, so the scope lands on the caller task.
2. Sweep the rest of the module doc for sibling claims that repeat the false
   mechanism. The handshake sentence ("onto the task that actually polls the
   producer") is true; leave it. The `JoinScopeBaked` item doc at lines 72-73
   ("handoffs to worker tasks keep the scope with the producer rather than
   with the route task") is also true — it says the scope VALUE travels with
   the cloned wrapper, not that the worker installs the task-local — so leave
   it. The test doc at lines 433-439 already states the caller-polled
   mechanism.
3. Do not touch any non-comment line; the `Service::call` body and every test
   stay byte-identical.

**Tests:** (executable spec — name, setup, action, assert)
- `rg -n "^//!.*returns the inner response future to the caller" crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` → exactly one match (the module doc line; the `///` test comment at line 435 is excluded by the `^//!` anchor).
- `rg -n "worker task calls the wrapper on its own task" crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` → zero matches after the edit.
- `cargo test -p camel-core --lib` → all tests pass; the module doc compiles into the crate rustdoc but changes no test.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core --no-deps` → exit 0 (rustdoc gate for the touched crate).
- `git diff -- crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` → only lines beginning `//!` change; zero code lines.

**Acceptance:**
- The module doc states the caller-polled mechanism and cites `JoinScope::set`; no sibling claim repeats the worker-install premise.
- `cargo fmt --check --all` exits 0.
- `cargo test -p camel-core --lib` exits 0.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core --no-deps` exits 0.
- The diff is doc-comment only.

- [x] 1.1

## mdbook docs (Finding B, bd `rc-7qbhe`)

### Task 1.2: Name the registration-seam walk seat in the Status paragraph and the `CONTEXT-MAP.md` Key Term

**Files:**
- `docs/src/sql-transactions.md` (modified)
- `CONTEXT-MAP.md` (modified)

**Steps:**
1. In `docs/src/sql-transactions.md` §Status, after "Joined SQL steps borrow
   the block's lent session instead of checking out a pooled connection of
   their own." insert the sentence from `design.md §Finding B`: a pre-lowered
   `RouteDefinition` registered through
   `CamelContext::add_route_definition` takes the same walk at the internal
   registration seam, before route-add, so its typed rejections (structural,
   `ManagerMissing` and dialect) surface there.
2. In `CONTEXT-MAP.md` `## Key Terms`, the `transacted block` entry: after the
   clause "the executor slice (bd rc-ggo3d) lowers the block to a running
   segment at route compile, so joined SQL steps borrow the block's lent
   session.", insert exactly: "A pre-lowered `RouteDefinition` registered
   through `CamelContext::add_route_definition` runs the same walk at the
   internal registration seam before route-add."
3. Sweep `docs/adr/0101-transacted-block-surface.md` §h and
   `openspec/specs/sql-transactions/spec.md` (load-time validation
   requirement): both already name the declarative load path, the canonical
   lowering and the internal registration seam. If either has drifted, fix
   it and list it in the park; otherwise leave them untouched and record the
   verdict.
4. Do not edit any `crates/**`, `.opencode/**`, `scripts/xtask/**` file, any
   spec delta, or any test.

**Tests:** (executable spec — name, setup, action, assert)
- `rg -n "registration seam" docs/src/sql-transactions.md` → exactly one match, in the §Status paragraph.
- `rg -n "registration seam" CONTEXT-MAP.md` → exactly one match, inside the `transacted block` Key Term.
- `mdbook build docs` (repo root) → exit 0, no warning that the changed page fails to render.
- `cd docs && mdbook test` → exit 0; no doctest regressed.
- `cargo xtask lint-context-citations` → exit 0.
- `openspec validate transacted-docs-truth --type change --json` → exit 0.
- `git diff --name-only` → only `docs/src/sql-transactions.md`, `CONTEXT-MAP.md`, and the change directory (plus any third site identified in step 3).

**Acceptance:**
- The Status paragraph names the registration seam and the typed rejection set, and the paragraph still reads coherently.
- The `CONTEXT-MAP.md` Key Term names the seam.
- ADR-0101 §h and the canonical spec are verified consistent; no undocumented third site remains.
- `mdbook build docs` exits 0; `cd docs && mdbook test` exits 0.
- `cargo xtask lint-context-citations` exits 0.
- No `src/**` change.

- [x] 1.2
