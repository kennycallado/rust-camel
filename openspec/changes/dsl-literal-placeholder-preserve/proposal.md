# Proposal: dsl-literal-placeholder-preserve

bd: rc-luew6 (part B of the e_opus 773 split; narrowed v1 per ruling 777).
Affected crates: **camel-dsl only** (plus spec/docs deltas). No new
dependencies (two workspace dev-dependencies for the probe harness only).

## Why

Environment and job-argument interpolation runs before route parsing and is
trusted (ADR-0032), so a `${...}` token inside an env/arg value — or produced
by the `$${env:X}` escape — is compiled as a LIVE Simple slot in route value
positions. The runtime probe (first commit, `probe-log.md`) proves the damage
today: the prefix-join attack `$$${env:NAME}` with `NAME={header.h}` reads the
header and puts its value on the wire (`probe_4e_prefix_join_attack`), a
whole-scalar env value equal to a slot does the same
(`probe_4f_whole_scalar_slot_value`), and the escape product `$${env:NAME}`
loads and then fails at runtime (`probe_4a_dollar_dollar_env_token`). Data
must never assemble a live `${...}` slot.

## What Changes

- The env/arg interpolation walk escapes every inserted span on its own at
  protected route-value positions (double `\`, `${` → `\${`), so substituted
  text stays literal on the wire; the landed part-A Simple decoder consumes
  the escapes on the Simple branch.
- A fail-closed join rule rejects (clear load error) escape-forming
  boundaries: an inserted span ending in `\` or `$`, starting with `{` or
  `$`, or following an authored `\`/`$` run. This covers the split opener
  and the prefix-join attack.
- The literal-branch decode runs only at gate-state-machine positions over
  the 19 step-container owner structs; every other caller of
  `bare_string_value_source` stays byte-identical. The 16 KiB length guard
  stays. Unprotected positions (URIs, ids, selectors), the legacy splice,
  the job path, and route-template materialization are unchanged.
- Explicitly excluded (moved out to bd): env defaults containing `\${`
  (token-aware mask) and rendering ambiguous joins — rc-seeu7; job-path and
  splice protection — rc-xn23m.

## Acceptance criteria

- The seven ruling-773 proofs pass (probe log §Q4 maps each to its probe
  test): escape product literal on the wire; env `${x}` stays literal;
  `C:\tmp` single `\`; `${env:NAME:-C:\}` resolves; prefix-join is a load
  error; unprotected positions byte-identical; fixtures single-quoted.
- Join-rule rejections (trailing `\`/`$`, leading `{`/`$`, after authored
  run) are load errors, never silent rewrites or live slots.
- Position table test pins the protected set field-for-field with the gate;
  one byte-identity test per non-gated caller; JSON twin parity.
- Probe 1 confirms canon: route-file `$${header.h}` evaluates the whole slot
  (`probe_1_route_file_dollar_dollar_header`, wire `B`); canon stays.

## Risk budget

Single-crate change, no grammar change in camel-language-simple (landed,
read-only). Accepted breaks are declared and superseded in the lvb delta:
data-assembled slots become literal or load errors (probe-pinned before/after).
Out of bounds: any behavior change at unprotected positions, the splice/job
path, or route-template materialization; any new dependency.
