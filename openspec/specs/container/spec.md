# container Specification

## Purpose
TBD - created by archiving change container-header-overrides. Update Purpose after archive.
## Requirements
### Requirement: Container header overrides are opt-in

The container producer SHALL accept configuration overrides from exchange
headers only when the endpoint parameter `allowHeaderOverrides` is `true`
(default `false`).

#### Scenario: Default endpoint rejects a gated volumes header

- **GIVEN** a `container:run` endpoint with `allowHeaderOverrides` unset
- **WHEN** an exchange carries `CamelContainerVolumes` with `/:/host:rw`
- **THEN** the producer fails with `ProcessorError` naming
  `CamelContainerVolumes` and makes no Docker call

#### Scenario: Default endpoint rejects a gated image or command header

- **GIVEN** a `container:run` or `container:exec` endpoint with
  `allowHeaderOverrides` unset
- **WHEN** the exchange carries `CamelContainerImage` or `CamelContainerCmd`
- **THEN** the producer fails with `ProcessorError` naming that header and
  makes no Docker call

#### Scenario: Every gated header fails when the option is off

- **GIVEN** an endpoint with `allowHeaderOverrides` unset
- **WHEN** the exchange carries any one of `CamelContainerAction`,
  `CamelContainerImage`, `CamelContainerVolumes`, `CamelContainerCmd`,
  `CamelContainerId`, `CamelContainerNetwork`, or `CamelContainerName`
- **THEN** the producer fails with `ProcessorError` naming that header before
  resolving the operation

#### Scenario: Result header from a prior producer is gated

- **GIVEN** a `container:run` produced an exchange with `CamelContainerId`
- **WHEN** a downstream `container:start` endpoint has
  `allowHeaderOverrides` unset
- **THEN** it fails naming `CamelContainerId`; with
  `allowHeaderOverrides=true` it proceeds

#### Scenario: Endpoint configuration works unchanged

- **GIVEN** a container endpoint configured only through URI parameters
- **WHEN** the exchange carries none of the gated headers
- **THEN** run, exec, lifecycle, and network operations behave as before

#### Scenario: Lifecycle takes containerId from the endpoint

- **GIVEN** a default `container:stop?containerId=x` endpoint
- **WHEN** the exchange carries no gated header
- **THEN** the producer stops container `x`

### Requirement: Header-sourced volumes gate host binds

When `allowHeaderOverrides=true`, header-sourced volume mounts SHALL allow
host binds only when the bind source is under the endpoint parameter
`allowedBindSources` (comma-separated list, default empty). Named volumes
SHALL remain allowed. Endpoint-URI volume mounts SHALL keep their current
semantics.

#### Scenario: Empty allowedBindSources rejects a host bind and accepts a named volume

- **GIVEN** a `container:run?allowHeaderOverrides=true` endpoint with empty
  `allowedBindSources`
- **WHEN** the exchange carries `CamelContainerVolumes=/:/host:rw`
- **THEN** the producer fails with `ProcessorError` and makes no create call
- **WHEN** the exchange instead carries `CamelContainerVolumes=data:/var/lib/data`
- **THEN** the producer creates the container with that named volume

#### Scenario: Root, parent, and relative sources are rejected

- **GIVEN** a `container:run?allowHeaderOverrides=true` endpoint
- **WHEN** a header bind source is `/`, contains a `..` component, or is
  relative (`./x`, `x/y`, `~`)
- **THEN** the producer fails with `ProcessorError` naming the offending entry

#### Scenario: allowedBindSources permits only listed sources

- **GIVEN** a `container:run?allowHeaderOverrides=true&allowedBindSources=/srv/app` endpoint
- **WHEN** a header bind source is `/srv/app/data`
- **THEN** the producer accepts it
- **WHEN** the source is `/srv/application` or `/etc`
- **THEN** the producer rejects it

#### Scenario: Invalid allowedBindSources fails at endpoint creation

- **GIVEN** a container URI with an `allowedBindSources` entry of `/`, a
  `..` component, or a relative path
- **WHEN** the endpoint is parsed
- **THEN** parsing fails with `InvalidUri`

#### Scenario: URI volumes are not gated

- **GIVEN** a `container:run?volumes=/host/html:/usr/share/nginx/html:ro` endpoint
  with `allowHeaderOverrides=false`
- **WHEN** the exchange carries no gated header
- **THEN** the producer creates the container with the URI bind mount

