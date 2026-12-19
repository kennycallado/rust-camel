# Tasks: camel-test-unit-tier-templates

All tasks land in one module group (single-phase change; design.md `## Phases` omitted).
Load-bearing context for every task: `openspec/changes/camel-test-unit-tier-templates/design.md`
(Fix mechanism steps 1-6, Template-parameter-typing section, Compatibility contract) and the
blessed delta `specs/mock-testkit/spec.md`. Build every diagnostic string from
`DiscoveryError` STRUCTURED FIELDS — never by parsing its Display text — and never add a
second `CamelError:` prefix (the r2 review finding).

## camel-cli commands::test

### Task 1.1: Route unit-tier file forms through discovery + legacy-shaped error mapping

**Files:**
- `crates/camel-cli/src/commands/test/runner.rs` (modified)
- `crates/camel-cli/src/commands/test/runner_tests.rs` (modified)

**Steps:**
1. In `load_routes` (runner.rs:191-245), replace the two file-form arms
   (`route_files_from_root`, `route_files`) with the shared discovery path; keep the inline
   `routes` arm and the no-source error byte-identical. Preserve `find_camel_toml_root` +
   `TestDocError::NoProjectRoot` for `route_files_from_root`.
2. Implement the path gates in `load_routes` in exactly this order per declared file:
   (a) anchor join (`root.join(path)` / `doc_dir.join(path)`, unchanged); (b)
   `Path::to_str()` — `None` → document error naming the lossy display (never convert
   lossily); (c) `camel_dsl::discovery::pattern_is_literal(&s)` — `false` → document error
   naming the original anchored spelling (REUSE the existing camel-dsl predicate; do not
   write a new metachar set); (d) `std::fs::metadata` pre-check in declared order —
   failure → the full error `{anchored}: IO error: Failed to read metadata of {anchored}:
   {e}` (outer wrapper + the loader's exact inner text, camel-dsl/src/util.rs:15-20, via
   `CamelError::Io`'s `IO error: {0}` prefix, camel-api/src/error.rs:334-335); collect all
   pre-checks before parsing (boot-tier
   precedence — the per-file metadata pass camel-integration-test's boot_scenario.rs:336
   runs, mirrored here).
3. Call `camel_dsl::discover_routes_with_threshold_security_and_env(&patterns,
   camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
   camel_dsl::SecurityCompileContext::default(), lookup)` ONCE per document (both forms never
   mix — single doc source). Reference BOTH defaults by name exactly as written; no numeric
   or struct literals. `lookup` stays `&|name| doc.env.get(name).cloned()`.
4. Add a private mapping fn in runner.rs:
   `fn map_discovery_error(err: DiscoveryError, original: &HashMap<String, String>) -> String`
   — it builds each string from the variant's fields (never `Display` re-parse) per design.md
   step 5. MECHANISM: for single-file variants (`Env`, `Yaml`, `Io`, `MaterializationFailed`,
   `TemplateSpec`) the fn emits the FULL legacy string, self-prefixing `{path}: ` from the
   variant's path with the original anchored spelling substituted — the file-form arm returns
   the fn output DIRECTLY (no `format!("{}: {e}", path)` wrap; that wrapper is deleted with
   the old arms). No-prefix exceptions: `MaterializationFailures` (multi-file multi-line),
   `DuplicateRouteId`, and the Display branches. The `original` map is keyed by the ACTUAL
   literal match string from the CLI's existing `glob` dependency (collected during the
   pre-check pass — run `glob::glob(&pattern)` per declared literal pattern and insert
   `match_string → original_declared_string`; do NOT canonicalize by stripping `./` — glob
   0.3.4 keeps `/./` but collapses a doubled separator `//`, so match-keyed lookup is the
   only faithful mapping); on key collision the FIRST declared spelling wins — insert only
   if absent — per the alias rule; on no match keep discovery's own spelling. Exact outputs
   (the table is the byte-exact compatibility pin):
   - `Env { path, var_name }` → `{path}: Route error: Environment variable '{var_name}' not
     set (required by {path})`
   - `Yaml { error, .. }` where `error` starts with `Route error: ` → `{path}: {error} (in
     {path})` — the full prefixed display, original spelling in BOTH path slots; any other
     prefix → `{path}: {error}` unchanged (no suffix, no added prefix)
   - `Io { path, source }` where the source text contains `exceeds max` → `{path}: IO error:
     Route file \`{path}\` is {n} bytes, exceeds max 16777216 bytes` (source text is already
     the loader's inner text); any other source → `{path}: IO error: Failed to read {path}:
     {source}`
   - `MaterializationFailures { failures }` → one line per `MaterializationFailure` built
     from fields: `{path} (template '{template_ref}'): {error}`, with `, route '{route_id}'`
     inserted before the closing paren when `route_id` is `Some`; joined with `\n`; NO
     `{path}: ` prefix (multi-file multi-line exception)
   - `MaterializationFailed { path, source }` → `{path}: {source}`;
     `TemplateSpec { path, error }` → `{path}: {error}`;
     `DuplicateRouteId { path, route_id }` → `Duplicate route id '{route_id}' in {path}`
     (no-prefix exception)
   - all remaining variants (`ReservedDocumentSuffix`, `UnsupportedExtension`,
     `JsonRequiresExplicitPattern`, glob/virtual-store, catch-all for the
     `#[non_exhaustive]` future) → their `Display` text (no added prefix), with the ORIGINAL
     anchored spelling substituted for the variant's path field via the same `original`
     lookup (design.md spelling rule covers the Display branches — `ReservedDocumentSuffix`,
     `UnsupportedExtension`)
5. Keep the 16 MiB cap behavior via discovery's own `read_file_capped` (already enforced
   inside discovery); do not re-implement the cap.

