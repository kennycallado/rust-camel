# Design: deps-refresh-2026-12

## Approach

Five upstream dependency changes land as one branch. Two are cherry-picks
(pr-78 workflows, pr-79 lockfile group + MSRV floor check). Three are manual
manifest bumps; one (redb 5) requires a small source migration probed during
design (compile probe, warm target `/home/shared/tmp/deps-refresh/target`).

### Probe conclusions (design-time, 2026-12-03)

1. **redb 5**: the only production range call site in `camel-core` is
   `crates/camel-core/src/cache/redb.rs::invalidate_prefix`
   (`table.range::<&str>((Bound::Included(prefix), upper_ref))`).
   `crates/camel-core/src/idempotent/redb_repository.rs` uses only
   get/insert/remove/commit — no range API, no production migration there
   (the prescribed `redb_repository_range_semantics_unchanged` test pins
   redb 5's bounds semantics over the real `KEYS_TABLE` via a test-only
   read; no production range method is added). redb 5 resolves to
   **5.0.1** (semver-compatible with the requested 5.0.0; MSRV 1.90 —
   floor-safe). Fix = drop the `::<&str>` turbofish; the
   `(Bound<KR>, Bound<KR>)` tuple is a valid `KeyRange` impl in 5.0.1, so
   the bounds and their semantics are unchanged. Compile probe confirmed:
   all four camel-core errors are that single site (E0107, 2×E0277, E0308).
2. **getrandom 0.4**: 0.4.3 compiles in the probe; MSRV 1.85 — floor-safe.
   Our use is `generate_run_id()` in
   `crates/camel-integration-test/src/namespace.rs` (`getrandom::fill` of a
   `[u8; 4]`, rendered as eight lowercase hex) — API unchanged between 0.3
   and 0.4 at this call shape; the prescribed test pins it.
3. **axum-server 0.9**: manifest-only change in camel-ws, camel-http,
   camel-component-mcp (same `tls-rustls` feature). The compile surfaces of
   the three components are covered by their component lanes on the unified
   build (`skip_specs` preserves the documented contract — cache prefix
   bounds — it is not proof of runtime parity; the lanes are the evidence).

### Deferred: pr-83 (wasmtime-wasi 49 → 51) — amendment 1

Not in this change. Facts established by the round-2 spec probe (kept here so
the follow-up does not re-derive them):

- `wasmtime-wasi 51.0.0` hard-depends on `wasmtime 51.0.0` (lockfile dep
  edge); Dependabot's `pr-83` keeps the root pin at 49, producing dual
  majors, and that shape cannot typecheck: `WasiView::ctx` hands
  `&mut self.table` to a v51 `WasiCtxView`; `register_*_wasi` passes a v49
  `Linker` into v51 `add_to_linker` parameters.
- Both crates declare `rust-version = "1.97.0"`; workspace floor is `1.96`
  (`Cargo.toml:65`) and CI's MSRV job pins `1.96.0` exactly (ADR-0095).
  Landing pr-83 requires an MSRV floor bump — owner decision, bd `rc-6yspc`
  (flagged human).
- Migration shape for the follow-up: unify root `wasmtime` at 51.0.0 (the 49
  explicit feature list is valid verbatim in 51 — identical feature names;
  `wat` is an implicit optional-dep feature in both; `bindings.rs` uses the
  `wasmtime::component::bindgen!` macro with no build.rs, so bindings
  regenerate at compile time), align the host-state table type to the
  `wasmtime_wasi::ResourceTable` re-export (`lib.rs:56`; wasmtime-wasi 51
  re-exports `ResourceTable` but NOT `Linker`, so
  `wasmtime::component::Linker<T>` signatures stay), and convert seam errors
  explicitly with causes preserved — never `map_err(|_| …)`.
- Local rustc was 1.99.1 during the probe — the MSRV conflict is invisible
  locally; only the pinned CI MSRV job sees it.

This change ships wasmtime 49.0.4 / wasmtime-wasi 49.0.4 manifest lines
unchanged (lock resolves 49.0.7, single major) and touches no
`camel-component-wasm` file. pr-79's lock pick touches exactly one line
inside the wasmtime-wasi dep block (transitive `rand 0.10.3` → `0.10.4`);
this landing restores it to `rand 0.10.3` post-cherry-pick so no
wasmtime/wasmtime-wasi lock line moves (amendment 1). The wasmtime dep block
is byte-identical between `main` and `pr-79` (verified by block diff).

### Accepted: pr-82 (axum-server 0.8 → 0.9) — amendment 2, e_opus consultation

Owner decision after consulting `@experts/e_opus` (note:
`.opencode/fleet/inbox/reference/e-opus-axum-server-0.9-2026-12-03.md`,
comment on bd `rc-36rjy`): **accept 0.9.2**. The round-3 mechanism was right,
the degradation claim wrong — 0.8 also never served a handshake that outlived
the signal: it completed the handshake with no shutdown check, read the
request, then dropped the connection unserved (`Interrupted` before first
poll), so the client could not know whether it ran. 0.9 fails at connect
(EOF/RST during connect — retryable by proxies), and removes a wait of up to
`handshake_timeout` (10 s) from `serve()` returning. In-flight requests drain
in both; idle keep-alive closes in both. Only camel-http signals graceful
shutdown (`camel-http/src/lib.rs` `graceful_shutdown(None)`); camel-ws and
camel-component-mcp abort the server task, so they cannot observe the
difference.

#### Shutdown contract (documented in camel-http crate docs)

