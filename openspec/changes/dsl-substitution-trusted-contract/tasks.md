# Tasks: dsl-substitution-trusted-contract

## camel-dsl

### Task 1.1: Import the contract probes and add the four ruled escape pins

**Files:**
- `crates/camel-dsl/src/literal_placeholder_probe.rs` (new)
- `crates/camel-dsl/src/lib.rs` (modified)
- `crates/camel-dsl/src/env_interpolation.rs` (modified)
- `crates/camel-dsl/Cargo.toml` (modified)
- `Cargo.lock` (modified)
- `crates/camel-dsl/tests/step_diagnostics_matrix.rs` (modified)

**Steps:**
1. Run `git cherry-pick -n 717fb6597` in the mission worktree. Restore only
   `openspec/changes/dsl-literal-placeholder-preserve/probe-log.md` and
   `openspec/changes/dsl-literal-placeholder-preserve/.openspec.yaml` from HEAD,
   removing those abandoned additions from both index and tree. Retain the five
   listed paths. If import conflicts, resolve only the listed paths without
   changing production behavior.
2. Keep the 14 imported test names and assertions unchanged. Keep
   `interpolate_string` crate-visible and the new module behind `#[cfg(test)]`.
3. Replace the module documentation with the trusted-substitution contract,
   rc-luew6 won't-fix, ruling 2026-12-27. Remove obsolete future-version,
   numbered-rule, and stale-design references from comments only. Keep the
   module name. Describe the test dependencies as contract-test dependencies.
4. Run `cargo test -p camel-dsl literal_placeholder_probe -- --list` before
   adding pins; record that the four new names are absent. These are
   characterization tests of existing behavior, so no artificial behavioral
   failure or production change is required.
5. Add exactly the four named pin tests below, using the existing `doc`,
   `interpolate` and `simple_wire` helpers. Before evaluating each new pin,
   parse with `parse_yaml_for_probe` and assert that the lowered value is
   `ValueSourceDef::Expression` with `language == "simple"`. Do not use
   `body_scalar` alone: it also accepts literals and would hide a gate
   regression. For bare `log:`,
   parse with `parse_yaml_for_probe`, match `BuilderStep::DeclarativeLog`
   message representation, then evaluate its source with `simple_wire`.
6. If a pin differs, stop mechanism work. Record its actual observed result
   for the conductor, pin that outcome, and report which position needs the
   explicit `language:`/`source:` alternative. Do not repair the mechanism.
7. Refresh only `CAMEL_DSL_CARGO_TOML_BYTES` and
   `CAMEL_DSL_CARGO_TOML_FNV1A_64` (and their doc comment) to the final
   `crates/camel-dsl/Cargo.toml`, per ruling-eopus-rc-luew6-scope-2026-12-27.
   Leave the workspace-deps and untagged-enum guards unchanged.
8. Run the tests and acceptance commands. Report outcomes and diff; do not
   commit or alter any OpenSpec artifact.

**Tests:**
- `pin_author_escape_env_token_renders_literal` — setup: lookup `NAME=B`
  and single-quoted `set_body: '\$${env:NAME}'`; action: interpolate,
  lower and assert Simple expression selection, compile and evaluate with `simple_wire`;
  assert: scalar equals `\${env:NAME}` and wire equals `${env:NAME}`.
- `pin_env_value_simple_escape_renders_literal` — setup: lookup
  `NAME=x\${foo}y` and `set_body: '${env:NAME}'`; action: interpolate,
  lower and assert Simple expression selection, compile and evaluate; assert: load/compile succeeds without an
  `unrecognized token` error and wire equals `x${foo}y`.
- `pin_author_escape_bare_log_renders_literal` — setup: lookup `NAME=B`
  and single-quoted `log: '\$${env:NAME}'`; action: interpolate, lower the
  log message and assert Simple expression selection, compile and evaluate its source; assert: substituted
  message equals `\${env:NAME}` and wire equals `${env:NAME}`.
