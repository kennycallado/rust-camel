# Tasks: to-template-guard

> Single phase (design.md `## Phases` declares one coherent slice). The three
> `##` sections below group that one phase topically — there are no
> `## Phase N` headings by design.
>
> **Authority note:** the error-message template in Task 1.1 is the single
> canonical rendering for all steps; it supersedes the illustrative wire_tap /
> enrich sentences in design.md §Approach where their wording diverges
> (tasks.md matches spec.md:33-36, which is the blessed contract).

## camel-dsl guard

### Task 1.1: Classifier module — runtime template tokens in destination URIs

**Files:**
- `crates/camel-dsl/src/destination_template.rs` (new)
- `crates/camel-dsl/src/lib.rs` (modified — add `mod destination_template;`)

**Steps:**
1. Create `crates/camel-dsl/src/destination_template.rs` with:
   - `pub(crate) enum TemplateToken` with variants `Namespace { token: String, class: &'static str }` and `Mustache { token: String }`.
   - `pub(crate) fn runtime_template_token(uri: &str) -> Option<TemplateToken>` implementing the blessed classification (design.md §Approach): find the FIRST offending token, where scanning works as follows:
     - **URI location** = `uri.split_once('?').map_or(uri, |(loc, _)| loc)` (FIRST `?`, no slot-awareness); runtime `${…}` tokens are only rejected inside the location; a `{{…}}` mustache token is rejected anywhere in the FULL uri; the function returns whichever offending token starts at the EARLIEST byte offset.
     - For each `${…}` span (from `${` to the first `}` after it, or to the END of the location if no `}` follows — unterminated): `trimmed = inner.trim()` (slot content trimmed of surrounding whitespace); `namespace = trimmed.split(['.', ':']).next().unwrap_or("")` — the segment before the first `.` or `:`; look the namespace up EXACTLY in a const 5-entry table: `header`, `body`, `exchangeProperty`, `property` (class string `exchangeProperty` for both `exchangeProperty` and `property`), `exception` (class string `exception`; its dotted sub-forms `exception.message`/`.kind`/`.code`/`.business_kind`/`exception.data.…` all classify through the same first-segment match). A table hit → offending token; a miss (e.g. `env`, `arg`, `jsonpath`, unknown) → LEGAL: continue scanning PAST that span (do not stop at a legal span — a later span may offend).
     - A `{{…}}` mustache span (from `{{` to the first `}}` after it, or to the end of the uri if no `}}` follows), class string `mustache placeholder`.
   - `pub(crate) fn destination_rejection_error(step: &str, uri: &str, token: &TemplateToken) -> camel_api::CamelError` returning `CamelError::Config` with EXACTLY this message shape (single line):
     `step '{step}' URI '{uri}' contains runtime template token '{token_text}' ({class}): static destination URIs are sent literally{step_clause}; use routing_slip for a single computed destination or recipient_list for fan-out`
     where `{class}` is `namespace '{name}'` for a Namespace token and `mustache placeholder` for a Mustache token, and `{step_clause}` is `` (empty) for `to` — rendering `…sent literally; use routing_slip…` —, ` — a wire tap is a side send` for `wire_tap`, and ` — enrichment merges the reply` for `enrich` and `poll_enrich` (each rendering `…sent literally — <clause>; use routing_slip…`). The `step` argument is the step verb as written in the document (`to`, `wire_tap`, `enrich`, `poll_enrich`).
   - A `const` namespace table with a SYNC doc comment: "SYNC with camel-language-simple parser.rs `is_lookup_word` (parser.rs:1214-1226); camel-dsl carries no language-crate dependency (hexagonal-boundary convention), this table is unit-tested here."
   - At the top of the module file, a temporary inner attribute `#![cfg_attr(not(test), allow(dead_code))]` (precedent: `env_interpolation.rs:364`) — the items have no non-test callers until Task 1.2 wires them; Task 1.2 REMOVES this attribute.
2. Add `mod destination_template;` to `crates/camel-dsl/src/lib.rs` (module stays `pub(crate)`; nothing is exported from the crate yet).
3. Write the unit tests listed below in a `#[cfg(test)] mod tests` inside `destination_template.rs`. Run them BEFORE implementing anything beyond signatures to confirm they fail, then implement until they pass (TDD; the worker runs `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl destination_template`).

