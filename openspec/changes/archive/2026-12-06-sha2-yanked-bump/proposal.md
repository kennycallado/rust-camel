# sha2-yanked-bump

Move `sha2` 0.11.2 -> 0.11.3 in `Cargo.lock` (0.11.2 is yanked).

## Why

Trivial change — lock-only patch bump. `cargo audit` reports sha2 0.11.2 as
yanked (no advisory, no vulnerability). It arrives via sqlx-mysql 0.9 -> sqlx,
i.e. camel-component-sql. 0.11.3 satisfies the same caret requirement.

## What changes

- `Cargo.lock`: 21 insertions / 21 deletions, every line a sha2 version swap.
  No manifest, no source.

## Spec impact

None. `skip_specs: true`.

## Evidence

- `cargo update -p sha2@0.11.2 --precise 0.11.3` (only sha2 moved).
- `cargo metadata --locked` exit 0 (lock coherent).
- `cargo audit`: 0 vulnerabilities, yanked group 3 -> 2, sha2 absent.
