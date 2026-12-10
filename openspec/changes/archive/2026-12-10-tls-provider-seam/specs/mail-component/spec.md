## MODIFIED Requirements

### Requirement: TLS posture

The component SHALL require STARTTLS on `smtp` and `imap` by default,
SHALL use implicit TLS on `smtps` and `imaps`, and SHALL use cleartext
only when the endpoint sets `allowCleartext=true`. Server certificates
SHALL verify against the webpki roots plus the account's `caFile`;
there SHALL be no option that disables verification. TLS SHALL use the
shared crypto provider seam (ADR-0106): the process default when one is
installed, otherwise the rustls aws-lc-rs default provider; the
component's own dependencies SHALL NOT enable a ring TLS provider
feature. The IMAP side builds its rustls configs through the seam; the
SMTP side resolves its TLS through lettre's provider selection (the
lettre aws-lc-rs feature, honoring an installed process default).

#### Scenario: smtp server without STARTTLS is refused by default

- **GIVEN** an `smtp` endpoint without `allowCleartext` and a server
  that does not advertise STARTTLS
- **WHEN** a message is sent
- **THEN** the send fails before authentication and no credential is
  transmitted

#### Scenario: imap server without STARTTLS is refused by default

- **GIVEN** an `imap` endpoint without `allowCleartext` and a server
  that does not advertise STARTTLS
- **WHEN** the consumer connects
- **THEN** the connect fails before LOGIN and no credential is transmitted

#### Scenario: implicit TLS

- **GIVEN** an `smtps` endpoint and a fake server that speaks TLS from
  the first byte
- **WHEN** a message is sent
- **THEN** the send succeeds with no STARTTLS command

#### Scenario: allowCleartext on an implicit-TLS scheme

- **GIVEN** URI `smtps://h?allowCleartext=true`
- **WHEN** the endpoint is created
- **THEN** creation fails naming `allowCleartext`

#### Scenario: explicit cleartext opt-in

- **GIVEN** an `smtp` endpoint with `allowCleartext=true`
- **WHEN** a message is sent to a plain server
- **THEN** the send succeeds

#### Scenario: private CA via caFile

- **GIVEN** a server certificate signed by a test CA listed in the
  account's `caFile`
- **WHEN** a message is sent over STARTTLS
- **THEN** the send succeeds; with the `caFile` removed it fails with a
  certificate-verification error

#### Scenario: ring-only TLS stack

- **WHEN** the component's manifest and the workspace entries of its TLS
  dependencies are inspected
- **THEN** no feature selected by the component's own dependency
  declarations enables a ring TLS provider: the stack is aws-lc-rs via
  the seam (ADR-0106), which replaces the former ring-only posture this
  scenario used to pin

#### Scenario: seam-resolved TLS stack

- **WHEN** the component's manifest and the resolved feature tree of its
  TLS dependencies are inspected
- **THEN** no feature selected by the component's own dependency
  declarations enables a ring TLS provider, the IMAP rustls configs
  resolve their crypto provider through the shared seam, and the SMTP
  transport resolves its provider through lettre's aws-lc-rs feature