**Tests:** (all in `crates/camel-dsl/src/destination_template.rs` `#[cfg(test)]`; setup for every test is `use super::*` and no other state)
- `rejects_header_scoped`: `runtime_template_token("http://pbx/x/${header.id}")` → returns `Some(Namespace)` with class string `header` and token text `${header.id}`.
- `rejects_header_whitespace_slot`: input `"http://pbx/x/${ header.id }"` → `Some(Namespace)`, class `header`, token text `${ header.id }`.
- `rejects_header_unterminated`: input `"http://pbx/x/${header.id"` → `Some(Namespace)`, class `header`, token text `${header.id`.
- `rejects_body_bare`: input `"seda:x/${body}"` → `Some(Namespace)`, class `body`.
- `rejects_body_scoped`: input `"seda:x/${body.content}"` → `Some(Namespace)`, class `body`.
- `rejects_exchange_property_scoped`: input `"kafka:orders/${exchangeProperty.key}"` → `Some(Namespace)`, class `exchangeProperty`.
- `property_alias_reports_exchange_property_class`: input `"kafka:orders/${property.key}"` → `Some(Namespace)` with class string `exchangeProperty`.
- `rejects_exception_forms`: inputs `"kafka:dlq/${exception.message}"`, `"kafka:dlq/${exception}"`, `"kafka:dlq/${exception.data.orderId}"` → each `Some(Namespace)` with class `exception`.
- `mustache_anywhere_rejected_including_query`: inputs `"http://pbx/x/{{id}}"` and `"file:/tmp/out?fileName={{id}}.txt"` → each `Some(Mustache)` (mustache is whole-URI).
- `mustache_unterminated_rejected`: input `"http://pbx/x/{{id"` → `Some(Mustache)`.
- `env_and_arg_namespaces_legal`: `runtime_template_token("seda:x/${env:VAR}")` → `None` and `runtime_template_token("seda:x/${arg:NAME}")` → `None` (classifier input is the POST-interpolation text, so env/arg never reach it as unresolved tokens).
- `escaped_runtime_token_still_rejected`: compose with the real interpolation seam — `crate::env_interpolation::interpolate_env_with("seda:x/$${header.x}", &|_| None)` returns `Result<String, String>` (`.expect` it in the test) and yields text containing `${header.x}` → `runtime_template_token` on that output returns `Some(Namespace)` class `header`. (Interpolation of `$${header.x}` preserves the runtime token; only env/arg escapes classify legal.)
- `multi_token_continuation`: `runtime_template_token("http://h/${env:PORT}/${header.id}")` → `Some(Namespace)` class `header` (scanning continues past the legal `env` span).
- `language_delegates_and_unknown_namespaces_legal`: inputs `"seda:x/${jsonpath:$.a}"`, `"seda:x/${foo.bar}"`, `"direct:a$b{c}"`, `"seda:{single}"`, `"seda:x/$"` → all `None` (not a substring ban).
- `query_value_token_stays_legal`: input `"file:/tmp/out?fileName=${header.id}.txt"` → `None` (URI location ends before `?`).
- `ternary_slot_with_question_mark_rejected`: input `"http://h/${header.id == 'a' ? 'b' : 'c'}"` → `Some(Namespace)` class `header` (first `?` cuts the slot; unterminated slot classifies by namespace prefix).
- `destination_rejection_error_names_alternatives`: build the error for `("to", "http://pbx/x/${header.id}", Namespace{class:"header",…})` → the rendered message contains `routing_slip`, `recipient_list`, the URI, the token, and `namespace 'header'`; for `("wire_tap", …)` the message additionally contains `a wire tap is a side send`; for `("enrich", …)` it contains `enrichment merges the reply`; all three still contain both alternative names.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl destination_template` exits 0 with all 17 tests passing.
- `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo fmt --check -p camel-dsl` and `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo clippy -p camel-dsl --all-targets -- -D warnings` exit 0.
- The module compiles as `pub(crate)` with no new external dependency in `crates/camel-dsl/Cargo.toml`.

- [x] 1.1

### Task 1.2: Load-path integration — validate_step, nested positions, canonical walk

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified — `validate_step` arms, `validate_route` fallback walk, `compile_canonical_step_at`; tests appended to the existing `#[cfg(test)] mod tests`)
- `crates/camel-dsl/src/destination_template.rs` (modified — if a helper is needed to keep call sites one-liners; no signature change)

