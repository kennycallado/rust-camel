# Proposal: routes-glob-mixed-families

## Why

`camel run --routes` accepts exactly one glob (`crates/camel-cli/src/main.rs:54`,
clap `Option<String>`). A broad pattern such as `dir/*` refuses JSON files by
design (`DiscoveryError::JsonRequiresExplicitPattern`,
`crates/camel-dsl/src/discovery.rs`), so a service cannot load `.yaml` and
`.json` route files in one run. The reporter (bd rc-r16a6, 0.65.0) writes JSON
content into `.yaml` files as a workaround. `Camel.toml` `routes` already takes
a pattern list (`config_routes: Option<Vec<String>>`) and mixes families today;
the single-valued flag is the only straggler.

## What Changes

- **`camel-cli`**: `--routes` becomes repeatable (clap `Vec<String>`); each
  occurrence appends one pattern, preserving argument order; a single
  occurrence resolves to a one-pattern override list. The override replaces
  the config/default list exactly as the single value did.
  `resolve_route_patterns_with` returns the override list verbatim; no
  precedence change. Help/doc text names the mixed-family form:
  `--routes 'routes/*.yaml' --routes 'routes/*.json'`.
- **`camel-cli` docs in scope**: the `Run` doc comment
  (`crates/camel-cli/src/main.rs:52`) and the crate README (`--routes` rows
  at `crates/camel-cli/README.md:95,150`) gain the mixed-family form.
- **`camel-dsl`**: no production change. Discovery already accepts plural
  patterns and authorizes JSON per pattern (`pattern_targets_json`); the
  broad-pattern refusal is preserved per occurrence.
- **Spec delta** (`dsl/spec.md`): one ADDED requirement pinning repeatable
  `--routes` semantics: one value per occurrence, ordered verbatim patterns,
  precedence (override > config > default), per-pattern JSON authorization,
  deterministic discovery order.
- **Out of scope (master park item)**: `docs/src/getting-started/cli.md:47`
  flag-table row — `docs/**` is barred from missions by standing order; the
  master records it.

## Rejected alternatives (probe evidence in design.md)

- **Brace globs (`*.{yaml,json}`)**: the pinned `glob` 0.3.4 has no brace
  alternation — probe shows `dir/{a.yaml,b.json}` and `dir/*.{yaml,json}`
  match nothing. Supporting braces means hand-rolling an expansion dialect in
  `camel-dsl` and mirroring it in `camel compile` (`pattern_targets_json`
  consumer) — a larger contract surface for the same need. CLI-side
  pre-expansion before passing patterns to discovery was also rejected: it
  breaks the verbatim-patterns policy (`run_tests.rs:72` — resolution returns
  patterns verbatim; discovery owns expansion).
- **Comma-delimited single value** (`--routes 'a/*.yaml,b/*.json'`):
  introduces a new delimiter dialect where globs legitimately contain
  literals; repeatable flag needs no new syntax.
- **Glob engine swap** (e.g. `globset` with brace support): new dependency
  across 7 crates (`Cargo.toml:274` workspace dependency surface;
  `globset` absent from the lockfile) for one feature need.
- **Auto-accept `.json` under broad patterns**: weakens the deliberate
  per-pattern authorization gate; the gate's idiom is owned by ADR-0062
  (:18-20, :46-48 — fail-closed discovery gates with operator-facing
  remediation text); no canon or rationale supports relaxing it.
- **No-code workaround** (document "put the JSON glob in Camel.toml"): the
  flag exists for config-less runs (`camel-cli/README.md:105`); leaving the
  gap open does not satisfy rc-r16a6.

## Acceptance Criteria

1. `camel run --routes 'routes/*.yaml' --routes 'routes/*.json'` discovers
   both files' routes in one run; order is deterministic.
2. One `--routes X` behaves byte-identically to today (backward compatible).
3. No `--routes` keeps the existing precedence: config list, else default glob.
4. A broad pattern still refuses JSON
   (`json_requires_explicit_pattern`), even beside a `.json`-targeting
   occurrence in the same invocation.
5. `openspec validate routes-glob-mixed-families --type change --json` passes;
   camel-dsl and camel-cli lane tests stay green, before/after counts recorded.

## Risk Budget

Low. Additive CLI arity change; production delta is ~10 lines in `camel-cli`
plus test updates. Discovery, the JSON gate, and config resolution are
untouched. bd: **rc-r16a6**.
