# Tasks: static-dir-placement-reject

Single phase (ruling Q2). Crate scope: `camel-cli` ONLY — any `src/` edit
outside `crates/camel-cli` is a STOP-and-escalate condition. Contract
reading per ruling: design.md "Two recorded boundaries" governs over the
word "exactly" — the templated-route slot rejects even declared parameters.
Spec text is frozen at hash
`69cf00e5e02708e2fd3844370f9b3dcfe3331274d26fe64a1cf1fd621f16abd5`; no
task edits `specs/` or `design.md`.

## camel-cli

### Task 1.1: Placement-aware collection walk with compile-time rejection

**Files:**
- `crates/camel-cli/src/compile/policy.rs` (modified)
- `crates/camel-cli/src/compile/policy/tests.rs` (new — unit table moves
  out of the inline `mod tests` so policy.rs stays under the 1k-line
  review bar)

**Steps:**
1. Add `pub(crate) const STATIC_DIR_ASSET_CLASS: &str = "static directory";`
   next to `SQL_ASSET_CLASS` (~:161). REMOVE the static arm from
   `collected_field` (:187) — step 4's interception owns static handling,
   so the arm would be unreachable dead code — and update the two stale
   doc comments: the module doc's collected list (:32) now reads
   "placement-checked `static_dir`/`staticDir` trees", and
   `collected_field`'s doc (:94-99) drops `static_dir` from its class
   list. Other classes' behavior unchanged.
1b. Move the existing inline `#[cfg(test)] mod tests` block (:691-804)
   verbatim into the new child module file
   `crates/camel-cli/src/compile/policy/tests.rs`
   (`#[cfg(test)] mod tests;` declaration in policy.rs, `use super::*;`
   at the top of tests.rs) — byte-identical move, no test edits.
2. Add a position state enum `StaticPos { Dsl, DeclStringMap, DeclJsonMap,
   Opaque }` (private, module-local) and a deny-site word, threaded as TWO
   new parameters through `collect_walk` (:418-454) alongside
   `tls_context`: `pos: StaticPos` and `deny_site: &'static str`. The
   root call at :412 passes `(StaticPos::Dsl, "document level")`. The
   deny-site word is what the rejection message names as the denied
   position; it is resolved deterministically (rules in steps 3-4), never
   invented at the error site.