**Tests:** (runner_tests.rs; `DiscoveryError` variants are constructible from camel-cli
tests — enum-level `#[non_exhaustive]` restricts matching, not construction)
- `discovery_error_mapping_matches_legacy_strings`: table-driven — for each row
  (constructed `DiscoveryError` variant + original-spelling lookup + expected exact string)
  assert `map_discovery_error(...)` equals the expected string byte-for-byte (single-file
  variants carry their own `{path}: ` prefix — see the step-4 mechanism). Rows:
  `Env{path:"/d/r.yaml", var_name:"V"}` → `/d/r.yaml: Route error: Environment variable 'V'
  not set (required by /d/r.yaml)`; `Yaml{error:"Route error: bad step (at line 3)"}` →
  `/d/./r.yaml: Route error: bad step (at line 3) (in /d/./r.yaml)` with original
  `/d/./r.yaml` (prefix AND suffix use ORIGINAL spelling, body keeps discovery's);
  `Yaml{error:"Config error: x"}` → `/d/r.yaml: Config error: x` (no suffix);
  `Io` InvalidData source text `Route file \`/d/r.yaml\` is 16777217 bytes, exceeds max
  16777216 bytes` → `/d/r.yaml: IO error: Route file \`/d/r.yaml\` is 16777217 bytes,
  exceeds max 16777216 bytes` (original spelling in both slots);
  `Io` `Other` source `"is a directory"` → `/d/r.yaml: IO error: Failed to read /d/r.yaml:
  is a directory`; `MaterializationFailures` with two failures (one `route_id:
  Some("bad1")`, one `None`) → exactly the two-line report
  `/d/r.yaml (template 'direct-mock', route 'bad1'): parameter 'name' declared type number
  but value 'soon' is not coercible` + newline + `/d/r2.yaml (template 'direct-mock'):
  template not found: nope`; `DuplicateRouteId{path:"/d/r.yaml", route_id:"t1"}` →
  `Duplicate route id 't1' in /d/r.yaml`; `MaterializationFailed{path:"/d/r.yaml",
  source:TemplateError::MissingParameter("p")}` → `/d/r.yaml: missing required parameter: p`
  (template.rs:73-74 display is `missing required parameter: {0}` — colon, no quotes; assert
  equality); `TemplateSpec` → `/d/r.yaml: duplicate template id 'x'`;
  `ReservedDocumentSuffix{path:"/d/a.test.yaml"}` with original lookup
  `"/d/a.test.yaml" → "/d/./a.test.yaml"` (discovery's field is the NORMALIZED path; the
  original anchored spelling is what the doc declared) → the Display text carrying
  `/d/./a.test.yaml` (the Display-branch substitution clause).
- `missing_route_file_pre_check_exact_string`: temp dir, doc `routeFiles: [nope.yaml]`,
  call `load_routes` → `Err` equals
  `{doc_dir}/nope.yaml: IO error: Failed to read metadata of {doc_dir}/nope.yaml:` prefix +
  the os error text (assert the full loader-shaped prefix exactly, suffix via `starts_with`).
- `metachar_and_non_utf8_route_paths_rejected_name_original`: three docs declaring
  `routeFiles: ["routes[1].yaml"]`, `["a*b.yaml"]`, `["c?d.yaml"]` → each `load_routes` call
  returns `Err` naming the original anchored spelling and none invokes discovery (assert the
  message does NOT contain `Glob pattern error`). Non-UTF-8 (under `#[cfg(unix)]`): route
  entries are `Vec<String>` in the document schema, so the fixture instead gives `doc_dir`
  itself a non-UTF-8 component (create the parent dir via
  `std::os::unix::ffi::OsStrExt` raw bytes, keep the declared file name UTF-8) → the
  step-2(b) UTF-8 gate's `Err` (it fires BEFORE metadata — design order (a)→(b)) carries the
  LOSSY display of the anchored path (per design step 2(b)) and contains no `Glob pattern
  error`. Assert no `Failed to read metadata` prefix (that would mean the wrong gate
  fired).
- `path_spelling_substitution_uses_original_anchored_form`: temp dir with a malformed
  `sub/bad.yaml` declared as a SINGLE entry `["sub//bad.yaml"]` (glob 0.3.4 collapses the
  doubled separator, so discovery's path field is `…/sub/bad.yaml` while the declaration is
  `…/sub//bad.yaml`) → `Err` uses the ORIGINAL declared spelling in both the prefix and the
  `(in …)` suffix (`…/sub//bad.yaml` twice), and the parse body once.
- `alias_spelling_first_declared_wins`: doc `routeFiles: ["sub//bad.yaml", "sub/bad.yaml"]`
  against the same malformed existing file (both declared spellings produce the same glob
  match) → `Err` names the FIRST declared spelling (`…/sub//bad.yaml`) in both the prefix
  and the `(in …)` suffix, and never the collapsed `…/sub/bad.yaml`.

**Acceptance:**
- `cargo test -p camel-cli --lib commands::test` passes (existing suites included).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0; `cargo fmt --check --all`
  exits 0; `cargo xtask lint-unwrap` exits 0 (no new `unwrap`/`expect` outside the existing
  `// allow-unwrap` conventions).
- No string in runner.rs is derived by matching on `DiscoveryError` display text (reviewer
  checks the mapping fn matches variants, not substrings of `err.to_string()`).

- [x] 1.1

### Task 1.2: Boot-level materialization proofs (both path forms, two-file split, typed env)

**Files:**
- `crates/camel-cli/src/commands/test/driver_tests.rs` (modified)

**Steps:**
1. Mirror the existing driver_tests fixture mechanics (temp dir + `write` route/doc files +
   `run_tests(&[doc_path], &mut out, &mut err).await` + `summary.exit_code` assertions).
   Template grammar = the scenario-tier fixture shape (`scenario_tests.rs:933-953`):
   template `direct-mock` with parameter `name`, materializations `direct:t1`/`direct:t2` →
   `mock:t1`/`mock:t2`.
2. Write the four proof tests below. The route files carry ONLY `templates:` +
   `templated_routes:` (+ `routes: []` where a routes key is needed by the parser), so a
   zero-route regression makes every send fail (`EndpointCreationFailed` → doc error →
   exit 2) — a vacuous pass is impossible.
3. For the typed-env fixture use the `crates/camel-dsl/tests/envtyped_route_docs.rs:89-107`
   shape exactly PLUS a terminal producer and an explicit instance id: template
   `rc8-delay-tpl`, parameter `delay` with `type: number`, steps `delay: "{{delay}}"`
   (whole-node) then `to: "mock:delayed"`, instantiated with `route_id: typed-delay` and
   `delay: "${env:T_MS}"`. `delay`
   is a built-in EIP step (camel-core `step_compilers/core.rs:82-92`), NOT a component — the
   doc BOOTS in the unit runner. Prove BOTH halves for the numeric case: the
   `load_routes` seam (route id `typed-delay` present in the returned defs — discovery
   copies the INSTANCE route_id into the materialized route, discovery.rs:1189-1193 — delay
   step carries numeric 1)
   AND execution (driver run: input sends to `direct:start`, `expects` requires
   `mock:delayed`, `exit_code == 0`, PASS row `{doc_path}#delayed` in `out`).
   Driver output labels are normalized bare mock names (`document.rs:876-881`): PASS rows
   read `{doc_path}#t1` / `{doc_path}#t2` / `{doc_path}#delayed`, never `mock:t1`. Invalid
   fixtures (the `soon` doc and the `bad1` doc) get VALID `inputs` and `expects` so they
   reach route loading and fail there (not at doc parse).

**Tests:** (driver_tests.rs; stderr-line asserts compare the FIRST stderr line — the
driver prefixes document errors with the doc path, `test.rs:563-579`)
- `templated_route_file_materializes_route_files_form`: one route file with the template +
  two instantiations (explicit `route_id: t1` / `route_id: t2`), doc `routeFiles:
  [routes.yaml]`, `inputs` sending to `direct:t1` and `direct:t2`, `expects` requiring
  `mock:t1` and `mock:t2` arrivals → `summary.exit_code == 0`, no doc_error rows, and the
  exact PASS rows `PASS {doc_path}#t1` and `PASS {doc_path}#t2` present in `out`.
- `templated_route_split_files_materializes_route_files_from_root_form`: project root with
  `Camel.toml`; `routes/tpl.yaml` declares the template; `routes/inst.yaml` declares two
  instantiations of it; doc at `tests/x.test.yaml` with `routeFilesFromRoot:
  [routes/tpl.yaml, routes/inst.yaml]`; same inputs/expects as above → `exit_code == 0`,
  both materialized routes accept exchanges (PASS rows `{doc_path}#t1`/`{doc_path}#t2`),
  proving document-wide (cross-file) materialization; if materialization is per-file this
  exits 2 (unknown template ref) — the assertion must fail.
- `materialization_failure_bad_param_exits_two_naming_route_id`: `Number`-typed parameter,
  instantiation `route_id: bad1` with non-numeric value `soon`, VALID `inputs`/`expects` →
  `exit_code == 2` and the FIRST stderr line equals the complete document-prefixed
  diagnostic: `{doc_path}: {route_file} (template '{tpl_ref}', route 'bad1'): parameter
  'delay' declared type number but value 'soon' is not coercible` (file + template + explicit
  route id + parameter error — the Q2 diagnostic pin, asserted in full).
- `typed_env_param_numeric_materializes_and_soon_fails_full_diagnostic`: two
  otherwise-identical docs (`env: { T_MS: "1" }` / `env: { T_MS: soon }`), route file
  per the exact fixture above (instance `route_id: typed-delay`); numeric doc → `load_routes`
  returns one def with route id `typed-delay` whose delay step value is numeric 1, AND the
  driver run exits 0
  with the `{doc_path}#delayed` PASS row (exchange actually flows through the typed
  materialized route); `soon` doc → `exit_code == 2`, FIRST stderr line equals the complete
  document-prefixed diagnostic including `route 'typed-delay'` and the parameter error
  (`{doc_path}: {route_file} (template 'rc8-delay-tpl', route 'typed-delay'): parameter
  'delay' declared type number but value 'soon' is not coercible`).

**Acceptance:**
- All four tests are regression-sensitive by construction: the route files carry only
  `templates:`/`templated_routes`, so the pre-fix per-file loader boots zero routes and every
  send fails (`EndpointCreationFailed` → doc error → exit 2) — a vacuous PASS is impossible.
  They pass with the Task 1.1 implementation in place.
- `cargo test -p camel-cli --lib commands::test` passes; `cargo clippy -p camel-cli
  --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Compatibility pins + inline-routes negative pin + lanes

**Files:**
- `crates/camel-cli/src/commands/test/runner_tests.rs` (modified)
- `crates/camel-cli/src/commands/test/driver_tests.rs` (modified)

**Steps:**
1. Add the negative pin: a doc with inline `routes:` PLUS a `templates:` key must still be
   rejected at document parse (`TestDocError::UnknownField`), exit 2 — the inline form stays
   untouched (doc schema owns this; no code change expected).
2. Add the template-free executable-routes pin: a template-free route file (plain `routes:`
   with one `direct:start` → `mock:result` route and a `${env:N:-plain}` set_header value)
   loads through the new discovery path with the SAME route id, same step set, and the
   interpolated header value `plain` — asserted on the `load_routes` output (route id +
   step kind/value), proving the executable-routes compat contract at the seam.
3. Run the lanes: `cargo test -p camel-cli --lib commands::test` AND the camel-cli lane row
   `cargo test -p camel-cli --no-default-features --features flavor-regular,exec
   --no-fail-fast` from AGENTS.md `## COMPONENT LANES` (the runner touches camel-cli only;
   camel-dsl/camel-test are consumed, not modified — no other lane applies). Report both
   results; environmental `commands::job` failures are pre-existing only if they manifest.

