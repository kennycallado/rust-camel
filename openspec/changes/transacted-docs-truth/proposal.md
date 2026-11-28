# Proposal: transacted-docs-truth

## Why

Two shipped documents still misdescribe the transacted-block machinery, and
readers trust them as the authoritative explanation.

- **A (bd `rc-8hp2y`).** The module doc of
  `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` says a
  `tower::buffer::Buffer` worker task calls the wrapper on its own task and
  installs the task-local there. The mechanism is false: `Buffer`'s worker only
  runs the synchronous `call` and returns the inner response future to the
  caller, which polls it, so `JoinScope::set` installs the scope on the caller
  task. Missions 644/645 falsified the premise and corrected the three named
  sites, but the module doc was out of that scope.
- **B (bd `rc-7qbhe`).** `docs/src/sql-transactions.md` describes route loading
  through "the single load walk" but still omits the third seat: an
  already-lowered `RouteDefinition` registered through
  `CamelContext::add_route_definition` runs the same shared walk at the
  internal registration seam and fails there with the typed rejection set
  before route-add. Mission 620 parked the omission as non-blocking.

## What Changes

- One module-doc sentence in `join_scope_baked.rs` states the true mechanism,
  plus a sweep of the module doc for sibling claims that repeat the false one.
- One sentence in the Status paragraph of `docs/src/sql-transactions.md`
  names the registration seam for pre-lowered route definitions.
- One clause in the `CONTEXT-MAP.md` "transacted block" Key Term names the
  same third walk seat (bd `rc-7qbhe` minor 2), listed in the park as the
  additional site found.
- A consistency sweep of `docs/adr/0101-transacted-block-surface.md` and the
  canonical `openspec/specs/sql-transactions/spec.md`; both already name all
  three seats, so no edit is expected.

Explicitly excluded: any `src/**` logic change, any spec/requirement change
(`skip_specs: true`), any new test behaviour.

## Acceptance criteria

- The module doc no longer claims the Buffer worker installs the scope; it
  describes the caller-polled future mechanism and cites the same contract the
  existing Buffer regression test pins.
- The Status paragraph in `docs/src/sql-transactions.md` names the
  registration seam, its pre-route-add seat, and the typed rejection set, and
  still reads coherently.
- No other in-repo doc repeats the false mechanism or omits the seam in a way
  that contradicts the fixed text; the ADR and canonical spec are verified,
  and any third site is listed in the park.
- `mdbook build docs` and `mdbook test` exit 0; `cargo test -p camel-core
  --lib` stays green, and `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core
  --no-deps` stays clean for the touched crate.

## Risk budget

Docs and doc-comments only. If either fix would need a code change, the
mission parks `blocked: behaviour` instead. No new dependency, no public API,
no runtime path.
