# Proposal: deps-refresh-2026-12

## Why

Five Dependabot PRs (78–82) are open against the 0.72.0 release window. The
conductor cannot push to Dependabot branches to repair CI on them, so the
backlog must land as one local branch on `main` instead of five PR merges. CI
on `main` is green at `6c201ce71`; the owner wants dependency debt cleared
**before** the version bump. Two of the five are pure lockfile/CI changes;
three are bumps, one of which (redb 5) needs a small source migration.

**Deferred: pr-83 (wasmtime-wasi 49 → 51).** wasmtime 51.0.0 and
wasmtime-wasi 51.0.0 declare `rust-version = "1.97.0"`; the workspace declares
`1.96` (`Cargo.toml:65`) and CI's MSRV job pins `1.96.0` exactly (ADR-0095
exact floor). Landing pr-83 requires an MSRV floor bump — an owner policy
decision that must not ride a dependency refresh (bd `rc-6yspc`, flagged
human). This change keeps wasmtime at 49 and the floor at 1.96; the
unification design (single root wasmtime at 51.0.0 + `wasmtime_wasi::
ResourceTable` re-export alignment) is preserved in design.md for the
post-release follow-up.

**Accepted: pr-82 (axum-server 0.8 → 0.9), amendment 2.** The round-3
behavioural finding is resolved by owner decision after an `e_opus`
consultation (full note: `.opencode/fleet/inbox/reference/
e-opus-axum-server-0.9-2026-12-03.md`): the mechanism is real but not a
degradation — 0.8 also never served a handshake that outlived the shutdown
signal (it completed the handshake, read the request, then dropped the
connection unserved), while 0.9 fails at connect (retryable by proxies) and
removes a wait of up to `handshake_timeout` (10 s) from `serve()` returning.
In-flight requests drain in both. Only camel-http signals graceful shutdown;
camel-ws and camel-component-mcp abort the server task, so they cannot
observe the difference. The accepted shutdown contract is recorded in
design.md ("Shutdown contract") and in the camel-http crate docs.

Spec impact: none. No requirement, scenario, or capability surface moves —
`skip_specs: true` (see `.openspec.yaml`). A dependency bump that migrates
source code is not trivial, so the full expert-gated flow applies.

bd: `rc-seo3f`.

## What Changes

Per PR (source refs `pr-78`…`pr-82`, read-only; never merged, never pushed):

| PR | bump | action in this landing |
|---|---|---|
| 78 | `actions/*` group (5 updates, 22 workflow files) | cherry-pick `3775738a` |
| 79 | cargo minor/patch group (24 updates) | cherry-pick `57f87426` (lockfile only) + MSRV floor check (`cargo +1.96.0`) on the compiling tree |
| 80 | `getrandom` 0.3 → 0.4 | manual manifest bump; API unchanged at our call sites |
| 82 | `axum-server` 0.8 → 0.9 | manual bump in 3 component manifests (ws, http, mcp), caret-pinned to `"0.9"` (never `>=0.8, <0.10`); accepted shutdown contract documented (amendment 2) |
| 81 | `redb` 4 → 5 | manual bump + migrate `invalidate_prefix` range call in `camel-core` |

If the pr-79 floor check shows any locked crate requiring rustc >1.96, that
crate is split out of the cherry-pick and parked with the list (amendment 1).

Out of scope: pr-83 (deferred, see Why); the 0.72.0 version bump itself; any
`camel-api` public surface change; any `#[allow(deprecated)]` edit.

## Acceptance criteria

- `cargo check --workspace --all-targets` clean (or the AGENTS.md clippy legs
  equivalent).
- `cargo test -p camel-core` green (camel-component-wasm is untouched by this
  change); component lanes for every touched crate green.
- `bash scripts/gates-local.sh` exit 0.
- MSRV floor check: `cargo +1.96.0 check --workspace --locked` (the pinned
  CI MSRV command) passes on the compiling tree (pr-79 guard, amendment 1).