- `pin_author_escape_double_quoted_yaml` — setup: lookup `NAME=B` and YAML
  `set_body: "\\$${env:NAME}"`; action: interpolate, lower and assert Simple expression selection, compile and
  evaluate; assert: wire equals `${env:NAME}`.
- All four: command `cargo test -p camel-dsl literal_placeholder_probe`;
  expected: absent before addition, 18 contract tests pass after addition,
  subject only to the binding observed-outcome stop rule.
- Existing 14 probes — setup: imported fixtures from `717fb6597`; action:
  run `cargo test -p camel-dsl literal_placeholder_probe`; assert: every
  imported assertion passes unchanged; expected: pass.
- Trusted-substitution scenario regression — setup: existing
  `substituted_env_slot_value`, `substituted_env_plain_stays_literal`,
  `unescaped_route_arg_fails_load`, and `escape_yields_slot_documented` in
  `tests/bare_string_interpolation.rs`, plus the imported probes;
  action: `cargo test -p camel-dsl`; assert: these tests and the full lane
  pass; expected: pass. These existing tests prove the expected lowered
  source, literal value, route-arg rejection, and escaped-env gate selection.
  `probe_4a_dollar_dollar_env_token` additionally proves an evaluation error.
  They do not prove the exact missing-`env` error wording, unresolved-name
  diagnostic wording, or `Hello B` runtime body. Those unchanged contract
  details remain outside the four-pin close-out's new runtime coverage;
  do not claim a green lane proves those details or invent extra tests.
- Simple decoder guard — setup: unchanged language implementation; action:
  `cargo test -p camel-language-simple`; assert: full lane passes; expected: pass.
- `derives_untagged_surface_unchanged` — setup: the contract-test
  dev-dependencies are added; action:
  `cargo test -p camel-dsl --test step_diagnostics_matrix derives_untagged_surface_unchanged`;
  assert: it passes with the refreshed camel-dsl manifest constants and
  unchanged workspace-deps and untagged-enum constants; expected: pass.

**Acceptance:**
- Exactly 18 test functions in `literal_placeholder_probe`; imported 14 names
  and assertions unchanged, four new names discovered and executed.
- Both full crate lanes exit 0.
- `cargo fmt --check --all` and `cargo clippy -p camel-dsl -- -D warnings`
  exit 0.
- No imported abandoned OpenSpec files remain. No production change beyond
  crate visibility for `interpolate_string`.
- `git diff ea3566568 -- crates/camel-dsl/tests/step_diagnostics_matrix.rs`
  touches only the two `CAMEL_DSL_CARGO_TOML_*` constants and their doc comment.
- Exercises all six scenarios of the blessed trusted-substitution requirement;
  preserve the explicit coverage limits above in the final evidence.

- [x] 1.1

## Guide and DSL context

### Task 2.1: Document the trusted-substitution escape contract

**Files:**
- `docs/src/languages/simple.md` (modified)
- `docs/src/configuration/env-interpolation.md` (modified)
- `crates/camel-dsl/CONTEXT.md` (modified)

**Steps:**
1. Replace the Simple guide sentence starting “For tokens the env pass would
   substitute” with the composed escape: `\$${env:X}` in route files,
   `\${` inside values, and `\\` in double-quoted YAML.
2. Rewrite “Literal `${...}` workaround” in the interpolation guide. Remove
   both rc-luew6 deferrals. Explain that environment and job-argument values
   are trusted and template-active, with no provenance at the template gate.
   Document single-quoted `set_body: '\$${env:NAME}'`, value `x\${foo}y`,
   and double-quoted `set_body: "\\$${env:NAME}"`. Keep explicit
   `language:`/`source:` as an alternative, retaining its existing examples.
3. State that endpoint URIs, route ids, and `simple:` selectors are verbatim:
   `$${env:NAME}` already produces a literal token there; an extra backslash
   remains in the value.
