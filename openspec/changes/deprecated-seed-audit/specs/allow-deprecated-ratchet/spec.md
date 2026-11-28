## ADDED Requirements

### Requirement: A marker's reason names the deprecated item

A valid marker's reason SHALL name the deprecated item the suppression
silences: the item, method, or trait whose deprecation would otherwise
produce the warning. A placeholder reason that names no deprecated item —
such as a seed marker that defers the choice to a future audit — SHALL NOT
be kept: the site is deleted, or the reason is rewritten to name the item
when the audit proves the warning is real. The lint does not parse the
reason for a name; this requirement is enforced at audit and review time.

#### Scenario: A marker that names the deprecated item conforms

- **GIVEN** the marked suppression `resources_subscribe_declines`, whose marker reason names the rmcp `subscribe` method as the deprecated item it silences
- **WHEN** the site is audited
- **THEN** the marker conforms and the suppression stays marked

#### Scenario: A placeholder reason does not conform

- **GIVEN** a suppression whose marker reason is a seed placeholder that names no deprecated item
- **WHEN** the site is audited and the owning crate compiles with no deprecation warning
- **THEN** the attribute and the marker are deleted, and the ratchet is shrunk by one

## MODIFIED Requirements

### Requirement: The marked count must equal the ratchet value

The file `scripts/xtask/ratchet-allow-deprecated.max` SHALL hold exactly one
integer line, the ratchet value. After the rc-rgajy audit (2026-11-28) the
value is 1: exactly one marked suppression remains, the
`resources_subscribe_declines` test that calls the deprecated rmcp
`subscribe` method on purpose. When the scan reports no violation, the
command SHALL compare the marked count across all scanned roots with the
ratchet value.
The command SHALL exit non-zero when the two numbers differ. A missing ratchet
file, a ratchet file without an integer line, and a ratchet file with more than
one data line SHALL also exit non-zero. The command SHALL report per-site
violations before it reports a ratchet mismatch. The command SHALL count marked
suppressions. It SHALL NOT compare their locations with the site list in the
header of the ratchet file.

#### Scenario: Count above ratchet fails naming the file

- **GIVEN** five marked suppressions in the scanned tree and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits non-zero, and the message contains `ratchet-allow-deprecated.max` and `suppressions: 5; ratchet value: 4`

#### Scenario: Count below ratchet fails as stale

- **GIVEN** three marked suppressions in the scanned tree and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits non-zero, the message contains `ratchet-allow-deprecated.max` and `suppressions: 3; ratchet value: 4`, and it tells the reader to shrink the file to 3

#### Scenario: Count equal to ratchet passes

- **GIVEN** four marked suppressions in the scanned tree and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits 0

#### Scenario: Missing ratchet file fails

- **GIVEN** a scanned tree with no violation and no `scripts/xtask/ratchet-allow-deprecated.max`
- **WHEN** the lint runs
- **THEN** it returns an error that names `ratchet-allow-deprecated.max`

#### Scenario: Ratchet file without an integer fails

- **GIVEN** a `scripts/xtask/ratchet-allow-deprecated.max` that contains comment lines only
- **WHEN** the lint runs
- **THEN** it returns an error that names `ratchet-allow-deprecated.max`

#### Scenario: Ratchet file with more than one data line fails

- **GIVEN** a `scripts/xtask/ratchet-allow-deprecated.max` whose data lines are `4` and `5`
- **WHEN** the lint runs
- **THEN** it returns an error that names `ratchet-allow-deprecated.max`

#### Scenario: The ratchet counts suppressions across all roots

- **GIVEN** one marked suppression in `crates/` and one marked suppression in `fuzz/`, and ratchet value 2
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits 0, and a ratchet value of 3 fails it as stale
