# Proposal: dsl-substitution-trusted-contract

## Why

Close rc-luew6 under the binding e_opus ruling of 2026-12-27. Substitution
is trusted operator configuration under ADR-0032. The existing Simple escape
already keeps substituted tokens literal. The spec and guide still promise
a future DSL encoder that will not be built.

## What Changes

- Pin the trusted-substitution contract in `camel-dsl` with the 14 existing
  runtime probes and four author/value escape tests.
- Modify `language-value-boundary` to document composed escapes without
  substitution provenance.
- Update the two ruled guide pages and `crates/camel-dsl/CONTEXT.md`.
- Keep the three archive tags and their evidence branches unchanged.

No DSL mechanism, new ADR, language implementation, job-path implementation,
or other crate changes are included. `camel-language-simple` is tested only
as the existing decoder dependency. Domain terms follow `CONTEXT-MAP.md`.

## Acceptance criteria

- Existing probe names and assertions remain unchanged.
- Four named pin tests verify scalar and rendered values from the ruling.
- The delta preserves existing requirement and unchanged scenario titles.
- Docs explain route-file, value, double-quoted YAML, and verbatim-position
  escapes, plus the first-closing-brace default limitation.
- Required lanes, documentation checks, and local sweep pass before parking.

## Risk budget

No runtime behavior change is allowed. Only `interpolate_string` becomes
crate-visible to support the test harness. If a pin differs from the ruling,
record observed behavior and retain explicit `language:`/`source:` as the
documented path for that position. Do not invent a mechanism.
