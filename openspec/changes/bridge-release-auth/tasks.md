# Tasks: bridge-release-auth

Single-phase change (design.md omits `## Phases`). Two tasks: the Rust seam +
tests, then the CI env exposure. TDD order inside task 1: step 1a writes the
PIN TEST alone and runs it (green — it pins pre-existing structure), step 1b
adds the other five prescribed tests (compile failure — the seam does not
exist), then steps 2–5 implement until all pass. ADR-0091 applies to all new
code: `#[must_use]` on the pure functions, context strings on `assert!`s, no
`unwrap()`.

## xtask bridge_versions

### Task 1.1: Auth seam, named 401/403/429 classification, wiring, six prescribed tests

**Files:**
- `scripts/xtask/src/bridge_versions/releases.rs` (modified)

**Steps:**
1. FIRST write the prescribed tests into the existing `mod tests`, in two
   waves: (1a) the PIN TEST `token_never_appears_in_finding_details` alone —
   run `cargo test -p xtask token_never_appears_in_finding_details`, it must
   be GREEN (it pins pre-existing structure); then (1b) the other five tests —
   `cargo test -p xtask bridge_versions::releases` must now FAIL to compile
   (the seam functions do not exist yet). Use literal calls — no `...`
   ellipsis placeholders. Then implement steps 2–5 until all six pass.
2. Add the pure token-selection seam in `releases.rs` (top-level, after
   `release_download_base`), each `pub fn` documented with a `///` doc
   comment per the file's existing convention:
   `#[must_use] pub fn select_token<'a>(gh: Option<&'a str>, github:
   Option<&'a str>) -> Option<&'a str>` returning the first non-empty value —
   `gh` before `github`; `None`/empty inputs fall through. Add
   `#[must_use] pub fn token_from_env() -> Option<String>` that reads
   `std::env::var("GH_TOKEN")` then `std::env::var("GITHUB_TOKEN")` and
   delegates to `select_token` (the explicit `<'a>` lifetime is required —
   E0106 without it).
3. Add the header-decision seam, documented likewise:
   `#[must_use] pub fn api_auth_header(token: Option<&str>) ->
   Option<(&'static str, String)>` with the KEYWORD-FREE binding (lint-secrets
   rejects the word `token` inside a format macro):
   `let value = token.filter(|t| !t.is_empty())?;
   Some(("Authorization", format!("Bearer {value}")))`. Add
   `#[must_use] pub fn auth_header_for_url(url: &str, token: Option<&str>) ->
   Option<(&'static str, String)>` which returns `api_auth_header(token)` ONLY
   when `url.starts_with("https://api.github.com/")` (trailing slash matters:
   `https://api.github.com.evil.example/` and
   `https://api.github.com@evil.example/` must NOT match), else `None` — the
   structural never-to-github.com guarantee.
4. In `classify_response`, insert an explicit arm `401 | 403 | 429 =>` before
   the `_` fallthrough producing one `ReleaseFinding` whose detail is
   `format!("release {tag}: GitHub API returned {status} (rate limited or
   unauthorised) at {api} - failing closed; set GH_TOKEN or GITHUB_TOKEN for
   this step to raise the anonymous API quota")`, `tag`/`url` as in the
   neighboring arms. Do not touch the `200`, `404`, `_` arms.
5. In `check_releases`, read the token ONCE before the loop:
   `let token = token_from_env();`. Inside the loop replace
   `agent.get(&url).call()` with a request builder: bind `let mut request =
   agent.get(&url);`, then `if let Some((name, value)) =
   auth_header_for_url(&url, token.as_deref()) { request =
   request.header(name, &value); }`, then `request.call()`. Keep the match
   arms otherwise identical.
6. Run `cargo fmt --check -p xtask`, `cargo clippy -p xtask --all-targets
   -- -D warnings`, and `cargo xtask lint-secrets`; fix anything they flag.

