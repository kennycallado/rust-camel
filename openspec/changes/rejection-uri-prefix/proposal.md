# Proposal: rejection-uri-prefix

## Why

Mission 713's compile-boundary rejection (`render_rejection`,
`crates/camel-core/src/lifecycle/adapters/step_compilers/mod.rs`) redacts the
template token but renders the URI through `camel_api::redact::redact_url`,
whose `?`/`#` truncation closes the authority window before the `@`. The
fixture `https://user:secret-sentinel{{tenant?x}}@host/x` therefore renders as
`... URI 'https://user:secret-sentinel{{tenant?[redacted]' ...` — the
credential prefix `secret-sentinel` survives (bd rc-gkuom, probed by mission
720). The rejection is reachable on the hot-reload per-action WARN whenever a
rebuild fails on a route carrying such a URI. The same builder is called with
the raw URI by the DSL load path (`camel-dsl/src/compile.rs:2656`), which
today echoes the whole credential-bearing URI — including query credentials
such as `kafka:orders?...&password=hunter2` — with no redaction at all.

## What Changes

- The shared builder `destination_rejection_error`
  (`crates/camel-core/src/destination_template.rs`) stops echoing URI text
  entirely: the message keeps `step`, the redaction-gated token (`[redacted]`
  when the token swallowed credential bytes), the token class, the per-step
  qualifier, and the `routing_slip` / `recipient_list` remediation hint.
- The token-containment rule (echo the token text only when the canonical
  redaction of the URI still contains it byte-for-byte) moves from the
  compile-boundary-only `render_rejection` into the shared builder, so the
  DSL load path inherits it. `render_rejection` is deleted — one renderer.
- Test updates: URI-fragment assertions in camel-dsl, camel-builder, and
  camel-core integration tests move to the new message contract (token +
  class + alternatives, never URI text); red-first tests prove both leak
  fixtures on `main`.
- Spec delta: MODIFY the two `dsl` requirements that own the rejection
  message (document guard and compile boundary), keeping every scenario
  header.

Not in scope: the classifier (`runtime_template_token`), the guard sites,
which URIs are rejected, `reload_watcher.rs` (mission 720's surface), and
`camel_api::redact` itself.

## Acceptance criteria

- A test asserting the rejection message for
  `https://user:secret-sentinel{{tenant?x}}@host/x` contains no
  `secret-sentinel` fails on `main` and passes after the fix.
- The same for the clipped Simple-token fixture
  `https://user:${header.secret-sentinel?x}@host/x` (the token renders
  `[redacted]` via the any-later-`@` veto), the later-window and
  slash-in-token counterexamples, and for the scheme-less
  query-credential fixture
  `kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}`
  through the DSL load path: no `hunter2` in the message.
- The canonical compile-boundary authority fixture asserts absence of the
  sentinel in BOTH the returned error and the persisted aggregate text.
- The 713 pins stay green: credential-free byte identity (guard renders
  exactly the builder output), captured-token `[redacted]`, credential-URI
  absence, per-action reload WARN carries no `URI '` text.
- Both surfaces (DSL load, compile boundary) render the new message through
  the one shared builder.

## Risk budget

Low. Message-text-only change on an existing guard; no classification,
routing, or endpoint behavior changes. Risk concentrates in stale message
pins (enumerated in design.md) and in the archive-safe MODIFIED delta shape.

Affected crates: camel-core, camel-dsl, camel-builder. Bd: rc-gkuom.
