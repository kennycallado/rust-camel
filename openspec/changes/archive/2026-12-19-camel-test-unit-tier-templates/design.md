# Design: camel-test-unit-tier-templates

## Approach

Route the unit tier's file route-source forms through the same discovery two-pass
`camel run` and the scenario tier already use, then map discovery errors back into the
document-error string shape the unit tier reports today. One file changes:
`crates/camel-cli/src/commands/test/runner.rs` (`load_routes`), plus new runner tests.

## Audit (mission deliverable 1)

### Current unit-tier route loading — the defect

`load_routes` (`runner.rs:191-245`) resolves three route sources:

- `routeFilesFromRoot` → anchored at `find_camel_toml_root(doc_dir)` (strict `Camel.toml`
  walk; missing root = `TestDocError::NoProjectRoot`, exit 2).
- `routeFiles` → anchored at `doc_dir`.
- inline `routes` → re-serialized under a top-level `routes:` key and loaded through
  `camel_dsl::parse_routes_with_env`.

Both file forms call `camel_dsl::load_from_file_with_env(&full, lookup)` and wrap errors as
`format!("{}: {e}", full.display())`. That loader is a **per-file parse**
(`crates/camel-dsl/src/yaml.rs:2791`): tree-walk-first interpolation + typed probe + YAML
route parse. It never sees `templates:`/`templated_routes:` as materialization inputs, so a
route file with one template + two templated routes (and `routes: []`) loads **zero** routes
(`routes: []` is empty; the template sections are not materialization inputs on this seam).
Every input send to a `direct:{{name}}` endpoint then fails with `EndpointCreationFailed`
(no consumer) — or the document boots green while testing nothing, depending on the doc's
expects. The scenario tier doc comment pins this repro
(`scenario_tests.rs:910-920`: "the per-file parse yielded zero routes").

### The discovery API surface (`crates/camel-dsl/src/discovery.rs`)

- `discover_routes_with_threshold_security_and_env(patterns: &[String],
  stream_cache_threshold: usize, security_ctx: SecurityCompileContext,
  env_lookup: &dyn Fn(&str) -> Option<String>) -> Result<Vec<RouteDefinition>, DiscoveryError>`
  (`:338`). Doc: "Hermetic callers (the integration tier) inject their layered environment
  here; the process environment is never consulted through this entry" — ambient-never holds.
- Two-pass per document (`parse_document_routes`, `:875`): raw template-body scan preempts env
  resolution; YAML arm interpolates through `interpolate_for_parse` (`:643` —
  `interpolate_yaml_source_with_provenance`, tree-walk-first, comments never interpolate,
  substituted leaves keep string typing) with **provenance for the typed probe**
  (`env_int_probe::parse_with_probe`, quiet probe parse then one logging re-parse on failure,
  `:908-942`) — identical semantics to `load_from_file_with_env` (yaml.rs:2778-2790 doc:
  "the same tree-walk-first strategy as discovery's YAML arm"). `${env:X:-default}` inline
  defaults resolve inside the interpolation when the lookup returns `None`; JSON arm runs the
  same typed probe (envtyped-routes task 1.5). 16 MiB cap: `read_file_capped` (`:209`,
  `MAX_ROUTE_FILE_SIZE`).
- Templates + templated specs accumulate per file; pass 2 materializes and appends; duplicate
  route ids across regular+materialized routes error (`DuplicateRouteId`).
- Errors (`DiscoveryError`, `:36-128`, `#[non_exhaustive]`): `Io`, `Yaml`, `Json`, `Env`,
  `UnsupportedExtension`, `ReservedDocumentSuffix` (literal pattern naming a `.test.yaml`/
  `.job.yaml` — fail loud), `DuplicateRouteId`, `MaterializationFailed { path, TemplateError }`,
  `MaterializationFailures { failures: Vec<MaterializationFailure> }` (aggregate; each renders
  `"{path} (template '{ref}'): {error}"`, `:198-206`), `TemplateSpec`, plus glob/virtual-store
  variants unreachable for literal patterns.

### The model to follow — scenario tier

`boot_scenario.rs:258-264` calls the env-aware discovery entry with
`route_patterns(doc, root, doc_dir)` (`:310-364`: anchored paths, existence pre-check so a
missing file errors naming the file, reserved-suffix fail-loud, glob-metacharacter rejection
rc-rbde1) + `config.stream_caching.threshold` + `SecurityCompileContext` from config +
`&|name| discovery_env.lookup(name)`, then `map_discovery_error` (`:371-388`).

### Defaults parity for the unit tier

