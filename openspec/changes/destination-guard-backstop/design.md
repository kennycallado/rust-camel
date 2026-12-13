# Design: destination-guard-backstop

## Approach

**Choke point: the camel-core compile boundary, not `camel_api` step validation.**

`camel_api::runtime::validate_steps` (via `CanonicalRouteSpec::validate_contract`) sees
only `CanonicalStepSpec::To`/`WireTap`: the default builder path
(`RouteBuilder::build()` -> `RouteDefinition` -> `CamelContext::add_route_definition`)
never builds a canonical spec, and `enrich`/`poll_enrich`/`to_layered` are not in
canonical v2 at all (`canonicalize_step` rejects them as unsupported). Guarding there
would leave hole 2 open and need a second hook. The compile boundary is the narrowest
point every authoring surface shares, and it is literally "a templated destination
cannot reach an endpoint": the guard runs immediately before `create_endpoint` during
route compile/registration — never per exchange.

**Classifier: move `destination_template.rs` from `camel-dsl` to `camel-core` verbatim**
(`pub mod destination_template`), so the document guard and the backstop reuse ONE
classifier and ONE error builder (`destination_rejection_error`). `camel-dsl` cannot be
the host: `camel-core` must not depend on `camel-dsl` (dependency direction), and
`camel-api` must stay a zero-camel-dep contract crate. Token classes, the first-`?`
location boundary, `${env:}`/`${arg:}` legality, escaped forms, mustache handling and
the `routing_slip`/`recipient_list` alternatives are blessed and byte-identical. The
DSL keeps its `guard_static_destination` wrapper; only the import path changes. The
public facade is exactly `camel_core::destination_template::{runtime_template_token,
TemplateToken, destination_rejection_error}` — the moved file is verbatim except the
`pub(crate)` visibility keywords becoming `pub` (all items keep their existing doc
comments for the docs ratchet). Test split: `escaped_runtime_token_still_rejected`
(destination_template.rs:281-289) calls the DSL's `env_interpolation` seam, so it
STAYS in `camel-dsl`; all classifier code and the pure classifier unit tests move
verbatim to `camel-core`.

**Guard sites** (one-liner helper `guard_static_destination(step, uri)`, compile-time).
The guard judges the **effective destination URI that reaches endpoint creation**:

- `step_compilers/endpoints.rs`: `compile_to` (`to` — also covers a `SkipTo`
  substitution target; an authored URI that a `SkipTo` rule replaces is never resolved
  and stays a document-load concern), `compile_to_layered` (`to_layered`),
  `compile_divert` (real leg `to`, copy leg `wire_tap`), the `WireTap` arm
  (`wire_tap`).
- `step_compilers/transforms.rs`: `Enrich` arm (`enrich`), `PollEnrich` arm
  (`poll_enrich` — the guard runs before the polling-consumer check).
- `route_compiler_ext.rs::resolve_error_handler`: `dlc_uri` (`dead_letter_channel`) and
  each policy `handled_by` (`handled_by`) — covers builder-authored
  `ErrorHandlerConfig` (`.dead_letter_channel(...)`, `.error_handler(config)`,
  `.on_exception(...).handled_by(...)`).

**Redaction at the new boundary (ADR-0051/ADR-0076)**: classification runs on the raw
authored URI exactly as blessed; only the RENDERED message at the compile boundary is
redacted, because the canonical `RegisterRoute` failure text is persisted into the
`RouteFailed` journal event. Rendering rule (review-round-4, containment-based):

- the URI field renders `camel_api::redact::redact_url(raw_uri)` (userinfo masked,
  query/fragment dropped behind sentinels, 256-byte cap);
- the token field renders the token text only when the redacted URI still CONTAINS it
  byte-for-byte — every token byte then provably survived redaction; otherwise
  (e.g. an unterminated `{{…` token that swallowed following query values) the token
  field renders `[redacted]`. The token CLASS, per-step qualifiers, message shape and
  the alternatives are unchanged, and the same `destination_rejection_error` builder
  renders both surfaces (the display variants are constructed `TemplateToken`s, not a
  second classifier).

The DSL document surface keeps its blessed 705 rendering (raw URI and raw token;
caller-facing load errors, not journaled) — the asymmetry is a recorded ruling, not
drift. Sentinel scenarios pin that synthetic credential bytes appear in NEITHER the
returned error NOR the persisted failure text, for both the URI field (userinfo +
`authPassword` query param) and a token-capture URI (unterminated mustache after the
credential). Clean test URIs (no userinfo/query, terminated tokens) render
byte-identical on both surfaces.

Compile-level tests pin the interception surface: a templated `SkipTo` target and a
templated `DivertCopyTo` copy leg are rejected, using the minimal component harness the
step-compiler tests already stand up.

