# Design: seda-config-mismatch-error

## Audit — where the equality is enforced today

- **Single site, role-agnostic.** `SedaComponent::create_endpoint(uri)`
  (`crates/components/camel-component-seda/src/lib.rs:880`) parses
  `SedaConfig::from_uri(uri)` then calls `get_or_create_state`
  (`lib.rs:845`). Producer and consumer endpoints both resolve through this
  one site during route boot — there is no separate producer/consumer
  validation. The conflict fires when the **second** same-name endpoint
  registers; the component cannot see producer/consumer roles there, so the
  message labels the URIs by registration order (`existing` vs `requested`)
  — `existing` is the URI that first created the shared state (later
  compatible registrations do not replace it), `requested` is the
  conflicting request. In the camel-112 static-boot scenario the route
  compiles its `to:` (producer) endpoint before it creates the `from:`
  (consumer) endpoint, so the producer's URI is `existing` and the
  consumer's URI is `requested`; send-time producer registration
  conflicts the other way (the booted `from:` is then `existing`).
- **What is compared** (`SedaConfig::is_compatible_with`, `lib.rs:291`):
  exactly `size`, `multipleConsumers`, `exchangePattern`,
  `concurrentConsumers`. Producer-only options (`blockWhenFull`,
  `discardIfNoConsumers`, `timeout`, `waitForTaskToComplete`) are
  deliberately NOT compared — each endpoint keeps its own `ProducerConfig`
  (`lib.rs:943`). A mismatch is any non-empty subset of the four compared
  fields; the current message already lists each field with both values.
- **Current error text**: `endpoint '<name>' already exists with different
  config: <field>: <a> vs <b>, ...` — queue name + field diffs, but no
  endpoint URIs. Today `is_compatible_with` itself formats this full
  historical detail; the design changes it to return only the diff list,
  with the final detail assembled in `get_or_create_state` where both URIs
  are in scope.
- **URI echo hazard**: seda accepts and ignores unrecognized query pairs
  (`SedaUriConfig` parses only its annotated params), so a raw-URI echo
  could surface arbitrary caller-supplied material (for example
  `password=<sentinel>`) in the error. Both URIs are therefore rendered
  through a safe diagnostic filter before they reach the detail.
- **Error carrier**: `endpoint_config_conflict_rejection` (`lib.rs:664`)
  wraps the detail in `CamelError::EndpointCreationFailedWithSource` with
  the crate-private typed marker `TerminalConfigError::EndpointConfigConflict`
  in the source chain. Classification (`is_seda_terminal_config_error`,
  consumed by camel-cli job detretry) is typed-provenance only (rc-3px7o):
  text never participates, so enriching the detail cannot change the
  failure class or the fast-fail (no-retry) behavior.
- **Gap**: `SedaEndpointState` (`lib.rs:405`) stores the first
  registration's `SedaConfig` but not its URI, so the existing endpoint's
  URI is unavailable at the conflict site.

## Approach

Smallest change; no new error kinds (the existing
`EndpointCreationFailedWithSource` detail carries arbitrary text):

1. `SedaEndpointState` gains an `origin_uri: String` field holding the
   SAFE rendering of the first registration's URI (later compatible
   registrations do not replace it); `SedaEndpointState::new(config,
   origin_uri)` — the six test-call sites updated mechanically.
2. `get_or_create_state(config, uri)` threads the requested URI in; on
   mismatch the canonical conflict detail becomes
   `endpoint '<name>' already exists with different config: '<safe(existing-uri)>' (existing) vs '<safe(requested-uri)>' (requested): <diffs>`
   where `<diffs>` is the unchanged per-field fragment list (`size: 10 vs
   5, ...`). `is_compatible_with` changes to return only the diff list
   (today it formats the full historical detail); the final text is
   assembled in `get_or_create_state` where both URIs are in scope.
3. Safe diagnostic rendering: a `safe_uri_render(uri)` helper built on the
   SHARED parser's pair enumeration — `camel_component_api::raw_query_pairs`
   (re-exported from camel-endpoint `uri.rs`; camel-component-api is already
   a seda dependency, so no new dep and no semantics drift). It splits
   query pairs honoring `RAW(...)` boundaries and returns percent-decoded
   keys with raw pairs; the helper keeps pairs whose decoded key is one of
   the eight recognized seda parameter names (`size`,
   `concurrentConsumers`, `multipleConsumers`, `blockWhenFull`,
   `discardIfNoConsumers`, `timeout`, `waitForTaskToComplete`,
   `exchangePattern`), preserving pair order, and drops everything else
   (unknown keys are ignored by the parser anyway — semantically no-ops, so
   the rendered URI stays semantically faithful). RAW-delimited values stay
   within their pair span, so a value like `RAW(a&size=sentinel&z=b)` can
   never forge a phantom `size=sentinel` pair. Recognized values are
   parser-validated numerics/bools/enums, so a conflict can only ever
   carry safe values. URI acceptance itself is NOT changed. An ordinary
   URI like `seda:q?size=10` renders byte-identical.
4. Boot-level proof: the route-level fixtures are static `from:`/`to:`
   route boots in the camel-cli job harness. Boot order matters: a static
   route compiles its `to:` endpoint BEFORE it creates the `from:`
   endpoint (route_controller compile path), so in the mismatching fixture
   (`from: seda:q?size=10`, `to: seda:q?size=5`) the `to:` URI is
   `existing` and the `from:` URI is `requested` — the diff reads
   `size: 5 vs 10`. (Send-time producer registration conflicts the other
   way — against the already-booted `from:` — which is why the existing
   camel-cli send-seam tests pin `size: 10 vs 5`; both orders are
   exercised by the two harnesses.) The route-boot seam renders the
   component error as a `DomainError::InvalidState` failure, so the boot
   fixture asserts the failure and the enriched text fragments only;
   typed-marker classification assertions stay at component level and the
   existing CLI retry seam. The matching variant (`from: seda:q?size=10`,
   `to: seda:q?size=10`) boots past endpoint creation (any residual
   failure, e.g. the no-active-consumers gate, proves the conflict did not
   fire). The byte-pin, two-field, and sentinel-suppression checks stay at
   component level.
5. Byte-pin updates: in-crate `config_conflict_detail_byte_identical`
   re-pins the new canonical wording (exact equality kept); the
   synthetic-imitation fixture text follows the new wording; the two
   camel-cli substring assertions gain the both-URIs fragments.

Behavior beyond the text is untouched: still a deterministic terminal boot
failure, still `EndpointCreationFailedWithSource` + typed marker.

## Affected crates

- `camel-component-seda`: state field, conflict text, tests.
- `camel-cli`: two test files' substring assertions (tests only, no source
  change).

## Architecture boundaries

Component-layer only (error diagnostics inside one component). No Runtime,
DSL, Services, Languages, or Functions surface changes. The typed-marker
classification contract with camel-cli (rc-3px7o / rc-zovuy) is preserved —
only the canonical conflict detail changes; the marker's Display stays
non-canonical and never equals a canonical message.

## Alternatives considered

- **New error kind carrying structured fields** — rejected: the mission
  says pick the smallest change; the existing variant already carries the
  fields as text, and no consumer parses structured fields.
- **Producer/consumer role labels in the text** — rejected: the conflict
  site is role-agnostic (see audit); labeling by registration order is the
  truthful wording and still names both URIs.
- **Storing the URI in the endpoints map beside the state** — rejected:
  a `HashMap<String, (Arc<_>, String)>` reshapes a shared structure for the
  same information; one field on the state is smaller.

## Phases

Single phase (single coherent slice: audit-informed text enrichment +
re-pinned tests + spec delta).
