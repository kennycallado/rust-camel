# Design: dsl-substitution-trusted-contract

## Approach

Apply the e_opus ruling of 2026-12-27 as a single contract close-out.
ADR-0032 classifies environment and job-argument values as trusted operator
configuration. The template gate sees substituted text exactly as it sees
authored text at the same position. No substitution provenance reaches it.

Import commit `717fb6597` without committing it, then drop its two abandoned
OpenSpec files. Keep only the probe module, its test-only module declaration,
test dependencies and lockfile entries, and crate-visible `interpolate_string`.
Keep all 14 test names and assertions. Replace comments about future behavior
with descriptions of the pinned contract.

Add these four tests in the same harness:

- `pin_author_escape_env_token_renders_literal`: `NAME=B`, single-quoted
  `set_body: '\$${env:NAME}'`; substituted scalar `\${env:NAME}`, rendered
  `${env:NAME}`.
- `pin_env_value_simple_escape_renders_literal`: `NAME=x\${foo}y`,
  `set_body: '${env:NAME}'`; loads and renders `x${foo}y`.
- `pin_author_escape_bare_log_renders_literal`: the first case through bare
  `log:`; substituted scalar `\${env:NAME}`, rendered `${env:NAME}`.
- `pin_author_escape_double_quoted_yaml`: `set_body: "\\$${env:NAME}"`;
  renders `${env:NAME}`.

These characterize existing behavior, not a feature requiring a red
behavioral test. Verify test discovery before running them. If any pin differs,
record its actual outcome and document explicit `language:`/`source:` for
that position. Do not change the mechanism.

### Existing runtime evidence

The probe commit and its probe log are preserved by
`archive/rc-luew6-c` (`7a0b67d1c`). The ruling records the existing pipeline
outcomes: route-file `$${header.h}` becomes a live whole slot; env values can
assemble live slots; Simple `\${` renders a literal opener.
`probe_3_default_with_authored_escape_unset_selects_split_token` and
`probe_3b_default_with_authored_escape_lookup_selected` pin that
default capture stops at the first `}` and a set value leaves the authored
trailing brace. Preserve those assertions rather than redesigning defaults.
The four new pins verify the composed escape using this same runtime harness.

Replace only the ruled trusted-substitution requirement, retaining its
unchanged scenarios. Add the two ruled escape scenarios. Update
`docs/src/languages/simple.md`, the literal-workaround section of
`docs/src/configuration/env-interpolation.md`, and the DSL Key Term with the
ruling's wording. No canonical spec edits occur before master archive.

## Affected crates

- `camel-dsl`: test module, test dependencies, test-only helper access, CONTEXT.
- `camel-language-simple`: unchanged; run its full lane as a decoder guard.

## Architecture boundaries

This stays within the DSL boundary and documents the existing Languages
contract. It changes no Runtime, Components, Services, Functions, control
plane, or data plane behavior. It creates no API port or adapter.

## Alternatives considered

Provenance tracking, narrowed template gates, and a DSL escape codec were
abandoned by the binding ruling. Do not reopen them. Explicit
`language:`/`source:` remains an alternative, not the required literal path.

## Verification and delivery

Run both full crate lanes, formatting, clippy, documentation checks, the
AGENTS.md registry gates and conductor additions, and the local sweep.
Record each exit code. Keep `/home/shared` above 15 GiB free. Use the ordered
test and docs commits from the mission order, then park without merge,
archive, push, tag changes, or ticket closure.
