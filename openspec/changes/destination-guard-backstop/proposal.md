# Proposal: destination-guard-backstop

## Why

Mission 705 (rc-dvia7) added a load-time guard in `camel-dsl` (`destination_template.rs`)
that rejects a static destination URI carrying a runtime template token (`${header.id}`,
`${body}`, `{{…}}`, …), naming `routing_slip` / `recipient_list` as the alternatives. The
guard is scoped to route-document load, so four recorded holes remain (bd rc-811ii):
a templated destination still reaches an endpoint when the route arrives through

1. the canonical `RegisterRoute` lowering in `camel-core` (`handle_register` ->
   `canonical_step_to_builder_step_at`) — no route document is loaded;
2. the Rust builder surface (`RouteBuilder::to` / `to_layered` / `wire_tap` / `enrich` /
   `poll_enrich` -> `RouteDefinition` -> `CamelContext::add_route_definition`);
3. route-level error-handler destinations (`dead_letter_channel`, `handled_by`) — static
   destination URIs outside the guarded step set.

Item 4 (`from:` sources and language delegates such as `${jsonpath:…}`) needs a recorded
ruling, not a code change: the token-class list is blessed and stays authoritative.

A templated URI is sent **literally** to the external system (the token text becomes the
URL/path), which is a correctness defect on every authoring surface, not only on
documents. The guard must fire at route compilation/registration time — never at first
exchange. The builder path never builds a canonical spec (`RouteBuilder::build()`
produces a `RouteDefinition` compiled by the camel-core step compilers), so the
backstop sits at the compile boundary, not in builder `build()` or canonical
validation.

## What Changes

- **Backstop at the camel-core compile boundary** (chosen over `camel_api`
  `validate_steps`, which never sees the builder `RouteDefinition` surface nor
  `enrich`/`poll_enrich`): one guard on the effective destination URI exactly where the
  route compiles and endpoints are created — `To`, `LayeredTo`, the `WireTap` arm, the
  real leg and copy leg of `DivertCopyTo` interception, `Enrich`, `PollEnrich` step
  compilers, plus `dlc_uri` and `handled_by` in error-handler resolution. The guard
  fires at route compilation/registration — never at first exchange.
- **Classifier reuse, no fork**: `destination_template.rs` moves from `camel-dsl` to
  `camel-core` as a public module so both the document guard (DSL) and the compile
  backstop (core) call the same classifier and error builder. Token classes, the
  location boundary (first `?`), `${env:}`/`${arg:}` legality, escaped forms, and the
  alternatives list are untouched.
- **Error-handler guard in the DSL** at the same place the existing error-handler load
  validations run (`validate_error_handler`): route-level `dead_letter_channel` and
  `on_exception` `handled_by` URIs.
- **Rulings recorded** (no code change): `from:` stays unguarded (a templated *source*
  is a different question — consumers resolve once, the alternatives are send-side
  patterns); language delegates stay legal because the namespace classifier's blessed
  class list is authoritative.
- Tests per surface — canonical route, builder `to`, `to_layered`, `wire_tap`, `enrich`,
  `poll_enrich`, `dead_letter_channel`, `handled_by` — each rejecting a templated URI
  with the same shaped error and accepting a clean one; **red on `main` first**, failure
  text recorded.

### Affected crates

`camel-core` (classifier module + compile-boundary guard + tests), `camel-dsl`
(classifier call sites now import from core; error-handler guard + tests), `camel-builder`
(tests only, proving the builder surface). No crate versions, no classifier behavior
changes, no `.opencode`/`.github`/ADR edits.

### References

- bd: rc-811ii (discovered-from rc-dvia7, closed as 35b355586)
- Blessed classifier: `crates/camel-dsl/src/destination_template.rs` (moves verbatim)
- Mission order: `.opencode/fleet/orders/713-destination-guard-backstop-mission.md`

## Acceptance criteria

- Every surface listed above rejects `http://x/${header.id}`-shaped URIs at
  build/registration with the 705-shaped message (URI, token, class, both alternatives,
  per-step qualifier) and accepts the clean counterpart.
- Red-then-green evidence per surface on `main` first, failure text recorded in the
  park report.
- The backstop runs once per route build; no per-exchange parsing is introduced.
- `cargo test -p camel-dsl`, `cargo test -p camel-core --lib`, `cargo test -p camel-builder`,
  the hexagonal boundary suite, workspace `--lib`, clippy on touched crates, and
  `scripts/gates-local.sh` all pass; `openspec validate` passes.

## Risk budget

- Low risk: the guard reuses a blessed classifier verbatim; the only behavioral delta is
  that previously silently-broken routes now fail at load/registration with a pointed
  error.
- Accepted: `to_layered` carries no special message qualifier (it is a send; the default
  clause applies), and a `SkipTo`-intercepted templated URI that never resolves is not
  rejected by the compile backstop (documents already reject it at load).
- Out of bounds: changing the classifier, its classes, the alternatives list, `from:`
  guarding, language delegates, `.opencode/*`, `.github/*`, `flake.nix`, ADRs.
