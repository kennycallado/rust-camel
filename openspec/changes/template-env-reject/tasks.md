# Tasks: template-env-reject

Single-phase change (no `## Phase N` grouping — see design.md, which has no
`## Phases` section). All cargo commands run with
`CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target` and
`TMPDIR=/home/shared/tmp` from the worktree root.

## camel-dsl/template (env_scan module)

### Task 1.1: Scanner grammar functions

**Files:**
- `crates/camel-dsl/src/template/env_scan.rs` (new)
- `crates/camel-dsl/src/template/mod.rs` (modified — add `pub mod env_scan;`)

**Steps:**
1. Create `env_scan.rs` with a module doc stating: read-only pre-pass-1 scan
   of raw template-body text; add a SYNC comment on the splice-grammar note
   pointing at `crates/camel-dsl/src/env_interpolation.rs:78` (ENV_RE) — the
   grammar is mirrored here because crate purity forbids the dependency
   (same pattern as the camel-lint mirror noted at the top of
   `env_interpolation.rs`).
2. Implement `pub(crate) fn find_unescaped_templated_env_token(body: &str) -> Option<(usize, String)>`:
   iterate every occurrence of the byte substring `{env:`; count the maximal
   run of `$` immediately before `{` (odd = unescaped); require immediately
   after `{env:` a name segment `[A-Za-z_][A-Za-z0-9_]*` (the env-name
   grammar) followed by the two bytes `{{`; return `Some((offset_of_dollar_run_start, token_spelling))`
   where `token_spelling` is the matched substring from the `$` run start
   through the first `{{` inclusive (e.g. `"${env:X_{{"`). Return `None`
   when any link fails (even run, non-matching name char before `{{`, no
   `{{`).
3. Implement `pub(crate) fn find_templated_env_token_any_parity(body: &str) -> Option<(usize, String)>`:
   identical but the `$`-run length is ignored while still REQUIRED — one or
   more dollars, odd or even (any parity); run 0 (bare `{env:`) is not a
   token. Used only in the YAML tagged band.
4. Unit tests in `#[cfg(test)] mod tests` in the same file covering, at
   minimum: the parity-based function across runs 0,1,2,3,4,5 (`None`,
   `Some`, `None`, `Some`, `None`, `Some`) with byte offsets pointing at
   the run start and the token spelling ending at the first `{{`; name
   segment boundaries (`X_` matches, `X-Y` does not, missing name does
   not); `{{` present vs absent; the any-parity variant accepting runs 1
   and 2 and rejecting run 0.

**Tests:** (executable spec — unit tests in `env_scan.rs`)
- `odd_runs_detected_with_byte_offsets`: setup — literal bodies covering
  runs 0–5 (`"{env:X_{{p}}"`, `"${env:X_{{p}}"`, `"$${env:X_{{p}}"`,
  `"$$$${env:X_{{p}}"`, `"a ${env:N_{{x}}}"`, five dollars); action — call
  `find_unescaped_templated_env_token`; assert — `Some` for runs 1/3/5 with
  the offset pointing at the run start and the token spelling ending at the
  first `{{`; `None` for runs 0/2/4.
- `any_parity_requires_at_least_one_dollar`: setup — `"${env:A_{{b}}"` and
  `"$${env:A_{{b}}"` and `"{env:A_{{b}}"`; action — call
  `find_templated_env_token_any_parity`; assert — `Some` for the first two
  (runs 1 and 2), `None` for run 0 (zero dollars is not a token).
- `name_segment_grammar`: setup — `"${env:X-Y{{p}}"`, `"${env:{{p}}}"`,
  `"${env:X_}"`; action — both functions; assert — all `None` (`-` breaks
  the name, missing name, no `{{`).

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo test -p camel-dsl --lib env_scan` exits 0 with the three new tests passing.
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo fmt --check --all` exits 0.
- No `unwrap()`/`expect()` outside tests (cargo xtask lint-unwrap stays green).
- (clippy -D warnings is deferred to Task 2.1: the crate-private scanner is unused until the seam wires it.)

