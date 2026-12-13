# Tasks: rejection-uri-prefix

Single-phase change. The rendering fix lands once in the shared builder
(`camel-core`); the two follow-up tasks migrate the stale URI-fragment pins
to the new message contract and add the surface-level regressions. Task 1's
fix makes the old URI-fragment pins in camel-dsl/camel-builder and in
camel-core (`endpoints.rs` + `runtime_commands_test`) fail until tasks 2
and 3 update them (expected interim red, bounded by this plan's task order
— each task's own gate list is chosen so the task's review only exercises
what it owns; task 1.1 itself updates the `--lib`-visible pins in step 5,
so its own GREEN gate is achievable).

Every `cargo` command in every task runs with
`CARGO_TARGET_DIR=/home/shared/tmp/rejection-uri-prefix/target`
(mission disk directive; stated here once instead of per command).

## camel-core: shared builder

### Task 1.1: builder renders no URI field; containment + any-later-@ veto move in; render_rejection deleted

**Files:**
- `crates/camel-core/src/destination_template.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/mod.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs` (modified)

**Steps:**
1. RED FIRST — add to the `tests` module of `destination_template.rs` a
   helper `rejection_message(uri: &str) -> String` that classifies
   `runtime_template_token(uri)` (panicking on `None` with the uri in the
   message) and renders `destination_rejection_error("to", uri, &token).to_string()`.
   Then add four builder-level tests:
   - `authority_window_leak_is_gone`: for
     `https://user:secret-sentinel{{tenant?x}}@host/x` assert the message
     contains `mustache placeholder`, `routing_slip`, `recipient_list`, the
     exact redacted token field `runtime template token '[redacted]'`, and
     contains NEITHER `secret-sentinel` NOR `URI '`.
   - `clipped_simple_token_vetoed`: for
     `https://user:${header.secret-sentinel?x}@host/x` assert the message
     contains `namespace 'header'`,
     `runtime template token '[redacted]'`, and contains NEITHER
     `secret-sentinel` NOR `URI '` NOR the raw clipped token text
     `${header.secret-sentinel`.
   - `later_window_and_slash_in_token_vetoed`: for
     `https://name@outer/a//user:${header.secret-sentinel?x}@host/x` and
     `https://user:secret{{a/b}}@host/x` assert
     `runtime template token '[redacted]'` and the absence of
     `secret-sentinel`, `user:secret`, and `URI '`.
   - `scheme_less_query_credential_leak_is_gone`: for
     `kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}`
     assert `runtime template token '[redacted]'`, `mustache placeholder`,
     and the absence of `hunter2` and `URI '`.
   Run `cargo test -p camel-core --lib destination_template` (env:
   `CARGO_TARGET_DIR=/home/shared/tmp/rejection-uri-prefix/target`) and
   record the RED output (the authority/clipped/later/scheme-less tests
   fail on `main` code: the URI field echoes `secret-sentinel` verbatim;
   the scheme-less fixture echoes `hunter2`).
2. Rewrite `destination_rejection_error` in the same file: keep the
   signature `(step: &str, uri: &str, token: &TemplateToken) -> camel_api::CamelError`;
   compute `let redacted_uri = camel_api::redact::redact_url(uri);`;
   compute the token display as
   `match uri.find(token.text()) { Some(start) if !uri[start..].contains('@') && redacted_uri.contains(token.text()) => token.text().to_string(), _ => "[redacted]".to_string() }`;
   render
   `format!("step '{step}' contains runtime template token '{display}' ({}): static destination URIs are sent literally{step_clause}; use routing_slip for a single computed destination or recipient_list for fan-out", token.class_description())`
   (keep the existing `// allow-secret: template token, not a credential`
   comment on the macro). Update the function doc comment: the URI field is
   omitted because `redact_url` cannot prove URI bytes safe (the `?`/`#`
   window-closing counterexample from design.md); the token echoes only
   under containment AND the any-later-`@` veto; `uri.find` returning
   `None` vetoes.
3. In `crates/camel-core/src/lifecycle/adapters/step_compilers/mod.rs`:
   delete `render_rejection` (lines ~399-419) and change
   `guard_static_destination` to call
   `crate::destination_template::destination_rejection_error(step, uri, &token)`
   directly; update `guard_static_destination`'s doc comment (classification
   still runs on the raw URI; the builder owns rendering and both gates;
   one renderer for every static-destination surface). Keep the existing
   `use` of `TemplateToken` only if still referenced; otherwise drop it.
4. In `destination_template.rs` tests, update
   `destination_rejection_error_names_alternatives`: remove `uri` from the
   `expected` containment list (keep `routing_slip`, `recipient_list`,
   `${header.id}`, `namespace 'header'`, `step 'to'`) and add an assertion
   that the message does NOT contain `http://pbx/x/${header.id}` (the URI
   field is omitted).
