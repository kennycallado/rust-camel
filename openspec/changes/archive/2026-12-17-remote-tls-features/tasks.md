# Tasks: remote-tls-features

Single-phase change (design.md `## Phases` omitted). Six ordered tasks.
Every task cites its design.md audit anchor. No task touches ADRs,
`.github/**`, `flake.nix`, or `.opencode/**`. All cargo commands run in the
worktree with `CARGO_TARGET_DIR=/home/shared/tmp/remote-tls-features/target`
and `TMPDIR=/home/shared/tmp` exported. Path convention: every evidence path in
this plan is worktree-root-relative
(`openspec/changes/remote-tls-features/evidence/` prefix on every path).
Baseline evidence
already captured pre-change lives in `/home/shared/tmp/remote-tls-features/baseline/`
(20 files; golden md5 `940e707bb04e0d797e2ecf693e33b8d1`; the four
default-features cli trees are named `cli-default.txt`, `cli-slim.txt`,
`cli-regular-exec.txt`, `cli-flavor-full.txt`; per-crate
`--no-default-features` feature-tree baselines `camel-auth` 14 reqwest / 60
rustls / 3 tokio-net, `camel-component-api` 14/78/4, `camel-core` 14/78/4,
`camel-api` 0/0/0).

## remote-tls-features (single phase)

### Task 1.1: Gate camel-auth behind feature `remote`

1. Provenance checks (moved from the removed baseline task): record the task's
   actual entry HEAD (`git rev-parse HEAD`); require `git diff 2e2ca8ca2..HEAD --stat`
   to touch ONLY `openspec/changes/remote-tls-features/**` (plan/spec bookkeeping -
   the blessed source is untouched) and `git status --short` to be empty outside
   `openspec/changes/remote-tls-features/**`; record all three facts in the task
   report before any edit.
**Anchor:** design.md audit-table rows `camel-auth | reqwest` and
`camel-auth | tokio/net`; `## Affected crates` camel-auth bullet (complete cfg
coverage list); stay-ungated list.

**Files:**
- `crates/services/camel-auth/Cargo.toml` (modified)
- `crates/services/camel-auth/src/lib.rs` (modified)
- `crates/services/camel-auth/src/introspection.rs` (modified)
- `crates/services/camel-auth/src/jwks.rs` (modified)
- `crates/services/camel-auth/src/oauth2.rs` (modified)
- `crates/services/camel-auth/src/jwt.rs` (modified)
- `crates/services/camel-auth/src/authn_cache.rs` (modified)
- `crates/services/camel-auth/src/permission_cache.rs` (modified)
- `crates/services/camel-auth/src/http_client.rs` (modified, declaration only)

**Steps:**
2. Cargo.toml: change `tokio = { workspace = true, features = ["sync", "time", "net"] }`
   to `tokio = { workspace = true, features = ["sync", "time"] }`; add
   `optional = true` to the `reqwest` entry (keep `features = ["json", "form"]`);
   add the feature table:
   `[features]` / `default = ["remote"]` / `remote = ["dep:reqwest", "tokio/net"]`.
3. lib.rs: `#[cfg(feature = "remote")]` on `pub mod http_client;` (L18). Split
   the re-exports exactly per design: keep `pub use introspection::{
   IntrospectionCacheOptions, IntrospectionResult, TokenIntrospector };`,
   `pub use jwks::{Jwk, JwksProvider};`, `pub use oauth2::TokenProvider;`,
   `pub use introspection_auth::IntrospectionAuthenticator;` ungated; add
   `#[cfg(feature = "remote")]` on `pub use http_client::{SsrfClientOptions,
   validate_uri };`, `pub use introspection::CachingTokenIntrospector;`,
   `pub use jwks::RemoteJwksProvider;`, `pub use oauth2::ClientCredentialsProvider;`.
