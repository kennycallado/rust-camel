## ADDED Requirements

### Requirement: Transport error text redacts the attached request URL

The shared transport-error mapping (`map_reqwest_error`) SHALL NOT include
userinfo, query, or fragment content of the URL attached to a
`reqwest::Error` in the display text of the `LlmError` it produces. When the
error carries an attached URL, the `Network` arm SHALL emit the reqwest kind
message with that URL rendered through `camel_api::redact::redact_url`
(userinfo masked to `***`, query and fragment contents replaced by
`?[redacted]` / `#[redacted]` sentinels in first-occurrence order, output
capped at 256 bytes), preserving the redacted authority (`***@host:port`,
subject to the same 256-byte cap) for diagnosability. The redaction SHALL be
implemented as a private pure formatter over (display text, attached URL) so
every branch is unit-testable without depending on reqwest-internal
construction. When the ` for url (...)` suffix reqwest appends for the
attached URL cannot be located in the display text, the formatter SHALL emit
exactly `request to {redacted url} failed` and SHALL NOT echo any part of
the raw display text. Errors without an attached URL pass through with the
reqwest kind message unchanged. Variant selection (Network vs Timeout vs
TransportTimeout and their parameters) SHALL remain exactly as specified in
the transport-error mapping requirement. This obligation covers every caller
of the shared helper — the genai chat adapter and the decision HTTP adapters,
whose current call sites map send/body errors only (a non-2xx status on a
successful send is classified separately, and genai status handling goes
through `ResponseFailedStatus` → the status mapping); opaque non-reqwest
boxed errors carry no redaction guarantee.

#### Scenario: an attached userinfo URL never leaks credentials

- **GIVEN** a mapped transport error with a URL attached via
  `reqwest::Error::with_url`:
  `http://user:secret@127.0.0.1:<refused-port>/v1/models?markerkey=markervalue#markerfrag`
- **WHEN** the raw error display text is asserted to contain `user:secret`,
  `markervalue`, and `markerfrag` before mapping (guarding against a vacuous
  fixture), and the error is mapped through the shared helper on the Network
  arm
- **THEN** the result is `LlmError::Network`, and the test
  `network_text_redacts_attached_url` passes asserting: the display text
  does not contain `secret`, `user:secret`, `markerkey`, `markervalue`, or
  `markerfrag`; it contains the redacted authority `***@127.0.0.1:<port>`
  and the sentinels `?[redacted]#[redacted]`

#### Scenario: decision-path deadline classification is unchanged

- **GIVEN** a non-connect timeout error (per-request deadline, decision
  policy has no read-idle guard) whose attached URL carries userinfo
- **WHEN** the error is mapped on the decision path with a per-request total
- **THEN** the test `decision_deadline_timeout_ignores_url_text` passes
  asserting the result is `Timeout(total)` exactly as before and no URL text
  appears in the display

#### Scenario: suffix mismatch fails closed

- **GIVEN** the private formatter invoked with a display text that contains
  the unredacted URL in a format other than reqwest's ` for url (...)`
  suffix, and the attached URL
- **WHEN** the formatter runs
- **THEN** the test `network_text_suffix_mismatch_fails_closed` passes
  asserting the output is exactly `request to {redact_url(attached_url)}
  failed` — no prefix, suffix, or other fragment of the raw display text
  appears

#### Scenario: URL-less transport errors pass through unchanged

- **GIVEN** a mapped transport error whose URL was removed via
  `reqwest::Error::without_url` (owned fixture; the public shape of an error
  carrying no attached URL)
- **WHEN** the error is mapped through the shared helper
- **THEN** the test `network_text_without_url_passthrough` passes asserting
  the display text is the bare reqwest kind message (`error sending
  request`), unchanged from the pre-change behavior