- [x] 1.1

### Task 1.2: JSON raw-byte structure scanner

**Files:**
- `crates/camel-dsl/src/template/env_scan.rs` (modified — add JSON scanner)

**Steps:**
1. Implement `pub(crate) struct ScanOffense { pub template_id: String, pub location: String, pub offset: usize, pub token: String, pub tagged_band: bool }` (Debug, Clone).
2. Implement `pub(crate) struct JsonScanOutcome { pub offenses: Vec<ScanOffense>, pub scan_complete: bool }` where `scan_complete == false` means the scanner stopped at a non-spliceable fragment (miss class).
3. Implement `pub(crate) fn scan_raw_json(raw: &str) -> JsonScanOutcome`: a
   byte-level recursive-descent JSON structure scanner that
   - tracks objects/arrays/string keys/values; string values are recorded
     with their WIRE byte range (between the quotes) and their decoded form
     of the KEY path only (`\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`,
     `\uXXXX` handled byte-exactly);
   - when an UNQUOTED fragment matching the SPLICE GRAMMAR appears at ANY
     structural position — value positions (`"port": ${env:PORT:-8084}`),
     member positions (`{ ${env:EMPTY:-} "templates": [ ... ] }`), between a
     key and its colon (`"key" ${env:EMPTY:-}: "v"`), or any other
     unquoted spot — the skip grammar mirrors ENV_RE VERBATIM, lexically,
     including the lenient `[^}]*` escape alternative and the
     `${arg:NAME:-default}` form (pass 1's dispatch still rejects that
     form; the scanner only skips): skip exactly that span and continue;
   - STOPS at the first unquoted fragment that is not spliceable (e.g. the
     `$x` in `"$schema": ${env:Q}$x${env:Q}`): emit ONE
     `tracing::debug!(stopped_at = offset, "template env scan stopped at non-spliceable fragment; strings after it are not scanned (owner-accepted miss class)")`,
     set `scan_complete = false`, and return the offenses collected so far.
     THIS IS THE ONLY stop-emission site in the change — the discovery seam
     does not log a second event;
   - locates the root `templates` array; for each element records the
     decoded `id` string as template id and walks its `routes` value;
     inside `routes`, every string value is a scan candidate EXCEPT the
     `source` value of a mapping whose keys include `language` decoding to
     the exact string `"minijinja"` and a string `source` (field-scoped
     exemption mirroring `template/materializer.rs::is_minijinja_source`);
     mapping keys are never scanned; `templates[*].parameters` and
     `templated_routes` are never scanned;
   - candidates are scanned with `find_unescaped_templated_env_token` over
     their WIRE BYTES; each hit produces a `ScanOffense` with
     `location` = the path inside the template body
     (`routes[i]`, `routes[i].steps[j]`, `routes[i].steps[j].source`-style
     dotted segments, arrays indexed);
   - strict JSON that fails to scan structurally (e.g. garbage outside
     strings after spliceable skips) sets `scan_complete = false` and stops
     the same way (one `debug!`), returning offenses found before the stop.
4. Unit tests in the same file.

**Tests:** (executable spec — unit tests in `env_scan.rs`)
- `json_wire_byte_parity`: setup — raw JSON string
  `"{\"templates\": [{\"id\": \"t\", \"routes\": [{\"from\": \"\\u0024${env:X_{{p}}}\"}]}]}"`;
  action — `scan_raw_json`; assert — one offense (the wire has one literal
  `$`), `template_id == "t"`, `location == "routes[0].from"`, token starts
  at the wire `$`.
- `json_escaped_no_wire_dollar_not_offense`: setup — same shape with
  `"\\u0024{env:X_{{p}}}"`; action — `scan_raw_json`; assert — zero
  offenses, `scan_complete == true`.