5. In `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs`,
   update the six interception-guard rejection pins — in each
   `assert_rejection_contains` list, DROP the full-URI entry and keep the
   bare token (all six URIs are `@`/`?`-free, so tokens still echo):
   `compile_rejects_templated_to_uri` (~:1386 `mock:x/${header.id}` →
   `${header.id}`), `compile_rejects_templated_layered_to_uri` (~:1410
   same), `compile_rejects_templated_wire_tap_uri` (~:1433 `mock:x/${body}`
   → `${body}`), `compile_rejects_templated_skip_to_target` (~:1461
   `mock:x/${header.id}` → `${header.id}`, plus ADD a negative assertion
   `!message.contains("mock:x/${header.id}")` — this test owns the
   compile-boundary URI-omission contract at the interception surface),
   `compile_rejects_templated_divert_real_leg` (~:1488
   `mock:entry/${header.id}` → `${header.id}`),
   `compile_rejects_templated_divert_copy_leg` (~:1515 `mock:tap/${body}`
   → `${body}`).
6. GREEN — run `cargo test -p camel-core --lib --features test-support`
   and `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`.
   The pre-existing pins `guard_message_is_byte_identical_for_credential_free_uris`,
   `guard_renders_credential_uri_redacted`, `guard_renders_captured_token_redacted`
   must pass UNCHANGED; the six updated `endpoints.rs` pins must pass with
   only the URI entry swapped for the bare token.

**Tests:** (executable spec)
- `authority_window_leak_is_gone`: uri classified as mustache token → render
  builder error → assert contains `mustache placeholder`/`routing_slip`/`recipient_list`/`[redacted]`,
  not contains `secret-sentinel`/`URI '`; command
  `cargo test -p camel-core --lib destination_template`; expected RED on
  main (leak), GREEN after step 2.
- `clipped_simple_token_vetoed`: uri classified as header-namespace token
  (`${header.secret-sentinel`, clipped at `?`) → render → assert contains
  `namespace 'header'`/`[redacted]`, not contains
  `secret-sentinel`/`${header.secret-sentinel`/`URI '`; same command;
  RED on main (URI field leaks), GREEN after step 2 (containment alone
  would still leak — the veto is what redacts).
- `later_window_and_slash_in_token_vetoed`: two uris (later-window,
  slash-in-token) → render → assert
  `runtime template token '[redacted]'`, no `secret-sentinel`, no
  `user:secret`, no `URI '`; same command; GREEN after step 2.
- `scheme_less_query_credential_leak_is_gone`: kafka fixture → render →
  assert `[redacted]` + `mustache placeholder`, not `hunter2`/`URI '`;
  same command; RED on main (raw echo), GREEN after step 2.
- Existing (unchanged, must stay green): `guard_message_is_byte_identical_for_credential_free_uris`,
  `guard_renders_credential_uri_redacted`, `guard_renders_captured_token_redacted`,
  `destination_rejection_error_names_alternatives` (updated per step 4);
  command `cargo test -p camel-core --lib --features test-support`.
- Six updated interception pins (step 5): `compile_rejects_templated_to_uri`,
  `compile_rejects_templated_layered_to_uri`, `compile_rejects_templated_wire_tap_uri`,
  `compile_rejects_templated_skip_to_target` (with the added URI-absence
  assertion), `compile_rejects_templated_divert_real_leg`,
  `compile_rejects_templated_divert_copy_leg`; command
  `cargo test -p camel-core --lib compile_rejects_templated`; expected
  GREEN after steps 2+5 (RED between step 2 and step 5 — the same fix that
  omits the URI field breaks these pins until step 5 swaps them).

**Acceptance:**
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- Invariant: the URI FIELD is omitted — for every fixture under test the
  rendered message contains no `URI '` prefix — verifiable by reading the
  diff (the only `URI '` occurrences in `destination_template.rs` are
  inside `!contains(...)` negative assertions; `render_rejection` and the
  `URI '{uri}'` format fragment are gone; this is a fixture-scoped proxy
  for the field-omission contract, not a universal substring ban — a token
  whose text contains `URI '` may still echo under the two gates).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.

- [x] 1.1

## camel-dsl: loader pins + loader regression

### Task 2.1: document-loader tests move to the new contract; three-fixture loader regression added

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)

