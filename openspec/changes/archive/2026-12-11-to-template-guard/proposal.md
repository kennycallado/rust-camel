# Proposal: to-template-guard

## Why

`to:` is a static destination: `BuilderStep::To(String)` is documented "resolved at
start time", the declarative lowering passes the raw string, and `compile_to` →
`resolve_send` creates the endpoint at route-compile time. Consequence (rc-dvia7,
telephony team): `to: "http://pbx/x/${header.id}"` is accepted at load and the URI
is sent **literally** — the exchange never reaches the intended per-exchange
destination, silently.

The fix the team needs already exists: `routing_slip` evaluates one expression per
exchange, routes through the resulting URI list, and caches resolved endpoints
(`cache_size` default 1000). The remaining defects are discoverability and the
silent footgun. bd: **rc-dvia7**.

## What Changes

- **Load-time guard** in `camel-dsl`: a route document whose static destination URI
  carries a runtime-namespace template token in the **URI location** (the text
  before the first `?`) is rejected when it loads, with an error naming the URI,
  the offending token, its token class, and the two supported alternatives
  (`routing_slip`, `recipient_list`).
  - Rejected token classes: `${header.…}`, `${body}` (bare or scoped),
    `${exchangeProperty.…}` (and its `property.` alias in the simple dialect,
    reported with the same class name), `${exception…}`, and the mustache
    `{{…}}` form (anywhere in the URI).
  - `${env:…}` and `${arg:…}` stay legal — they are resolved at load by
    `camel-dsl/src/env_interpolation.rs` before this check. Query-parameter
    values are not guarded: components own their per-exchange parameter
    evaluation (e.g. the file component's `fileName`). The guard classifies
    namespaces; it is not a `${` substring ban.
  - Steps guarded: `to`, `wire_tap`, `enrich`, `poll_enrich` (the complete
    static-destination set of `DeclarativeStep`, including nested positions:
    `cache.on_miss` and `circuit_breaker.fallback`) and the canonical-JSON
    `to` / `wire_tap` steps (the complete set of `CanonicalStepSpec`). The Rust
    builder (incl. `to_layered`) is out of scope — not a route document.
- **Docs**: a "dynamic destination" subsection under `to` in
  `docs/src/yaml-dsl/step-verbs/basic.md` and a cross-link from
  `docs/src/eip/routing-slip.md`, showing the one-element `routing_slip` recipe,
  the two caveats (one evaluation per exchange; `,` delimiter default) and the
  endpoint cache.

Explicitly excluded (bd resolution): making `to:` dynamic, changing
`routing_slip`/`recipient_list` semantics, touching the endpoint resolver or route
lifecycle, changing `env_interpolation` behaviour or the `${env:}`/`${arg:}`
grammar.

## Acceptance criteria

- `to: "…${header.x}"`, `…${body}`, `…${exchangeProperty.x}`, `…${exception.message}`,
  `…{{tok}}` fail at document load **when the token sits in the URI location**;
  each error names `routing_slip`.
- `wire_tap`, `enrich`, `poll_enrich` templated URIs fail the same way; nested
  occurrences (`cache.on_miss`, `circuit_breaker.fallback`) fail too.
- `${env:VAR}` / `${arg:NAME}` in `to:` (through the injected-lookup and job-path
  seams) still load; a plain URI containing bare `$` or `{` still loads;
  `to: "file:/tmp/out?fileName=${header.id}.txt"` still loads (query value);
  `routing_slip: { simple: "…${header.x}" }` still loads.
- Canonical JSON `to`/`wire_tap` with a runtime token is rejected.
- Docs state the one-evaluation and delimiter caveats and the cache.

## Risk budget

- The guard must not reject `${env:}`/`${arg:}`, a bare `$`, or any URI without a
  runtime token — false positives are the main risk; the classifier is a pure,
  unit-tested function.
- Extending the guard to other step kinds, or to the builder /
  `RegisterRoute` lowering paths, is out of bounds; nested occurrences of the
  guarded step kinds are in scope.

## Affected crates

`camel-dsl` (guard + tests), docs (no crate change). Spec delta: `dsl`.
