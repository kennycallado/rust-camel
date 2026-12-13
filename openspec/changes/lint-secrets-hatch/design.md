# Design: lint-secrets-hatch

## The lint and its hatch (parser facts, read from source)

`cargo xtask lint-secrets` (dispatch `LintSecrets` in
`scripts/xtask/src/main.rs`) scans source files for credential-looking
patterns inside `format!`-family macros and tracing structured fields
(rule hit here: "sensitive field name in format macro").

Escape-hatch mechanics, from `main.rs` (the `push_violation` closure):

- The hatch is the literal substring `// allow-secret`. A reason may follow
  after it (`// allow-secret: reason`) — the check is
  `window.contains("// allow-secret")`, and the lint's own test at
  `main.rs:7601` uses `// allow-secret: token is the param name, not a
  credential`.
- Window: from `anchor_line - 2` (two lines above the macro invocation
  start) down to the flagged keyword's own line. The doc comment names the
  reasons: "cargo fmt reflows trailing comments, multiline macros push the
  keyword several lines below the invocation, and statement-leading comments
  sit above the macro start itself".
- Violations whose first line starts with `//` are skipped anyway; the
  suppression check is what covers flagged code lines.

## Where the violations come from

`credential_fixture_details()` in
`crates/camel-cli/src/commands/run_tests.rs` (added by mission 720,
`c0f664610`) returns ten `DiscoveryError::Yaml { error }` detail texts used
by the rc-psohd log-capture tests. Each text embeds a fake URI whose
userinfo "credential" is the `secret-sentinel` marker string. Nine entries
are plain `.into()` literals — not scanned by this rule. The tenth entry is
a block expression that must build its 180-char-padded sentinel
programmatically, hence `format!`:

- line 1117 `let slot = format!("{{{{secret-sentinel-{}{}}}", ...)` —
  builds the sentinel TOKEN `{{secret-sentinel-ppp…p}}`;
- line 1118 `format!("YAML parse error ... 'https://user:{slot}@host/x' ...")`
  — wraps that token in the fixture REJECTION TEXT.

Fixture-vs-real classification (order step 3): both lines are inside the
binary's `#[cfg(test)]` test module, in the test-support function consumed
only by in-binary log-capture assertions; neither string is emitted by
production code; the
"credential" bytes are the project's sentinel convention. Nothing here could
carry a live credential. Verdict: suppress both; nothing to park.

## Chosen fix

One standalone comment line directly above each flagged `format!`:

```rust
        {
            // allow-secret: test fixture sentinel token, no credential
            let slot = format!("{{{{secret-sentinel-{}{}}}", "p".repeat(180), "}}");
            // allow-secret: test fixture URI text, no credential
            format!("YAML parse error in routes/api.yaml: step 'to' URI 'https://user:{slot}@host/x' ...")
        },
```

Window check for each violation AFTER the edit (anchors are the macro start
lines; windows are `anchor-2 ..= keyword-line`):

- violation 1 (keyword on `let slot`): window includes the comment line
  directly above it. HIT.
- violation 2 (keyword on `format!`): window = [`let slot` line, its comment,
  `format!` line]. The comment directly above `format!` is inside. HIT.

Why standalone lines, not trailing comments: `cargo fmt` reflows trailing
comments on long lines (the lint's own doc comment warns about this); a
trailing comment appended to the 210-char `format!` line would push the
hatch out of the keyword's line and break suppression. Standalone statement-
leading comments are fmt-stable and are an explicitly supported placement.

Why one comment per flagged line (not one comment for the whole block):
the order mandates per-line suppression with a reason naming what the string
is; a single comment far above would also silently cover future additions to
the block.

Cost: 2 comment lines. Zero behavioural bytes.

## Alternatives rejected

- Rewrite the fixture entry as string literals (like its nine siblings) —
  changes string construction and diff shape; forbidden (comment-only diff).
- Rename the sentinel away from `secret-` — changes fixture content and
  weakens the R3 probe generation's realism; forbidden.
- Add an xtask exclusion list entry — expands the lint's public surface for
  a one-off; the inline hatch is the documented mechanism.
- Suppress with a trailing comment on line 1117 only — covers violation 1
  and (via window) violation 2, but leaves violation 2's justification
  implicit and is fmt-fragile. Rejected in favour of explicit per-line
  hatches.

## Verification design

- Before: `cargo xtask lint-secrets` reports 2 violations (lines 1117,
  1118), exit non-zero ("lint-secrets: FAILED").
- After: same command exits 0, zero violations.
- Behaviour: `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --lib` passes after the edit (the suite owns
  `run_tests.rs`, including the rc-psohd capture tests that consume these
  fixtures).
- Diff property: `git diff main...HEAD -- crates/` contains only comment
  insertions.

## Gates (record exit codes)

`cargo xtask lint-secrets` (the fix) · `cargo xtask lint-log-redaction` ·
`cargo fmt --check --all` · `cargo test -p camel-cli
--no-default-features --features flavor-regular,exec --lib` ·
`openspec validate lint-secrets-hatch --type change`.
Full registry sweep + lanes is the merge-gate precondition owned by the
master conductor before squash-merge (comment-only diff ⇒ Rust gates other
than the ones above still run at the merge gate on this branch).

## Phases

Single-phase: one implementation task (comments), then the gate sweep.