3. Compute the descent position per mapping entry in the `Mapping` arm,
   consulting the entry key, the entry value shape, and the current
   mapping's sibling keys (collect them once per mapping into a
   `Vec<&str>` via `map.keys().filter_map(|k| k.as_str())`; `Mapping::get`
   with a `&str` index is the established shim pattern,
   `compile/manifest.rs:540`):
   - entry `parameters` with a Mapping value: `DeclJsonMap` when siblings
     contain `method` and NOT `name` (`RouteDslRestOperation` :1927, `path`
     is `#[serde(default)]` :1932); `DeclStringMap` when siblings contain
     (`id` AND `from`) | `to` (string value) | `wire_tap` | `enrich` |
     `poll_enrich` | `uri`; `Dsl` with deny-site
     `"templated route parameters"` when siblings contain
     `route_template_ref` (:1838 — the instance mapping; template
     resolution rejects undeclared instance parameters,
     `materializer.rs:42-56`); otherwise `Dsl` (covers the
     template-definition `parameters` Vec :1811 and every unknown holder).
   - entry `headers` with a Mapping value while inside a `response`
     parent: `DeclJsonMap` (`RouteDslRestResponse.headers` :1983). Never
     key-name-global (`RouteDslPermissionContext.headers` is
     `Vec<String>` :393).
   - entry `config` with a Mapping value: `DeclStringMap` when the current
     mapping was entered as a `security_policy` value (:268);
     `DeclJsonMap` when siblings contain `marshal` (:1397) or `unmarshal`
     (:1413).
   - parent-key tracking: entering the value of `response` arms
     `headers`→`DeclJsonMap` / `schema`→`Opaque` for the next level;
     entering the value of `security_policy` arms `config`; entering the
     value of `throw` arms `data`→`Opaque`; entering the value of `send`
     arms `body`/`headers`→`Opaque`; entering the value of `args` makes
     the whole subtree `Opaque`.
   - OPAQUE STICKINESS: when the incoming position is `Opaque`, every
     descent below it stays `Opaque` for static handling regardless of
     holder/parent keys — holder signatures and parent-key arming are
     computed only from `Dsl`/`Decl` states, so a nested
     `{x: {to: 'log:y', parameters: {static_dir: w}}}` inside an opaque
     value is never reclassified as a declaration (payload stays payload).
   - sibling sigs for opaque values: `value` next to `key`
     (`set_header.value` :781-783) or next to `name`
     (`set_property.value` :806-808) → `Opaque`; `request_schema` →
     `Opaque`; `schema` inside an `unmarshal` sibling context → `Opaque`;
     `input_schema` → `Opaque` (`mcp.rs:556-567`: any JSON object passes).
   - `set_body`/`transform` shape test when descending into those values:
     a Mapping WITH a `value` sibling → `value` entry `Opaque`, every
     other entry `Dsl`; a Mapping WITHOUT `value` → the whole mapping is
     `Dsl` (bare value-source object, `reject_bare_map` `yaml.rs:2441-2466`);
     a Sequence or scalar → `Opaque` (non-object literals pass the
     lowering, `yaml.rs:2447-2449`).
   - deny-site words for descended values (reset to `""` on every descent
     unless a rule here applies): descending into a bare
     `set_body`/`transform` object sets the subtree's deny-site to
     `"set_body value-source object"` / `"transform value-source object"`;
     descending into the ELEMENTS of a `steps` sequence sets the direct
     element mappings' deny-site to `"step field"` (deeper descents reset
     to `""`); descending into a DECLARATION-map value (`DeclStringMap` /
     `DeclJsonMap`) KEEPS the parent mapping's resolved location word —
     recompute it for the parent mapping by the same priority (parent
     deny-site if non-empty; `id` AND `from` siblings →
     `"route field"`; else `"non-free-form mapping"` — the SAME
     fallback the parent resolution uses, never `""`) and thread THAT
     as the deny-site for the declaration map's entries, so a type
     error inside the map names the same location the parent would
     (`security_policy.config` entries therefore report
     `non-free-form mapping`); every other descent resets to `""`.
4. Key handling at the top of the entry loop, BEFORE the existing
   `collected_field` check, only when
   `key == "static_dir" || key == "staticDir"`:
   - `StaticPos::Opaque` → skip this entry for static handling (continue
     normal walk; no collection, no rejection).
   - `StaticPos::DeclStringMap` → require `val.as_str()`; collect ONE
     `AssetRef` via `checked(key, STATIC_DIR_ASSET_CLASS, s, site,
     SubstitutionContext::Literal)`; a list/mapping/scalar value returns
     `Err(CompileError::UnsupportedAsset)` built by
     `denied_static_message` with the threaded deny-site word of THIS
     map (set at declaration-map entry — see the deny-site rules), the
     string-value rule (`a string-valued parameters map takes a single
     path string — declare each tree in its own parameters entry`),
     the permitted shape phrase (`free-form parameters map`), and the
     example (`static_dir: www`) — the same parts as the Dsl message,
     with the string rule inserted after the position word.
   - `StaticPos::DeclJsonMap` → collect via `string_values(key,
     STATIC_DIR_ASSET_CLASS, val)?` and pass EACH returned string through
     `checked(key, STATIC_DIR_ASSET_CLASS, s, site,
     SubstitutionContext::Literal)` before pushing (a nested mapping
     value is rejected by `string_values`' fail-closed arm; an absolute
     path or a dynamic placeholder is rejected by
     `checked` (`${` detection — same rules as every other slot) — same rules as every other slot).
   - `StaticPos::Dsl` → return
     `Err(CompileError::UnsupportedAsset)` built by a helper
     `fn denied_static_message(key: &str, position: &str) -> String` (so
     unit tests assert it once). The position word is, in priority order:
     the threaded `deny_site` when non-empty; else `"route field"` when
     the current mapping has `id` AND `from` siblings; else
     `"non-free-form mapping"`. The message names, in order: the authored
     key in single quotes — the message begins with
     `field 'static_dir' (static directory):` and continues with the
     position word, the shape phrase, and the example),
     the class `static directory`, the denied position word, the permitted
     shape phrase `free-form parameters map` (declare static_dir inside a
     free-form parameters map — a route's, a to/wire_tap/enrich/
     poll_enrich step's, an enrich full config's, a REST operation's, a
     REST response's headers, or a security_policy/marshal/unmarshal
     config), and the example (`parameters:\n  static_dir: www`).
   - Descent of the entry VALUE uses the computed position and deny-site;
     entries inside a `DeclStringMap` value descend as `Dsl` with the
     deny-site reset (a nested mapping under a string-map entry is a load
     error at boot); entries inside a `DeclJsonMap` value descend as
     `DeclJsonMap` (recursively tolerated).