Stopping the camel process triggers HTTP server shutdown through the CLI's
settle path (`ServerRegistry::settle_all`, `camel-cli/src/commands/run.rs`;
the HTTP server's axum `Handle` receives `graceful_shutdown(None)`,
`camel-http/src/lib.rs`). The listener closes BEFORE the drain wait begins.
Connections that finished the TLS handshake have their in-flight requests
drained; axum sets no drain deadline, and the CLI bounds its settle wait
and warns when responses may be truncated — shutdown attempts to drain
in-flight requests, with no completion guarantee. Removing
one of several routes does NOT close the shared listener — only that route
deregisters (`camel-http/src/lib.rs` route deregistration paths). Idle
keep-alive connections and connections still in TLS handshake are closed. A
client whose handshake is cancelled sees a connect-phase error, which is
safe to retry; a client whose request was in flight sees it completed
unless the settle budget expires. For rolling updates, operators use a
kubernetes `preStop` delay — it reduces rollout risk; it is not a zero-loss
guarantee (the framework-side drain delay is filed as a follow-up, bd
`rc-ujw1i`, not done here). No invented guarantees: the docs state only
what the code does.

#### Amendment-2 checks (verified against published 0.9.2 source, corrected per round-4 review)

1. **`tls-rustls` / tls12 — camel's effective protocol set is unchanged.**
   The upstream feature declaration expanded: 0.8's `tls-rustls` was
   `["tls-rustls-no-provider", "rustls/aws-lc-rs"]`; 0.9 adds
   `"rustls/tls12"`. But that expansion has no runtime effect here: the
   workspace's own `rustls = { version = "0.23", features = ["ring"] }`
   (root `Cargo.toml`) keeps rustls's default features — and rustls 0.23's
   defaults include `tls12` — so the protocol set was already TLS 1.2 + 1.3
   before the bump. All three crates build `ServerConfig::builder()` with no
   version pinning (camel-http `load_tls_config` at `lib.rs:1673`, camel-ws
   `lib.rs:2322`, mcp `registry.rs:562`). `aws-lc-rs` unchanged (lock has
   1.19.0).
2. **Default timer — no behavior change, no leak.** axum-server 0.9
   installs `TokioTimer::new()` unconditionally on the http1 and http2
   builders (`server.rs:176-183`) and immediately sets
   `header_read_timeout(None)` "to preserve the previous behavior" — so the
   hyper header-read-timeout default is NOT activated; the timer's role is
   hyper-internal bookkeeping (e.g. `keep_alive_timeout`). It is a
   per-server handle on the runtime clock — not a per-connection resource;
   nothing leaks. camel-http/ws/mcp use only axum-server's high-level API
   (`from_tcp_rustls`, `Handle`, `serve`) and never construct hyper builders
   or timers, so nothing assumes its absence and no timeout semantics move
   with the bump.

Pin: `axum-server = { version = "0.9", features = ["tls-rustls"] }` (caret)
in all three manifests — never `>=0.8, <0.10` (0.9.0 has breaking
`TlsService` changes; a range would let the lockfile choose the semantics).

### Affected crates

- `camel-core`: redb 5 range migration in `cache/redb.rs` (drop the
  turbofish; ~1 production line) + two prescribed pin tests;
  `idempotent/redb_repository.rs` unchanged in production (prescribed
  bounds-semantics test reads `KEYS_TABLE` test-only: keys `a`, `b`, `c`,
  range `(Bound::Included("a"), Bound::Excluded("c"))`, expect ordered
  `[a, b]`).
- `camel-integration-test`: getrandom 0.4 (no source change expected; pin
  test).
- `camel-component-ws`, `camel-component-http`, `camel-component-mcp`:
  `axum-server = "0.9"` manifest line only (caret-pinned; amendment 2
  contract documented in camel-http crate docs).
- Workflow files: pr-78 cherry-pick (GitHub Actions group — not Rust).
- `Cargo.lock`: pr-79 cherry-pick + resolution from the three bumps; wasmtime
  entries identical to `main` (49.0.7, single major).

### Architecture boundaries

No architectural boundary moves. `camel-api` public surface untouched (no
dependency crosses it — order constraint). Data/control plane split,
hexagonal boundaries (camel-core hexagonal test lane), and the documented
cache prefix-bounds contract are preserved — the redb migration changes the
call spelling, not the bounds. Runtime/DSL/Components/Services/Languages/
Functions layering untouched. Relevant ADRs: ADR-0069 §4 (document-namespace
run ids via getrandom), ADR-0091 (new-code style norms apply to migrated
lines), ADR-0095 (MSRV exact-floor policy — the reason pr-83 is deferred).

### Phases

Omitted — single-phase change (one coherent dependency-refresh slice).

## Alternatives considered

- **Merge Dependabot branches** — rejected: the conductor never pushes; one
  branch needs a source repair that cannot be made there.
- **Land pr-83 with an MSRV bump in the same change** — rejected: a floor
  bump is owner policy (ADR-0095), must not ride a dependency refresh;
  deferred with the unification design recorded above (amendment 1).
- **Defer pr-82 over the shutdown-semantics change** — resolved by amendment
  2 after the e_opus consultation: 0.8 failed those clients later and worse
  (request sent, then dropped unserved); 0.9's connect-phase failure is the
  more retryable case. Accepted with a documented contract, not deferred.
- **Suppress the redb range errors** (`#[allow]`, `map_err(|_|…)`) —
  forbidden by the order and by ADR-0091 norms; the migration is real.

## Stop condition

If the redb migration exceeds ~60 changed lines of production migration edits
(tests, manifests, and lockfile churn excluded), park — release must not wait
on a subsystem rewrite. If the pr-79 floor check finds a locked crate
requiring rustc >1.96, split that crate out of the cherry-pick and park with
the list (amendment 1).