- `json_spliceable_fragments_skipped`: setup — raw texts
  `"{\"port\": ${env:PORT:-8084}, \"templates\": [{\"id\": \"t\", \"routes\": [{\"from\": \"${env:X_{{p}}}\"}]}]}"`
  and `"{ ${env:EMPTY:-} \"templates\": [{\"id\": \"t\", \"routes\": [{\"from\": \"${env:X_{{p}}}\"}]}]}"`;
  action — `scan_raw_json`; assert — one offense each,
  `scan_complete == true` (fragments skipped at value and member positions).
- `json_stops_at_first_non_spliceable_fragment`: setup — raw text
  `"{\"$schema\": ${env:Q}$x${env:Q}, \"templates\": [{\"id\": \"t\", \"routes\": [{\"from\": \"${env:X_{{p}}}\"}]}]}"`
  with a tracing capture installed (the established subscriber-capture
  pattern of `discovery.rs`'s test module, `WarnMessageVisitor`-style);
  action — `scan_raw_json`; assert — zero offenses, `scan_complete == false`,
  and EXACTLY ONE captured `debug!` event matching the stop message (the
  outcome struct is the primary assertion; the count pins the single
  emission site).
- `json_minijinja_source_skipped_sibling_scanned`: setup — raw JSON with a
  template route step mapping `{"language": "minijinja", "source": "${env:X_{{p}} ok", "note": "${env:X_{{p}}}"}`;
  action — `scan_raw_json`; assert — exactly one offense whose `location`
  names the `note` field (e.g. `routes[0].steps[0].note`), none for
  `source`.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo test -p camel-dsl --lib env_scan` exits 0 (Tasks 1.1 + 1.2 tests).
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo fmt --check --all` exits 0.
- `scan_raw_json` never calls any env lookup and never rewrites its input (compile-time: `&str` in, no interior mutation).
- (clippy -D warnings deferred to Task 2.1, same reason as 1.1.)

- [x] 1.2

### Task 1.3: YAML decoded-tree walker

**Files:**
- `crates/camel-dsl/src/template/env_scan.rs` (modified — add YAML walker)

**Steps:**
1. Implement `pub(crate) struct YamlScanOutcome { pub offenses: Vec<ScanOffense>, pub parse_ok: bool }` where `parse_ok == false` means the raw tree could not be parsed (scan skipped, no guarantee claimed — owner ruling leaves that band unclaimed).
2. Implement `pub(crate) fn scan_raw_yaml(raw: &str) -> YamlScanOutcome`:
   - `serde_yml::from_str::<noyalib::compat::serde_yaml::Value>(raw)` (the
     compat alias used by `template/yaml.rs`); on parse failure return
     `YamlScanOutcome { offenses: vec![], parse_ok: false }`;
   - FIRST walk the whole document tree to detect any `Value::Tagged` node
     (the tagged/raw-splice band flag — pass 1 splices raw for the whole
     document when any tagged scalar exists); descend into Tagged inner
     values during detection;
   - THEN walk `templates[*]` (root mapping key `templates`): record each
     element's `id` string as template id, walk its `routes` value
     recursing mappings (by decoded key) and sequences, descending Tagged
     inners, scanning every decoded STRING scalar with the band-appropriate
     function — `find_unescaped_templated_env_token` normally,
     `find_templated_env_token_any_parity` when the band flag is set —
     building `location` EXACTLY like the JSON scanner (`routes[i]`,
     `routes[i].steps[j]`-style dotted segments, arrays indexed, over the
     decoded tree);
     skipping the `source` value of a `language == "minijinja"` +
     string-`source` mapping (field-scoped, siblings scanned); mapping keys
     never scanned; `parameters`/`templated_routes` never scanned;
   - band hits carry `tagged_band: true`; offsets are byte offsets into the
     DECODED scalar.
3. Unit tests in the same file.

**Tests:** (executable spec — unit tests in `env_scan.rs`)
- `yaml_decoded_scan_catches_escaped_spelling`: setup — raw YAML
  `"templates:\n  - id: t\n    routes:\n      - from: \"timer:${\\u0065nv:X_{{p}}}\""`;
  action — `scan_raw_yaml`; assert — one offense (decoded to `${env:X_{{p}}`),
  `parse_ok == true`, `tagged_band == false`.
- `yaml_tagged_document_sets_band_and_rejects_any_parity`: setup — raw YAML
  `"templates:\n  - id: t\n    routes:\n      - from: !custom \"timer:\\u0024${env:X_{{p}}}\""`;
  action — `scan_raw_yaml`; assert — one offense with
  `tagged_band == true` (wire-odd token caught by the any-parity rule).
- `yaml_minijinja_source_skipped_sibling_scanned`: setup — YAML template
  route step `- to:\n    language: minijinja\n    source: "${env:X_{{p}} ok"\n    note: "${env:X_{{p}}}"`;
  action — `scan_raw_yaml`; assert — one offense for the `note` sibling,
  none for `source`.
- `yaml_unparseable_raw_tree_skips`: setup — raw text `"templates: [unclosed"`;
  action — `scan_raw_yaml`; assert — `parse_ok == false`, zero offenses.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo test -p camel-dsl --lib env_scan` exits 0 (Tasks 1.1–1.3 tests).
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo fmt --check --all` exits 0.
- (clippy -D warnings deferred to Task 2.1, same reason as 1.1.)

- [x] 1.3

## camel-dsl/discovery (seam + acceptance tests)

### Task 2.1: Seam wiring and aggregate error construction

**Files:**
- `crates/camel-dsl/src/discovery.rs` (modified)

**Steps:**
1. Add a private helper `fn reject_offending_template_bodies(raw_content: &str, path_str: &str, ext: Option<&str>) -> Result<(), DiscoveryError>`:
   - `Some("yaml") | Some("yml")` → `template::env_scan::scan_raw_yaml`;
     `Some("json")` → `template::env_scan::scan_raw_json`; other exts →
     `Ok(())`.
   - JSON with `scan_complete == false`: keep whatever offenses were
     collected — NO log here (the scanner's stop event is the change's only
     emission; owner ruling round-3 fix 1).
   - YAML with `parse_ok == false`: return `Ok(())` (scan skipped).
   - Map every `ScanOffense` to a `MaterializationFailure { path:
     path_str.to_string(), template_ref: offense.template_id.clone(),
     route_id: None, error: TemplateError::InvalidBody(message) }` —
     message format, normal band:
     `"template '{id}' {location}: unsupported unescaped env token '{token}' with a templated name — resolving templated env names is not supported at load time"`;
     tagged band:
     `"template '{id}' {location}: tagged scalar: escape parity not evaluated; remove the tag or the token (token '{token}')"`;
   - any offenses → `Err(DiscoveryError::MaterializationFailures { failures })`.
2. Call the helper in `parse_document_routes` immediately BEFORE the
   `interpolate_for_parse` call (`discovery.rs:833`), passing
   `raw_content`, `path_str`, `ext`; propagate its `Err` with `?` before
   pass 1 runs.
3. Add `use crate::template::env_scan;` to the imports.

**Tests:** (executable spec — covered by the discovery tests of Tasks 2.2/2.3; none new here)

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo test -p camel-dsl --lib` exits 0 (existing suite stays green — the wiring must not reject any document the blessed spec says to accept).
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo fmt --check --all` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0 (first clippy checkpoint — the scanner is now wired and no longer dead code).

- [x] 2.1

### Task 2.2: Discovery acceptance tests — core scenarios

**Files:**
- `crates/camel-dsl/src/discovery.rs` (modified — `#[cfg(test)] mod tests`)

**Steps:**
1. Add the following tests to the in-module test suite, using the
   established `tempfile::tempdir()` + `fs::write` +
   `discover_routes(&[pattern])` pattern; injected-lookup tests use
   `discover_routes_with_threshold_security_and_env(&[pattern],
   camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD,
   SecurityCompileContext::default(), &lookup)`; every fixture document is a
   full route document: `routes: []`, a `templates` section with the cited
   body, and a `templated_routes` entry
   (`route_template_ref: <id>`, `parameters: {p: svc}`) whenever the test
   instantiates. JSON fixtures mirror `{"routes": [], "templates": [...],
   "templated_routes": [...]}`.
2. Test list (names and exact assertions; design.md §Tests is the source):
   - `yaml_template_unescaped_templated_env_rejected` — template `tpl-a`,
     route `from: "timer:${env:X_{{p}}}"`, instance `p: svc` →
     `Err(DiscoveryError::MaterializationFailures)`; exactly one failure;
     `failure.template_ref == "tpl-a"`; `failure.path` == the file path;
     `failure.route_id.is_none()`; `failure.error` matches
     `TemplateError::InvalidBody(ref m)` with `m` containing
     `"routes[0]"` and `"${env:X_{{"`.
   - `json_template_unescaped_templated_env_rejected` — same fixture in
     JSON, template `tpl-j` → same aggregate shape with
     `template_ref == "tpl-j"`.
   - `json_dollar_parity_is_source_bytes` — JSON template body
     `"\u0024${env:X_{{p}}}"` (write the backslash-u escape literally in
     the fixture file) → rejected; and `"\u0024{env:X_{{p}}}"` →
     `discover_routes` returns `Ok`.
   - `even_dollar_runs_pass_unchanged` — untagged YAML document, template
     body `from: "timer:$${env:X_{{p}}}"` instance `p: svc` → `Ok`, exactly
     one route, `routes[0].from_uri() == "timer:${env:X_svc}"`; second
     document `from: "timer:$$$${env:X_{{p}}}"` → `Ok`,
     `from_uri() == "timer:$${env:X_svc}"`.
   - `plain_env_token_without_mustache_keeps_behavior` — template body
     `from: "timer:${env:OK}"`, injected lookup `OK -> "svc"` → `Ok`,
     `from_uri() == "timer:svc"`.
   - `minijinja_source_exempt_sibling_in_same_mapping_not` — YAML template
     route using the recognized step shape `- script:` with mapping
     `{language: minijinja, source: "clean {{p}} ok", note: "${env:X_{{p}}}"}``
     (the existing `script:` expression-object shape of
     `tests/route_template_parity.rs::minijinja_templated_route_compiles_with_literal_source`;
     `ToStep.to` requires a string and cannot carry this mapping) →
     rejected, the single failure's message contains `note`; companion
     document with the token only in `source` → `Ok`.
   - `rejection_is_aggregate_not_env` — assert
     `matches!(err, DiscoveryError::MaterializationFailures { .. })`;
     `err.class() == "materialization_failures"`; the nested failure error
     matches `TemplateError::InvalidBody`; negative assert
     `!matches!(err, DiscoveryError::Env { .. })`.
   - `plain_route_document_not_rejected` — YAML and JSON documents with
     `routes: [{from: "timer:${env:X_{{p}}}"}]` and NO templates section →
     both return `Ok` (count of routes is whatever today's loader yields —
     assert only `Ok`, per the blessed scope boundary).
   - `one_failure_per_offending_string` — one template body string
     containing the token twice → exactly one failure; a second offending
     string in another route → exactly two failures, both
     `MaterializationFailures` entries. Every instantiating fixture in this
     task declares `p: svc` on its `templated_routes` entry.
3. Run the targeted suite.

**Tests:** (the nine tests above ARE the deliverable; each is a named
`#[test]` fn in `discovery.rs`'s test module exercised by
`CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo test -p camel-dsl --lib discovery::tests`)