4. Add a Known limitation note in the same guide section: default capture in
   `${env:N:-default}` stops at the first `}`. A default containing `\${...}`
   splits, and a set value leaves the authored trailing `}` as a stray literal.
   Cite `probe_3_default_with_authored_escape_unset_selects_split_token` and
   `probe_3b_default_with_authored_escape_lookup_selected`.
5. Add Key Term **Template-active substitution** in DSL CONTEXT using the
   exact paragraph from Step 3 of the binding ruling, including ADR-0032,
   ruling date, and `literal_placeholder_probe`.
6. If Task 1.1 reported a differing pin outcome, document its observed
   behavior and keep explicit `language:`/`source:` as the path for that
   position. Report the deviation to the conductor for spec reconciliation.
7. Run the acceptance commands. Report diff and results; do not commit or
   edit OpenSpec artifacts, other docs, or any ADR.

**Tests:**
- `literal-contract-documentation` — setup: the three edited prose files;
  action: run this command from the worktree; assert: no obsolete multiline
  promises remain and the ruled additions appear; expected: assertion
  failure before edit, pass after edit. File/read errors are failures.

  ```sh
  python3 - <<'PY'
  from pathlib import Path
  import re
  simple = Path("docs/src/languages/simple.md").read_text()
  env = Path("docs/src/configuration/env-interpolation.md").read_text()
  context = Path("crates/camel-dsl/CONTEXT.md").read_text()
  for text in (simple, env):
      assert not re.search(r"(?:deferred\s+to|until)\s+rc-luew6|DSL encoder", text)
      assert r"\$${env:" in text
      assert r"\${" in text
      assert r"\\" in text
  for token in ("Known limitation", "probe_3_default_with_authored_escape_unset_selects_split_token",
                "probe_3b_default_with_authored_escape_lookup_selected",
                "endpoint URIs", "route ids", "simple:", "job argument"):
      assert token in env, token
  for token in ("Template-active substitution", "ADR-0032", "2026-12-27",
                "literal_placeholder_probe", r"\$${env:X}", r"\${"):
      assert token in context, token
  PY
  ```
- `documentation-links` — setup: edited guide and CONTEXT; action:
  `cargo xtask lint-doc-links` and `cargo xtask lint-context-citations`;
  assert: both exit 0; expected: pass.
- `dsl-rustdoc` — setup: unchanged production DSL plus contract tests;
  action: `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-dsl --no-deps`;
  assert: exit 0; expected: pass.
- `guide-examples` — setup: edited guide; action: run `mdbook test` with
  the docs directory as command working directory; assert: exit 0;
  expected: pass.

**Acceptance:**
- Only the three listed prose files change.
- All four documentation checks exit 0; no future encoder promise remains.
- Exact ruled Key Term and the two default-limit probe references appear.
- `cargo fmt --check --all` and `cargo clippy -p camel-dsl -- -D warnings`
  exit 0.
- Documents the blessed trusted-substitution requirement without adding a
  mechanism or new architectural decision.

- [x] 2.1

## Conductor-owned final acceptance

After both task reviews pass, run and record each exit code:

- `openspec validate dsl-substitution-trusted-contract --type change --json`.
- Every AGENTS.md QUALITY GATES command except `lint-commits`, including
  `doc-guide-test` because guide pages changed. Run each gate separately;
  `GATES_SKIP=lint-commits bash scripts/gates-local.sh` provides the registry
  execution and the required exit-zero sweep. Preserve its per-gate results.
- `cargo build --workspace` before tests, `cargo test --workspace --lib`,
  and `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`.
- Task-level full DSL/Simple lanes and camel-dsl rustdoc remain mandatory.
- Enumerate N/A gates explicitly. No Rust gate is N/A for this source/manifest
  diff. Any unrun or failed gate blocks an all-green claim.
- Obtain holistic `reviewers/r_gpt` review and commit `.review.json` inside
  this change directory. Park at the absolute mission inbox path without
  merge, archive, tag edits, push, or ticket closure.