**Tests:** (executable spec — name, arrange, act, assert)
- `api_request_carries_bearer_when_token_env_is_set`: setup: none (pure seam)
  → act: `select_token(Some("tok-a"), Some("tok-b"))` and
  `api_auth_header(Some("tok-a"))` → assert: selection is `Some("tok-a")`
  (GH_TOKEN precedence), header is
  `Some(("Authorization", "Bearer tok-a".to_string()))`; also assert the
  empty-fallthrough contract from the delta scenario:
  `select_token(Some(""), Some("tok-b"))` is `Some("tok-b")` and
  `select_token(None, Some("tok-b"))` is `Some("tok-b")`. Command:
  `cargo test -p xtask api_request_carries_bearer_when_token_env_is_set`.
- `api_request_has_no_authorization_without_token`: act:
  `api_auth_header(None)`, `api_auth_header(Some(""))`,
  `select_token(None, None)`, `select_token(Some(""), None)`, and
  `select_token(Some(""), Some(""))` → assert: all `None` (covers the delta's
  "neither is set or both are empty"). Command:
  `cargo test -p xtask api_request_has_no_authorization_without_token`.
- `asset_request_never_carries_the_token`: act:
  `auth_header_for_url` with `Some("secret-token")` on:
  `https://github.com/kennycallado/rust-camel/releases/download/jms-bridge-v0.9.1/jms-bridge-0.9.1-linux-musl-x86_64.tar.gz`
  (asset/download host), `http://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1`
  (wrong scheme), `https://example.com/releases/tags/x` (foreign host),
  `https://api.github.com.evil.example/repos/x` (lookalike suffix), and
  `https://api.github.com@evil.example/repos/x` (lookalike userinfo)
  → assert: all five yield `None`; and
  `auth_header_for_url("https://api.github.com/repos/kennycallado/rust-camel/releases/tags/jms-bridge-v0.9.1", Some("secret-token"))`
  equals
  `Some(("Authorization", "Bearer secret-token".to_string()))`. Command:
  `cargo test -p xtask asset_request_never_carries_the_token`.
- `status_403_maps_to_named_rate_limit_finding`: setup: none → act:
  `classify_response(Bridge::Jms, "0.9.1", 403, None)` → assert: one finding;
  detail contains `rate limited or unauthorised`, contains `403`, contains
  `set GH_TOKEN`, contains `failing closed`; url equals
  `release_api_url("jms-bridge-v0.9.1")`. Command:
  `cargo test -p xtask status_403_maps_to_named_rate_limit_finding`.
- `status_401_and_429_use_the_same_named_finding`: act:
  `classify_response(Bridge::Jms, "0.9.1", 401, None)` and
  `classify_response(Bridge::Jms, "0.9.1", 429, None)` → assert: both yield
  one finding whose detail contains `rate limited or unauthorised` and `set
  GH_TOKEN`; assert `classify_response(Bridge::Jms, "0.8.8", 500, None)`
  still produces the old `unexpected HTTP status 500` wording. Command:
  `cargo test -p xtask status_401_and_429_use_the_same_named_finding`.
- `token_never_appears_in_finding_details`: PIN TEST — green before and
  after the implementation (classification never receives the token; this
  test pins that structural guarantee). setup: sentinel token string
  `"ghs_sentinel_abc123"` in scope → act: enumerate every finding-producing
  path with literal calls keyed to `Bridge::Jms, "0.8.8"`:
  `classify_response(Bridge::Jms, "0.9.1", 401, None)`,
  `classify_response(Bridge::Jms, "0.9.1", 403, None)`,
  `classify_response(Bridge::Jms, "0.9.1", 429, None)`,
  `classify_response(Bridge::Jms, "0.9.1", 404, None)`,
  `classify_response(Bridge::Jms, "0.8.8", 500, None)`,
  `classify_response(Bridge::Jms, "0.8.8", 200, Some("<html>gateway</html>"))`
  (invalid JSON), `classify_response(Bridge::Jms, "0.8.8", 200, None)`
  (missing body), the draft body from `PASS_BODY.replace(r#""draft":false"#,
  r#""draft":true"#)` via `classify_response(Bridge::Jms, "0.8.8", 200,
  Some(&draft))`, the missing-asset body `body_with(&[JMS_ASSETS[0],
  JMS_ASSETS[1], JMS_ASSETS[2]], false)` via `classify_response(Bridge::Jms,
  "0.8.8", 200, Some(&missing))`, and
  `classify_transport_error("jms-bridge-v0.8.8", "timed out")` → assert: for
  every collected finding (unwrap the `Err` variants — tests may use
  `expect_err("finding path")`, the file's convention, which also keeps the
  pin non-vacuous by failing on `Ok`), the detail does NOT contain the
  sentinel.
  Command: `cargo test -p xtask token_never_appears_in_finding_details`.

