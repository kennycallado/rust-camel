# Design: static-dir-placement-reject

## Probe: runtime-accepted, opaque, and denied positions

Authority: `crates/camel-dsl/src/route_ast.rs` (the boot-time route parser),
read in full; no serde aliases/`rename_all` on any route/step struct (only
enums :302/:1911/:3117/:3127), so mapping keys are exact snake_case.
The walk distinguishes THREE classes, per the parser contract:

1. **Declaration slots** — free-form maps the parser tolerates; a
   `static_dir`/`staticDir` key there boots green and the tree is collected.
2. **Opaque data** — subtrees typed `serde_json::Value` (or untagged-JSON
   fallbacks); the parser tolerates ANY key inside, so `static_dir` there is
   payload data: left untouched and NOT collected (no rejection).
3. **Denied positions** — `deny_unknown_fields` mappings and typed maps
   where the key (or its value type) fails load; compile rejects.

**Declaration slots and holder signatures** (checked on the mapping that
holds the free-form key; exact snake_case):

| Holder | Signature | Key | Value rule |
|---|---|---|---|
| `RouteDslRoute` :214 | `id`+`from` | `parameters` :218 | direct string |
| `ToStep` :674 | `to` (string; no `method`) | `parameters` :677 | direct string |
| `WireTapStep` :1199 | `wire_tap` | `parameters` :1202 | direct string |
| `EnrichStep` :1695 | `enrich` | `parameters` :1698 | direct string |
| `PollEnrichStep` :1705 | `poll_enrich` | `parameters` :1708 | direct string |
| `EnrichConfig` :1726 | `uri` | `parameters` :1733 | direct string |
| `RouteDslRestOperation` :1927 | `method` (no `name`; `path` is `#[serde(default)]` :1932) | `parameters` :1967 | string or list, nested OK |
| `RouteDslRestResponse` :1974 | parent key `response` | `headers` :1983 | string or list, nested OK |
| `RouteDslSecurityPolicy` :256 | parent key `security_policy` | `config` :268 | direct string |
| `MarshalStep` :1395 | sibling `marshal` | `config` :1397 | string or list, nested OK |
| `UnmarshalStep` :1406 | sibling `unmarshal` | `config` :1413 | string or list, nested OK |

String-map `parameters` values MUST be strings (`deserialize_string_parameters`
:72-100 rejects every non-string value :91-95) — a list-valued `static_dir`
in a string map is a type error at boot and is REJECTED at compile time;
each tree needs its own scalar entry. JSON-map slots
(`BTreeMap<String, serde_json::Value>`) tolerate any shape: string or
string-list values, at any nesting depth. Signature collisions resolved:
REST operation checked before `ToStep` (an operation has `to` :1939);
`method`+`name` = `BeanStepData` :3042-3047 (no parameters field) → denied;
`headers` scoped to the `response` parent because
`RouteDslPermissionContext.headers` :393 is a typed `Vec<String>`;
template-definition `parameters` is a `Vec` (:1811) — excluded (no
signature match); `path` on `RouteDslRest` :1864 lacks `method`.
REST load-time validation (`rest.rs`) does not police `parameters` names.

**Opaque-data positions** (parser tolerates any key; untouched, uncollected):

- `set_header.value` (sibling `key`, `Option<serde_json::Value>` :781-783)
  and `set_property.value` (sibling `name`, :806-808)
- `set_body`/`transform` with a `value` sibling (parses as `SetBodyConfig`,
  `deny_unknown_fields` :879-882): the `value` entry is opaque, every other
  entry is denied; non-object `Literal` values (arrays, scalars) PASS the
  lowering (`literal_value_source` :2441-2452 only rejects objects) →
  opaque subtrees
- `throw.data` (parent key `throw`, `Option<serde_json::Value>` :714)
- REST operation `request_schema` (:1958); REST response `schema` (:1980);
  `unmarshal.schema` (:1411)
