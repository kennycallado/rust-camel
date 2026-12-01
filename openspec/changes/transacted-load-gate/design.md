# Design: transacted-load-gate

## Approach

One gate decides manager existence: the route-build walk, which resolves
against the registry that bundle boot populated. Parse stops pre-empting it.

**The seam (camel-core `transacted_walk.rs`).** `WalkResolvers` and the
`walk_block` tail stay UNCHANGED (`walk_block(step, None)` already means
structural + per-arm only; `Some(...)` already fails closed through the
manager tail). The two-state representation lives at the deferred entry:
`walk_transacted_block_deferred(step, resolve_manager:
Option<&dyn Fn(&str) -> Option<Arc<dyn TransactionManager>>>)` maps
`None` → `walk_block(step, None)` ("this caller has no registry": defer,
the manager tail never runs) and `Some(f)` → the existing
`WalkResolvers { resolve_manager: f, resolve_url: None }` path (a supplied
registry that lacks the datasource → typed `ManagerMissing`). The
registry-backed entries (`walk_transacted_block`, registration seam,
canonical lowering) are untouched — one gate, route build, per
`resolve_transaction_manager` fail-closed semantics.

**The DSL (camel-dsl `compile.rs`).** The internal `ResolveManager<'a>`
threading becomes `Option<ResolveManager<'a>>` through the lowering fan-in
(~10 internal signatures, mechanical). Exactly three entry classes:

- Production parse entries — `compile_declarative_route_with_stream_cache_threshold`
  (the choke point behind yaml.rs, json.rs, template/materializer.rs, bundle
  boot) — pass `None`: no registry at parse, defer.
- `compile_declarative_route_with` — the explicit resolver-parameterized test
  seam — wraps its resolver in `Some` (existing callers in
  `transacted_authoring_test.rs`, `transacted_dark_test.rs`,
  `transacted_load_rejections.rs` keep compiling; a supplied-but-empty
  resolver still fails `ManagerMissing` at that seam).
- Registry-backed core entries — canonical lowering arm and the registration
  seam — unchanged: they own the gate.

The `DeclarativeStep::Transacted` arm passes the `Option` straight to
`walk_transacted_block_deferred`; the call-site text is unchanged (the
`declarative_and_canonical_share_one_walk` source assertions survive
verbatim). The canonical arm (`walk_transacted_block_deferred_unresolved`)
is untouched.

**Inline `on_exceptions` clause (bless-round-1 finding, verified).** The
clause lowering (`compile.rs` ~1002-1034) keeps only `BuilderStep::Processor`
steps and warns about the rest; today the dark contract accidentally failed
loudly there (`ManagerMissing` during clause-step compile). With parse
deferring, a clean block in an inline clause would be silently dropped before
route build — fail-silent. Fix: after the clause steps compile (so per-arm
rejections still win first), reject any `BuilderStep::Transacted` reachable
at any depth in the clause's compiled steps — including inside container
steps the clause drops — with a typed `CamelError::RouteError` naming the
clause and pointing at `handled_by` (consistent with the clause's existing
inline rejections; no new `TransactionError` variant per the 604d cap; no
handler-execution support).

**Route build (camel-core) — proven, not rewritten.** `handle_register_internal`
already walks with `deps.transaction_registry` + catalog-backed URL resolution
and the typed `TransactionError` crosses the registration port intact.

**`camel run` typed-error preservation (bless-round-1 finding, verified).**
`run.rs`'s fail-closed route-add loop wraps every failure as
`Boot(RouteError("Failed to add route ..."))` — stringifying the typed
error. Fix: extract the loop into a `pub(crate)` helper; `CamelError::Transaction`
errors pass through typed (`Boot(e)`, datasource in the rendered message);
every other error keeps the existing wrap. Unit-tested in `run_tests.rs`
through the real `CamelContext` + `camel_dsl` parse chain (no infra).

**"Failed at route build, not parse"** is proven behaviourally: the tests show
parse returning `Ok` and the typed error surfacing from
`CamelContext::add_route_definition`. The typed error's message is not
re-worded (that would touch `camel-api`; out of scope).

### Gate table: phase × check × owner

| Check | Before (owner / phase) | After (owner / phase) |
|---|---|---|
| parallel/multicast/wireTap/async/seda reaching joined sql | shared walk / parse | unchanged — shared walk / parse |
| transaction-control + runtime-SQL text per joined arm | shared walk / parse | unchanged — shared walk / parse |
| StreamList in block, foreign/unnamed datasource, nested block, dynamic target | shared walk / parse | unchanged — shared walk / parse |
| `Managed` outside a block | shared walk / parse + registration seam | unchanged |
| malformed block / unknown key | parser / parse | unchanged |
| transacted block in an inline `on_exceptions` clause | accidental `ManagerMissing` at parse (dark contract) | explicit typed rejection at parse (per-arm checks still win first) |
| **manager existence** | shared walk / parse — **always-absent resolver: every clean block rejected on every entry** | shared walk / **route build** — registry-backed, fail closed typed; production parse defers (`None`); the resolver test seam consults its supplied registry; core canonical + registration entries keep the gate |
| dialect stage (URL scheme) | boundary owning catalog / route build | unchanged |