5. Keep the `tls_context` threading untouched; `cert`/`key`/`client_ca`
   gating, `xslt`/`xsd` collection, URI/operand collection, and both
   reject-half walks (`walk`, `forbidden_field`) keep their current
   behavior — `static_dir` is not in `forbidden_field`, so the reject
   half stays silent and the rejection surfaces from collection as
   `SourceError::Policy` (compile exit 2).

**Tests:** (unit table in `mod tests` of policy.rs; every case calls
`collect_document_assets("app.yaml", doc)` unless stated; commands:
`cargo test -p camel-cli --lib compile::` and
`cargo test -p camel-cli --lib compile::policy`)
- `static_collected_from_every_declared_slot`: nine sub-docs — route
  `parameters`; `to` step `parameters`; `wire_tap` step `parameters`;
  `enrich` step `parameters`; `poll_enrich` step `parameters`;
  `enrich: {uri: x, parameters: {static_dir: w}}`; REST operation
  `parameters` (string AND list AND nested `{a: {static_dir: w}}`); REST
  response `headers`; `marshal`/`unmarshal` `config` (string and list) →
  assert the expected `AssetRef` count, class ==
  `STATIC_DIR_ASSET_CLASS`, and declared path for each.
- `static_collected_from_security_policy_config_string`:
  `security_policy: {config: {static_dir: w}}` → exactly one ref; and the
  same doc with a list value → `UnsupportedAsset` naming the string rule
  AND the `non-free-form mapping` position (the declaration-map fallback
  word).
- `static_skipped_in_every_opaque_position`: twelve sub-docs —
  `set_header: {key: k, value: {static_dir: w}}`;
  `set_property: {name: n, value: {static_dir: w}}`;
  `set_body: {value: {static_dir: w}}`; `set_body: [{static_dir: w}]`;
  `transform: {value: {static_dir: w}}`; `throw: {code: c, data:
  {static_dir: w}}`; REST op `request_schema: {static_dir: w}`; REST
  response `schema: {static_dir: w}`; `unmarshal: {unmarshal: j, schema:
  {static_dir: w}}`; MCP tool `input_schema: {static_dir: w}`; job
  `execute: {send: {to: t, body: {static_dir: w}}}`; job
  `execute: {send: {to: t, headers: {static_dir: w}}}` → each asserts
  `refs.is_empty()` and `Ok(())`.
- `static_stays_opaque_through_nested_declarations` (stickiness
  regression): `set_header: {key: k, value: {x: {to: 'log:y',
  parameters: {static_dir: w}}}}` — a full declaration-shaped mapping
  nested inside an opaque value → `Ok(())` and `refs.is_empty()` (the
  inner `parameters` map is payload, never reclassified).
- `static_json_slot_paths_pass_checked`: REST op `parameters` with
  `static_dir: /abs/www` → `UnsupportedAsset` containing `absolute path`;
  `marshal: "j", config: {static_dir: "${env:TREE}"}` →
  `UnsupportedAsset` containing `dynamic placeholder`.
- `static_skipped_for_job_argument_name`: job doc with
  `args:\n  static_dir:\n    default: www` → `Ok(())` and
  `refs.is_empty()`.