4. introspection.rs: `#[cfg(feature = "remote")]` on `CachingTokenIntrospector`
   (struct L69, `impl CachingTokenIntrospector` L81, its inherent methods, the
   `impl fmt::Debug` L195, `impl TokenIntrospector` L209), the
   `CachingTokenIntrospector`-only support type `CachedEntry` (+ its impls),
   and the constants and `use` items referenced ONLY by gated code.
   CLASSIFY TESTS BY GATED-SYMBOL USE, not by
   `reqwest::Client::new()` presence: tests referencing any gated symbol
   (`CachingTokenIntrospector`, `CachedEntry`, `CachedKeys`, `RemoteJwksProvider`,
   `ClientCredentialsProvider`, `TokenResponse`, `build_ssrf_pinned_client`,
   `SsrfClientOptions`) get `#[cfg(all(test, feature = "remote"))]`; the five
   introspection serialization/default tests that touch only ungated types
   (`IntrospectionResult`, `IntrospectionCacheOptions`, `TokenIntrospector`)
   stay ungated, as does `jwk_from_json_fields` in jwks.rs.
5. jwks.rs: `#[cfg(feature = "remote")]` on `RemoteJwksProvider` (struct L34,
   impls L61/L193), the `CachedKeys` type (jwks.rs:28, + its impls), and any
   constants/imports used only by gated code. Gate with
   `#[cfg(all(test, feature = "remote"))]` every test that uses a gated symbol
   — INCLUDING the direct `build_ssrf_pinned_client` test (jwks.rs:375), which
   constructs neither `RemoteJwksProvider` nor a `reqwest::Client` literal but
   calls the gated function. Offline `Jwk`/`JwksProvider` tests and
   `jwk_from_json_fields` stay ungated.
6. oauth2.rs: `#[cfg(feature = "remote")]` on `TokenResponse`+impl, `CachedToken`+impl,
   `ClientCredentialsProvider`+impls (L73–L205), the module's remote-only
   `use` imports, and its remote-only constants (e.g. `DEFAULT_SKEW`) — any
   item used solely by gated code. Gate the `#[cfg(test)] mod
   tests` (L238) as `#[cfg(all(test, feature = "remote"))]` if EVERY test in it
   uses a gated symbol — apply the symbol rule per test: `debug_redacts_access_token`
   (oauth2.rs:445) stays gated WITH the module because it uses gated
   `TokenResponse` even though it never builds an HTTP client; any test using
   only ungated types moves to an ungated module instead.
7. jwt.rs: wrap the `RemoteJwksProvider`-backed validator harness in
   `#[cfg(all(test, feature = "remote"))]` — the block starting at the comment
   `// ---- RemoteJwksProvider-backed validator harness (jwks-refresh-guard) ----`
   (L511) and ending BEFORE `#[tokio::test] async fn extracts_generic_groups_roles`
   (L694, which stays ungated). Move that block into a new
   `#[cfg(all(test, feature = "remote"))] mod remote_jwks_harness` placed
   INSIDE the existing `mod tests` and opened with `use super::*;` (keeping the
   moved `use` lines too, including `use std::time::Duration;`), so the parent
   helpers it calls (`multi_role_mapper`, `make_token`, `claims_with_defaults`,
   `validator_with_jwk`) resolve verbatim — do NOT duplicate them.
8. authn_cache.rs L87 and permission_cache.rs L3: rewrite the intra-doc links
   to gated types (the bracketed link to `CachingTokenIntrospector`) as plain
   code text: remove the square-bracket link syntax, keep the path as literal
   text.
9. Run the four checks in Acceptance; fix any unused-import or dead-code
   warnings the cfgs expose (e.g. `use` items only referenced by gated code)
   with matching cfg gates — never `#[allow(dead_code)]`.

**Tests:**
- `auth_no_default_compiles`: setup = steps 1–8 applied → action =
  `cargo check -p camel-auth --no-default-features --all-targets` → assert
  exit 0 (dev/test targets included; gate any dev test referencing gated items
  under `#[cfg(all(test, feature = "remote"))]` the same way rather than
  deleting it).
- `auth_remote_compiles`: action = `cargo check -p camel-auth --features remote --all-targets`
  → assert exit 0.
- `auth_lib_tests_default`: action = `cargo test -p camel-auth --lib` → assert
  all pass (default features = remote on; offline AND remote tests run).