## Affected crates

- `camel-dsl`: resolver threading becomes `Option`; production entries defer;
  inline-clause rejection.
- `camel-core`: `walk_transacted_block_deferred` accepts the `Option`
  (`WalkResolvers`/`walk_block` unchanged); walk-tail doc comments updated;
  deferred-entry unit tests updated to the two-state semantics.
- `camel-cli`: the run seam's route-add loop extracted into a testable
  helper; typed `Transaction` errors pass through unstringified.
- `camel-api`: NOT touched. `SqlTransactionManager`: NOT touched.
- `camel-bundles` — **declared test-only exception**: `security_boot.rs`'s
  `bundle_boot_rejects_block` (a `#[cfg(test)]` unit) codifies the dark
  contract and would flip `cargo test --workspace --lib` red. It is updated
  with the change (clean block loads; fail-closed unknown-datasource proof
  moves to the route-build tests). No camel-bundles behavior changes. The
  mission order's park triggers (camel-api port / SqlTransactionManager
  changes) do not fire; recorded in the park report.

## Architecture boundaries

DSL keeps authoring + structural lowering checks; camel-core keeps the
registry and the ONE manager gate at route build; camel-api ports untouched
(hexagonal boundary test must stay green). ADR-0101 surface unchanged; this
implements the slice-2 handoff its dark contract anticipated. The
`None`-means-no-registry representation matches CONTEXT-MAP's `ManagerMissing`
semantics (registry supplied and unregistered → typed error; never a default
manager or auto-commit).

## Phases

Single-phase (see proposal): one coherent slice — seam optionality, entry
rewiring, tests.

## Test design (prescribed names + two additions)

1. `parse_defers_the_manager_check_when_no_registry_is_supplied` (camel-dsl
   `transacted_load_wiring_test.rs`, replacing the two codified-rejection
   tests — deliberate, visible): production YAML+JSON parse entries accept a
   clean block (Auto steps; the block-level manager check fires on the block
   datasource) on `pg`. **This is the pre-change failing
   reproduction** (today: `ManagerMissing` from parse).
2. `parse_still_rejects_structurally_invalid_blocks` (same file): parallel
   inside a block, transaction-control text, malformed block — parse errors
   persist, typed, before route build.
3. `route_build_fails_closed_for_a_datasource_without_a_manager`
   (camel-dsl tests, through the real chain: parse `Ok` →
   `CamelContext::add_route_definition` on a context whose registry lacks the
   datasource → typed `ManagerMissing` naming it; proves the phase moved).
4. `route_build_accepts_a_registered_datasource` (same file): context with a
   registered manager for `pg` (+ catalog with a postgres URL) accepts the
   parsed definition — real context, not a variant re-read.
5. `auto_mode_is_unaffected_by_the_gate_move` (camel-dsl): an in-block
   `Auto` sql step carrying transaction-control text, with a registered
   manager + catalog: parse `Ok` AND route build `Ok` — proves the step does
   not join and per-arm guards stay off `Auto`, not merely that parse defers;
   plus the out-of-block `Auto` case.
6. `inline_on_exceptions_clause_rejects_a_transacted_block` (camel-dsl,
   addition): clean block in an inline clause → typed rejection pointing at
   `handled_by`; a transaction-control-text block in a clause still rejects
   with the per-arm error first (frozen precedence); a block NESTED inside a
   container step (e.g. a `filter`) in a clause rejects too — coverage at any
   depth, including containers the clause would drop.
7. `run_seam_preserves_the_typed_manager_missing_error` (camel-cli
   `run_tests.rs`, addition): the extracted route-add helper returns
   `Boot(Transaction(ManagerMissing { datasource }))` with the datasource in
   the rendered text; discovery/parse succeeded before it.

Supporting updates (deliberate, named): `transacted_load_wiring_test.rs`
flips from codified rejection to deferral; camel-core `transacted_walk.rs`
deferred-entry unit tests gain the two-state semantics (`None` → deferred
`Ok`, `Some(absent)` → `ManagerMissing`, per-arm precedence preserved);
camel-bundles `bundle_boot_rejects_block` flips to boot-load-accepts (see
scope exception). Runtime-against-PG proof stays in the CI docker lane
(`deferred-to-CI`).

## Risks

- `transacted_walk.rs` doc-comment tests and source-level assertions in
  `compile.rs` codify the old contract; both are updated deliberately.
- Feature-unification surface: `--workspace` builds compile the same crates;
  no new dev-deps, so no cycle risk.
