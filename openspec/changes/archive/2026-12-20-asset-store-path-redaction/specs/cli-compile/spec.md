## ADDED Requirements

### Requirement: Redact secret-class asset paths from boot-failure diagnostics

Compiled-artifact boot-failure diagnostics SHALL NOT name a secret-class asset's logical
store path: when a decode-time manifest/store agreement check (kind, length, or BLAKE3
digest disagreement, including the public path-rule violations), a pre-boot preparation
failure (store-inconsistency guard, substitution path-safety rule, or asset-registry
population verification), or a typed store-reference kind check re-run at artifact
request assembly renders a diagnostic that would carry the asset's store path, a
secret-class entry SHALL render the opaque label `<secret asset>` in place of the path,
while still naming the failure class; public-class entries SHALL keep rendering their
logical store path. Whether an entry is secret-class SHALL be decided by the store
entry's asset class, so a manifest that misclassifies a private-key store entry as
public does not defeat redaction. Where a disagreement diagnostic renders two path
operands (the manifest-declared path and the paired store path), each operand SHALL be
rendered through the same store-index lookup, so a manifest row that names another
entry's withheld private-key path does not print it. Diagnostics whose rendered path is
the malformed input's own data are outside this requirement: contract-violation
rejections (a manifest entry whose class is secret yet carries a path) and
store-decoder-internal structural rejections (duplicate, invalid, or misplaced index
references, including substitution references resolved by the store decoder). No key
material SHALL appear in any boot-failure diagnostic. Failure classes and exit codes
SHALL be unchanged: the diagnostic remains a fail-closed exit-2 message.

#### Scenario: Secret store-entry diagnostic withholds the logical path

- **GIVEN** a preparation-seam store fixture embedding a private-key-class asset whose
  store entry is unreadable at preparation, exercised through the preparation seam
  (decode bypassed; fixture state independent of global registry population)
- **WHEN** the preparation fails before boot
- **THEN** the rendered diagnostic names the `substitution rewrite failed` failure class
  and renders `<secret asset>` instead of the asset's logical store path regardless of
  whether the registry-population read guard or the disk-branch guard fired, and neither
  the path nor any key bytes appear anywhere in the diagnostic

#### Scenario: Secret integrity-verification diagnostic withholds the logical path

- **GIVEN** a checksum-consistent artifact image whose manifest row disagrees with a
  private-key-class store entry — either a patched manifest digest, or a public-class
  manifest row declaring the withheld secret asset's store path as its own — and an
  isolated registry fixture whose secret-class store entry fails population verification
- **WHEN** the decode-layer agreement check runs over the encoded image, or the isolated
  registry verification runs
- **THEN** the rendered diagnostic names its failure wording — the manifest-schema
  failure class with the digest-mismatch or path-disagreement wording for the decode
  check, the `asset registry:` verification wording for the registry check — and renders
  `<secret asset>` in place of every operand that names the secret asset's logical store
  path, and neither that path nor any key bytes appear anywhere in the diagnostic

#### Scenario: Public asset diagnostics stay path-named

- **GIVEN** preparation-seam and decode-layer fixtures identical to the secret cases but
  with a public-class asset (for example a certificate)
- **WHEN** the same preparation and verification failures fire
- **THEN** the diagnostic still names the asset's logical store path and the failure
  class, because only secret-class entries are withheld
