# Design: gate-registry-cover

## Approach

Three one-line registry edits, no source changes.

### Diff 1 — doc-build registry + CI step (same commit)

`AGENTS.md ## QUALITY GATES`:

```diff
 - name: doc-build
   run: RUSTDOCFLAGS="-D warnings" cargo doc -p camel-api -p camel-core
     -p camel-builder -p camel-dsl -p camel-endpoint
-    -p camel-component-api -p camel-component-validator -p camel-xslt --no-deps
+    -p camel-component-api -p camel-component-validator -p camel-xslt
+    -p camel-component-redis --no-deps
```

`.github/workflows/docs.yml`, step `Build Rustdoc`:

```diff
           cargo doc \
             -p camel-api \
             -p camel-core \
             -p camel-builder \
             -p camel-dsl \
             -p camel-endpoint \
             -p camel-component-api \
             -p camel-component-validator \
             -p camel-xslt \
+            -p camel-component-redis \
             --no-deps
```

`lint-gate-parity` compares these statements after whitespace/backslash
normalization, so both sides must move in the same commit. The docs.yml
comment above the step already says "same eight crates"; this change makes it
nine and the count in the comment must be updated (the comment is not parsed
by the lint, but leaving a stale count is drift).

### Diff 2 — seda component lane

`AGENTS.md ## COMPONENT LANES`:

```diff
+# --- camel-component-seda: inline src/lib.rs unit tests (no tests/ dir),
+#     so the lane runs the lib target when the crate is touched.
+camel-component-seda | local | cargo test -p camel-component-seda
```

Why `local`: the crate has no `tests/**`, no `[[test]]` target and no
`[features]` table; its tests are `#[cfg(test)]` modules inside
`src/lib.rs` (4387 lines, including the `is_direct_startup_race`
classification tests). `cargo test -p camel-component-seda` is the complete
suite and needs no container. Hence `local`, not `docker`.

Finding: bd rc-t1klk says "the crate has an integration surface". That
premise is stale — `gates-local.sh` reports `blocking: 0` because there is no
`tests/**` surface. The lane is still worth declaring: without it, a
change touching seda's `src/lib.rs` never runs its unit tests in a local
sweep. The bd ticket gets a comment recording the correction.

## Affected crates

- `camel-component-redis` (`crates/components/camel-redis`): docs now built
  by the gate. No code change.
- `camel-component-seda`: tests now run by the lane when touched. No code
  change.

## Architecture boundaries

Tooling only. No Runtime, DSL, Components, Services, Languages or Functions
boundary is touched.

## Decision: default features only

The `doc-build` gate builds every listed crate with default features
(`rustdoc` on the lib). Adding an `--all-features` leg for redis alone would
make the gate heterogeneous and could surface product-doc failures unrelated
to this mission, which the order forbids fixing here. rc-nzjgn's caveat is
acknowledged and filed as a follow-up: whether the whole gate should gain an
`--all-features` leg is a separate, wider decision (ubuntu-latest docs job
time and eight other crates' docs). This change adds redis under the existing
semantics only.

## Cost

Measured on this tree with a fresh target dir:
`RUSTDOCFLAGS="-D warnings" cargo doc <registry crate set> --no-deps`
before (8 crates) and after (9 crates), plus the warm delta attributable to
redis. Numbers go in the park; expectation is sub-minute on a warm target and
proportional dependency compile on a cold one.

## Alternatives considered

- Add only `-p camel-component-redis` to AGENTS.md and let CI drift: rejected
  — lint-gate-parity fails by construction.
- Declare seda as `docker`: rejected — no container dependency.
- Declare seda as `cargo test -p camel-component-seda --lib`: rejected — it
  would skip the doc tests that `cargo test -p` also runs; the extra seconds
  are not worth an incomplete suite.