- Range-semantics pin tests (prescribed): `redb_repository_range_semantics_unchanged`
  (test-only read over the real `KEYS_TABLE` pinning inclusive/exclusive bounds
  across three keys — no production range method is added),
  `cache_redb_range_semantics_unchanged` (exercises `invalidate_prefix("ns:")`
  over keys `ns:`, `ns:a`, `ns;` — first two deleted, successor `ns;` retained),
  `getrandom_fill_still_yields_four_bytes` (via `generate_run_id()`: exactly
  eight lowercase hex characters). The repository pin test is concrete:
  insert keys `a`, `b`, `c` into the real `KEYS_TABLE`, read with
  `(Bound::Included("a"), Bound::Excluded("c"))` test-only, assert the
  ordered result is exactly `[a, b]` — inclusive and exclusive bounds as the
  order prescribes.
- `cargo tree -d` / lock diff: no duplicate major of any of the three
  manually bumped crates (getrandom, axum-server, redb). getrandom is
  baseline-scoped: the workspace's direct edge resolves
  to 0.4.3; pre-existing transitive 0.x lines on `main` (0.2.x/0.3.x via
  untouched upstream deps) are tolerated — no NEW duplicate lines, and
  removing the old ones is out of scope.
- pr-79 lock hygiene: the cherry-pick must not move wasmtime/wasmtime-wasi
  entries (amendment 1). Verified conflict surface: exactly one transitive
  line inside the wasmtime-wasi dep block (`rand 0.10.3` → `0.10.4`); the
  wasmtime block itself is byte-identical between `main` and `pr-79`.
  Restore that line post-cherry-pick (`rand` stays 0.10.3 in this landing).
- axum-server 0.9 checks (amendment 2, verified at design time and corrected
  per round-4 review): the upstream `tls-rustls` feature declaration expands
  (adds `rustls/tls12`), but camel's effective protocol set is UNCHANGED —
  the workspace's own `rustls = { version = "0.23", features = ["ring"] }`
  keeps rustls default features (`tls12` included) already; our
  `ServerConfig::builder()` calls pin no versions; axum-server 0.9 installs
  a hyper timer by default (http1+http2 builders) while explicitly setting
  `header_read_timeout(None)` to preserve previous behavior — no timeout
  semantics change; the timer is a per-server runtime-clock handle (it powers
  `keep_alive_timeout`), not a per-connection resource, and camel-http/ws/mcp
  use only the high-level `from_tcp_rustls`/`Handle`/`serve` API.
- Lockfile hygiene (amendment 1 compliance, verified): wasmtime and
  wasmtime-wasi dep blocks byte-match `main` in the prepared lock; the only
  resolution drift beyond the three bumps is two dev-tooling edges
  (`prost-build`, `prost-derive` → `itertools 0.14`; both itertools
  versions remain in the lock) — no wasmtime entry moves and no
  MSRV-relevant crate changes.
- Shutdown contract documented where a user looks for TLS behaviour (camel-
  http crate docs), matching design.md "Shutdown contract"; changelog note
  goes in the landing commit body (amendment 2). Contract wording (round-4
  fixes + plan-bless sharpening): the contract describes the camel
  process's settle path (`ServerRegistry::settle_all`) — the listener
  closes BEFORE the drain wait begins, not "immediately on signal", and not
  on single-route deregistration — removing one of several routes keeps the
  shared listener up; in-flight drain has no
  axum deadline but camel-cli bounds its wait and warns responses may be
  truncated, so `preStop` reduces rollout risk without a zero-loss
  guarantee.

## Risk budget

- Acceptable: redb 5.0.x resolves above 5.0.0 (semver-compatible; recorded in
  the park note).
- Not acceptable: swallowed error causes (`map_err(|_| …)`), silenced
  diagnostics (`#[allow]`) in migrated call sites, runtime behavior changes in
  range semantics, `.opencode/*` edits, MSRV floor movement.
- Stop condition: if the redb migration exceeds ~60 production lines, park —
  the release must not wait on a subsystem rewrite. If the pr-79 group pulls a
  crate needing rustc >1.96, split that crate out and park with the list.
