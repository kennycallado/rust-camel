# Proposal: static-dir-placement-reject

## Why

The compile-time asset collection walk (`camel-cli/src/compile/policy.rs`
`collect_walk`) gathers `static_dir`/`staticDir` trees at ANY mapping position
of the normalized document. Documents that declare `static_dir` at a position
the runtime route parser denies (document level, route level, step level —
`camel-dsl/src/route_ast.rs` mapping structs are `deny_unknown_fields`)
compile green but can never boot: the DSL parser rejects the unknown route
field at load. Boot fails CLOSED (no security impact) — the defect is
fail-late UX: the operator learns of a fatal document defect only at boot,
not at compile time (bd **rc-epx5i**, r2embed task 3.2 review follow-up;
dependency rc-mval9 closed).

## What Changes

- `collect_walk` classifies every position into THREE classes, derived from
  a parser/lowering probe (structs and line numbers in design.md):
  declaration slots — the free-form `parameters` map family (route,
  `to`/`wire_tap`/`enrich`/`poll_enrich` steps, `enrich`/`poll_enrich`
  full config), REST operation `parameters`, REST response `headers`, and
  `security_policy`/`marshal`/`unmarshal` `config` — where the tree is
  collected; opaque payload data (`set_header`/`set_property` values,
  `set_body`/`transform` wrapped `value` mappings and non-object
  literals, `throw.data`, REST schemas, `unmarshal.schema`, MCP tool
  `input_schema`, job `execute.send.body`/`headers`, the job `args:`
  subtree — its keys are argument names) — left untouched, uncollected;
  and denied positions — everything else, including
  `templated_routes[].parameters` (template resolution rejects undeclared
  instance parameters and the template may live in another document, so
  compile rejects fail-closed; recorded over-rejection boundary, follow-up
  in bd).
- `static_dir`/`staticDir` at a DENIED position is a compile-time
  rejection: a clear `CompileError::UnsupportedAsset` naming the authored
  key, the asset class ("static directory"), the denied position, the
  permitted shape, and a valid authoring example. Fail-closed; both
  spellings covered.
- Value rules are per slot type: string-valued slots (route and step
  `parameters`, `security_policy.config`) take a single path string only
  (a list there is a boot-time type error and is rejected at compile);
  JSON-valued slots (REST operation `parameters`, REST response
  `headers`, `marshal.config`, `unmarshal.config`) take a string or a
  string list at any depth. Root-relative paths and no `${...}` remain
  required everywhere.
- Existing document-level fixtures in `compile_asset_test.rs`
  (`compile_expands_static_dir_deterministically_and_fails_on_symlink`,
  `compile_nested_static_trees_dedupe_per_file`) migrate their declarations
  into the step `parameters` shape; their assertions (deterministic
  expansion, dedupe, symlink fail-closed) stay intact.
- New compile-time rejection tests (document-level `static_dir`, route-level
  `staticDir`, step-direct key, list value in a string map) and green tests
  for parser-accepted positions beyond step parameters (route-level
  `parameters` map) and for opaque payload data (`set_header.value`).
- Spec: ONE `## ADDED Requirements` entry in the delta — a new requirement
  "Static directory declarations are placement-checked" under
  `specs/cli-compile/spec.md`; canon already covers the collected asset
  matrix (its embedding requirement), and no existing scenario header is
  touched.

Affected crates: `camel-cli` only (expected; if the probe had required a
`camel-dsl` `src/` change, the mission would stop — it did not).

## Acceptance criteria

- A document declaring `static_dir`/`staticDir` at any parser-denied position
  fails AT COMPILE TIME with an error naming the key, the class, the denied
  position, and the permitted shape (asserted on variant + message).
- The working authoring shape (`static_dir` inside a step's free-form
  `parameters` map, `STATIC_ROUTE_DOC`) stays green, as do every other
  parser-accepted position.
- Existing static-tree semantics (deterministic expansion, symlink
  fail-closed, nested dedupe) unchanged at accepted positions.

## Risk budget

- Over-rejection risk (compile rejects a shape the parser tolerates) is the
  safe direction; the accepted set is derived from the probe's parser-exact
  holder signatures and documented deviations are fail-closed.
- Out of bounds: `camel-dsl` `src/` changes, parser accept-and-strip
  alternatives, `.opencode/*`, ADRs, flake.nix.