- `static_rejected_at_every_denied_position`: sub-docs — document-level
  `static_dir: www`; route-level `staticDir: www` beside `id`/`from`;
  step-level `to: log:x` + sibling `static_dir: www`; bare
  `set_body: {static_dir: www}`; bare `transform: {static_dir: www}`;
  `tls: {static_dir: www}`; `rest: {path: /api, operations: [],
  static_dir: w}` (direct field of the `RouteDslRest` mapping,
  :1855-1890 real shape); `templates: [{id: t, parameters:
  [{name: n}], static_dir: w}]` (direct field of the template
  definition); MCP tool with an unknown sibling
  (`tools: [{name: t, input_schema: {type: object}, static_dir: w}]` →
  the tool mapping denies `static_dir`); templated route
  `templated_routes: [{route_template_ref: t, parameters: {static_dir:
  w}}]` → message contains `templated route parameters`; rest block
  `http_error_mapping: {codes: {a: 1}, kinds: {b: 2}, static_dir: w}`
  (typed mapping denies the key); `security_policy: {permission:
  {required: true, context: {headers: {static_dir: w}}}}` (typed
  `Vec<String>` headers, :393); route `parameters: {a: {static_dir: w}}`
  (a mapping nested inside a string-map entry is a load error at boot) →
  each sub-doc asserts `Err(CompileError::UnsupportedAsset)` with the
  authored key named in the message.
- `static_denied_message_names_key_class_shape_example`: one doc-level
  rejection → assert the message contains, in separate assertions:
  `'static_dir'`, `static directory`, `document level`, `parameters`,
  and `static_dir: www`.
- `static_string_map_list_value_rejected` (scenario-verbatim shape): a
  `to` step with `parameters: {static_dir: [a, b]}` → `UnsupportedAsset`
  containing `single path string`; plus a route-level
  `parameters: {static_dir: [a, b]}` sub-doc asserting the same rule
  (same code path, second shape).

**Acceptance:**
- `cargo test -p camel-cli --lib compile::` exits 0 (new tests green,
  26 pre-existing `commands::job` environmental failures excluded by the
  filter if they manifest).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- No `unwrap()` introduced (`cargo xtask lint-unwrap` exits 0).
- No change outside `crates/camel-cli/src/compile/policy.rs` and
  `crates/camel-cli/src/compile/policy/tests.rs`.

- [x] 1.1

### Task 1.2: CLI compile tests — rejection, route-parameters green, fixture migration

**Files:**
- `crates/camel-cli/tests/compile_asset_test.rs` (modified)
- `crates/camel-cli/tests/compiled_asset_roundtrip_test.rs` (modified —
  doc comment only, lines 293-299; the `STATIC_ROUTE_DOC` fixture at :300
  stays byte-identical)

**Steps:**
1. Migrate the fixture in
   `compile_expands_static_dir_deterministically_and_fails_on_symlink`
   (:653): replace the document string at :670 with
   `"routes:\n  - id: static\n    from: timer:t\n    steps:\n      - to:
   log:x\n        parameters:\n          static_dir: www\n"` — every other
   assertion in the test (deterministic bytes, FIFO skip, substitution
   absence, symlink exit 2 naming `link.txt`, no artifact) unchanged.
2. Migrate the fixture in `compile_nested_static_trees_dedupe_per_file`
   (:736): replace the document (:745-753) with two steps each carrying a
   scalar entry —
   `routes:\n  - id: static\n    from: timer:t\n    steps:\n      - to:
   log:x\n        parameters:\n          static_dir: static/www\n      -
   to: log:y\n        parameters:\n          static_dir: static/www/sub\n`
   — keeping the per-file dedupe assertions and empty-substitutions
   assertion unchanged.