**Tests:** (runner_tests.rs + driver_tests.rs; harness named per test)
- `inline_routes_with_templates_key_still_rejected_unknown_field` (driver harness:
  `run_tests`, doc yaml with both keys) → exit 2 with the existing lowercase message
  `unknown field in test document` (document_error.rs:81 display; assert that substring and
  exit code; no new error class).
- `json_route_file_loads_through_discovery_json_arm` (load seam: `load_routes`): doc
  `routeFiles: [r.json]`, `r.json` body
  `{"routes":[{"id":"json-int","from":"direct:start","steps":[{"throttle":{"max_requests":"${env:J:-2}","period_secs":1}}]}]}`
  with doc `env: { J: "3" }` → `Ok` defs with route id `json-int` and the JSON-arm typed
  probe applied (`max_requests` numeric 3) — pins the `.json` exception clause of the delta.
- `template_free_file_routes_unchanged_through_discovery`: TWO halves. Definition checks
  (load seam): loaded defs contain exactly route id `plain-route`, from `direct:start`, to
  `mock:result`, and the set_header step value `plain`. Execution (driver
  `run_tests`): fixture `expects: {mock:result: {count: 1}}` and an input to
  `direct:start` with an `expectReply` header assertion for `plain` → `exit_code == 0` and
  the exact rows `PASS {doc_path}#result` and `PASS {doc_path}#reply[0] direct:start` in
  `out` (the driver prints the verdict row, not the count — test.rs:724-740).