- `auth_lean_tree`: action = `cargo tree -p camel-auth -e features,no-dev
  --no-default-features --locked --prefix none > $CARGO_TARGET_DIR/../auth-tree-nodev.txt`
  FIRST (assert the tree command exits 0 — a failed tree must never count as
  lean), then `grep -cE 'reqwest|rustls|tokio feature "net"' $CARGO_TARGET_DIR/../auth-tree-nodev.txt`
  → assert output is `0` (baseline: reqwest=14, rustls=60, tokio-net=3).
- `auth_published_default`: action = `cargo tree -p camel-auth -e features,no-dev
  --locked --prefix none > $CARGO_TARGET_DIR/../auth-tree-def.txt` (assert exit
  0), then `grep -c 'reqwest' $CARGO_TARGET_DIR/../auth-tree-def.txt` → assert
  non-zero (published default keeps reqwest).

**Acceptance:**
- All five test commands above exit as specified.
- `cargo fmt --check -p camel-auth` exit 0; `cargo clippy -p camel-auth --all-targets -- -D warnings` exit 0.
- `git diff` on `crates/services/camel-auth/` contains no behavioural edits:
  only `#[cfg]` attributes, import moves, doc-link de-bracketing, and the
  manifest feature table.

- [x] 1.1

### Task 1.2: Gate camel-component-api behind feature `tls`

**Anchor:** design.md audit-table rows `camel-component-api | rustls` and
`| rustls-pemfile`; `## Affected crates` camel-component-api bullet;
stay-ungated list (`TlsReloadHandler`/`TlsReloadRegistry`, CONTEXT-MAP.md
201–203).

**Files:**
- `crates/components/camel-component-api/Cargo.toml` (modified)
- `crates/components/camel-component-api/src/lib.rs` (modified)
- `crates/components/camel-component-api/src/tls_source.rs` (modified)
- `crates/components/camel-component-api/src/tls_provider.rs` (modified, declaration only)

**Steps:**
1. Cargo.toml: `rustls = { workspace = true, optional = true }`;
   `rustls-pemfile = { version = "2", optional = true }`; add to `[features]`:
   `default = ["tls"]` (replacing `default = []`) and
   `tls = ["dep:rustls", "dep:rustls-pemfile"]`. On the path-only self
   dev-dependency (L52 `camel-component-api = { path = ".", features =
   ["test-support", "traced-test-capture"] }`) add `default-features = false`
   so a TLS-off dev build stays TLS-off. Do NOT touch `test-support` or
   `traced-test-capture` definitions.
2. lib.rs: `#[cfg(feature = "tls")]` on `pub mod tls_provider;` (L28). Keep
   `pub mod tls_source;` (L29) ungated — the registry lives there.
3. tls_source.rs module doc (L1–2): convert BOTH intra-doc links —
   `[`ServerTlsSource`]` and `[`rustls::ServerConfig`]` — to plain code text
   (remove the link brackets; keep the paths as literals).
4. tls_source.rs imports: `#[cfg(feature = "tls")]` on `use rustls::ServerConfig;`
   (L14) and `use std::path::PathBuf;` (L9 — only `ServerTlsSource` uses it).
5. tls_source.rs items: `#[cfg(feature = "tls")]` on `ServerTlsSource` (struct
   L21 + `impl` L31) and its `#[cfg(test)] mod tests` (L210) re-gated as
   `#[cfg(all(test, feature = "tls"))]`. `TlsReloadHandler` (L134),
   `TlsReloadRegistry` (L153), and `mod registry_tests` (L314) stay ungated.
6. Verify no other file in the crate references `rustls` or `rustls_pemfile`
   (`grep -rn 'rustls' crates/components/camel-component-api/src --include='*.rs' | grep -v tls_`
   must be empty); if a hit exists, stop and report `audit-gap: <file>`.

**Tests:**
- `capi_no_default_compiles`: setup = steps 1–6 applied → action =
  `cargo check -p camel-component-api --no-default-features --all-targets` →
  assert exit 0 (genuinely exercises TLS-off because of the L52 fix).
- `capi_tls_compiles`: action = `cargo check -p camel-component-api --features tls --all-targets`
  → assert exit 0.
- `capi_lib_tests_default`: action = `cargo test -p camel-component-api --lib`
  → assert all pass (tls on by default; the ADR-0106 seam tests incl.
  `pq_handshake_negotiates_x25519mlkem768` run).