3. Add `compile_rejects_static_dir_at_denied_positions` (one `#[test]`,
   four sub-cases, each: write doc → `compile(dir.path(), "app.yaml",
   "out.bin", None)` → SEPARATE
   assertions):
   - sub-case A document-level: `"static_dir: www\n"` appended at document
     root of a minimal route doc.
   - sub-case B route-level: `- id: r\n  from: timer:t\n  staticDir: www`
     (direct route field, camelCase spelling).
   - sub-case C step-direct: a `to` step with sibling `static_dir: www`
     outside `parameters`.
   - sub-case D string-map list: a `to` step with
     `parameters:\n          static_dir:\n            - a\n            -
     b` → exit 2 and the FULL diagnostic (each as its own check):
     quoted `'static_dir'`, `static directory`, the `step field`
     position word, the string rule (`single path string`), the shape
     phrase `free-form parameters map`, the example `static_dir: www`,
     and no artifact on disk.
   - for EACH sub-case assert in this order, as independent checks:
     (1) `output.status.code() == Some(2)`; (2) stderr contains the
     authored key in single quotes (`'static_dir'` / `'staticDir'` — the
     message's quoted-key form, which the example line alone cannot
     satisfy for the camelCase spelling); (3) stderr contains
     `static directory`; (4) stderr contains the denied position word
     (`document level` / `route field` / `step field`); (5) stderr
     contains the distinct shape phrase `free-form parameters map` (the
     example line contains `parameters:` but not this phrase); (6) stderr
     contains `static_dir: www` (authoring example); (7) the artifact
     file does not exist.
4. Add `compile_collects_static_dir_from_route_parameters_map`: route doc
   with `parameters: {static_dir: www}` at ROUTE level beside `id`/`from`
   → exit 0; decode the artifact and assert the asset entries equal the
   same set the step-parameters shape produces for the same tree (build a
   `www/a.txt` fixture tree; reuse the existing `asset_entries`/`decode_v2`
   helpers).
5. Fix the stale doc comment of `STATIC_ROUTE_DOC`
   (`compiled_asset_roundtrip_test.rs:293-299`): replace "the compile-time
   collection walk gathers it at any mapping level" with
   "the compile-time collection walk gathers it from placement-checked
   free-form map positions (step `parameters` maps; a document-level key
   is a compile-time rejection)". The `const STATIC_ROUTE_DOC` string
   itself is NOT touched.

**Tests:** (commands: `cargo test -p camel-cli --test compile_asset_test`
and `cargo test -p camel-cli --test compiled_asset_roundtrip_test`)
- `compile_rejects_static_dir_at_denied_positions` (new, step 3): setup
  `ArtifactScratch::new()` + `project_in` + minimal route docs; act
  compile; assert the independent checks per sub-case (seven for A-C, eight for D); expected
  green after Task 1.1.
- `compile_collects_static_dir_from_route_parameters_map` (new, step 4):
  setup www tree + route doc; act compile + decode; assert exit 0 and
  asset entries `assets/www/a.txt` class `static directory`; expected
  green after Task 1.1.
- `compile_expands_static_dir_deterministically_and_fails_on_symlink`
  (migrated, step 1): expected green with identical assertion outcomes.
- `compile_nested_static_trees_dedupe_per_file` (migrated, step 2):
  expected green with identical per-file dedupe outcomes.
- `round_trip_memory_served_class_creates_no_temp_files` (existing
  roundtrip test at :885, uses `STATIC_ROUTE_DOC` via the
  `static_route` fixture): expected green, fixture unchanged.

**Acceptance:**
- `cargo test -p camel-cli --test compile_asset_test` exits 0.
- `cargo test -p camel-cli --test compiled_asset_roundtrip_test` exits 0.
- `git diff` shows no edit to the `STATIC_ROUTE_DOC` const string.
- Exit-code and key-named assertions are separate `assert!`s (grep-able).

- [x] 1.2

### Task 1.3: Docs correction — CONTEXT.md authoring-shape sentence

**Files:**
- `crates/camel-cli/CONTEXT.md` (modified)