**Acceptance:**
- All nine tests pass; `cargo test -p camel-dsl --lib` green (no existing-test regressions).
- `cargo fmt --check --all` and `cargo clippy -p camel-dsl --all-targets -- -D warnings` exit 0.
- Tests contain no `thread::sleep` (`cargo xtask lint-test-sleep` exits 0) and mutate no process env vars (`cargo xtask lint-no-env-mutation-unguarded` exits 0).

- [x] 2.2

### Task 2.3: Discovery acceptance tests — ruling fixtures

**Files:**
- `crates/camel-dsl/src/discovery.rs` (modified — `#[cfg(test)] mod tests`)

**Steps:**
1. Add the five remaining tests (design.md §Tests 10–14):
   - `splice_compatible_json_mixed_document_rejected` — JSON with the
     numeric env position in a top-level `rest` block BEFORE `templates`:
     `"rest": [ { "host": "0.0.0.0", "port": ${env:PORT:-8084} } ]`
     (`RouteDslRest.port` is `u16` — a real numeric leaf the splice repairs,
     `route_ast.rs:1813-1819`) beside a template URI
     `from: "${env:X_{{p}}}"` in `templates` →
     `Err(MaterializationFailures)` naming the template and file.
   - `json_spliceable_member_position_fragment_still_scanned` — raw JSON
     `{ ${env:EMPTY:-} "templates": [ { "id": "tpl-e", "routes": [ {
     "from": "timer:${env:X_{{p}}}" } ] } ], "templated_routes": [ {
     "route_template_ref": "tpl-e", "parameters": { "p": "svc" } } ] }`
     with injected lookup leaving `EMPTY` unset →
     `Err(MaterializationFailures)` (the splice erases the member-position
     fragment at load today).
   - `yaml_escaped_env_spelling_rejected_marker_independent` —
     `from: "timer:${\u0065nv:X_{{p}}}"` (the `\u0065` escape written
     literally in the YAML double-quoted scalar) → rejected; the identical
     document plus an unrelated comment line containing `{env:` → same
     rejection (both variants asserted in the one test).
   - `yaml_tagged_scalar_rejects_any_parity` —
     `from: !custom "timer:\u0024${env:X_{{p}}}"` →
     `Err(MaterializationFailures)`, single failure message contains
     `"tagged scalar: escape parity not evaluated"` and `"${env:X_{{"`.
   - `json_miss_class_after_first_non_spliceable_fragment` — BOTH orders
     with the top-level `"$schema"` member (the root's recognized field,
     `route_ast.rs:149-163`) whose value is the unquoted
     `${env:Q}$x${env:Q}` fragments, injected lookup `Q -> "\""`, template
     `tpl-m` with route `from: "timer:${env:X_{{p}}}"` and instance `p: svc`:
     order A (`$schema` member first, `templates` after) → `Ok`, exactly one
     route, `from_uri() == "timer:${env:X_svc}"` (miss class, pinned to this
     fixture); order B (`templates` first) →
     `Err(MaterializationFailures)` with `template_ref == "tpl-m"`
     (guarantee half). No load-failure assertion beyond these exact cases.
2. Run the full targeted suite plus the whole lib suite.

**Tests:** (the five tests above ARE the deliverable; exercised by
`CARGO_TARGET_DIR=/home/shared/tmp/template-env-reject/target cargo test -p camel-dsl --lib discovery::tests`)

**Acceptance:**
- All five tests pass; full `cargo test -p camel-dsl` exits 0 (blessed criterion (f): existing discovery and template tests stay green).
- `cargo fmt --check --all`, `cargo clippy -p camel-dsl --all-targets -- -D warnings`, `cargo xtask lint-unwrap`, `cargo xtask lint-test-sleep`, `cargo xtask lint-no-env-mutation-unguarded` all exit 0.
- Single stop-emission site verified by grep, exit 1-on-missing:
  `grep -c "template env scan stopped at non-spliceable fragment" crates/camel-dsl/src/template/env_scan.rs` >= 1 and
  `grep -c "template env scan stopped" crates/camel-dsl/src/discovery.rs` == 0 (no second site).

- [x] 2.3