**Acceptance:**
- `cargo test -p xtask` exits 0 with all six new tests green and every
  pre-existing `bridge_versions` test still green (incl.
  `classify_non_404_status_fails_closed` on 500).
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p xtask` exits 0.
- `cargo xtask lint-secrets` exits 0 (the `Bearer` format macro must use the
  keyword-free `value` binding from step 3).
- `scripts/xtask/Cargo.toml` unchanged (`git diff --name-only` shows no
  Cargo.toml) — no new dependency.
- Token-identifier containment, verified by:
  `grep -nE 'GH_TOKEN|GITHUB_TOKEN' scripts/xtask/src/bridge_versions/releases.rs`
  hits only `///` doc lines, the two `std::env::var` calls, the
  401/403/429 remedy detail literal, the `mod tests` remedy assertions
  of tests 4–5 (their unavoidable `contains("set GH_TOKEN")`), and test 1's
  static assert-context strings naming the env vars (prose only, no values);
  and
  `grep -nE 'println!|eprintln!|print!|log::|tracing::|panic!|dbg!' scripts/xtask/src/bridge_versions/releases.rs`
  has no hits.
- Mission manual proof (executed at STAGE 4 gate recording, results go to the
  park report; never print or paste the token value):
  1. `GH_TOKEN=$(gh auth token) cargo xtask lint-bridge-versions --check-releases`
     → expected exit 0 (authenticated quota, releases exist).
  2. `env -u GH_TOKEN -u GITHUB_TOKEN cargo xtask lint-bridge-versions --check-releases`
     → expected exit 0, or the named `rate limited or unauthorised` finding
     with the GH_TOKEN remedy if the local anonymous quota is spent — either
     outcome is recorded verbatim.
  3. Discriminator run proving the new path end-to-end:
     `GH_TOKEN=bridge-release-auth-invalid cargo xtask lint-bridge-versions --check-releases`
     → MUST exit non-zero with three `GitHub API returned 401 (rate limited
     or unauthorised)` findings and MUST NOT print
     `bridge-release-auth-invalid` anywhere in the output.

- [x] 1.1

## ci workflow

### Task 2.1: Expose GH_TOKEN to the lint-bridge-releases CI step

**Files:**
- `.github/workflows/ci.yml` (modified)

**Steps:**
1. On the `lint-bridge-releases` step (search `- name: lint-bridge-releases`),
   add below its `run:` line:
   `env:` / `  GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}` at the same indentation
   as `run:`. The `run:` line
   `cargo xtask lint-bridge-versions --check-releases` stays byte-identical.
2. Confirm no other step, matrix, or workflow-level env gains a token; the
   diff touches only this step block.

**Tests:**
- No Rust test applies (YAML-only change). Executable verification:
  (a) byte-identity of the `run:` command is proven by diff inspection —
  `git diff .github/workflows/ci.yml` shows exactly two added lines and the
  `run:` line byte-identical; belt-and-braces:
  `grep -F -A1 'name: lint-bridge-releases' .github/workflows/ci.yml` still
  shows `run: cargo xtask lint-bridge-versions --check-releases`;
  (b) non-regression (these gates do NOT parse this step, they only prove no
  collateral breakage): `cargo xtask lint-gate-parity` exits 0 and
  `bash scripts/gates-lanes-test.sh` exits 0. Command:
  `cargo xtask lint-gate-parity && bash scripts/gates-lanes-test.sh`.

**Acceptance:**
- `git diff .github/workflows/ci.yml` shows exactly two added lines
  (`env:` + the `GH_TOKEN` mapping) inside the `lint-bridge-releases` step.
- `cargo xtask lint-gate-parity` exits 0; `bash scripts/gates-lanes-test.sh`
  exits 0.
- The `run:` command line under `lint-bridge-releases` is byte-identical to
  the AGENTS.md `## QUALITY GATES` entry — proven by the two-added-lines diff
  inspection above (NOT by lint-gate-parity, which only covers clippy/doc-build).

- [x] 2.1
