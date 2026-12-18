## MODIFIED Requirements

### Requirement: typed SEDA terminal-config-error classification

The SEDA crate SHALL classify a pipeline error as a terminal
configuration error only when the error carries the crate's typed
terminal-config marker — an `EndpointCreationFailedWithSource` whose
source chain, within the classifier's bounded walk depth of 8 source
hops, contains the marker type. The marker type SHALL NOT be
constructible or nameable outside the SEDA crate. Message text SHALL
play no part in classification. The crate SHALL construct every
terminal-config rejection through in-crate constructors, and each
rejection's outer detail SHALL stay byte-identical to its canonical
wording: the multipleConsumers+wait rejection keeps the historical
wording (`multipleConsumers=true with waitForTaskToComplete != Never is
not supported — a single request cannot have N valid replies without
aggregator semantics`), and the endpoint-config-conflict rejection uses
the canonical conflict wording `endpoint '<name>' already exists with
different config: '<existing-uri>' (existing) vs '<requested-uri>'
(requested): <diffs>`, produced when an endpoint is requested with a
config incompatible with the existing endpoint state of the same name.
The conflict detail SHALL name both endpoint URIs — the
already-registered endpoint's URI and the newly requested endpoint's
URI, labeled by registration order (`existing` is the URI that first
created the shared state; compatible registrations do not replace it) —
followed by every mismatching compared field with both values (the
compared fields remain exactly `size`, `multipleConsumers`,
`exchangePattern`, `concurrentConsumers`). Both URIs SHALL be rendered through a safe
diagnostic filter built on the shared URI parser's pair enumeration
(`RAW(...)` boundary-aware splitting, percent-decoded key matching):
only pairs whose decoded key is a recognized seda parameter reach the
detail, in their original order; unrecognized or sensitive URI material
SHALL be suppressed and never echoed, and a `RAW(...)`-delimited value
SHALL stay within its pair span (it can never forge a phantom pair).
URI acceptance itself is unchanged. The boot-level rule is
proven by a static `from:`/`to:` route fixture: a mismatching pair fails
boot with the enriched detail (a static route compiles its `to:` endpoint
before it creates the `from:` endpoint, so the `to:` URI is `existing`
and the `from:` URI is `requested`), a matching pair boots past endpoint
creation. The marker SHALL cover both terminal variants
— the multipleConsumers+wait conflict and the endpoint config
conflict. The marker's own Display SHALL be non-canonical diagnostic
text that never equals a canonical rejection message.
`is_seda_terminal_config_error` SHALL report true for an error carrying
either marker variant within the walk limit, and
`is_direct_startup_race` SHALL report false for the same (both
combinations are deterministic — no consumer timing and no retry can
ever satisfy them), and true when the marker sits deeper than 8 source
hops (bounded walk; boundary tested at the limit and beyond). The plain
`EndpointCreationFailed` variant SHALL never classify as a
terminal-config error.

#### Scenario: genuine multipleConsumers+wait reject fails fast

- **GIVEN** a SEDA fanout endpoint (`multipleConsumers=true`) with an
  active consumer and a producer whose `waitForTaskToComplete` is not
  `Never`
- **WHEN** the producer send rejects through the terminal-config
  constructor
- **THEN** `is_seda_terminal_config_error` reports true and
  `is_direct_startup_race` reports false (terminal, no retry)

#### Scenario: genuine endpoint config conflict fails fast

- **GIVEN** a SEDA endpoint state registered for name `<n>` with one
  config, and an endpoint creation request for the same name with an
  incompatible config (for example a different `size`)
- **WHEN** `create_endpoint` rejects through the config-conflict
  constructor
- **THEN** `is_seda_terminal_config_error` reports true and
  `is_direct_startup_race` reports false (deterministic conflict, no
  retry on any arm)

#### Scenario: config-conflict rejection detail stays byte-identical

- **GIVEN** an endpoint request whose config conflicts with the existing
  endpoint state (`size: 10 vs 5` diff)