The unit tier boots `CamelContext::builder().build()` with **default** config
(`runner.rs:93-115`): no Camel.toml read for stream caching or security. Default config's
`stream_caching.threshold` is `camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD`
(128 KiB, `stream_cache.rs:6,22`), and there is no authenticator →
`SecurityCompileContext::default()`. Discovery's own fall-backs are exactly these two values
(`discovery.rs:916-917`, `:922`, `:990`), so passing them explicitly yields the same compile
the current `ctx.add_route_definition` path performs.

### Env seam parity

Unit tier lookup is `|name| doc.env.get(name).cloned()` (`runner.rs:198`): document `env:` map
first, inline `:-default` second (interpolation), ambient never (the hermetic entry never reads
process env). Typed parity: the discovery YAML arm applies the same provenance-based typed
probe, including document-env-supplied values (rc-93wct / env-int-placeholder-typing; canon
`mock-testkit` "LEAN tier resolves env placeholders…" requirement, `spec.md:1562-1577`,
already worded against `DiscoveryError::Env`).

### Template parameter typing vs the typed env probe

Template parameter values are NOT route positions. The typed env probe
(`env_int_probe`, route parse) coerces integer-typed ROUTE leaves only
(`template/yaml.rs:15-23`: "the typed-probe path … coerces integer placeholder leaves only
for the ROUTE parse"). After env interpolation, each template parameter is coerced to its
DECLARED type at materialization resolution time (`template/materializer.rs:70-86`:
`Number` → `parse_typed_number`, `Boolean` → `parse_typed_bool`; failure =
`TemplateError::InvalidParameter` naming the parameter, type, and value). So a document-env
value reaching a `Number`-typed parameter must be numeric or materialization fails naming the
parameter — regardless of the typed probe, which never sees parameter positions. The delta's
env scenario pins exactly this, mirroring the `envtyped_route_docs.rs` typed-template fixture
(`YAML_TYPED_TEMPLATE_DOC`, tests line 89-107): a `type: number` parameter `delay` consumed as
the entire whole-node `delay: "{{delay}}"` value, instantiated with `delay: "${env:T_MS}"`, in
two otherwise-identical documents (`T_MS: "1"` and `T_MS: soon`). Resolution validates
coercibility; whole-node substitution then emits the typed number. The invalid document's
diagnostic is `TemplateError::InvalidParameter`'s display: `parameter 'delay' declared type
number but value 'soon' is not coercible` (lowercase `number`, `template.rs:82`).

### Canon

- `openspec/specs/route-templates/spec.md` — materialization semantics (aggregate failure
  report `:60`, threshold reach `:36-42`), all scoped to discovery runs; tier-neutral.
- `openspec/specs/integration-tier/spec.md:1078` — "templated route file materializes"
  (scenario tier only).
- `openspec/specs/dsl/spec.md:414` — "templates materialize through the injected entry"
  (discovery's env entry).
- `openspec/specs/mock-testkit/spec.md:1562+` — the unit-tier (LEAN) requirement pins env
  interpolation + typed probe but says **nothing** about template materialization. Canon does
  NOT already require unit-tier materialization → **ADD-only delta** under `mock-testkit`
  (decision per mission order item 4). No existing scenario headers are modified.

### Docs

`docs/src/testing/camel-test.md` mentions `routeFiles` paths only as never-interpolated
identifier-scope facts (`:251`); it makes no claim about templates in route files → no docs
change (deliverable 5: audit-driven no-op).

### Inline routes form

The test-document schema rejects unknown fields at parse (`classify_yaml_error` →
`TestDocError::UnknownField`); `templates:` is not a `TestDocument` field, so templates cannot
arrive through inline `routes:`. Inline form stays on `parse_routes_with_env` unchanged.

## Fix mechanism

In `load_routes`, replace the two file-form arms:

1. Anchor each declared file exactly as today (`root.join(path)` / `doc_dir.join(path)`),
   keeping `NoProjectRoot` for `routeFilesFromRoot` without a Camel.toml ancestor.
2. Declared-order existence pre-check per file (mirror `boot_scenario.rs:336`): `fs::metadata`
   failure → the loader's exact io error (pinned below). The pre-check runs over ALL declared
   files, in declared order, BEFORE discovery parses anything — the boot tier's precedence
   (`route_patterns` checks every file's metadata first). Error-precedence contract: a missing
   declared file is reported before a sibling file's parse failure OR unresolved-env failure
   (env resolution happens inside discovery's parse pass, so it ranks below the pre-check).
   Today's per-file loader
   reported the earlier malformed file instead; the doubly-broken document is the one case
   whose winner changes, and it changes toward boot-tier parity. Every single-fault case keeps
   today's exact message.
3. Reject glob metacharacters BEFORE discovery, and require UTF-8 representability: convert
   each anchored path with `Path::to_str()` FIRST — a `None` is a document error naming the
   lossy display (discovery patterns are `&[String]`; never convert lossily). Then reject any
   string where `camel_dsl::discovery::pattern_is_literal` (public, checks all six
   metacharacters `* ? [ ] { }`) returns false. The unit test-document parser does NOT reject
   metacharacters in `routeFiles`/`routeFilesFromRoot` (the scenario tier has a load-time doc
   gate, rc-rbde1; the unit parser has no such gate), and discovery glob-interprets every
   pattern (`discovery.rs:670-689` — a literal metacharacter filename would silently load
   siblings, or nothing). Reject with a document error naming the ORIGINAL anchored spelling.
   This covers metacharacters in the declared filename AND any anchor directory component
   (e.g. `dir[1]/routes.yaml`). Rejected paths are never glob-converted.
   The reserved-suffix gate stays on the original declared path (discovery's own
   `ReservedDocumentSuffix` fires for literal patterns once metacharacter rejection upstream
   guarantees literalness).
   Diagnostic spelling rule: runner-rendered path fields (the pre-check io message, mapped
   variants' path components, and the known `Display` branches — `ReservedDocumentSuffix`,
   `UnsupportedExtension`) use the ORIGINAL anchored spelling: when the discovery path names
   one declared match, use that declaration's spelling; when multiple declarations produce the
   same discovery path (verified with glob 0.3.4: `./routes.yaml` and `routes.yaml` glob to
   the same path — distinct paths to the same file do NOT trigger this), use the FIRST
   declared spelling — documented fallback. DSL error PAYLOADS stay
   unchanged: text inside parser-generated diagnostics (e.g. a missing `source_file` script
   reference embedded by the loader, yaml.rs:2545-2562, 2654-2659) keeps the parser's own
   spelling — restoring the outer route path cannot restore a `/./` inside such a payload, and
   spelling changes INSIDE DSL-generated diagnostics are explicitly allowed.
4. Call `discover_routes_with_threshold_security_and_env(&patterns,
   DEFAULT_STREAM_CACHE_THRESHOLD, SecurityCompileContext::default(), lookup)` once per
   document — one call, so template/instantiation pairs spanning two files of the same form
   materialize document-wide (the boot tier accumulates templates across files; the per-file
   loader never could). Patterns from both forms never mix — the doc parser enforces
   single-source.
5. Map `DiscoveryError` into the runner's existing `String` shape, building each message from
   the variant's STRUCTURED FIELDS (not `Display`, whose aggregate omits fields). Pinned
   legacy strings — the mapping fn emits the FULL legacy string, self-prefixing `{path}: `
   (original spelling substituted) for single-file variants; the legacy
   `format!("{}: {e}", path)` wrapper is DELETED with the old per-file arms (the fn output
   is returned directly — never wrap a self-prefixed string). The full document-error
   strings are:
   - Missing file (pre-check): `{path}: IO error: Failed to read metadata of {path}: {io_err}`
     — loader `read_route_file_capped` (`camel-dsl/src/util.rs:15-20`) via `CamelError::Io`
     Display `IO error: {0}` (`camel-api/src/error.rs:334-335`), original path spelling
     (`root.join(path)` / `doc_dir.join(path)` display).
   - Unresolved env: `{path}: Route error: Environment variable '{var}' not set (required by
     {path})` — loader yaml.rs:2815-2818; `DiscoveryError::Env` carries the same words
     (discovery.rs:54-55). Map from fields to `{path}: Route error: Environment variable
     '{var_name}' not set (required by {path})`.
   - Malformed YAML: the `Yaml { path, error }` field already carries `CamelError`'s display
     prefix (discovery.rs:939-942 maps `e.to_string()` of the CamelError). For the
     `Route error: …` class, append ONLY the loader's suffix: `{path}: {error} (in {path})`
     where `{error}` = the full prefixed display and the trailing `{path}` is the ORIGINAL
     anchored spelling — the loader appends ` (in {path})` to `RouteError(msg)` only
     (yaml.rs:2819-2825). For any other parser error class (the loader's `other => Err(other)`
     arm), map to `{path}: {error}` unchanged — no suffix.
   - Oversize vs read failure: do NOT equate `Io` `InvalidData` with oversize — invalid UTF-8
     read failures also produce `InvalidData`. Distinguish by the source text: a source
     containing `exceeds max` is the cap diagnostic → `{path}: IO error: Route file \`{path}\`
     is {n} bytes, exceeds max 16777216 bytes` (source text is the loader's exact inner text,
     util.rs:21-28); any other `Io` source (read failure, UTF-8) → `{path}: IO error: Failed
     to read {path}: {source}` (util.rs:29-30 shape; the metadata-failure string never
     collides because the pre-check already handled metadata).
   - `MaterializationFailures { failures }`: build the multi-line report from fields — one
     line per `MaterializationFailure` as `{path} (template '{template_ref}'): {error}`, plus
     `, route '{route_id}'` inserted before the closing paren when `route_id` is `Some` (the
     aggregate `Display` omits `route_id`; the fields carry it, discovery.rs:190-205). No
     single-path prefix (the aggregate spans files).
   - `MaterializationFailed { path, source }` (single-template parse/coercion surface):
     `{path}: {source}` — template failures name template/route through the aggregate or the
     `TemplateError` text.
   - `TemplateSpec { path, error }` (duplicate template id, invalid template spec):
     `{path}: {error}`.
   - `DuplicateRouteId { path, route_id }`: `Duplicate route id '{route_id}' in {path}` —
     file + route id contract, NO template reference (the variant carries no template
     reference, discovery.rs:79-81).
   - `ReservedDocumentSuffix { path }` / `UnsupportedExtension { path, .. }` /
     `JsonRequiresExplicitPattern` (unreachable for literals) / glob/virtual-store variants
     (unreachable after metacharacter rejection) → their Display text, document-error class.
   - Any future variant (`#[non_exhaustive]`) → Display text via a catch-all arm.
6. Inline `routes:` arm and the no-source error stay unchanged (untouched code paths).

### Compatibility contract (testable)

"Compatibility" for template-free supported YAML means **unchanged executable routes** — the
same endpoints and step behavior after boot — and the same document-error classes and message
wording. It does NOT mean byte-identical `RouteDefinition` internals: discovery attaches
source hashes to routes and stages script watches through `ScriptWatchRegistry` accumulation
(`discovery.rs:788-807`) where the old loader registered watch deps directly per route
(`yaml.rs:2804-2824`) — an internal difference with no executable effect. The explicit
exceptions (degenerate inputs only, all aligning with the boot tier's literal-path classes):
- `.json` routeFiles entries: previously sent to the YAML loader (a JSON text that is also
  valid YAML could load; JSON-specific shapes failed); now always discovery's JSON arm
  (typed-probe parity included) — aligns with the scenario tier.
- `.txt`/unknown extensions: clean `UnsupportedExtension` document error instead of a YAML
  parse error.
- `routeFiles` naming a `.test.yaml`/`.job.yaml`: discovery's fail-loud `ReservedDocumentSuffix`
  error instead of a schema parse error. Both exit 2 naming the path.
- Rejected literal paths: a declared path containing glob metacharacters (e.g.
  `routes[1].yaml`) or not representable as UTF-8 is a document error naming the original
  anchored spelling — previously passed directly to the per-file loader (`Path::join` +
  `load_from_file_with_env`, runner.rs:206-221; never globbed): a metacharacter spelling that
  matched no file failed there as a missing-file error, and a non-UTF-8 path was lossily
  displayed.
- DSL-generated diagnostic payloads: spelling inside parser-generated text (e.g. a missing
  `source_file` script reference embedded by the loader, yaml.rs:2545-2562, 2654-2659) may
  follow the loader's own resolution — the unchanged-wording requirement does not extend
  inside such payloads; only runner-rendered path fields are pinned to the original anchored
  spelling.
- Doubly-broken documents (earlier file failing parse or env resolution AND later file
  missing): the missing file
  wins (declared-order existence pre-check; boot-tier precedence) where the per-file loader
  reported the earlier fault.
No existing camel-cli test pins any of these (audit of `runner_tests.rs`/`driver_tests.rs`:
error assertions are `contains(path)`-shaped — e.g. `missing_file_exits_two`
driver_tests.rs:689-698 pins only the path substring and exit 2; the LEAN env scenarios pin
variable naming and exit classes — all preserved by the mapping above).

## Affected crates

- `camel-cli` (commands::test): `runner.rs` `load_routes` file-form arms, error mapping, new
  runner tests. Driver/tier-derivation path (`runner.rs:959-982`) consumes the same
  `load_routes`, so tier derivation and execution stay consistent automatically.

## Architecture boundaries

Runtime / DSL / Components / Services / Languages / Functions untouched. `camel-dsl` is
consumed through its existing public discovery API; no camel-dsl change, no new public
surface anywhere. The change is contained in the camel-cli test command layer, respecting the
hexagonal boundary (CLI orchestrates; DSL owns parsing/materialization).

## Alternatives considered

- **Materialize in `load_from_file_with_env`** (teach the per-file loader the two-pass):
  rejected — duplicates discovery state machinery (template accumulators, cross-file duplicate
  detection) on a second seam and diverges from the boot tier's actual code path.
- **Call `discover_routes` and ignore errors**: rejected — ambient-env leak and lost
  path-annotated errors.
- **Teach scenario-tier-only**: not applicable; the scenario tier is already correct.

## Phases

Single phase (omitted per template): one coherent slice — fix + tests in `camel-cli`.