- `legacy_single_fault_errors_exact_first_stderr_line` (driver harness, THREE separate valid
  documents — valid `inputs`/`expects` so each reaches route loading): (a) missing file →
  exit 2, first stderr line `{doc_path}: {doc_dir}/nope.yaml: IO error: Failed to read
  metadata of {doc_dir}/nope.yaml: No such file or directory (os error 2)` (legacy
  `load_from_file_with_env` io text + the old `{path}: {e}` wrapper, runner.rs:206-221);
  (b) unresolved no-default `${env:MISSING_X}` → exit 2, first stderr line
  `{doc_path}: {doc_dir}/r.yaml: Route error: Environment variable 'MISSING_X' not set
  (required by {doc_dir}/r.yaml)`; (c) malformed YAML → exit 2, first stderr line
  `{doc_path}: {doc_dir}/r.yaml: Route error: {parser message} (in {doc_dir}/r.yaml)`.
  These are the byte-exact compat pins; adjust only the os-error/parser-message tails if the
  actual text differs (assert the pinned prefix + tail shape).
- `missing_declared_file_wins_over_earlier_faults` (load seam): doc A `routeFiles:
  [bad.yaml, gone.yaml]` where `bad.yaml` is malformed → `Err` names `gone.yaml` (not the
  parse error); doc B `routeFiles: [envhole.yaml, gone.yaml]` where `envhole.yaml` holds an
  unresolved no-default placeholder → `Err` names `gone.yaml` (pre-check outranks parse and
  env failures — the pinned precedence rule).
- `extension_and_reserved_suffix_exceptions_fail_loud_naming_path` (load seam): 
  `routeFiles: [x.txt]` with `x.txt` CREATED (an empty file — otherwise the metadata
  pre-check wins before discovery sees the extension) → `Err` equals the rendered text
  `Unsupported file extension 'txt' in {anchored}` (the Display text, not the variant
  name); `routeFiles: [a.test.yaml]` (a file that exists) → `Err` reserved-suffix document
  error naming the path; neither message contains a YAML parse error.

**Acceptance:**
- `cargo test -p camel-cli --lib commands::test` green; camel-cli lane row command exits 0
  (or any failure is demonstrated pre-existing on `commands::job` environmental grounds and
  reported in the park).
- `bash scripts/gates-local.sh` passes in the STAGE 4 sweep (recorded there, not per-task).

- [x] 1.3
