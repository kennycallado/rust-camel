# cli-deptree-fixture

Regenerate `crates/camel-cli/tests/fixtures/default-deptree.txt` after the
wasmtime 50.0.4 / MSRV 1.97 merge changed the default feature closure.

## Why

Trivial change — generated dependency-closure data, no source logic.
The fixture is the golden snapshot owned by
`feature_profiles::default_closure_matches_golden`; the dependency refresh and
the wasmtime 49 -> 50 closure move (cap-primitives, ambient-authority and the
rest of the 49-only subtree leave; new feature edges enter) made it stale in
both directions. Same maintenance as `9e7aca6c1` (2026-12-03), which landed
inside the 0.72.0 release series with the same ticket reference.

## What changes

- Regenerate the fixture with the command documented in the test module header
  (`CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev --prefix
  none --locked | sed ... | sort -u`).
- 93 lines: 39 insertions, 54 deletions, all in the fixture file. No `.rs`
  change, no manifest change.

## Spec impact

None: no requirement, scenario or capability moves. `skip_specs: true`.

## Evidence

`cargo test -p camel-cli --test feature_profiles
default_closure_matches_golden` -> 1 passed, 0 failed (run on the regenerated
tree, `CARGO_TARGET_DIR=/home/shared/tmp/cli-deptree-fixture/target`).
