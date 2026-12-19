## ADDED Requirements

### Requirement: Unit tier route files materialize templates and templated routes

The unit-tier runner (`camel test --unit`) SHALL load `routeFiles` and
`routeFilesFromRoot` route files through the same discovery two-pass the boot tier uses, so
`templates:` and `templated_routes:` declared in route files materialize into runnable routes
exactly as `camel run` and the scenario tier materialize them — including across files of one
document (a template declared in one file, instantiated in another). A declared route-file
path containing glob metacharacters (`*`, `?`, `[`, `]`, `{`, `}`) SHALL be rejected as a
document error naming the path (declared paths are literal files, not patterns); the
reserved-suffix gate applies to the original declared path. The document `env:` map SHALL
remain the first resolution layer, inline `:-default`s the second, and the ambient environment
SHALL remain unreachable. The loader's typed env probe parity SHALL hold for ordinary route
positions (string-valued positions keep string typing, integer-typed whole-scalar placeholders
coerce); template parameter values are NOT route positions — after env interpolation each
parameter SHALL be coerced to its DECLARED parameter type at materialization resolution, so a
non-numeric document-env value in a `Number`-typed parameter position fails materialization
naming the parameter, type, and value (resolution validates coercibility against the declared
type; whole-node substitution then emits the typed number — the route typed probe never sees
parameter positions). An aggregate instance materialization failure SHALL be
reported as a document error (apparatus class, exit 2) with one line per failing instance
naming the route file, the template reference, and the explicit route id when declared;
a duplicate materialized route id SHALL be a separate document error naming the route file
and the route id (it carries no template reference). A missing declared route file SHALL be
reported (naming the file) before any sibling file's parse failure or unresolved-env failure,
via the declared-order existence pre-check the boot tier uses. A declared literal path
containing glob metacharacters, or not representable as UTF-8, SHALL be rejected as a
document error naming the original anchored spelling. Runner-rendered path fields in every
document error SHALL use the original anchored spelling; when multiple declarations produce
the same discovery path, the first declared spelling is used. Template-free route files in supported
YAML form
SHALL load with unchanged executable routes and the same document-error classes and message
wording as the per-file loader produces today — with these explicit exceptions: a `.json`
route file now loads through discovery's JSON arm (previously it was sent to the YAML
loader), an unknown
extension fails `UnsupportedExtension`, and a route file carrying the reserved
`.test.yaml`/`.job.yaml` suffix fails loud naming the path (previously a schema parse error);
when an earlier declared file fails parse or env resolution and a later declared file is
missing, the missing
file is the reported error (boot-tier precedence, not the per-file loader's parse-first
order). Spelling inside DSL-generated diagnostic payloads (e.g. a parser-embedded missing
`source_file` reference) may follow the loader's own resolution — the unchanged-wording
requirement does not extend inside such payloads.

#### Scenario: templated route file materializes in the unit tier (routeFiles)

- **GIVEN** a `.test.yaml` whose `routeFiles` reference one route file containing one template
  (`direct:{{name}}` → `mock:{{name}}`) and two `templated_routes` instantiations with
  explicit route ids producing `direct:t1` and `direct:t2`
- **WHEN** the unit tier boots the document and sends one input to each of `direct:t1` and
  `direct:t2`
- **THEN** both sends complete through the materialized routes (arrival at `mock:t1` and
  `mock:t2`), where the per-file parse previously booted zero routes

#### Scenario: template and instantiation split across files materialize (routeFilesFromRoot)

- **GIVEN** a project with `Camel.toml` at its root, a `.test.yaml` declaring
  `routeFilesFromRoot: [routes/tpl.yaml, routes/inst.yaml]` where `routes/tpl.yaml` declares
  the template and `routes/inst.yaml` declares two instantiations of it (explicit route ids
  `t1`, `t2`)
- **WHEN** the unit tier loads the document
- **THEN** both materialized routes exist and accept sends — materialization is document-wide,
  not per-file

#### Scenario: instance materialization failure names file, template, and route id

- **GIVEN** a `.test.yaml` whose `routeFiles` reference a route file with a `Number`-typed
  template parameter and a `templated_routes` instantiation declaring an explicit
  `route_id: bad1` and a non-numeric value for that parameter
- **WHEN** the unit tier loads the document
- **THEN** the run exits 2 as a document error whose message names the route file, the
  template reference, and the explicit route id `bad1`, with the materialization failure
  naming the parameter, its declared type, and the offending value — no silent zero-route boot

#### Scenario: document env fixture resolves a typed template parameter (numeric and invalid)

- **GIVEN** two otherwise-identical documents (route file mirroring the
  `envtyped_route_docs.rs` typed-template shape: template with a `type: number` parameter
  `delay` consumed as the entire whole-node `delay: "{{delay}}"` value, instantiated through
  `templated_routes` with `delay: "${env:T_MS}"`), one declaring `env: { T_MS: "1" }` and one
  declaring `env: { T_MS: soon }`
- **WHEN** the unit tier loads each document
- **THEN** the numeric document materializes with the numeric delay (route exists and runs —
  resolution validated coercibility, whole-node substitution emitted the number), and the
  invalid document fails materialization reporting
  `parameter 'delay' declared type number but value 'soon' is not coercible` (lowercase
  `number`) — declared-type coercion at resolution, not the route typed probe

#### Scenario: template-free route file keeps today's routes, errors, and classes

- **GIVEN** a `.test.yaml` whose `routeFiles` reference a template-free route file (plain
  `routes:` list, optionally with `${env:NAME:-default}` placeholders), plus three single-fault
  documents: one referencing a missing file, one with an unresolved no-default placeholder,
  one with malformed YAML
- **WHEN** the unit tier loads each document
- **THEN** the template-free document's loaded routes execute exactly as before this
  requirement (same endpoints, same step behavior); the missing-file document exits 2 with
  today's `IO error: Failed to read metadata of <path>` wording; the unresolved-placeholder
  document exits 2 naming the variable with today's `Environment variable '<var>' not set
  (required by <path>)` wording; the malformed-YAML document exits 2 with today's
  `Route error: <parse message> (in <path>)` wording
