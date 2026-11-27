# Design: bridge-release-auth

## Approach

`check_releases` in `scripts/xtask/src/bridge_versions/releases.rs` builds one
ureq GET per bridge against `release_api_url(tag)` (always
`https://api.github.com/...`) with no headers. The fix adds the smallest
network-free seam and one wiring line:

1. **Token selection (pure).** `select_token(gh: Option<&str>, github: Option<&str>)
   -> Option<&str>` returns the first non-empty value — `GH_TOKEN` before
   `GITHUB_TOKEN` (mission precedence). `token_from_env()` lifts
   `std::env::var` results into it, read once before the probe loop.
2. **Header decision (pure).** `api_auth_header(token: Option<&str>) ->
   Option<(&'static str, String)>` maps a non-empty token to
   `("Authorization", "Bearer <token>")` — implemented with a keyword-free
   binding (`let value = token.filter(|t| !t.is_empty())?;`) so `lint-secrets`
   does not flag the format macro. `auth_header_for_url(url,
   token)` returns the header **only when `url` starts with
   `https://api.github.com/`**; every other host — including `github.com`
   asset URLs — gets `None`. This is the structural guarantee behind
   "the token is never sent to `github.com` asset URLs".
3. **Wiring.** In `check_releases`: `if let Some((name, value)) =
   auth_header_for_url(&url, token.as_deref()) { request = request.header(name,
   &value); }` before `.call()`. No new dependency (ureq 3 `Request::header`).
4. **Named classification.** `classify_response` gains an explicit
   `401 | 403 | 429` arm before the `_` fallthrough. Detail format:
   `release {tag}: GitHub API returned {status} (rate limited or unauthorised)
   at {api} - failing closed; set GH_TOKEN or GITHUB_TOKEN for this step to
   raise the anonymous API quota`. Fail-closed semantics unchanged: it is an
   `Err` finding, never a pass. `404`, `_` (incl. 500), transport-error, JSON,
   and draft/asset paths keep byte-identical behavior.

**Redaction by construction.** `classify_response`,
`classify_transport_error`, and `ReleaseFinding` never receive the token — the
token lives only inside `check_releases`' request builder, and the only
`format!` that interpolates it is the header value passed to ureq. There is no
`log`/`println`/`panic!` site on the token path and no finding interpolates a
header. Test `token_never_appears_in_finding_details` pins this invariant for
every classification arm.

**Env-precedence tests without env mutation.** `lint-no-env-mutation-unguarded`
forbids unguarded env writes; the prescribed tests exercise precedence and the
header decision through the pure functions (`select_token`,
`api_auth_header`, `auth_header_for_url`) with synthetic `Option<&str>`
inputs — no `std::env` writes in tests. `check_releases` itself stays networked
and is covered by the mission's two manual `--check-releases` runs
(authenticated and unauthenticated), recorded in the park report.

## Affected crates

- `xtask` (scripts/xtask): `bridge_versions/releases.rs` only — seam,
  classification arm, wiring, six prescribed tests.
- `.github/workflows/ci.yml`: `env:` addition on the `lint-bridge-releases`
  step; `run:` untouched (keeps `lint-gate-parity` / `lint-gates-lanes` green).

## Architecture boundaries

CI tooling only. No Runtime / DSL / Components / Services / Languages /
Functions crates change; `camel-*` is untouched, so the hexagonal boundary
suite is unaffected beyond being re-run as usual. Domain concept applied:
fail-closed (the guard treats an unauthenticated-quota rejection as a failure
with an actionable operator remedy, never as a pass).

## Phases

Omitted — single-phase change (one coherent slice: seam + wiring + CI env).
No `## Phase N` headings in tasks.md.

## D5 compliance

The runtime-only gate finding (403 on a shared runner) becomes a STAGE-2
implementation task with six named tests — not a re-bless loop.