**Steps:**
1. RED FIRST — add `load_rejects_credential_uris_without_uri_field` next to
   `load_rejects_mustache_token_in_to` (~line 9660): build five documents
   with `destination_to_doc`, one per fixture: F1
   `https://user:secret-sentinel{{tenant?x}}@host/x`, F2
   `https://user:${header.secret-sentinel?x}@host/x`, F3
   `https://name@outer/a//user:${header.secret-sentinel?x}@host/x`, F4
   `https://user:secret{{a/b}}@host/x`, F5
   `kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}`;
   for each, take `load_rejection(&doc)` and assert the message contains
   `routing_slip` and `recipient_list`, the exact redacted token field
   `runtime template token '[redacted]'` (F1-F5), and contains NEITHER its
   live credential prefix (`secret-sentinel` for F1-F3, `user:secret` for
   F4 — the actual userinfo prefix in that fixture, since `secret-sentinel`
   does not occur in F4's URI, `hunter2` for F5) NOR `URI '`;
   additionally assert `mustache placeholder` for F1, F4, F5;
   `namespace 'header'` for F2, F3; and `[redacted]` for F2, F3, F4 (the
   owning scenario requires the redacted token field for all three
   residual shapes). Run
   `cargo test -p camel-dsl load_rejects_credential_uris_without_uri_field`.
   With task 1.1 committed this is GREEN immediately: record GREEN and
   cite task 1.1's builder-level RED for the same fixtures. RED is
   baseline-only (a pre-1.1 checkout shows the loader echoing raw URIs) —
   do not stash or switch branches to obtain it.
2. Update the nine stale URI-fragment pins in the same file's test module —
   in each `assert_message_contains` expected list, REPLACE the URI entry
   with the bare token text when that list has no other token entry (the
   token still echoes: these fixtures are credential-free, `@`-free), and
   DROP the URI entry when the bare token is already pinned alongside:
   `load_rejects_header_token_in_to_location` (drop `uri`, keep `token`;
   ALSO add, after the `assert_message_contains` call, an
   `assert!(!message.contains("URI '"), "...")` — the three clean header
   fixtures own the delta's URI-field-omission THEN), 
   `load_rejects_body_and_exchange_property_and_exception_in_to` (replace
   `uri` with the matching bare token per variant: `${body}`,
   `${exchangeProperty.key}`, `${exception.message}`),
   `load_rejects_property_alias_with_exchange_property_class` (drop
   `kafka:orders/${property.key}`, keep `${property.key}`),
   `load_rejects_mustache_token_in_to` (drop `http://pbx/x/{{id}}`, keep
   `{{id}}`), `load_rejects_templated_wire_tap_enrich_poll_enrich`
   (replace `uri` in `shared` with `${header.id}`),
   `load_rejects_nested_on_miss_and_breaker_fallback` (replace both
   `seda:x/${header.id}` entries with `${header.id}`),
   `canonical_rejects_templated_to_and_wire_tap` (replace
   `seda:x/${header.id}` with `${header.id}` and `seda:x/${body}` with
   `${body}`), `error_handler_document_rejects_templated_dead_letter_channel`
   (replace `kafka:dlq/${header.id}` with `${header.id}` — the URI entry is
   this test's only token pin), `error_handler_document_rejects_templated_handled_by`
   (replace `seda:x/${exception.message}` with `${exception.message}` — same).
3. GREEN — run the full `cargo test -p camel-dsl`.

**Tests:** (executable spec)
- `load_rejects_credential_uris_without_uri_field`: five documents via
  `destination_to_doc` (F1 authority, F2 clipped Simple, F3 later-window,
  F4 slash-in-token, F5 scheme-less) → `load_rejection` per document →
  per-document assertions as in step 1; command
  `cargo test -p camel-dsl load_rejects_credential_uris_without_uri_field`;
  RED only against the pre-1.1 baseline (loader echoes raw URIs there);
  GREEN when first run after task 1.1 (record GREEN and cite task 1.1's
  builder-level RED for the same fixtures, or run once against the
  baseline to record fresh RED).
- Nine updated pins: same commands as before, e.g.
  `cargo test -p camel-dsl load_rejects_header_token_in_to_location`;
  the OLD pins (URI entries) fail once task 1.1 is committed — GREEN after
  step 2.

**Acceptance:**
- `cargo test -p camel-dsl` exits 0.
- No `assert_message_contains` call in the destination-guard test block
  passes a full URI string that contains `"://"` or starts a scheme-less
  authority — verifiable by `grep -n 'http://pbx/x\|kafka:orders/\|seda:x/\|kafka:dlq/\|kafka:orders?' crates/camel-dsl/src/compile.rs`
  returning no hits inside `assert_message_contains` argument lists.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.

- [x] 2.1

## camel-builder + camel-core integration: boundary pins

### Task 3.1: builder-surface and canonical-register pins move to the new contract; canonical clipped-authority regression added

**Files:**
- `crates/camel-builder/tests/destination_guard_test.rs` (modified)
- `crates/camel-core/tests/runtime_commands_test.rs` (modified)

**Steps:**
1. In `crates/camel-builder/tests/destination_guard_test.rs`, replace the
   URI-fragment entries in each `assert_fragments` list with the bare token
   text (all these URIs carry no `@`, so tokens still echo): line ~56
   `mock:x/${header.id}` → `${header.id}`; ~96 same for `to_layered`; ~136
   `mock:x/${body}` → `${body}`; ~178 `mock:x/${header.id}` →
   `${header.id}`; ~227 `p-${header.id}` → `${header.id}`; ~265
   `mock:dlq/${header.id}` → `${header.id}`; ~307
   `mock:x/${exception.message}` → `${exception.message}`. Leave the
   class/qualifier/alternatives/step entries untouched.
2. In `crates/camel-core/tests/runtime_commands_test.rs`: in
   `canonical_register_rejects_templated_to_with_persisted_failure` change
   the `fragments` array entry `mock:x/${header.id}` → `${header.id}` (the
   array feeds both the returned-error and persisted-text assertions); in
   `canonical_register_rejects_templated_wire_tap` change
   `mock:x/${body}` → `${body}`; in
   `canonical_register_redacts_credential_uri_sentinels` ADD
   `runtime template token '${header.id}'` to both `assert_contains` lists
   (returned error at ~:1050 and persisted text at ~:1069) — the URI's `@`
   precedes the token, so the veto must NOT fire and the token must echo
   (this test owns the veto-does-not-overfire contract).
3. RED-THEN-GREEN REGRESSION — add
   `canonical_register_rejects_clipped_authority_window` after
   `canonical_register_redacts_credential_uri_sentinels`, modeled on it:
   spec id `guard-clipped-authority`, one `CanonicalStepSpec::To` with uri
   `https://user:secret-sentinel{{tenant?x}}@host/x`; assert the returned
   error contains `mustache placeholder`, `routing_slip`, `recipient_list`,
   `runtime template token '[redacted]'`, and contains NEITHER
   `secret-sentinel` NOR `URI '`; then load the aggregate and make the same
   four containment and two absence assertions on the persisted
   `RouteRuntimeState::Failed` text. Run
   `cargo test -p camel-core --test runtime_commands_test canonical_register_rejects_clipped_authority_window`;
   record the outcome (RED only if run against pre-1.1 code; with 1.1
   committed it is GREEN immediately — cite task 1.1's recorded RED for the
   fixture).
4. Refresh the two stale RED-baseline comments in
   `crates/camel-builder/tests/destination_guard_test.rs` (header comment
   ~:9-11 and the `builder_poll_enrich_rejects_templated_uri_at_registration`
   doc comment ~:201-203 claim the poll_enrich URI "REGISTERS silently" on
   `main` — stale since 713's guard landed; rewrite both to state the
   rejection fires on `main` and these tests pin the message contract).
   The blessed delta's poll_enrich scenario keeps its historical
   parenthetical (spec text stays as blessed; the discrepancy is noted in
   the park report).
5. GREEN — run `cargo test -p camel-builder --test destination_guard_test`,
   `cargo test -p camel-core --test runtime_commands_test`, and
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`.

**Tests:** (executable spec)
- Updated builder pins: command
  `cargo test -p camel-builder --test destination_guard_test`; the OLD pins
  (URI fragments) fail once task 1.1 is committed — GREEN after step 1.
- Updated canonical fragments + the added `${header.id}` echo pin: command
  `cargo test -p camel-core --test runtime_commands_test canonical_register_rejects_templated_to_with_persisted_failure`,
  `... canonical_register_rejects_templated_wire_tap`,
  `... canonical_register_redacts_credential_uri_sentinels`; GREEN after
  step 2 (the old URI-fragment entries fail once 1.1 lands; the added
  token-echo assertion is GREEN immediately post-1.1).
- `canonical_register_rejects_clipped_authority_window`: runtime + spec as
  in step 3 → `RegisterRoute` fails → returned-error assertions, then
  `repo().load("guard-clipped-authority")` → `Failed(text)` assertions;
  command `cargo test -p camel-core --test runtime_commands_test canonical_register_rejects_clipped_authority_window`;
  GREEN when first run after task 1.1 (run it against the pre-1.1 baseline
  only if recording fresh RED evidence; otherwise cite task 1.1's recorded
  builder-level RED for the same fixture).

**Acceptance:**
- `cargo test -p camel-builder` exits 0 (full crate, not just the one
  test target).
- `cargo test -p camel-core --test runtime_commands_test` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`
  exits 0 (registered camel-core lane, AGENTS.md duplicate-owner rows).
- `grep -c 'mock:x/\|mock:dlq/\|p-\${header.id}' crates/camel-builder/tests/destination_guard_test.rs`
  finds no hits inside `assert_fragments` argument lists.
- `cargo fmt --check --all` exits 0;
  `cargo clippy -p camel-core -p camel-dsl -p camel-builder --all-targets -- -D warnings` exits 0.

- [x] 3.1