- `capi_lean_tree`: action = `cargo tree -p camel-component-api -e features,no-dev
  --no-default-features --locked --prefix none > $CARGO_TARGET_DIR/../capi-tree-nodev.txt`
  (assert tree exit 0 first), then `grep -cE 'rustls|reqwest' $CARGO_TARGET_DIR/../capi-tree-nodev.txt`
  → assert output is `0` (baseline: rustls=78, reqwest=14).
- `capi_published_default`: action = `cargo tree -p camel-component-api -e features,no-dev
  --locked --prefix none > $CARGO_TARGET_DIR/../capi-tree-def.txt` (assert exit
  0), then `grep -c 'rustls' $CARGO_TARGET_DIR/../capi-tree-def.txt` → assert
  non-zero.

**Acceptance:**
- All five test commands above exit as specified.
- `cargo fmt --check -p camel-component-api` exit 0; `cargo clippy -p camel-component-api --all-targets -- -D warnings` exit 0.
- `git diff` shows no behavioural edits: only cfg attributes, doc de-linking, manifest changes.

- [x] 1.2

### Task 1.3: Workspace entries + consumer declarations per the audit table

**Anchor:** design.md `## Consumer declarations` table (every `**remote**` /
`**tls**` row) and the `Ungated remainder` section (no edits there).

**Files (modified manifests, exact entries):**
- `Cargo.toml` (workspace root)
- `crates/camel-cli/Cargo.toml`
- `crates/camel-bundles/Cargo.toml`
- `crates/components/camel-component-keycloak/Cargo.toml`
- `crates/camel-test/Cargo.toml`
- `crates/components/camel-component-grpc/Cargo.toml`
- `crates/components/camel-component-mcp/Cargo.toml`
- `crates/components/camel-http/Cargo.toml`
- `crates/components/camel-mail/Cargo.toml`
- `crates/components/camel-ws/Cargo.toml`
- `crates/camel-fake-bridge/Cargo.toml`
- `crates/camel-bench/Cargo.toml`
- `crates/components/camel-rabbitmq/Cargo.toml`
- `scripts/xtask/Cargo.toml`

**Steps:**
1. Root `Cargo.toml`: L80 `camel-auth = { path = "crates/services/camel-auth",
   version = "=0.73.0", default-features = false }`; L98 `camel-component-api =
   { path = "crates/components/camel-component-api", version = "=0.73.0",
   default-features = false }`. Nothing else in the root manifest changes.
2. camel-cli: in `[dependencies]`, change L66 `camel-component-api.workspace = true`
   to `camel-component-api = { workspace = true, features = ["tls"] }`; ADD
   `camel-auth = { workspace = true, features = ["remote"] }` next to it
   (normal non-optional edge — this is the PROMOTION; slim keeps the reqwest
   edge its baseline closure had). In `[dev-dependencies]` REMOVE the
   `camel-auth.workspace = true` line and its two-line `# camel-auth is
   test-only here` comment block (now redundant — the normal edge covers dev use).
3. camel-bundles: L66 `camel-auth = { workspace = true, optional = true }` →
   add `features = ["remote"]` (activates whenever `security` selects the dep).
4. camel-component-keycloak: `camel-auth.workspace = true` →
   `camel-auth = { workspace = true, features = ["remote"] }`.
5. camel-test: `camel-auth.workspace = true` (L60) → add `features = ["remote"]`;
   component-api entry (L19) → `features = ["test-support", "tls"]`.
6. camel-component-grpc, camel-component-mcp, camel-http, camel-mail,
   camel-ws, camel-fake-bridge: their `camel-component-api.workspace = true`
   entries → `{ workspace = true, features = ["tls"] }`. Leave every
   `camel-auth` entry in grpc/mcp/ws/http UNCHANGED (they use only ungated
   symbols; grpc/http keep plain auth deps, mcp/ws keep plain auth deps).
7. camel-bench: the L25 `camel-component-api = { workspace = true, features =
   ["test-support"] }` entry → add `"tls"` to the features list (read the
   manifest first to confirm which section L25 sits in; edit that entry only).
8. camel-rabbitmq: the DEV component-api entry (L53) → add `"tls"` (its
   tests/tls_harness.rs calls `crypto_provider`); leave the L15 normal entry
   untouched.