**Steps:**
0. Remove the temporary `#![cfg_attr(not(test), allow(dead_code))]` attribute from `destination_template.rs` — its items now have non-test callers.
1. In `validate_step` (`compile.rs:2639`): inside the existing `DeclarativeStep::To(ToStepDef { uri })` and `DeclarativeStep::WireTap(WireTapStepDef { uri })` arms (after the empty-URI checks), and in the `DeclarativeStep::Enrich(_)` / `DeclarativeStep::PollEnrich(_)` arms (move them out of the shared no-op match arm into their own arms — they currently sit in the `| DeclarativeStep::Enrich(_) | DeclarativeStep::PollEnrich(_)` no-op list at compile.rs:2846-2848), call `destination_template::runtime_template_token(uri)` and on `Some(token)` return `Err(destination_rejection_error(step_verb, uri, &token))` where `step_verb` is `"to"` / `"wire_tap"` / `"enrich"` / `"poll_enrich"` respectively.
2. In `validate_step`'s `DeclarativeStep::Cache(_)` arm (currently part of the no-op list at compile.rs:2847-2850): split it into its own arm that recurses `for s in &def.on_miss { validate_step(s)?; }` (field name per `model.rs` `CacheStepDef.on_miss`), so nested `to` steps in `on_miss` are validated (this also applies the existing empty-URI sibling checks to that position, per design.md).
3. In `validate_route` (`compile.rs:2612`): after the `circuit_breaker` threshold checks, walk `for s in &cb.fallback { validate_step(s)?; }` so nested `to` steps in the declarative breaker fallback are validated (the fallback `Vec<DeclarativeStep>` is lowered at compile.rs:385-389).
4. In `compile_canonical_step_at` (`compile.rs`, the `CanonicalStepSpec::To { uri }` and `CanonicalStepSpec::WireTap { uri }` arms): before building the `BuilderStep`, run the same classifier check with step verbs `"to"` / `"wire_tap"` and the wire_tap clause for the latter (the canonical `To` arm uses the plain `to` message; no enrich variants exist in canonical).
5. Confirm `validate_route` is reached by every document surface (it already is: `compile_declarative_route_body` calls it first — YAML, JSON, materialized templates, REST and MCP subtrees). Do NOT add any guard to camel-core.
6. Append the document-level tests below to the existing `#[cfg(test)] mod tests` in `compile.rs`, near the other `validate` tests. Write them first, confirm they fail, then make them pass.