**Steps:**
1. Rewrite the stale sentence at :220-223 (it currently begins "Two
   authoring shapes stay bounded: a document-level `static_dir:` key
   compiles into the store but is rejected" and ends "fail-late,
   fail-closed (bd rc-epx5i);") to state the compile-time rejection.
   The replacement text is: "Two authoring shapes stay bounded: a
   `static_dir`/`staticDir` key outside a free-form map position
   (document level, route or step fields, templated-route parameters) is
   a compile-time rejection — exit 2 naming the quoted key, the static
   directory class, the denied position, the permitted `parameters`
   shape, and a valid authoring example; static trees are collected only
   from placement-checked free-form maps (route and step `parameters`,
   REST operation `parameters`, REST response `headers`,
   `security_policy`/`marshal`/`unmarshal` `config`), and templated-route
   parameters are rejected even when the template declares the parameter
   (bd rc-epx5i; template-body asset collection: bd rc-0auwp); payload
   data — `set_header`/`set_property` values, schemas, job send bodies
   and headers, and job `args:` names — stays ordinary uncollected
   document data." The replacement sentence ends where the original
   sentence ended, before the TLS authoring-shape sentence. Keep the TLS
   sentence that follows unchanged; keep the :209 sentence (the
   backticked `static_dir` step-parameter trees wording) unchanged.
2. Re-read the whole edited paragraph for grammar; the file is
   English-only prose (language policy).

**Tests:**
- `grep -n "compiles into the store but is rejected" crates/camel-cli/CONTEXT.md`
  → zero hits (stale sentence gone).
- `grep -n "compile-time rejection" crates/camel-cli/CONTEXT.md` → ≥1 hit
  in the asset paragraph.
- `grep -n "rc-0auwp" crates/camel-cli/CONTEXT.md` → exactly 1 hit.
- `grep -Fc '`static_dir` step-parameter trees'
  crates/camel-cli/CONTEXT.md` → same count as before the edit (the
  backticked :209 wording preserved; fixed-string match so the backticks
  are part of the needle).
- `grep -n "stays ordinary uncollected document data"
  crates/camel-cli/CONTEXT.md` → exactly 1 hit (declaration-vs-data
  exception stated).

**Acceptance:**
- The five greps above pass.
- `git diff --stat` shows only `crates/camel-cli/CONTEXT.md`.
- No `docs/**` file changed → `doc-guide-test` stays N/A (recorded in the
  gate table).

- [x] 1.3

## Phase acceptance (park gate — full contract, ruling Q2 + AGENTS.md)

All commands run in the worktree; every exit code recorded in the park
report. `CARGO_TARGET_DIR=/home/shared/tmp/static-dir-placement-reject/target`,
`TMPDIR=/home/shared/tmp`; check `df -h /home/shared` ≥ 55 G before the
sweep; delete the target at park.

1. `cargo test -p camel-cli --test compile_asset_test` — exit 0
2. `cargo test -p camel-cli --test compiled_asset_roundtrip_test` — exit 0
3. `cargo test -p camel-cli --lib compile::` — exit 0 (26 pre-existing
   `commands::job` environmental failures recorded if they manifest;
   excluded by the `compile::` filter)
4. `cargo fmt --check --all` — exit 0
5. Clippy, all THREE AGENTS.md variants — each exit 0:
   - `cargo clippy -p camel-cli --all-targets -- -D warnings`
   - `cargo clippy -p camel-cli -- -D warnings`
   - `cargo clippy -p camel-cli --no-default-features --features
     flavor-regular,exec --all-targets -- -D warnings`
6. camel-cli lane row: `cargo test -p camel-cli --no-default-features
   --features flavor-regular,exec --no-fail-fast` — exit 0
7. `bash scripts/gates-local.sh` — exit 0 (transient systemd unit,
   `nix develop -c` inside when `$IN_NIX_SHELL` unset, polled in-turn;
   network/docs-toolchain gates left to CI per the local-sweep default)
8. `openspec validate static-dir-placement-reject --type change --json` —
   valid
9. Additional local substitutes from the conductor flow: `cargo build
   --workspace`, `cargo test --workspace --lib`,
   `cargo test -p camel-core --test
   hexagonal_architecture_boundaries_test` — exit 0
10. N/A enumeration recorded explicitly (expected N/A: `doc-guide-test`
    — no `docs/**` change; network gates per gates-local default skip)
