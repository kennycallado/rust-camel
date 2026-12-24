# Proposal: route-sweep-job-doc-lens

## Why

The route-example parser sweep
(`crates/camel-test/tests/route_example_parser_sweep.rs`) validates every
yaml/yml/json fence with the camel-dsl route-DSL parser. One swept fence is a
valid document of *another* grammar that embeds a route source, so the route
lens rejects it and the fence sits in the baseline ledger as a permanent
entry:

- `docs/src/cli/job.md` fence 0 is a `camel job` document
  (`description`/`args`/`execute` plus an inline `routes:` source) — valid per
  `crates/camel-cli/src/commands/job/document.rs`, foreign to the route-DSL
  lens (`unknown field: description`). This is the last baseline entry, bd
  **rc-fvkum**. Its inline route itself was repaired on main (`7e9fc3f03`,
  bd rc-82oh2): the embedded `routes` block now parses with the route DSL —
  only the job envelope (`execute:`/`args:`/`description`) is foreign to the
  lens.

A baseline row is the wrong home for this fence: baselined entries are
transient ("fixed and removed"), and no fence-side edit can make a job
document parse as a route-DSL document. The landed sibling treatment
(`ScenarioDocumentExcluded` for `docs/src/testing/**` scenario fragments,
bd rc-l4kxi) is the precedent.

## What Changes

- Explicit job-document exclusion in the sweep, recorded as a ledger row
  (never silently dropped): `JobDocumentExcluded` for `docs/src/cli/**`
  Markdown fences whose raw text is a YAML mapping carrying the job-document
  envelope shape — a top-level `execute:` key plus **exactly one** route
  source (`routes`/`routeFiles`/`routeFilesFromRoot`; the job grammar
  rejects source conflicts). No blanket `docs/src/cli/**` exclusion: the
  envelope shape decides, and the predicate runs only on route-producing
  (`Ready`) envelopes.
- Extracted-inline-route guard (e_gpt round-3 directive from the rejected
  822 gate, preserved in bd rc-82oh2): the `routes` block of every excluded
  job document is extracted, re-rendered as YAML, and must parse with the
  route DSL into a non-empty list of valid routes — id + string `from`, and
  `camel_endpoint::parse_uri`-loadable endpoint sources; embedded scripts
  must resolve to `Mutating`. A future job document with an unloadable
  inline route fails the sweep.
- Remove the `docs/src/cli/job.md 0` baseline row; the baseline becomes
  comments-only (zero entries) with the format contract and the
  ParseError-set == baseline-set equality guard retained.
- Remove `key_only_baseline_keys()` and its fixed-list test; the baseline
  guard's per-entry step checks stay (the guard remains meaningful for any
  future baseline entry).

Explicitly excluded: no change to the job grammar, no new camel-test
dependency, no `docs/**` edits, no change to the landed
`ScenarioDocumentExcluded` behavior.

## Acceptance criteria

- `cargo test -p camel-test --test route_example_parser_sweep` passes with a
  zero-entry baseline; the ParseError key set is empty and equals the
  baseline key set.
- `docs/src/cli/job.md` fence 0 is recorded as `JobDocumentExcluded` (not
  ParseError, not Parsed, not baseline); exact one-of assertions; the
  scenario exclusion (`camel-test.md` fence 8) is unchanged.
- Route fences in the same doc family still parse, keyed:
  `openapi-plugin.md` fence 0 stays `Parsed`; family key sets over
  `docs/src/cli/**` are pinned exactly.
- The extracted inline routes of `job.md` fence 0 parse (non-empty, valid
  sources: DSL-accepted id + string `from`, `parse_uri`-loadable endpoint);
  negative fixtures prove the guard bites (empty routes, missing id,
  unloadable endpoint with a redaction assertion that the violation never
  echoes the raw URI's `route-sweep-needle` credential sentinel,
  non-mutating script, and a `rest`-carrying file-backed fence tripping
  "no embedded routes") without changing the fences' exclusion
  classification.
- The mixed-source job-document shape (`routes` + `routeFiles`) is not
  excluded and pins `ParseError`; execute-only and file-backed
  (`execute` + `routeFiles`) job fragments stay `PartialExcluded`;
  whole-file sites never match the fence-only predicate.

## Risk budget

In-bounds: sweep-classifier changes in the camel-test test target only,
sweep summary/ledger format additions, baseline fixture comments. Out of
bounds: `docs/**` edits, new crate dependencies, grammar changes,
baseline-compare contract changes.

bd: rc-fvkum (primary); prerequisite rc-82oh2 (landed); precedent rc-l4kxi
(landed).
