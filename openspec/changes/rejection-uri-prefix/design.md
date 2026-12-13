# Design: rejection-uri-prefix

## Approach

The rejection message is rendered by one shared builder,
`camel_core::destination_template::destination_rejection_error(step, uri,
token)`, called from both surfaces: the DSL document load guard
(`camel-dsl/src/compile.rs:2656`, raw URI) and the camel-core compile
boundary (`step_compilers/mod.rs:404` `render_rejection`, `redact_url`-ed
URI). The fix lands once in the builder; both surfaces inherit it.

### Rendering shape: (a) drop URI detail entirely

The mission offers two shapes. Shape (b) — emit only the common prefix of
the raw URI and `redact_url(uri)` — was analyzed and REJECTED with a
concrete counterexample: it fails the mission's own primary fixture.

`redact_url` enumerates authority windows from maximal `/` runs, and each
window ends at the next `/`, `?`, or `#`. For
`https://user:secret-sentinel{{tenant?x}}@host/x` the first window closes at
the `?` INSIDE the mustache token, so the window content is
`user:secret-sentinel{{tenant` — it contains no `@`, no userinfo is masked,
and the render truncates at that same `?`:

- raw:      `https://user:secret-sentinel{{tenant?x}}@host/x`
- redacted: `https://user:secret-sentinel{{tenant?[redacted]`