**Tests:** (document-level; each builds a minimal route document string and calls the loader)
- `load_rejects_header_token_in_to_location`: three YAML docs with `- to: "http://pbx/x/${header.id}"`, `- to: "http://pbx/x/${ header.id }"`, `- to: "http://pbx/x/${header.id"` → `crate::yaml::parse_yaml(&doc)` returns `Err` for each; EVERY error string contains its own full URI text, its own token text, `namespace 'header'`, `routing_slip`, and `recipient_list`.
- `load_rejects_body_and_exchange_property_and_exception_in_to`: three YAML docs (`- to: "seda:x/${body}"`, `- to: "kafka:orders/${exchangeProperty.key}"`, `- to: "kafka:dlq/${exception.message}"`) → each `Err`, messages contain `namespace 'body'`, `namespace 'exchangeProperty'`, `namespace 'exception'` respectively, and both alternative names.
- `load_rejects_property_alias_with_exchange_property_class`: YAML doc with `- to: "kafka:orders/${property.key}"` → `Err` containing `${property.key}` and `namespace 'exchangeProperty'`.
- `load_rejects_mustache_token_in_to`: YAML doc with `- to: "http://pbx/x/{{id}}"` → `Err` containing `mustache placeholder`, `routing_slip`, `recipient_list`.
- `load_accepts_env_namespace_via_injected_lookup`: YAML doc with `- to: "http://host:${env:PORT}/x"` → `crate::yaml::parse_routes_with_env(&doc, &|name| (name == "PORT").then(|| "8080".to_string()))` returns `Ok`.
- `load_accepts_arg_namespace_via_job_path_seam`: YAML doc text with `- to: "seda:x/${arg:NAME}"`; first `crate::env_interpolation::interpolate_with_args(&text, &|_| None, &|name| (name == "NAME").then(|| "42".to_string()))` (returns `Result<String, String>`, `.expect` it; the public arg-capable seam the job path composes, env_interpolation.rs:136), then `parse_yaml` on the interpolated text → `Ok`.
- `load_accepts_escaped_load_time_namespaces`: YAML doc with `- to: "seda:x/$${env:VAR}/$${arg:NAME}"` → `crate::yaml::parse_routes_with_env(&doc, &|_| None)` returns `Ok` (the seam unescapes both forms, env_interpolation.rs:78, 270-274); match the compiled route's `BuilderStep::To` URI and assert it equals `"seda:x/${env:VAR}/${arg:NAME}"` — the escapes become literal load-time-namespace text, proving spec.md:97-101.
- `load_accepts_plain_uri_with_dollar_and_brace`: two docs `- to: "direct:a$b{c}"` and `- to: "seda:{single}"` → each `parse_yaml` → `Ok`.
- `load_accepts_query_value_token`: YAML doc with `- to: "file:/tmp/out?fileName=${header.id}.txt"` → `parse_yaml` → `Ok` (location boundary).
- `load_accepts_routing_slip_and_recipient_list_templates`: two docs, `- routing_slip: { simple: "http://pbx/api/calls/${header.callId}" }` and `- recipient_list: { simple: "seda:${header.queue}" }` → each `parse_yaml` → `Ok`.
- `load_rejects_templated_wire_tap_enrich_poll_enrich`: three docs (`wire_tap: "seda:x/${header.id}"`, `enrich: { uri: "seda:x/${header.id}" }`, `poll_enrich: { uri: "seda:x/${header.id}" }` in their YAML shapes) → each `Err` with `namespace 'header'`, both alternatives, and the per-step clauses (`a wire tap is a side send` / `enrichment merges the reply`).
- `load_rejects_nested_on_miss_and_breaker_fallback`: doc A: `cache` step with `on_miss: [- to: "seda:x/${header.id}"]`; doc B: `circuit_breaker: { failure_threshold: 1, open_duration_ms: 1000, fallback: [- to: "seda:x/${header.id}"] }` (use the YAML field shapes from `examples/cache-example/routes.yaml` and the circuit-breaker fallback tests in compile.rs) → each `Err` containing `namespace 'header'` and both alternatives.
- `canonical_rejects_templated_to_and_wire_tap`: two canonical JSON docs (shape per `canonical.rs` tests: `{"routes":[{"route_id":"r","from":"timer:tick?period=1000","steps":[{"step":"to","config":{"uri":"seda:x/${header.id}"}}],"version":1}]}` and the same with `{"step":"wire_tap","config":{"uri":"seda:x/${body}"}}`) → `crate::canonical::parse_canonical_json(&json)` returns `Err` with `namespace 'header'` / `namespace 'body'` and both alternatives.
- `materialized_template_params_stay_legal`: build a `RouteTemplateSpec` with one `string` parameter `topic` and a route whose step is `- to: "kafka:{{topic}}"`, then materialize+compile through `crate::template::materializer::materialize_and_compile` (crates/camel-dsl/src/template/materializer.rs:306 — the entry its own tests use, avoiding `ScriptLoadContext` boilerplate; callable from the compile.rs test mod — same crate) with `topic = "orders"` → `Ok` (template substitution precedes the guard).

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl` exits 0 (full crate suite — includes the new tests and proves no existing test regressed).
- `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo test -p camel-integration-test --test simple_template_wave_test` exits 0 (the mission-359 fixture proves the location boundary end to end).
- `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo fmt --check -p camel-dsl` and `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo clippy -p camel-dsl -p camel-core --all-targets -- -D warnings` exit 0.
- `git -C . diff --stat` shows no change outside `crates/camel-dsl/`.

- [x] 1.2

## docs

### Task 1.3: Dynamic-destination docs under `to` and the routing-slip cross-link

**Files:**
- `docs/src/yaml-dsl/step-verbs/basic.md` (modified — new subsection under `## to` at line 35, before `## log`)
- `docs/src/eip/routing-slip.md` (modified — new subsection + cross-link)

