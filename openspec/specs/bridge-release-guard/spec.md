# bridge-release-guard Specification

## Purpose
The published-bridge release guard: `cargo xtask lint-bridge-versions --check-releases` verifies that each registry bridge version has a GitHub release carrying the expected assets, that the asset bytes are usable, and that the bump procedure and CI execution stay consistent with the registry. The check is fail-closed: a transport or auth failure is a finding, not a silent pass.
## Requirements
### Requirement: Release existence is checked against the registry

The system SHALL provide `cargo xtask lint-bridge-versions --check-releases`,
which for every entry in `bridges/versions.toml` requires a published,
non-draft GitHub release named `{bridge}-bridge-v{version}` and the assets
declared by that bridge's release matrix: `linux-musl-x86_64.tar.gz`,
`macos-aarch64.tar.gz`, `windows-x86_64.zip`, and
`{bridge}-bridge-{version}-SHA256SUMS`. It SHALL report per bridge and include
the exact URL that failed.

When `GH_TOKEN` or `GITHUB_TOKEN` is set and non-empty (checked in that order),
the request to `api.github.com` SHALL carry `Authorization: Bearer <token>`.
When neither is set, the request SHALL carry no `Authorization` header. The
token SHALL be sent only to `api.github.com` URLs — never to `github.com`
asset URLs — and SHALL never be logged or embedded in a finding detail or
panic message. An HTTP 401, 403, or 429 response SHALL map to a fail-closed
finding whose detail names the cause (`rate limited or unauthorised`) and
states the remedy: set `GH_TOKEN`/`GITHUB_TOKEN` for the step. A bare
`unexpected HTTP status` line SHALL NOT be the only diagnosis for those
statuses.

#### Scenario: Published release with every matrix asset passes

- **GIVEN** `bridges/versions.toml` names a version whose release is published and not a draft
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** the release check passes for that bridge and exits zero when every bridge passes

#### Scenario: Declared but never released version fails with the exact URL

- **GIVEN** `bridges/versions.toml` declares `jms = "0.9.1"` and no `jms-bridge-v0.9.1` release exists
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** it fails, names `jms-bridge-v0.9.1`, and prints
  `https://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1`

#### Scenario: Published release missing a platform asset fails

- **GIVEN** the release tag exists but its asset list omits `windows-x86_64.zip` or `SHA256SUMS`
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** it fails for that bridge and names the missing asset and the release download URL

#### Scenario: Registry outage fails closed

- **GIVEN** the release API returns a non-404 error, times out, or returns invalid JSON
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** the check fails, names the exact requested URL, and does not report a pass

#### Scenario: Authenticated request carries the bearer header

- **GIVEN** `GH_TOKEN` is set to a non-empty token (`GITHUB_TOKEN` may also be set)
- **WHEN** the release probe requests a release from `api.github.com`
- **THEN** the request carries `Authorization: Bearer <GH_TOKEN value>`, with
  `GH_TOKEN` taking precedence over `GITHUB_TOKEN`, and an empty `GH_TOKEN`
  falls through to a non-empty `GITHUB_TOKEN`

#### Scenario: Unauthenticated request carries no authorization header

- **GIVEN** neither `GH_TOKEN` nor `GITHUB_TOKEN` is set or both are empty
- **WHEN** the release probe requests a release from `api.github.com`
- **THEN** the request carries no `Authorization` header and every other
  request property is unchanged

#### Scenario: Asset download URLs never receive the token

- **GIVEN** `GH_TOKEN` (or `GITHUB_TOKEN`) is set and non-empty
- **WHEN** the auth-header decision runs for a
  `https://github.com/kennycallado/rust-camel/releases/download/{tag}` URL — or
  any host other than `https://api.github.com/`
- **THEN** no `Authorization` header is produced for that request

#### Scenario: Rate-limit or auth rejection produces the named finding with the remedy

- **GIVEN** the release API answers `403`, `401`, or `429` (for example, a shared
  runner IP exhausted the anonymous quota)
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** the bridge fails closed with a finding whose detail names the cause
  (`rate limited or unauthorised`), includes the status and the exact URL, and
  tells the operator to set `GH_TOKEN`/`GITHUB_TOKEN` for the step — and the
  finding detail never contains the token value

### Requirement: Offline lint and tag validation remain unchanged

The system SHALL keep `cargo xtask lint-bridge-versions` and
`cargo xtask lint-bridge-versions --tag <tag>` byte-identical when
`--check-releases` is absent. Release findings SHALL NOT suppress offline
constant, live-set, or tag findings; both result sets SHALL be reported and the
command SHALL exit non-zero when either fails.

#### Scenario: Default invocation has no network effect

- **GIVEN** a checkout with no network access
- **WHEN** `cargo xtask lint-bridge-versions` runs without `--check-releases`
- **THEN** output and exit status match the pre-change behavior and no HTTP request is made

#### Scenario: Tag validation is unchanged

- **GIVEN** the registry has `jms = "0.8.8"`
- **WHEN** `cargo xtask lint-bridge-versions --tag jms-bridge-v0.9.1` runs
- **THEN** it reports the same tag-mismatch diagnostic as before this change