9. scripts/xtask: L11 `camel-component-api.workspace = true` →
   `{ workspace = true, features = ["tls"] }` (its main.rs:359 calls
   `install_process_default` unconditionally).

**Tests:**
- `workspace_entries_flipped`: action = `grep -n 'default-features = false' Cargo.toml | grep -cE 'camel-auth|camel-component-api'`
  → assert output `2`.
- `cli_promotion`: action = `awk '/^\[dev-dependencies\]/{d=1} /^\[dependencies\]/{d=0} /camel-auth/ && !d' crates/camel-cli/Cargo.toml | grep -c 'features = \["remote"\]'`
  → assert non-zero AND `awk '/^\[dev-dependencies\]/{d=1} d && /camel-auth/' crates/camel-cli/Cargo.toml | wc -l`
  = `0` (normal edge present, dev edge gone).
- `optin_greps`: action = for each of the thirteen opt-in files assert its
  expected feature string appears (e.g.
  `grep -c 'features = \["remote"\]' crates/components/camel-component-keycloak/Cargo.toml` = 1;
  `grep -c '"tls"' crates/components/camel-component-grpc/Cargo.toml` >= 1;
  `grep -c '"tls"' scripts/xtask/Cargo.toml` = 1) → all assert true.
- `resolution_ok`: action = `cargo tree -p camel-cli -e no-dev --locked --prefix none > $CARGO_TARGET_DIR/../cli-tree-resolve.txt`
  → assert the cargo tree command itself exits 0 (no pipe, no `head` — the
  producer's exit code is the assertion; the file content is unused).

**Acceptance:**
- All four test commands assert as specified.
- `git diff <entry-commit-of-this-task> --stat` shows ONLY the fourteen
  manifests listed above (compare against this task's entry state, excluding
  plan/evidence bookkeeping — the cumulative branch diff legitimately contains
  earlier tasks' files).
- No example, benchmark-fixture, or `Ungated remainder` manifest was edited
  (`git diff <entry-commit-of-this-task> --name-only | grep -E 'examples/|benchmarks/|contenders/'` empty).

- [x] 1.3

### Task 1.4: Derivation evidence + per-package compile proof

**Anchor:** design.md `AUTHORITATIVE DERIVATION` paragraph (ruling Condition
A/B); ruling Q3 "xtask shown explicitly as a tls opt-in".

**Files:**
- `openspec/changes/remote-tls-features/evidence/consumer-packages.txt` (new)
- `openspec/changes/remote-tls-features/evidence/consumer-checks.txt` (new)

**Steps:**
1. Run the derivation verbatim under `pipefail` and save (`set -o pipefail;`
   first — a jq/grep failure inside the pipeline must not pass silently):
   `set -o pipefail; cargo metadata --format-version 1 --no-deps | jq -r '.packages[] | select([.dependencies[].name] | any(.=="camel-auth" or .=="camel-component-api")) | .name' | grep -vxE 'camel-auth|camel-component-api' | LC_ALL=C sort -u > openspec/changes/remote-tls-features/evidence/consumer-packages.txt`
   (run from the worktree root; the PIPELINE's exit code must be 0).
2. Write the header into
    `openspec/changes/remote-tls-features/evidence/consumer-checks.txt` — FIRST
    truncate it (run `: > openspec/changes/remote-tls-features/evidence/consumer-checks.txt`)
    so a re-run cannot leave stale rows, THEN write the header: the date, the
    commit hash, and the line `xtask: tls opt-in (design.md audit table; scripts/xtask/Cargo.toml
    carries features = ["tls"] because scripts/xtask/src/main.rs:359 calls
    tls_provider::install_process_default unconditionally)` — then verify
    `grep -c '^xtask$' openspec/changes/remote-tls-features/evidence/consumer-packages.txt` = 1 and record that
    check in the evidence file.
3. For each package name in `openspec/changes/remote-tls-features/evidence/consumer-packages.txt`
    (while-read loop), run
    `cargo check -p "$pkg" --all-targets` and append `"$pkg exit=$?"` to
    `openspec/changes/remote-tls-features/evidence/consumer-checks.txt`. Do not
    stop on failure — record every exit code. Never truncate after the header.
4. If ANY package exits non-zero: STOP, report `audit-gap: <pkg> <error
   summary>` — that package needs a declaration the audit table missed. Do not
   add features ad hoc without updating design.md first.

**Tests:**
- `derivation_runs`: action = step 1 command → assert exit 0 and
  `consumer-packages.txt` is non-empty and sorted
  (`sort -u -c openspec/changes/remote-tls-features/evidence/consumer-packages.txt`
  exits 0; `grep -c '^xtask$' openspec/changes/remote-tls-features/evidence/consumer-packages.txt` = 1).
- `all_packages_green`: action = build the success list from COMPLETE rows —
  `grep -E ' exit=0$' openspec/changes/remote-tls-features/evidence/consumer-checks.txt | sed 's/ exit=0$//' | LC_ALL=C sort`
  (sort WITHOUT `-u`, so a duplicate green row fails the diff) — and diff it
  one-for-one against `openspec/changes/remote-tls-features/evidence/consumer-packages.txt` —
  assert `diff` is EMPTY (every derived package appears exactly once as a
  green check; both missing packages and duplicate rows fail).
- `count_free_plan`: action = `grep -cE '\((66|68|69) consumer' openspec/changes/remote-tls-features/design.md openspec/changes/remote-tls-features/proposal.md`
  → assert both counts `0` (no hard-coded consumer-count figures; source
  line-number citations such as `http_client.rs:66` are not counts and stay).

**Acceptance:**
- Every derived package compiles `--all-targets` (exit 0 recorded).
- `xtask` appears in the derived list and its check is green.
- Both evidence files are committed.

- [x] 1.4

### Task 1.5: Golden fixture mechanical edit + four-flavor fresh-tree proof

**Anchor:** design.md `## Golden contract: mechanical edit + fresh-tree proof
(two separate checks)`; blessed delta spec scenarios "golden dependency snapshot
matches" and "fresh version-sensitive trees move only by the swap".

**Files:**
- `crates/camel-cli/tests/fixtures/default-deptree.txt` (modified, exactly two lines)
- `openspec/changes/remote-tls-features/evidence/fresh-tree-diffs.txt` (new)
- `openspec/changes/remote-tls-features/evidence/golden-md5-after.txt` (new)

**Steps:**
1. Mechanical edit, nothing else:
   `sed -i 's/^camel-auth feature "default"$/camel-auth feature "remote"/; s/^camel-component-api feature "default"$/camel-component-api feature "tls"/' crates/camel-cli/tests/fixtures/default-deptree.txt`.
   Do NOT run any fixture generator.
2. Prove the edit is exactly two lines: `git diff --numstat --
   crates/camel-cli/tests/fixtures/default-deptree.txt` must report `2	2`
   (two lines added, two deleted) AND
   `git diff -U0 -- crates/camel-cli/tests/fixtures/default-deptree.txt | grep -cE '^[+-]camel-(auth|component-api) feature'`
   must print `4` (two removed old lines, two added new lines).
3. `md5sum crates/camel-cli/tests/fixtures/default-deptree.txt | tee
   openspec/changes/remote-tls-features/evidence/golden-md5-after.txt` — assert
   the digest differs from `940e707bb04e0d797e2ecf693e33b8d1` (baseline copy at
   `/home/shared/tmp/remote-tls-features/baseline/default-deptree.txt`).
4. `cargo test -p camel-cli --test feature_profiles default_closure_matches_golden`
   → assert pass WITHOUT regenerating any fixture.
5. Fresh-tree proof, version-sensitive, per flavor. Baseline files (captured
   pre-change): `/home/shared/tmp/remote-tls-features/baseline/cli-default.txt`
   (flags: none), `cli-slim.txt` (`--no-default-features --features flavor-slim`),
   `cli-regular-exec.txt` (`--no-default-features --features flavor-regular,exec`),
   `cli-flavor-full.txt` (`--no-default-features --features flavor-full`).
   For each flavor, normalize the archived
   `/home/shared/tmp/remote-tls-features/baseline/cli-<flavor>.txt` with
   `sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s| \[\*\]||g' | LC_ALL=C sort -u > before.norm`.
   Run the flavor's `cargo tree -p camel-cli -e features,no-dev --locked
   --prefix none <flags> > after.raw` and require exit 0. Normalize `after.raw`
   with the same pipeline into `after.norm`. Run both pipelines under
   `set -o pipefail` and require exit 0. Diff after-vs-before into
   `openspec/changes/remote-tls-features/evidence/fresh-tree-diffs.txt` under
   headers `=== <flavor> ===`. Then produce a SIGNED-ONLY diff with
   `diff --old-line-format='-%L' --new-line-format='+%L' --unchanged-line-format='' before.norm after.norm > section.diff`
   - plain `diff` output is FORBIDDEN for the counts. The diff command must
   exit 1 (differences found; exit 0 means identical trees, which is also a
   failure - the swap must be visible). Each section diff must contain
   EXACTLY these four signed lines and no other lines:
   `-camel-auth feature "default"`, `+camel-auth feature "remote"`,
   `-camel-component-api feature "default"`, `+camel-component-api feature
   "tls"` (assert per section: `grep -c '^-' section.diff` = 2,
   `grep -c '^+' section.diff` = 2, `wc -l section.diff` = 4, and each of the
   four exact lines present via `grep -Fx -- '-camel-auth feature "default"'`
   etc. - the `--` guards the leading dash).
6. If any diff shows more than the swap: STOP, report `closure-moved: <flavor>
   <unexpected diff>` — that is a reviewer-refusal condition, not a fixture to
   refresh.

**Tests:**
- `golden_two_line_edit`: action = step 2 assertions → assert `2	2` numstat and
  the 4-line grep count.
- `golden_passes_unregenerated`: action = step 4 command → assert test pass;
  `git status --short crates/camel-cli/tests/fixtures/` shows only
  `default-deptree.txt` modified.
- `fresh_trees_swap_only`: action = step 5 loop over the four flavors → assert
  every diff section has exactly the four signed lines above and no other
  hunks (grep -Fx on each of the four, plus the 2/2 counts).
- `flavors_keep_capability`: action = for each of the four normalized
  after-trees assert non-zero counts of `camel-auth feature "remote"`,
  `camel-component-api feature "tls"`, `reqwest feature "form"`,
  `reqwest feature "json"`, and `rustls` (grep -c each) — every flavor,
  slim included, keeps the shipped capability edges.

**Acceptance:**
- The four test commands assert as specified.
- `fresh-tree-diffs.txt` contains four sections, each exactly the four signed
  lines.
- `golden-md5-after.txt` committed; digest differs from baseline.

- [x] 1.5

### Task 1.6: Kernel closure proof + lean checks + park-prep

**Anchor:** design.md `## Closure-proof method`; ruling Q3 kernel-closure and
lean-check list; blessed delta spec scenario "default binary closure is unchanged".

**Files:**
- `openspec/changes/remote-tls-features/evidence/kernel-closure-after.txt` (new)
- `openspec/changes/remote-tls-features/evidence/lean-checks.txt` (new)

**Steps:**
1. Kernel closure proof. For each of SEVEN crates run
   `cargo tree -p <pkg> -e features,no-dev --locked --prefix none
   [--no-default-features] > <scratch>` (require tree exit 0 BEFORE any grep —
   a failed tree must never count as lean) and append labeled sections with the
   grep assertions to `openspec/changes/remote-tls-features/evidence/kernel-closure-after.txt`:
   - `--no-default-features` quartet per ruling Q3: camel-auth (`grep -cE
     'reqwest|rustls'` = 0 AND `grep -c 'tokio feature "net"'` = 0; baselines
     `baseline/camel-auth-nodefault-features.txt` 14/60/3),
     camel-component-api (`grep -cE 'rustls|rustls-pemfile|reqwest'` = 0;
     baseline 14/78/4), camel-core (`grep -cE 'reqwest|rustls'` = 0; baseline
     14/78/4), camel-api (`grep -cE 'reqwest|rustls'` = 0; baseline 0/0/0).
   - Default-resolution trio per proposal acceptance: camel-processor,
     camel-dsl, camel-builder at their normal resolution (no
     `--no-default-features`): `grep -cE 'reqwest|rustls'` = 0 each; baselines
     `baseline/camel-{processor,dsl,builder}-features.txt` (14/78 each).
2. Lean checks, each recorded with its exit code in
   `openspec/changes/remote-tls-features/evidence/lean-checks.txt`: `cargo check -p camel-auth --no-default-features
   --all-targets`; `cargo check -p camel-component-api --no-default-features
   --all-targets`; `cargo check -p camel-bundles --all-targets`; `cargo check
   -p camel-bundles --features security --all-targets`.
3. Published-default check (record in kernel-closure-after.txt; capture each
   tree to a scratch file FIRST and require its exit 0 before parsing — same
   fail-closed pattern as Task 1.1): `cargo tree -p camel-auth -e features,no-dev --locked --prefix none > $CARGO_TARGET_DIR/../auth-def.txt`
   then `grep -c reqwest $CARGO_TARGET_DIR/../auth-def.txt` non-zero AND
   `cargo tree -p camel-component-api -e features,no-dev --locked --prefix none > $CARGO_TARGET_DIR/../capi-def.txt`
   then `grep -c rustls $CARGO_TARGET_DIR/../capi-def.txt` non-zero.
4. Clippy registry quartet with `-D warnings` (record each exit code in
   `lean-checks.txt`), exactly as in AGENTS.md `## QUALITY GATES`:
   (a) `cargo clippy --workspace --all-features --exclude camel-cli --exclude camel-component-kafka --exclude security-keycloak --exclude security-wasm-policy --all-targets -- -D warnings`;
   (b) `cargo clippy -p camel-component-kafka --all-targets -- -D warnings`;
   (c) `cargo clippy -p camel-cli -- -D warnings`;
   (d) `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings`.
5. `cargo build --release -p camel-cli` exits 0; record the exit code in
   `openspec/changes/remote-tls-features/evidence/lean-checks.txt`.
6. Park-prep lanes (behavior.md: integration lanes before done): run ALL SIX
   named local lane commands for the touched crates, recording each exit code
   in `lean-checks.txt` —
   `cargo test -p camel-auth`;
   `cargo test -p camel-component-api`;
   `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`;
   `cargo test -p camel-bundles`;
   `cargo test -p camel-bundles --features security`;
   `cargo test -p xtask`.
   All six must exit 0. THEN run the registry lane sweep BEFORE park —
   `env -u GATES_ONLY -u GATES_SKIP GATES_LANES=1 bash scripts/gates-local.sh`
   (from the worktree root; the `env` strip prevents an inherited selector
   from silently skipping lanes while the sweep exits zero) — and record its
   exit code in `lean-checks.txt`: behavior.md requires the touched-crate
   integration lanes green before reporting done, so any remaining
   touched-crate local lane fails HERE, not at the merge gate. Docker lanes
   stay CI-owned.
7. Diff-scope guard (record in `lean-checks.txt`): `git diff main --stat`
   appended, and REJECT (stop the mission) if it touches `docs/adr/`, any
   `**/ADR-*`, `.github/`, `flake.nix`, `.opencode/`, or any Cargo.lock
   VERSION row (lock structural changes from the feature flips are acceptable;
   a version change is not — assert with
   `git diff main -- Cargo.lock | grep -cE '^[+-]version'` = 0).

**Tests:**
- `kernel_closure_lean`: action = step 1 greps → assert all seven
  zero-counts (four nodefault + three default-resolution) with the
  before/after table in the evidence file.
- `lean_checks_green`: action = step 2 → assert all four exit=0 lines present.
- `published_defaults_kept`: action = step 3 → assert both counts non-zero.
- `clippy_quartet_green`: action = step 4 → assert four exit=0 lines.
- `lanes_six_green`: action = step 6 → assert all six exit=0 lines AND the
  registry sweep (`env -u GATES_ONLY -u GATES_SKIP GATES_LANES=1 bash
  scripts/gates-local.sh`) exit 0 recorded.
- `diff_scope_clean`: action = step 7 → assert no ADR/.github/flake.nix/
  .opencode path in `git diff main --stat` and zero Cargo.lock version-row
  changes.

**Acceptance:**
- All six test commands assert as specified.
- The two evidence files are committed.

- [x] 1.6
