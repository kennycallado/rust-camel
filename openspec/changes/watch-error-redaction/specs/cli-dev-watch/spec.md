## ADDED Requirements

### Requirement: Route-file reload failure logging

When route discovery fails during the `camel run --watch` route-reload pass,
the watch boundary flattens the typed `DiscoveryError` at the CLI flattening
point (`flatten_discovery_error`) before it reaches the reload pass: the full,
unredacted error text SHALL be logged at DEBUG once, at that flattening point
(DEBUG carries the unredacted text by policy, mission 713 C3), and the
returned `CamelError::RouteError` SHALL carry only the operator route file
path (when the variant names one; the aggregate and no-file variants render
`<multiple files>`) and the variant's fixed snake_case failure class from the
closed `DiscoveryError::class()` set — never `var_name`, `route_id`,
`pattern`, `extension`, error, or source text. The reload-pass WARN SHALL
therefore contain only the abort report plus that flattened text: WARN SHALL
NOT carry document bytes in any shape, and no redaction heuristics run at the
watch boundary. The WARN SHALL be emitted on every discovery failure (actual
visibility remains subject to the operator's log-level filters), and the
reload pass SHALL abort without applying a diff when discovery fails — a
previously applied route set survives an aborted pass, and no reload outcome
is published from an aborted pass.

#### Scenario: credential-bearing fixtures flatten to the class-only shape

- **GIVEN** the ten credential-bearing discovery fixtures — namespace
  `https://user:pa${body}@host/x`, mustache `https://user:{{secret-sentinel}}@host/x`,
  mustache padded past the redaction output cap, `?`-inside-slot
  `https://user:{{secret-sentinel?x}}@host/x`, credential bytes before a
  clipped slot (`https://user:secret-sentinel{{tenant?x}}@host/x`), an `@`
  inside the slot (`https://user:{{piece@slot-tail-sentinel}}/x`), query
  credentials in scheme-less URIs (`kafka:orders?…&password=hunter2&topic={{topic}}`,
  `mcp:call?…&password=hunter2&tool={{tool}}`), a protocol-relative authority
  (`//user:secret-sentinel{{x}}@host/x`), and a backslash-window authority
  (`foo:\u:secret-sentinel{{x}}@e/`) — each embedded as the `error` text of a
  `DiscoveryError::Yaml { path: "routes/api.yaml", … }`
- **WHEN** each fixture goes through `flatten_discovery_error` and the reload
  pass logs the failure
- **THEN** the WARN line equals exactly
  `hot-reload: route discovery failed (reload aborted): Route error: routes/api.yaml (yaml_parse)`
  and contains no fixture sentinel beyond the class token (`hunter2`,
  `secret-sentinel`, `slot-tail-sentinel`, `pa${`, `${`, `{{` — the bare
  password prefix `pa` cannot appear because the equality pins the whole
  line)

#### Scenario: full load error text stays at debug

- **GIVEN** the same credential-bearing fixtures
- **WHEN** `flatten_discovery_error` runs
- **THEN** the full unredacted error text appears under a DEBUG-level capture
  and is absent under an INFO-floor capture (level-aware proof)

#### Scenario: credential-free failing document keeps the fixed shape

- **GIVEN** a failing route document whose flattened load error carries no
  credential bytes and no template slots
  (`DiscoveryError::Yaml { path: "routes/broken.yaml", error: "unknown field 'mode'" }`)
- **WHEN** `flatten_discovery_error` runs
- **THEN** the returned text is exactly
  `Route error: routes/broken.yaml (yaml_parse)` — the same fixed shape as the
  credential-bearing case, with no detail text

#### Scenario: aborted pass keeps the seeded route and publishes nothing

- **GIVEN** a watcher with a seeded route already applied and a stub
  `discover_fn` that fails discovery on the pass after the seed
- **WHEN** the failing pass runs
- **THEN** the WARN carries only the abort report and the flattened
  `Route error: <path> (<class>)` text, the seeded route still runs
  (`runtime_route_ids()` contains it), and no reload outcome is published
