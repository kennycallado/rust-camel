# Proposal: lint-secrets-hatch

## Why

`cargo xtask lint-secrets` is red on `main` since `c0f664610` (mission 720;
bd rc-n4b32, p2). It flags two lines in
`crates/camel-cli/src/commands/run_tests.rs`:

```
1117: let slot = format!("{{{{secret-sentinel-{}{}}}", "p".repeat(180), "}}");
      rule: sensitive field name in format macro
1118: format!("YAML parse error in routes/api.yaml: step 'to' URI
      'https://user:{slot}@host/x' ...") — same rule
lint-secrets: FAILED
```

Both lines sit inside `credential_fixture_details()`, the mission-720
test-fixture builder producing ten credential-bearing guard-rejection TEXTS
for log-capture assertions. The strings are fake URIs whose "credential" is
the `secret-sentinel` marker; no real credential exists. The nine sibling
entries are plain string literals (`.into()`), which the lint does not scan;
only this one entry is built with `format!` (the R3 180-char padding variant),
so only its two lines trip the "sensitive field name in format macro" rule.
The lint cannot tell fixture from credential; the project's own hatch
(`// allow-secret`) exists for exactly this case.

A red `lint-secrets` blocks the merge gate for every concurrent mission
(AGENTS.md: "The merge gate and any release bump require exit 0").

## What Changes

- Comment-only, one file: `crates/camel-cli/src/commands/run_tests.rs`.
- One `// allow-secret: <reason>` comment line directly above each of the two
  flagged `format!` invocations (lines 1117 and 1118), stating what the
  string is. Reasons follow the example form: `test fixture sentinel token,
  no credential` / `test fixture URI text, no credential`.
- Excluded: no logic change, no string content change, no test assertion
  change, no lint-rule change, no `scripts/xtask/**`, no `.opencode/*`,
  `.github/*`, `flake.nix`, ADRs. Do not merge, push, archive or close bd.

Affected crates: `camel-cli` (comment-only diff).

Spec impact: none — behaviour unchanged (comments are compiled away); no
requirement, scenario or capability moves. `skip_specs: true` is set in
`.openspec.yaml`. No `openspec/specs/` delta is authored; archive must not
modify the spec canon beyond filing the change.

## Acceptance criteria

- `cargo xtask lint-secrets` exits 0 with zero violations reported.
- Every line the lint flags in this repo is either suppressed with a reason
  that names what the string is, or (if a real credential-bearing message)
  parked as a finding instead. Enumerated result: exactly 2 violations, both
  fixtures — both suppressed; nothing parked.
- The owning suite passes unchanged:
  `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --lib` — proving the suppression changed nothing
  behaviourally.
- `git diff` vs `main` touches ONLY `run_tests.rs` comment lines and the
  `openspec/changes/lint-secrets-hatch/` artifacts.
- Mission gates green: `cargo xtask lint-log-redaction`,
  `cargo fmt --check --all`,
  `openspec validate lint-secrets-hatch --type change`.

## Risk budget

- Acceptable: the hatch is the lint's documented escape hatch
  (`scripts/xtask/src/main.rs`: "Escape hatch: append `// allow-secret` to
  the line"); the parser accepts the comment anywhere from two lines above
  the macro invocation start down to the flagged keyword's own line
  (`window.contains("// allow-secret")`). A standalone comment line directly
  above each macro is inside both windows and survives `cargo fmt` reflow
  (the case the window exists for).
- Out of bounds: rewording the lint, weakening the rule, editing the fixture
  strings themselves (order constraint: comment-only diff), suppressing any
  line that is NOT a fixture.

Bd: rc-n4b32
