## ADDED Requirements

### Requirement: Load-time host capability admission

The system SHALL validate every route against the installed host profile at
registration and at compilation (which serves hot-reload prepare and dry-run),
rejecting a route the profile cannot run with the typed
`CamelError::HostCapability`. The native profile SHALL pass host admission for
every route. The verdict SHALL depend only on the route and the admission
environment — the profile, the live registry entries, and the effective
inherited error handler held fixed — not on the authoring surface: routes
representable on YAML, JSON, canonical and
the Rust builder SHALL produce the same verdict on each. Existing non-host
behaviour is unchanged: steps canonical v2 does not support keep their
canonical rejection (a route-local error handler still fails on the canonical
path), and errors raised for non-capability reasons keep their existing types.

#### Scenario: registration rejects with the typed error

- **GIVEN** a restricted host profile installed on the context
- **WHEN** a route needing a capability the profile does not provide is added
  via the registration path
- **THEN** registration fails before the route runs, with
  `CamelError::HostCapability` carried intact through the port

#### Scenario: compilation rejects the same route

- **GIVEN** the same restricted profile
- **WHEN** the route is compiled (directly, as a hot-reload prepare, or as a
  dry-run)
- **THEN** compilation fails with the same typed rejection registration
  produced

#### Scenario: the native profile changes no behaviour

- **GIVEN** the default (native) profile on the context
- **WHEN** routes of any shape are registered and compiled
- **THEN** host admission passes for every route and no host-capability error
  is produced

#### Scenario: the same route yields the same verdict on every surface

- **GIVEN** a route needing `SharedState`, authored as YAML, as JSON, as a
  canonical v2 document, and through the Rust builder
- **WHEN** each form is validated against the same restricted profile that
  does not provide `SharedState`
- **THEN** all four produce a `HostCapabilityError` naming the same route id
  and capability, and a native profile passes host admission for all four

