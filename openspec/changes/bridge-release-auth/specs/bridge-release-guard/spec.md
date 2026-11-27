# bridge-release-guard — delta

## MODIFIED Requirements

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
