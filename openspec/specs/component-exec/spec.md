# component-exec Specification

## Purpose
TBD - created by archiving change base64-hex-data-formats. Update Purpose after archive.
## Requirements
### Requirement: Exec resultBody option and fail-closed endpoint query

The `exec` component SHALL parse the endpoint URI query string at endpoint creation instead of discarding it. The only supported option SHALL be `resultBody` with values `json` (the default, today's behaviour: the body is the `ExecResult` JSON object with base64 `stdout`/`stderr`) and `stdout` (the body SHALL be `Body::Bytes` carrying the raw stdout bytes — not base64, not JSON; if stdout was truncated by the profile cap, the body SHALL be exactly the truncated bytes and the existing `CamelExecStdoutTruncated` header SHALL remain the authority). `resultBody=stdout` SHALL change the body only: all output headers (`CamelExecExitCode`, `CamelExecExitAccepted`, `CamelExecTimedOut`, `CamelExecStderr` lossy text, truncation flags), metrics, audit events, and the non-error-outcome contract SHALL be unchanged, and the default (`json`) SHALL be bit-identical to the previous behaviour. No `stderr` or other `resultBody` value SHALL exist.

The query parser SHALL fail closed: any unknown query key, unknown `resultBody` value, malformed pair, or duplicate `resultBody` option (whether the repeats conflict or are identical) SHALL fail endpoint creation with `CamelError::InvalidUri` carrying a FIXED diagnostic string (the failure class and the accepted option/values) that NEVER echoes the raw query key or value; the URI SHALL appear in the message only through the canonical fail-closed redactor (`redact_url_fail_closed`), which replaces the entire query with `?[redacted]` — so no raw query material ever enters an error message (ADR-0076 whole-query redaction). This is a declared behaviour change: previously an unknown query key was silently ignored, which let a misspelled option (e.g. `resultBody`) degrade the route silently; fail-closed matches the component's ADR-0037 posture, so `exec:p?bogus=1` now fails at endpoint creation. The `exec` sandbox, profile validation, audit events, and metrics SHALL NOT change.

#### Scenario: default body stays the ExecResult JSON

- **GIVEN** an endpoint created from `exec:echo` (no query) or `exec:echo?resultBody=json`
- **WHEN** the producer runs `echo` successfully
- **THEN** the body is the `ExecResult` JSON object with base64 `stdout`, identical to the previous behaviour

#### Scenario: resultBody=stdout yields exact stdout bytes including non-UTF-8

- **GIVEN** an endpoint created from `exec:{profile}?resultBody=stdout` where the profile prints bytes including a non-UTF-8 byte
- **WHEN** the producer runs
- **THEN** the body is `Body::Bytes` equal to the exact stdout bytes — a base64 or lossy-text path cannot satisfy this
- **AND** the output headers are unchanged from the default behaviour

#### Scenario: truncated stdout yields the truncated bytes

- **GIVEN** a profile whose `stdout_max_bytes` truncates the tool output and a URI with `resultBody=stdout`
- **WHEN** the producer runs
- **THEN** the body is exactly the truncated byte prefix and `CamelExecStdoutTruncated` is `true`

#### Scenario: unknown query key fails closed with a redacted URI

- **GIVEN** an endpoint URI whose query carries an unknown option with a secret-shaped marker, e.g. `exec:echo?api_key=sk-supersecret`
- **WHEN** the component creates the endpoint
- **THEN** creation fails with `CamelError::InvalidUri` carrying the fixed unknown-option diagnostic
- **AND** the message contains the redacted query form (`exec:echo?[redacted]`) and contains neither the raw key (`api_key`) nor the raw value (`sk-supersecret`)

#### Scenario: duplicate resultBody options fail closed

- **GIVEN** an endpoint URI with conflicting repeats (`exec:echo?resultBody=json&resultBody=stdout`) or identical repeats (`exec:echo?resultBody=stdout&resultBody=stdout`)
- **WHEN** the component creates the endpoint
- **THEN** creation fails with `CamelError::InvalidUri` carrying the fixed duplicate-option diagnostic, and the message does not echo the raw query values

#### Scenario: unknown resultBody value fails closed

- **GIVEN** an endpoint URI `exec:echo?resultBody=stderr`
- **WHEN** the component creates the endpoint
- **THEN** creation fails with `CamelError::InvalidUri` naming the accepted values (`json`, `stdout`), without echoing the raw value

#### Scenario: composition with the base64 data format

- **GIVEN** a real route `direct:in` with steps `to("exec:{profile}?resultBody=stdout")` then `unmarshal(base64)`, compiled through a `CamelContext` with the exec bundle registered
- **WHEN** the profile echoes base64-encoded payload text and the route runs
- **THEN** the final body bytes equal the decoded payload — the design-of-record composition `exec:tool?resultBody=stdout` → `unmarshal: base64`

