## ADDED Requirements

### Requirement: Lazily started resources report Degraded until first use

The health subsystem SHALL classify a lazily started resource (an XML
bridge sidecar, a producer pool) that has not been used yet as `Degraded`,
never `Unhealthy`: readiness covers only what the process owns, so an
unlaunched resource SHALL NOT by itself fail readiness. Only a start or
load failure, probe-observed failure, or probe timeout that the resource's
own readiness probe observes SHALL classify the resource `Unhealthy`; this
classification is scoped to the resource's own readiness probe and SHALL
NOT exclude other checks from rendering the route unhealthy. Once the resource has started
and its probe affirmatively reports the resource healthy, the probe SHALL
report `Healthy`. The WASM load state SHALL be tracked per endpoint: each
endpoint's load state determines only that endpoint's own probe result,
never another endpoint's. Aggregation across probes SHALL follow the
worst-status order `Unhealthy` > `Degraded` > `Healthy`; an unstarted
resource's `Degraded` never masks a real `Unhealthy` on the same route.

#### Scenario: Unstarted lazy resource is classified Degraded and does not fail readiness

- **GIVEN** a route whose lazily started resource has not been launched
  yet — an XSLT bridge not yet launched, a CXF or JMS bridge slot or SQL
  producer pool not yet created, or a WASM endpoint not yet loaded — and
  no other health check on the route reports a worse status
- **WHEN** the resource's readiness probe runs
- **THEN** the probe reports `Degraded` and the route's aggregate
  readiness is `Degraded` (unconditional, regardless of runtime state);
  when aggregate runtime readiness is `Healthy` or `Degraded`, readiness
  serves HTTP 200 with the pod Ready, and when any other route or runtime
  service reports `Unhealthy`, readiness serves HTTP 503 per the
  health-probe-bodies status-code mapping while this route's probe result
  is unchanged

#### Scenario: Real start or load failure of the resource is classified Unhealthy

- **GIVEN** a lazily started resource whose start or load failure,
  probe-observed failure, or probe timeout is observed by the resource's
  own readiness probe (a route-level failure the resource probe does not
  observe is governed by worst-status aggregation, not by this
  classification)
- **WHEN** the resource's readiness probe runs
- **THEN** the probe reports `Unhealthy` and the route's readiness serves
  HTTP 503 with the pod NotReady

#### Scenario: Started resource with an affirmative probe result reports Healthy

- **GIVEN** a lazily started resource that has been started and whose
  probe call completes with an affirmative healthy result
- **WHEN** the resource's readiness probe runs
- **THEN** the probe reports `Healthy`

#### Scenario: WASM load state is independent per endpoint

- **GIVEN** two WASM endpoints served by the same component, where the
  first endpoint failed to load and the second has not been used yet
- **WHEN** each endpoint's readiness probe runs
- **THEN** the first endpoint's probe reports `Unhealthy` (load failure)
  and the second endpoint's probe reports `Degraded` (not loaded), each
  determined by its own endpoint load state and independent of the other
  endpoint's probe result
