## ADDED Requirements

### Requirement: on_exceptions status_range matching

An `error_handler.on_exceptions` clause SHALL accept an optional `status_range` string field whose value is an inclusive HTTP status range written in decimal digits (no sign) as `"LO-HI"` (for example `"400-499"`, `"500-599"`) or a single status (`"503"`, equivalent to `"503-503"`). Whitespace around each bound SHALL be trimmed before parsing. Both bounds SHALL be valid HTTP status codes (`100-599`) and `LO` SHALL NOT exceed `HI`. The clause SHALL match only when the primary error (`err.primary()` — a cleanup-context carry is transparent to matching, exactly as for `code`/`kind`/`message_contains`) is a `CamelError::HttpOperationFailed` whose `status_code` satisfies `LO <= status_code <= HI`; no other primary error kind SHALL satisfy the `status_range` conjunct. The field SHALL combine with `code`, `kind`, and `message_contains` as a conjunction: a clause matches when every set field matches (so a clause setting both `code` and `status_range` can never match, because `code` requires a `Business` error while `status_range` requires an `HttpOperationFailed`). Clause evaluation SHALL stay first-match-wins in declaration order, and the predicate SHALL test the typed `status_code` field of the primary error, never the rendered error message. Loading SHALL reject invalid ranges — empty string, non-numeric or signed parts, wrong arity, a reversed range (`LO > HI`), or a bound outside `100-599` — with a route error naming the `status_range` field and showing the rejected value; YAML and JSON routes share the lowering path, so both formats SHALL reject the same invalid strings at load, each reporting the field and the rejected value under its own DSL error format.

#### Scenario: 4xx clause catches a thrown 404

- **GIVEN** a route with `error_handler.on_exceptions: [{status_range: "400-499", continued: true}, {status_range: "500-599", handled: true}]` and a body step after the failing HTTP call
- **WHEN** the route body fails with `CamelError::HttpOperationFailed` carrying `status_code: 404`
- **THEN** the first clause matches: the route continues with the steps after the failing one and completes without raising the error

#### Scenario: 5xx lands in the 5xx clause of the same route

- **GIVEN** the same two-clause route as the 404 scenario
- **WHEN** the route body fails with `status_code: 503`
- **THEN** the second clause matches: the error is absorbed and the exchange completes without the error and without running the steps after the failing one

#### Scenario: both range endpoints match inclusively

- **GIVEN** a route with `error_handler.on_exceptions: [{status_range: "400-499", handled: true}]`
- **WHEN** the route body fails with `status_code: 400`, then separately with `status_code: 499`
- **THEN** both errors are absorbed; a failure with `status_code: 500` under the same clause propagates unmatched

#### Scenario: cleanup-wrapped HTTP failure matches through the primary

- **GIVEN** a route with `error_handler.on_exceptions: [{status_range: "400-499", handled: true}]`
- **WHEN** the route body fails with the `status_code: 404` `HttpOperationFailed` wrapped in a cleanup-context carry
- **THEN** the clause matches the wrapped error through its primary and absorbs it

#### Scenario: non-HTTP errors never satisfy the status conjunct

- **GIVEN** a route with `error_handler.on_exceptions: [{status_range: "400-499", handled: true}]`
- **WHEN** the route body fails with a `Business` error or a `ProcessorError`
- **THEN** the clause does not match and the error propagates unmatched

#### Scenario: status_range combines as a conjunction with kind and message_contains

- **GIVEN** a route with `error_handler.on_exceptions: [{kind: "HttpOperationFailed", message_contains: "upstream", status_range: "500-599", handled: true}]`
- **WHEN** the route body fails with `HttpOperationFailed` `status_code: 502` whose message contains `upstream`
- **THEN** the clause matches; when any one conjunct fails (wrong status or wrong message) the clause does not match

#### Scenario: a code-plus-status_range clause can never match

- **GIVEN** a route with `error_handler.on_exceptions: [{code: "ORDER_NOT_FOUND", status_range: "400-499", handled: true}]`
- **WHEN** the route body fails with `HttpOperationFailed` `status_code: 404` (not a `Business` error)
- **THEN** the clause does not match and the error propagates unmatched

#### Scenario: declaration order and catch-all precedence unchanged

- **GIVEN** a route with `on_exceptions: [{status_range: "400-499", continued: true}, {kind: "*", handled: true}]` and a body step after the failing call
- **WHEN** the route body fails with `HttpOperationFailed` `status_code: 404`, then separately with an `Io` error
- **THEN** the 404 lands in the ranged first clause (the route continues past the failure) and the `Io` error lands in the wildcard second clause (absorbed)

#### Scenario: single-status range

- **GIVEN** a route with `error_handler.on_exceptions: [{status_range: "503", handled: true}]`
- **WHEN** the route body fails with `HttpOperationFailed` `status_code: 503`
- **THEN** the clause matches and the error is absorbed

#### Scenario: invalid ranges rejected at load in YAML and JSON

- **GIVEN** a route definition (YAML, and identically its JSON form) with an `on_exceptions` clause whose `status_range` is `""`, `"4xx"`, `"+400"`, `"400-"`, `"400-499-500"`, `"499-400"`, or `"600-699"`
- **WHEN** the route is loaded
- **THEN** loading fails with a route error naming the `status_range` field and the rejected value