**Error-handler guard in the DSL document load** (mission item 3): extend
`validate_error_handler` — the same place the existing error-handler load validations
run — to guard `dead_letter_channel` and each `on_exceptions` clause `handled_by`.
`from:` stays out. A DSL document therefore rejects at load; the compile-level guard is
the second net for non-document surfaces.

**Step names in the message**: `to`, `to_layered`, `wire_tap`, `enrich`, `poll_enrich`,
`dead_letter_channel`, `handled_by`. `to_layered` is a send, so the default clause
applies (no special qualifier); `wire_tap`/`enrich`/`poll_enrich` keep their blessed
qualifiers.

**Rulings (mission item 4, no code change):**

- `from:` stays unguarded: a source URI is resolved once at startup to create a
  consumer; there is no per-exchange meaning for a token in it, and the alternatives
  (`routing_slip`/`recipient_list`) are send-side patterns. A dynamic *source* would be
  a new feature with its own lifecycle design, not an extension of this guard.
- Language delegates (`${jsonpath:…}`, …) stay legal: the classifier is a namespace
  classifier with a blessed class list (header/body/exchangeProperty/property
  alias/exception + mustache); unknown namespaces are legal by design. The class list
  is authoritative and untouched.

**Cost** (park note): the backstop is one linear scan of the URI string per destination
per route build/compile. It sits on the same code path that already parses the URI and
creates the endpoint once; no per-exchange parsing or allocation is introduced.

**Red-first discipline** (mission deliverable): every rejection fixture uses a scheme
whose endpoint creation otherwise succeeds on `main` (`mock:x/...` with the mock
component registered, document-level loads needing no components), so the red
baseline records the silent acceptance — the expect-rejection assertion failing, not an
unrelated component error. Clean-counterpart fixtures use the same registered schemes;
`poll_enrich`'s clean fixture uses the polling-capable `file` component (dev-dep
addition to `camel-builder`), since `mock`/`seda` expose no `PollingConsumer`.

**Canonical sentinel test**: a `RegisterRoute` command rejected by the guard must carry
the token-class message both in the returned error and in the persisted Failed-state
failure text (`RuntimeExecutionAdapter::to_domain` maps the `CamelError` to
`DomainError::InvalidState(err.to_string())`, and `registration_failure_message`
persists that text verbatim — the test pins this so a future mapping cannot silently
truncate the diagnostic). The live canonical tests land in
`crates/camel-core/tests/runtime_commands_test.rs` (integration file: `--lib` never
compiles it), so the gate run includes
`cargo test -p camel-core --test runtime_commands_test` explicitly.

**Reviewer-fix rulings (spec-gate rounds 2–4, recorded for the park)**:

- Round 2–3 (adopted in round 4): URI redaction at the compile-boundary diagnostic via
  the canonical `camel_api::redact::redact_url` (ADR-0051 lists credential-bearing URLs
  as credential bytes; ADR-0076 owns the helper). The failure text persists into the
  `RouteFailed` journal event (`RuntimeExecutionAdapter::to_domain` ->
  `registration_failure_message` -> `aggregate.fail`), so this change's
  canonical-registration rejection is a NEW journal-bearing disclosure path for
  credential-shaped destination URIs; the round-2 "no new channel" argument missed
  that. Rendering-only; the classifier and the DSL surface stay blessed-raw.
- Round 4 (adopted pre-park, verified by the reviewer's synthetic probe): an
  unterminated `{{…` token runs to the END of the URI and can swallow a FOLLOWING
  `authPassword` value into the token field — redacting the URI field alone still
  leaks through the token field. Fix: containment rule above (token text prints only
  if the redacted URI still contains it; else `[redacted]`), keeping class,
  qualifiers, shape, alternatives and the DSL surface untouched.
Producers are built once at compile, as before.

## Affected crates

- `camel-core`: `destination_template` module (moved verbatim, now `pub`), guard helper
  + call sites in `step_compilers/{endpoints,transforms}.rs` and
  `route_compiler_ext.rs`, compile-boundary + error-handler + interception tests.
- `camel-dsl`: import path for the classifier; `validate_error_handler` extension;
  error-handler document tests.
- `camel-builder`: tests only (builder surface proof through
  `CamelContext::add_route_definition`); dev-dep addition of `camel-component-file`
  for the polling-capable clean `poll_enrich` fixture.

## Architecture boundaries

DSL layer keeps document-load validation (its job); Runtime (camel-core) owns the
compile/registration boundary guard on `BuilderStep`s; `camel-api` is untouched (no
contract-crate pollution — the hexagonal boundary test keeps policing layer imports;
the new core module imports nothing new). No component, language, or service crates
change.