**Steps:**
1. In `basic.md`, add a `### Dynamic destination` subsection directly under `## to` containing, in this order:
   - a statement that `to:` is static (resolved at start, sent literally) and that a runtime-namespace template in the URI LOCATION — `${header.…}`, `${body}`, `${exchangeProperty.…}`, `${exception.…}` (and the `property.` alias), or a `{{…}}` placeholder — is rejected when the route loads, with the error naming `routing_slip` and `recipient_list`; a token in a QUERY-PARAMETER value is not rejected (components evaluate their own parameters, e.g. the file component's `fileName`);
   - the recipe exactly as blessed:
     ```yaml
     - routing_slip:
         simple: "http://pbx/api/calls/${header.callId}"
     ```
   - the two caveats verbatim in meaning: the expression is evaluated ONCE PER EXCHANGE; the default `uri_delimiter` is `,` so a comma inside the URI splits the slip — set `uri_delimiter` when the computed URI can contain a comma; and resolved endpoints are cached (`cache_size`, default 1000);
   - one line noting that a literal `{{` cannot appear in a destination URI (route-template `\{{` escapes included — use percent-encoding for a literal brace).
2. In `routing-slip.md`, add a `### Dynamic destination` subsection after the existing "The slip is computed once." paragraph: the same recipe, the same two caveats and the cache sentence, and the sentence "A static `to:` URI carrying a runtime template is rejected at load; see the [`to` step docs](../yaml-dsl/step-verbs/basic.md#dynamic-destination)." Keep every existing sentence of the page unchanged.
3. Run the doc gates: `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp bash scripts/gates-local.sh` is the STAGE 4 sweep — for this task run the two doc-relevant checks directly: `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo xtask lint-doc-links` and, if `mdbook` is available, `cd docs && mdbook test` (CI owns the full doc build; report which ran).

**Tests:**
- This task has no Rust tests; its checks are the link lint and (if available) mdbook test: `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo xtask lint-doc-links` exits 0; `cd docs && mdbook test` exits 0 when run.
- Content check: `grep -c "uri_delimiter" docs/src/yaml-dsl/step-verbs/basic.md docs/src/eip/routing-slip.md` ≥ 1 in each file, and both files contain `once per exchange` (case-insensitive) and `cache_size`.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/to-template-guard/target TMPDIR=/home/shared/tmp cargo xtask lint-doc-links` exits 0.
- Both doc files state the one-evaluation caveat, the `,` delimiter caveat, and the `cache_size` default 1000.
- The recipe block matches the blessed YAML form exactly.

- [x] 1.3

## follow-up tracking

### Task 1.4: File the out-of-scope bd follow-up

**Files:** none (bd record only, from the repo ROOT `/home/kenny/dev/rust-camel` — never from the worktree).

**Steps:**
1. From `/home/kenny/dev/rust-camel` run one `bd create` (retry-safe form: `scripts/bd-create-idempotent.sh`) titled `dsl: destination-template guard follow-ups (RegisterRoute lowering, builder surface, error-handler destinations, delegates)` with type `task`, priority `3`, `--deps discovered-from:rc-dvia7`, and a description listing the four recorded exclusions from design.md §Call sites item 3, each with its reason:
   - camel-core canonical `RegisterRoute` lowering (`handle_register` → `canonical_step_to_builder_step_at`) has no route-document load step; a backstop there (or at the camel-api `validate_steps` choke point) would also reach `camel-builder`'s canonical build;
   - the Rust builder surface (`to`, `to_layered`, `wire_tap`, `enrich`, `poll_enrich` on `BuilderStep` compile) is not a route document;
   - route-level error-handler destinations `dead_letter_channel` and `handled_by` are static destination URIs outside the guarded step set;
   - `from:` is a source URI; language delegates (`${jsonpath:…}` etc.) in destination URIs are runtime namespaces the classifier intentionally leaves legal (mission token-class list is authoritative).
2. Record the created issue id in the mission park report (no code or doc file changes).

**Tests:** none — a tracking-record task.

**Acceptance:**
- `cd /home/kenny/dev/rust-camel && bd show <new-id> --json` shows the issue open, type `task`, with the `discovered-from:rc-dvia7` dependency and all four exclusions in the description.

- [x] 1.4