The common prefix of these two strings is
`https://user:secret-sentinel{{tenant?` — the credential survives inside
it. The guarantee behind shape (b) ("cannot contain a byte the redactor
masked") is true but insufficient: these bytes were never masked, because
the `?`-in-token defeated the window scan. `window_has_at_sign` (the
fail-closed gate) uses the same window enumeration and also returns false
here, so `redact_url_fail_closed` does not rescue shape (b) either. Fixing
`redact_url` itself is out of scope: it is the canonical redactor for many
surfaces, and bd rc-gkuom scopes the fix to 713's rejection surface.

Shape (a): the builder omits the URI field entirely. The message becomes:

```
step '{step}' contains runtime template token '{token| [redacted]}' ({class}): static destination URIs are sent literally{step_clause}; use routing_slip for a single computed destination or recipient_list for fan-out
```

Precision (bless round 1): the requirement forbids the URI FIELD, not all
URI-derived text — the token itself is URI-derived and stays, gated.

Usefulness is retained per the mission: the author learns the failing step,
the offending token (when safe), the token class, and the remediation hint;
the URI lives in the document the author just edited.

### Token gates: containment AND the any-later-@ veto

The 713 containment rule stays necessary but is NOT sufficient (bless
rounds 1-2 found the residual shapes). The token text is echoed only when
BOTH gates pass.

1. Containment: `redact_url(uri).contains(token.text())` byte-for-byte.
2. Any-later-`@` veto (bless round 2 formulation, replacing the
   first-`@`/first-introducer offset rule of round 1): let `token_start` =
   `uri.find(token.text())`. If `uri[token_start..]` contains ANY `@`, the
   token renders `[redacted]`. Rationale: `authority_windows` closes each
   window at the next `/`, `?`, or `#`, so a `/`, `?`, or `#` inside or
   before the token leaves the apparent userinfo up to a LATER `@` unmasked
   in the render; a first-`@` comparison cannot see that (counterexamples,
   all killed by the veto):
   - `https://user:${header.secret-sentinel?x}@host/x` — the classifier
     clips the token at `${header.secret-sentinel` (the location scan stops
     at the `?`) and that text survives the render byte-for-byte;
   - `https://name@outer/a//user:${header.secret-sentinel?x}@host/x` — the
     FIRST `@` belongs to a benign earlier window, so an intro/at offset
     gate stays inert while the later window leaks;
   - `https://user:secret{{a/b}}@host/x` — the `/` inside the token closes
     the window before an `@` no window ever covers.
   The veto is conservative (over-masking is the established precedent in
   `redact.rs`): tokens after the last `@`, and URIs with no `@`, fall
   through to gate 1 only. `token_start` is found with
   `uri.find(token.text())` — always found by construction (tokens are
   sliced from the URI); `None` vetoes (conservative).

The gates live in the builder (no classifier change: `TemplateToken` keeps
carrying text only; no redactor change). Simulation of the veto against 11
fixtures (all pins, all four leak shapes, both counterexamples) echoes
tokens only for `mock:x/${header.id}`, `mock:x/${body}`, and the
`mock://...@host/x/${header.id}?...` pin URI (its `@` precedes the token)
— every fixture with a sentinel renders `[redacted]`.

### One renderer

The gates move from `render_rejection` (compile-boundary only) into the
shared builder, which fixes the DSL load path twice over: it echoed the
raw URI, and it had no containment check at all (an unterminated token
such as `{{id?authPassword=leaked-sentinel` swallowed a query credential
verbatim there). `render_rejection` is deleted;
`guard_static_destination` calls the builder directly with the raw URI and
raw token. One renderer.

## Affected crates

- camel-core: builder rewrite + containment; delete `render_rejection`;
  new builder/guard tests (authority + scheme-less fixtures).
- camel-dsl: no source change (its guard already delegates to the
  builder); loader-test URI-fragment pins move to the new contract; new
  red-first loader test for the scheme-less fixture.
- camel-builder: `destination_guard_test.rs` URI-fragment pins move to
  token pins.
- camel-core `tests/runtime_commands_test.rs`: two fragment arrays drop the
  URI entry.

## Architecture boundaries

Runtime-only message rendering inside camel-core's destination-template
module; the camel-core → camel-api `redact` edge already exists. The DSL
keeps no language-crate dependency; the classifier, the guard sites, the
rejected-URI set, and `reload_watcher.rs` are untouched. Synthetic
credential bytes appear in neither the returned error nor the persisted
`RouteFailed` text (unchanged invariant, now true for the authority
fixture too).

## Test-update inventory (stale URI-fragment pins)

All pin token/class/alternatives that survive; only the URI fragment is
dropped (or narrowed to the token):

- camel-dsl `compile.rs` tests: header-location (3 variants), body/
  exchangeProperty/exception, property alias, mustache, wire_tap/enrich/
  poll_enrich (`shared` array), nested on_miss + breaker fallback,
  canonical to/wire_tap, error-handler `dead_letter_channel` and
  `handled_by`.
- camel-builder `destination_guard_test.rs`: to, to_layered, wire_tap,
  enrich, poll_enrich (`p-${header.id}` → `${header.id}`), dlc, handled_by.
- camel-core `runtime_commands_test.rs`: `canonical_register_rejects_templated_to_with_persisted_failure`
  fragments (shared with the persisted-text assertion),
  `canonical_register_rejects_templated_wire_tap`.
- camel-core `src/lifecycle/adapters/step_compilers/endpoints.rs`: six
  interception-guard pins (`compile_rejects_templated_to_uri`,
  `_layered_to_uri`, `_wire_tap_uri`, `_skip_to_target` — which additionally
  gains a URI-absence assertion, `_divert_real_leg`, `_divert_copy_leg`)
  drop the full-URI entry for the bare token.
- camel-core `step_compilers::guard_tests`: all three tests stay green
  unchanged (byte identity compares guard output to builder output; the
  credential tests assert absence/class only).
- camel-cli `run_tests.rs` `credential_fixture_details`: flattener INPUTS
  constructed manually — they keep passing and keep guarding the mission-720
  flattener contract; untouched.

## Red-first evidence (expected on `main`)

1. Builder, authority fixture:
   `destination_rejection_error("to", "https://user:secret-sentinel{{tenant?x}}@host/x", &token)`
   — message contains `secret-sentinel` (RED), must not (plus the `URI '`
   field must be absent).
2. Builder, Simple clipped-token fixture:
   `destination_rejection_error("to", "https://user:${header.secret-sentinel?x}@host/x", &token)`
   — the clipped token `${header.secret-sentinel` passes containment on
   `main`... (RED via the URI field today; post-fix the any-later-`@` veto
   renders the token `[redacted]`).
3. Guard, authority fixture via `guard_static_destination` — RED (leaks
   through the `?`-truncated render).
4. Builder, scheme-less fixture
   `kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}` —
   message contains `hunter2` (RED).
5. DSL loader, ALL THREE fixtures in route documents — the authority
   fixture, the Simple clipped-token fixture, and the scheme-less fixture —
   each load error contains its sentinel (RED; raw echo today); post-fix
   all three messages name token/class/alternatives with the URI field
   omitted and no sentinel bytes.
6. Canonical compile boundary, authority fixture through `RegisterRoute`
   (`camel-core/tests/runtime_commands_test.rs`, next to
   `canonical_register_redacts_credential_uri_sentinels`): assert BOTH the
   returned error AND the persisted aggregate `Failed` text contain no
   `secret-sentinel` and no `URI '`, and name the exact token field
   `runtime template token '[redacted]'` + class + alternatives. The
   existing `canonical_register_redacts_credential_uri_sentinels` gains a
   `runtime template token '${header.id}'` pin (returned + persisted): its
   `@` precedes the token, so the veto must NOT fire.

Existing pins re-checked under the veto (all stay green unchanged):
`guard_message_is_byte_identical_for_credential_free_uris` (no `@` — veto
inert), `guard_renders_credential_uri_redacted` (the `@` precedes the
token; no later `@` — veto inert, containment passes),
`guard_renders_captured_token_redacted` (containment renders
`[redacted]`), `canonical_register_redacts_credential_uri_sentinels` (same
shape as the guard pin), `canonical_register_redacts_captured_token_sentinels`
(`runtime template token '[redacted]'` still matches), and the
camel-builder/camel-dsl token pins (`mock:` URIs carry no `@` after the
token).