- **WHEN** the rejection renders
- **THEN** the outer detail reads exactly `endpoint '<name>' already
  exists with different config: '<existing-uri>' (existing) vs
  '<requested-uri>' (requested): size: 10 vs 5` (the canonical conflict
  wording naming both endpoint URIs and the diff)

#### Scenario: config-conflict detail names both endpoint URIs

- **GIVEN** a static route whose `from:` is `seda:q?size=10` and whose
  `to:` is `seda:q?size=5` (the camel-112 producer/consumer pair)
- **WHEN** the route boots — the `to:` endpoint compiles first (existing
  `seda:q?size=5`), then the `from:` endpoint requests (requested
  `seda:q?size=10`) and the config conflict fails the boot
- **THEN** the rendered failure text contains both `seda:q?size=5` and
  `seda:q?size=10` with the diff `size: 5 vs 10`, labeled `existing` and
  `requested` respectively (typed classification is asserted at the
  component-level scenarios, not at this rendering seam)

#### Scenario: config-conflict detail suppresses unrecognized URI material

- **GIVEN** an endpoint registered as `seda:q?size=10&password=sentinel`
  and a second endpoint creation request for `seda:q?size=5` — and a
  second registration pair `seda:r?size=10&password=RAW(a&size=sentinel&z=b)`
  versus `seda:r?size=5`, where the `RAW(...)` span contains what looks
  like a `size=sentinel` pair
- **WHEN** the second registrations reject with the config conflict
- **THEN** the error text renders the existing URIs as the safe
  `seda:q?size=10` and `seda:r?size=10`, and contains neither `password`
  nor `sentinel` nor a phantom `size=sentinel` pair (the `RAW(...)` span
  stays within its unrecognized pair, which is dropped whole)

#### Scenario: config-conflict detail names every differing field

- **GIVEN** an endpoint registered as `seda:mm?size=100` and a second
  endpoint creation request for `seda:mm?size=200&multipleConsumers=true`
  (two compared fields differ)
- **WHEN** the second registration rejects with the config conflict
- **THEN** the error text names both differing fields with values —
  `size: 100 vs 200` and `multipleConsumers: false vs true` — in the one
  detail

#### Scenario: matching same-name config still boots

- **GIVEN** a static route whose `from:` is `seda:ok?size=10` and whose
  `to:` is `seda:ok?size=10` (equivalent compared config)
- **WHEN** the route boots and endpoint creation runs for both endpoints
- **THEN** no config conflict fires — both endpoints share the one
  endpoint state, and any residual send failure is of a different class
  (for example the no-active-consumers gate), never
  `already exists with different config`

#### Scenario: foreign imitation of the config wording stays retryable

- **GIVEN** a plain `EndpointCreationFailed` whose text byte-matches the
  canonical config-conflict wording
- **WHEN** the classification runs
- **THEN** `is_seda_terminal_config_error` reports false and
  `is_direct_startup_race` reports true (typed provenance only)

#### Scenario: typed source without the terminal-config marker stays retryable

- **GIVEN** an `EndpointCreationFailedWithSource` whose source chain
  carries a foreign error type instead of the marker
- **WHEN** the classification runs
- **THEN** `is_seda_terminal_config_error` reports false and
  `is_direct_startup_race` reports true

#### Scenario: terminal-config marker at exactly the walk limit classifies

- **GIVEN** an endpoint-creation failure whose source chain carries the
  typed terminal-config marker at exactly 8 source hops
- **WHEN** the classification runs
- **THEN** `is_seda_terminal_config_error` reports true and
  `is_direct_startup_race` reports false (inclusive limit)

#### Scenario: terminal-config marker beyond the walk limit stays retryable

- **GIVEN** an endpoint-creation failure whose source chain carries the
  typed terminal-config marker deeper than 8 source hops
- **WHEN** the classification runs
- **THEN** `is_seda_terminal_config_error` reports false and
  `is_direct_startup_race` reports true (bounded walk, boundary tested)