#### Scenario: Offline drift does not suppress release checks

- **GIVEN** a scratch registry disagrees with the checked-in `BRIDGE_VERSION` constants
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** it reports the offline drift and still executes and reports the release check for every registry entry

### Requirement: The release check executes in CI

The system SHALL run `cargo xtask lint-bridge-versions --check-releases` as a
step in the `quality` job of `.github/workflows/ci.yml`, SHALL list the same
command in the `## QUALITY GATES` block of `AGENTS.md` under the name
`lint-bridge-releases`, and SHALL include that name in the default skip list of
`scripts/gates-local.sh` with prose explaining that it needs the network. The
step SHALL expose `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}` to the gate while the
step's `run:` command stays unchanged.

#### Scenario: CI executes the gate

- **GIVEN** a pull request reaches the `quality` job
- **WHEN** the workflow steps run
- **THEN** a `lint-bridge-releases` step invokes `cargo xtask lint-bridge-versions --check-releases` and fails the job on a non-zero exit

#### Scenario: Local sweep skips the gate by name

- **GIVEN** `scripts/gates-local.sh` runs with default settings
- **WHEN** it parses the `AGENTS.md` registry
- **THEN** `lint-bridge-releases` appears in the skipped summary and is not executed, while the offline `lint-bridge-versions` gate still runs

#### Scenario: CI authenticates the gate without changing its command

- **GIVEN** the `lint-bridge-releases` step in `.github/workflows/ci.yml`
- **WHEN** the step runs
- **THEN** the process environment contains `GH_TOKEN` bound to
  `secrets.GITHUB_TOKEN`, the `run:` command is byte-identical to the
  `AGENTS.md` registry entry, and `lint-gate-parity` / `lint-gates-lanes`
  remain green

### Requirement: JMS published artifact smoke

The system SHALL provide a JMS published-bridge smoke workflow triggered by
`workflow_run` on `JMS Bridge Release` and by `workflow_dispatch` with a
`bridge_version` input. It SHALL verify the published tarball against its
SHA256SUMS and run the existing `jms_consumer_receives_from_activemq` test with
`CAMEL_JMS_BRIDGE_BINARY_PATH` pointing at the downloaded binary. It SHALL
independently require the tag derived from `bridges/versions.toml` to exist even
when a dispatch overrides the downloaded version. The CXF smoke SHALL remain
unchanged.

#### Scenario: Post-release smoke runs the published JMS binary

- **GIVEN** `JMS Bridge Release` completes successfully for a `jms-bridge-v*` tag
- **WHEN** the JMS smoke workflow runs
- **THEN** it downloads the published tarball and checksum, exports `CAMEL_JMS_BRIDGE_BINARY_PATH`, and executes `jms_consumer_receives_from_activemq` successfully

#### Scenario: Dispatch override cannot hide an unreleased registry version

- **GIVEN** `bridges/versions.toml` says `jms = "0.9.1"` and a dispatch passes an older published `bridge_version`
- **WHEN** the JMS smoke resolves the download version
- **THEN** it still fails because `jms-bridge-v0.9.1` does not exist

#### Scenario: Timeout kills the process group

- **GIVEN** the cargo test phase exceeds its deadline
- **WHEN** the smoke's deadline expires
- **THEN** it terminates the entire process group, reports a timeout failure, and leaves no `jms-bridge` process running

### Requirement: Bridge bump procedure follows the registry

The system SHALL document `bridges/versions.toml` as the single version source,
`cargo xtask bump-bridge` as the atomic edit for the registry and its registered
`BRIDGE_VERSION` constants (both `xml` constants), and the `{bridge}-bridge-v*`
tag as the release trigger. It SHALL require post-tag verification and state that
only a human pushes the tag.

#### Scenario: Bump uses the registry path

- **GIVEN** an operator bumps `jms` from `0.8.8` to `0.9.1`
- **WHEN** they follow the procedure
- **THEN** the registry and `camel_jms::BRIDGE_VERSION` change together, no Gradle literal is edited, and the workflow instructs the human to push the tag

#### Scenario: Post-tag verification catches an unpublished version

- **GIVEN** the tag was pushed but the release is missing or incomplete
- **WHEN** the operator runs `cargo xtask lint-bridge-versions --check-releases`
- **THEN** it fails and names the missing release or asset URL, and the procedure blocks declaring the bump complete

### Requirement: Scratch registry proof

The system SHALL allow the guard to be demonstrated against a scratch registry
copy whose version exists, without committing that copy. The committed registry
and bridge constants SHALL remain unchanged after the proof.

#### Scenario: Published scratch version demonstrates the pass path

- **GIVEN** a scratch copy of `bridges/versions.toml` sets `jms = "0.8.8"` while the checked-in constants still say `0.9.1`
- **WHEN** `cargo xtask lint-bridge-versions --check-releases` runs
- **THEN** the release check reports `jms-bridge-v0.8.8` as passing even though the offline check reports the expected drift

#### Scenario: Scratch change is reverted

- **GIVEN** the scratch registry was used for the proof
- **WHEN** the proof finishes
- **THEN** `bridges/versions.toml` is restored byte-for-byte to `jms = "0.9.1"` and `git status` shows no registry change