- MCP tool `input_schema` (`RouteDslMcpTool` :198, `serde_json::Value`;
  lowering validates only `is_object()` — `validate_tool_input_schema`
  `mcp.rs:556-567`, "NO stricter grammar: any JSON object passes") → the
  whole schema subtree is opaque
- compiled JOB documents reach the same walk (`sources.rs:1013-1031`):
  `execute.send.body` (`JobBody::Json` for objects/arrays —
  `job_body_from_value` `commands/job/document.rs:376-382`),
  `execute.send.headers` (`HashMap<String, serde_json::Value>` :349) are
  payload → opaque (parent-key `send`), and the whole top-level `args:`
  subtree is opaque: `normalize_job_args`
  (`commands/job/document.rs:668-706`) reads its keys as ARGUMENT NAMES
  (identifier grammar :655-664, reserved-name check) with
  `{required/default/description/type}` declarations —
  `args: {static_dir: {default: www}}` is a valid argument named
  `static_dir`, not an asset position
- every nested position inside an opaque subtree stays opaque

**Denied positions** (compile rejects): document root (`RouteDslRoutesMapping`
:149-150), route direct fields, every step's direct fields (`RouteDslStep`
untagged enum :588; per-struct `deny_unknown_fields`), `RouteDslRest`
:1855, `RouteDslTemplate` :1807, `RouteDslTemplateParameter` :1819, MCP
(`mcp.rs`: `RouteDslMcp` :124, server :156, tools :193, resources :493 —
typed, no free-form maps outside `input_schema`), typed maps
(`HttpErrorMappingTable.codes`/`kinds` `BTreeMap<String,u16>`
:1901/:1904, `RouteDslPermissionContext.headers` `Vec<String>` :393), any
mapping nested inside a string-map `parameters` (non-string value = load
error), a list/mapping value in a string-map declaration slot, the
`set_body`/`transform` BARE OBJECT: a `Literal`-fallback object is never a
literal body — `literal_value_source` → `reject_bare_map`
(`yaml.rs:2441-2466`, used by both verbs, `yaml.rs:1270-1272` and the
`set_body` arm) rejects it with "unknown key(s) … in value-source mapping",
naming `static_dir` itself → boot fails because of the key → compile
rejects — and `RouteDslTemplatedRoute.parameters` (:1844): template
resolution rejects supplied parameters the template does not declare
(`TemplateError::UnknownParameter`, `resolve_params`,
`template/materializer.rs:42-56`) and the declaring template may live in
ANOTHER document (cross-file template references,
`discovery.rs:1831-1870`), so a per-document walk cannot verify
boot-validity → rejected fail-closed. This is a recorded over-rejection
boundary: the one legal corner (a template declaring a `static_dir`
parameter whose instance supplies it) compiles red though it would boot
green; template-body/instance-parameter asset collection is a separate
follow-up (bd, discovered-from rc-epx5i).

**Formal contract:** compile rejects a `static_dir`/`staticDir` key exactly
when the runtime parser would reject the document because of that key
(unknown field, non-string value in a string map, unknown key in a bare
`set_body`/`transform` value-source object, undeclared templated-route
parameter); it collects the key at declaration slots; it ignores it inside
opaque payload data. Two recorded boundaries: holder signatures approximate
struct identity locally (a coincidentally-shaped mapping the parser rejects
for unrelated reasons still fails boot on those unrelated fields), and the
templated-route slot is over-rejected fail-closed (above).

## Approach

Compile-side only (`crates/camel-cli/src/compile/policy.rs`), mirroring the
nested-`routeFiles` precedent (`forbidden_field` :104-116 +
`allow_route_sources` :105) and the existing context-tracking walk
(`collect_walk` :418-454, sticky `tls_context` via `is_asset_context`
:196-201). NOT accept-and-strip: the probe proves position-dependent
collection is implementable in the existing walk, so compile-time rejection
stands (order directive).

1. Add `STATIC_DIR_ASSET_CLASS: &str = "static directory"` (file pattern:
   `SQL_ASSET_CLASS` :161) and use it in `collected_field` :187.
