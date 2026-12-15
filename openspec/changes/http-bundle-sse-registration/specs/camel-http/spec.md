## ADDED Requirements

### Requirement: HTTP bundle registration surface

The `HttpBundle` SHALL register exactly one component for each of the schemes `http`,
`https`, and `sse`, and SHALL NOT register any other scheme, regardless of the
configuration the bundle was built from. Registration order SHALL NOT be part of the
contract.

#### Scenario: bundle built from an empty config registers exactly the three schemes

- **GIVEN** a `HttpBundle` built from an empty TOML table
- **WHEN** `register_all` is driven against a registrar that records every registered
  component's scheme
- **THEN** the recorded scheme set is exactly `{http, https, sse}`, with each scheme
  registered exactly once

#### Scenario: the registration set does not depend on configuration values

- **GIVEN** a `HttpBundle` built from a TOML table carrying valid `HttpConfig` values
- **WHEN** `register_all` is driven against a registrar that records every registered
  component's scheme
- **THEN** the recorded scheme set is exactly `{http, https, sse}`, identical to the
  empty-config case
