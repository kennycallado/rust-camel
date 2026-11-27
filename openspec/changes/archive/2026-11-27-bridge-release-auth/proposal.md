# Proposal: bridge-release-auth

## Why

CI run `46032156953` (push of `d74fbb4b1`) failed only in Quality Gates →
`lint-bridge-releases`, with three identical findings: `unexpected HTTP status
403` for `cxf-bridge-v0.8.5`, `jms-bridge-v0.9.1`, and `xml-bridge-v0.8.4`
(bd: rc-qln04, p2). The same gate passed on the previous run and passes locally
both authenticated and unauthenticated. Root cause: `scripts/xtask/src/bridge_versions/releases.rs`
calls `api.github.com` with no `Authorization` header. Anonymous GitHub API
quota is 60 requests/hour per IP; GitHub-hosted runners share IPs, so the gate
can fail for a reason unrelated to this repository. The defect is environmental
flakiness, not repo content — the gate must not fail because a shared runner IP
exhausted the anonymous quota.

## What Changes

- `scripts/xtask/src/bridge_versions/releases.rs`: when `GH_TOKEN` or
  `GITHUB_TOKEN` (in that order) is set and non-empty, the **api.github.com**
  request carries `Authorization: Bearer <token>`. Unauthenticated behavior is
  unchanged. A pure seam (token selection + header-for-URL decision +
  status→finding mapping) keeps the six prescribed tests network-free.
  HTTP 401/403/429 map to a fail-closed finding whose detail names the cause
  (`rate limited or unauthorised`) and states the remedy: set
  `GH_TOKEN`/`GITHUB_TOKEN` for the step.
- The token is never sent to `github.com` asset URLs, never logged, and never
  embedded in a finding detail or panic message.
- `.github/workflows/ci.yml`: the `lint-bridge-releases` step gains
  `env: GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}`. The `run:` command is unchanged,
  so `lint-gate-parity` and `lint-gates-lanes` stay green.
- Spec delta to `openspec/specs/bridge-release-guard/` (MODIFIED requirements,
  existing scenarios preserved verbatim).

Explicitly excluded: asset-download flows in release workflows, token storage
or new configuration surfaces, any new dependency, changes to the gate command
or the AGENTS.md registry.

## Acceptance criteria

- Authenticated lookup sends `Authorization: Bearer <token>` to api.github.com
  only; unauthenticated lookup sends no `Authorization` header.
- 401/403/429 produce a named `rate limited or unauthorised` finding that keeps
  failing closed and names the token-env remedy — not a bare HTTP status.
- The six mission-prescribed tests pass in `releases.rs`; `cargo test -p xtask` green.
- CI step exposes `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}`; command untouched.
- `gates-local.sh` still skips the network gate; both manual proof runs
  (with token / with both token vars unset) are recorded in the mission park.

## Risk budget

Low. Single crate (`xtask`, a CI tool — not published), one workflow env line,
no runtime crates. Acceptable: classification detail wording tweaks during
review. Out of bounds: sending the token to any non-api.github.com host, logging
the token, weakening any fail-closed path, new dependencies, secret changes
beyond `secrets.GITHUB_TOKEN`.

## Affected crates

- `xtask` (scripts/xtask): releases probe seam, classification, tests.
- No workspace crate changes; boundary is CI tooling only.