2. Thread a position state through `collect_walk`: `Decl(StringMap)` /
   `Decl(JsonMap)` / `Opaque` / `Dsl` (default). Computed per entry when
   descending: the holder signatures above; parent-key tracking for
   `response`, `security_policy`, `throw`, job `send`, and job `args`
   values; the `set_body`/`transform` shape test (a mapping with a `value`
   sibling → Config rules; a bare object → Dsl; an array/scalar →
   Opaque); the `input_schema` sibling sig; `request_schema`/`schema`
   opaque in their parent contexts.
3. Key handling in the walk: at `Decl(StringMap)` collect ONLY a direct
   string (a list/mapping value is `UnsupportedAsset` naming the
   string-value rule); at `Decl(JsonMap)` collect string or string-list
   (`string_values` :459) at any depth; at `Opaque` skip silently; at
   `Dsl` return `CompileError::UnsupportedAsset` naming the authored key,
   the class, the denied POSITION, the permitted SHAPE ("declare
   static_dir inside a free-form `parameters`/`config` map"), AND a valid
   authoring example (`parameters:\n  static_dir: www` inside a route
   step) — the CLI test asserts BOTH the shape and the example explicitly.
   `checked` (:530: no `${...}`, no absolute path) applies at both
   declaration kinds; existing classes' (`cert`/`key`/`xslt`/`xsd`)
   behavior unchanged.
4. Tests (executable; exact table in tasks.md): policy.rs unit table over
   the three classes — collected paths; NO asset for opaque data
   (`set_header.value`, `set_body: {value: {static_dir: www}}`,
   `throw.data`, op `request_schema`, MCP tool `input_schema`, job
   `execute.send.body`/`headers`, job `args: {static_dir: {default: www}}`);
   `UnsupportedAsset` for a string-map list value, a bare
   `set_body`/`transform` object, a `templated_routes[].parameters`
   static_dir (denied — per-document template resolution impossible), and
   every other denied position; `compile_asset_test.rs` CLI tests —
   `compile_rejects_static_dir_at_denied_positions` (document-level
   `static_dir`, route-level `staticDir`, step-direct key; each asserts
   exit 2, no artifact, and stderr naming the authored key + asset class +
   structural location + permitted shape + a valid authoring example) and
   `compile_collects_static_dir_from_route_parameters_map`
   (green, asset entries equal the step-parameters shape). Migrate the two
   document-level fixtures (:670 string; :751 list → two steps, each with a
   scalar `static_dir` parameters entry) keeping deterministic-expansion,
   symlink fail-closed, and per-file dedupe assertions. `STATIC_ROUTE_DOC`
   roundtrip stays untouched; its stale "gathers it at any mapping level"
   doc comment (:293-299) is corrected to the placement-checked wording.

## Affected crates

- `camel-cli`: `compile/policy.rs` (walk + rejection), tests. No
  `camel-dsl` change required — the parser already enforces the denied set;
  compile rejects earlier (probe proves compile-time rejection possible).

## Architecture boundaries

DSL: unchanged (read-only probe). Compile (camel-cli): owns the placement
contract. Runtime/boot: unchanged — fail-closed behavior preserved, moved
from boot to compile. No API, manifest, or store-format changes.

## Spec disposition

`openspec/specs/cli-compile/spec.md` covers the collected matrix (embedding
requirement :113, static scenarios :421-425/:437-441 — placement-agnostic).
The delta is ONE `## ADDED Requirements` entry — new requirement "Static
directory declarations are placement-checked" with its scenarios; no
existing scenario headers touched; `skip_specs` not needed.

## Docs disposition

`crates/camel-cli/CONTEXT.md:209` already states the step-parameter shape.
The stale fail-late sentence at :220-223 ("a document-level `static_dir:`
key compiles into the store but is rejected at discovery ... fail-late")
is corrected to the compile-time rejection as an explicit documentation
task. ADR-0075 records the same limitation but ADRs are out of scope
(mission constraint); the bd issue carries the correction.
