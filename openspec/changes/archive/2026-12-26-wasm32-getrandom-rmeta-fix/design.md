# Design: wasm32-getrandom-rmeta-fix

Change type: tooling/lock fix (no openspec delta; `skip_specs: true`). It
restores compliance with the already-blessed
`openspec/specs/wasm-kernel-compilation/spec.md`, whose
"Lockfile edges and closure stability" requirement names this exact
`cargo update -p ahash` result as the permitted lockfile change.

## Probe (root cause, verified locally)

### Failure reproduction (before fix)

Worktree base `a5347bcf4` (= main at dispatch), lock as on main. Toolchain:
rustc 1.101.0 (CI's toolchain) via temporary sysroot wrapper built from
`/nix/store/cz1vclsv7jvyzdn3768n9p8inc99x6gw-rustc-1.101.0-x86_64-unknown-linux-gnu`
+ `rust-std-1.101.0-x86_64-unknown-linux-gnu` +
`rust-std-1.101.0-wasm32-unknown-unknown`; no repo changes for this (wrapper
lives in `/home/shared/tmp`).

```
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-processor \
  --target wasm32-unknown-unknown
```

Exit code 101 (`/home/shared/tmp/probe-fail.log`):

```
error[E0464]: multiple candidates for `rmeta` dependency `getrandom` found
  --> .../ahash-0.8.17/src/random_state.rs:82:17
   = note: candidate #1: .../build/getrandom/750d4745b5c39784/out/libgetrandom-*.rmeta
   = note: candidate #2: .../build/getrandom/ab668f5af4592bf1/out/libgetrandom-*.rmeta
error: could not compile `ahash` (lib)
```

This matches the diagnosis of CI run 51937615550 — same error code
`E0464`, same source location (`random_state.rs:82`), same two-candidate
`build/getrandom/<hash>/out` shape; the local build-hash directory names
differ from CI's (750d4745b5c39784/ab668f5af4592bf1 vs CI's
64deb3fd35a0acf1/f923c9dcd91918ff), so this is a diagnosis match, not a
byte match. Command 1 of the job
(`camel-api`) passes because `camel-api`'s default wasm32 graph does not pull
`ahash`. Command 2 failed; equivalent failures for commands 3-5 are
inferred — `cargo tree` shows `ahash` enters
through `jsonschema 0.60.2 -> camel-json-schema -> camel-processor` (and
camel-core/dsl/builder via the camel-processor chain). Only command 1
(pass) and command 2 (fail, log kept) were separately executed in the
baseline state; the failures of commands 3-5 are INFERRED from the shared
`camel-processor` dependency chain, not separately logged.

### Root cause

`ahash 0.8.17`'s manifest (vendored at
`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ahash-0.8.17/Cargo.toml`):

- line 111: `[dependencies.getrandom] version = ">=0.3.1, <0.5",
  optional = true` — enabled by the `runtime-rng` feature (active in the
  workspace graph),
- line 174: `[target.'cfg(target_arch = "wasm32")'.dependencies.getrandom]
  version = "0.4", features = ["wasm_js"]` — non-optional, active on every
  wasm32 target.

On host targets only the optional edge exists → single `getrandom` → builds
fine. On wasm32 both edges activate. The two requirements are compatible
(`^0.4` satisfies `>=0.3.1, <0.5`), so a single `getrandom 0.4.4` satisfies
both — but the lock on `main` records BOTH `getrandom 0.3.4` and
`getrandom 0.4.4` as `ahash` dependencies. Cargo trusts the frozen lock,
builds both rmetas, and rustc rejects the duplicate extern candidates
(E0464).

Historical evidence: at `3c903f4d6` (job green, run 51818900613) the lock's
`ahash` stanza listed only `getrandom 0.4.4`. The rc-u5tld lock update
(`b1dbf1750`) re-resolved the optional broad edge to `0.3.4` (resolver
version-reuse preference), producing the dual-edge state. Not MSRV-driven:
`getrandom 0.4.4` declares `rust-version = "1.85"`, workspace `rust-version`
is `1.97`.

Why the duplicate stays hidden natively: the wasm32-only edge is inactive on
host, so the dual-edge lock never breaks host builds — only the CI job's
wasm32 checks expose it.

Graph facts (reverse deps, current lock): `getrandom 0.3.4` is strictly
required by bcrypt 0.18.0, jsonschema 0.60.2, jsonschema-value 0.60.2,
rand_core 0.9.5, referencing 0.60.2, surrealdb 4.1.0, surrealdb-core 4.1.0,
surrealdb-types 4.1.0, tempfile 3.27.0. `getrandom 0.4.4` is strictly
required by camel-api, camel-integration-test, jobserver 0.1.35,
quinn-proto, rand 0.10.5, uuid, zip. A fix therefore cannot remove
`getrandom 0.3.4` from the lock; it must make `ahash` use only `0.4.4` —
exactly the pre-`b1dbf1750` state and exactly what the blessed
`wasm-kernel-compilation` spec sanctions.

### Fix

```
cargo update -p ahash --precise 0.8.17
```

Resulting lock diff (exact, 1 insertion, 2 deletions):

```
 ahash 0.8.17 deps:      - "getrandom 0.3.4"   (keeps "getrandom 0.4.4")
 tempfile 3.27.0 deps:   "getrandom 0.3.4" -> "getrandom 0.4.4"
```

- `ahash`'s optional edge re-resolves onto the already-selected `0.4.4`
  (satisfies both manifest edges), eliminating the dual-edge state.
- `tempfile 3.27.0`'s optional edge (`>=0.3.0, <0.5`, default-features =
  false, rust-version 1.63) unifies onto `0.4.4` — semver-valid (the range
  is NOT a strict `0.3.4` requirement; it admits `0.4.x` by construction),
  and it is the same unification the spec documents. Consequence stated
  plainly: BOTH `ahash` and `tempfile` switch their runtime RNG version on
  native targets too, not only on wasm32 — `tempfile`'s native RNG
  dependency changes even though no Camel source changes. `tempfile`'s sole
  call site is `getrandom::u64()` (`tempfile-3.27.0/src/util.rs:61`,
  reseeding after name collisions), an API present and stable in both
  `0.3.x` and `0.4.x`; no other tempfile code path touches `getrandom`.
- `getrandom 0.3.4` remains in the lock for its strict consumers listed
  above (verified: its stanza is untouched).
- Package set unchanged: no crate added or removed (spec requirement
  "SHALL NOT add or remove any crate in Cargo.lock" holds).
- `cargo audit` stays a gate (exit 0 on the fixed lock); the 11 allowed
  warnings are nine unmaintained and two yanked packages, pre-existing and
  unrelated to this edge move. The allowlist is NOT modified by this
  change.

This is a resolution fix, not a job workaround: the eight CI commands are
untouched, coverage is kept, and no production behavior changes (no source
file is modified).

## Closure-stability evidence (locked feature trees)

**Lens caveat (round-2 plan-bless correction):** the normalized rows below
collapse duplicate package lines with `sort -u`, so they cannot
distinguish distinct feature-configurations of the same version. A
configuration-preserving comparison (`cargo tree --workspace
-e normal,build,features --prefix none -f '{p} [{f}]'`) of the committed
fix vs baseline differs at the workspace root by exactly ONE
configuration line: `getrandom v0.3.4 []` (the build-context
configuration reached via `prost-build → tempfile`) is LOST;
`getrandom v0.4.4 [std,sys_rng]`, `cfg-if feature "default"` and
`libc v0.2.191 [default,std]` are unchanged on both sides (authoritative
clean-room measurement, see Owner ruling section; an earlier 4-line
reading was contention-era noise). The flattened rows are therefore
NECESSARY but not SUFFICIENT closure evidence at the configuration
lens; the delta is an allowed consequence of the sanctioned tempfile
edge per the owner ruling.

The spec's closure guarantee is scoped to the native dependency graph, the
`camel-cli` default closure and the `flavor-regular,exec` closure. Locked
normalized feature-tree comparisons (edges `normal,features` for the
workspace/`camel-auth` roots, `features,no-dev` for the CLI roots — the
golden test's own shape — each normalized by stripping path/`(*)` markers
and sorting unique) were captured against the baseline lock (`a5347bcf4`)
and the fixed lock, in the same tree:

| Root | Before → After (normalized lines) | Result |
|---|---|---|
| native workspace (`cargo tree --workspace -e normal,features`) | 3336 → 3336 | IDENTICAL |
| native workspace WITH build edges (`-e normal,build,features`) | 3394 → 3394 | IDENTICAL |
| native `camel-auth` | 517 → 517 | IDENTICAL |
| `camel-cli` default (`-e features,no-dev`) | 2666 → 2666 | IDENTICAL |
| `camel-cli` `flavor-regular,exec` | 2666 → 2666 | IDENTICAL |

Raw captures: `/home/shared/tmp/feature-trees/{before,after}-*.txt`; the
CLI goldens also pass without regeneration (`cargo test -p camel-cli
--test feature_profiles`, run in the gate phase).

### Member-level census with build edges (recorded delta, ruled)

The protected roots above do not cover every sub-root lens. A per-member
locked comparison with normal+build edges and feature configurations
(`cargo tree -p <member> -e normal,build,features`, same normalization)
over all 184 workspace members shows 106 roots whose resolved
feature-configurations change, each by EXACTLY the RNG-version node.
(The 104/2/78 classification below is the FLATTENED lens; the
authoritative configuration-preserving census — same 106 changed roots,
classified 100 loss-only / 6 swap / 78 identical, zero violations — is
in the Owner ruling section below.)

- 104 roots: lose `getrandom v0.3.4`, gain nothing (single-line diff).
  Mostly examples/benchmarks/fixtures whose only native `getrandom 0.3.4`
  consumer was `tempfile` (often via the `prost-build` build-dep chain)
  or `ahash`.
- 2 roots (`camel-bridge`, `camel-json-schema`): lose `getrandom v0.3.4`
  AND gain `getrandom v0.4.4` — a same-size version swap (these roots had
  no other `0.4.4` consumer before).
- 78 roots: identical (including `camel-api`, `camel-auth`, the CLI
  crates' own roots, `bench-loadgen`, `axum-bare-fixture`).
- No root gains or loses any crate; the only per-root changes are the
  RNG-version feature nodes above. (One initial capture,
  `camel-component-controlbus`, was polluted by a concurrent cargo
  lock-wait line and re-captured clean: IDENTICAL.)

## Owner ruling (2026-12-26, e_opus delegated owner authority)

Verdict: **Option A** — accept the committed `cargo update -p ahash
--precise 0.8.17` fix; Option B (one-line hand-edited variant) REJECTED
(hand edits to the lock violate the rc-u5tld cargo-only rule; the lock
must come only from `cargo update -p ahash --precise 0.8.17`).

The governing requirement, quoted (openspec/specs/wasm-kernel-compilation/
spec.md:98-106):

> ### Requirement: Lockfile edges and closure stability
>
> The change SHALL NOT add or remove any crate in `Cargo.lock`. The only
> permitted lockfile changes are dependency edges: the target-gated
> `camel-auth` edge to `getrandom 0.2.17`, and the `cargo update -p ahash`
> result in which `ahash` drops its `getrandom 0.3.4` edge and `tempfile`
> moves its `getrandom` edge from `0.3.4` to `0.4.4`. The native
> package/feature closure, the `camel-cli` default closure and the
> `flavor-regular,exec` closure SHALL be unchanged.

Owner interpretation (recorded, no spec amendment): in this requirement,
"native package/feature closure" means the package set, the native
normal-dependency feature closure, and the two `camel-cli` closures
(goldens). The closure sentence cannot also forbid the result of the
edge move it explicitly permits. The configuration-preserving workspace
root delta measured under the committed fix is therefore an ALLOWED
consequence of the sanctioned tempfile edge — authoritative clean-room
measurement (both capture sides exit 0 with empty stderr, review
regeneration `/home/shared/tmp/review-census/`):

- `getrandom v0.3.4 []` REMOVED — the entire measured workspace-root
  delta. Allowed consequence of the tempfile edge; matches 3c903f4d6
  (last wasm32-kernel-check green, where both ahash and tempfile were on
  `getrandom 0.4.4`). In the authoritative comparison,
  `getrandom v0.4.4 [std,sys_rng]`, `cfg-if feature "default"` and
  `libc v0.2.191 [default,std]` are all UNCHANGED (present on both
  sides, surviving dedup). An earlier 4-line delta reading
  (cfg-if/libc/0.4.4 lines) came from captures taken during concurrent
  cargo builds and is superseded by this measurement.

The member census remains in evidence as strict-lens record; the owner
interpretation scopes the spec guarantee to the surfaces named above.
Config-preserving census counts (lens `-f '{p} [{f}]'`, fail-closed
invariant, run after the ruling): total 184 members — 78 identical,
100 loss-only (`getrandom v0.3.4 <cfg>` removed), 6 swap
(`getrandom v0.3.4 <cfg>` removed and `getrandom v0.4.4 <cfg>` added),
zero violations; every per-member diff consists exclusively of those
RNG-version config nodes.
Operational conditions from the ruling, adopted into tasks.md: the
baseline evidence is re-captured from a SEPARATE `a5347bcf4` worktree
with NO lock swap in the verification worktree, and the member census
runs fail-closed (any diff line outside the RNG-node class fails the
task; capture exits and empty stderr are asserted; `LC_ALL=C` pinned).

Documented distinction (does NOT weaken the guarantee): a standalone native
`cargo tree -p camel-processor -e normal,features` DOES change — its
resolved feature tree loses the `getrandom v0.3.4` node (single-line diff;
`getrandom 0.4.4` was already present via `uuid`/`ahash`). The spec does
not protect the standalone `camel-processor` root, and the loss is the
intended consequence of the two sanctioned edge moves: in camel-processor's
NATIVE tree, ONLY `ahash` pulled `getrandom 0.3.4` — `tempfile` is absent
from that tree (0 occurrences in both before/after captures) — and the
loss follows from ahash's edge move alone. (`jsonschema` 0.60.2's
`getrandom 0.3.4` edge is
`cfg(target_arch = "wasm32")`-gated (`jsonschema-0.60.2/Cargo.toml:374`,
with the `wasm_js` feature), so it contributes `0.3.4` only on wasm32,
where it is a strict requirement and remains in the graph alongside the
`0.4.4` that `ahash` now solely binds.) Package counts
and a successful build alone do not prove closure stability; the
per-root tree comparisons above are the evidence.

### Fix variant probe (round-2 plan-bless response)

A narrower lock edit was probed and VERIFIED (script
`/home/shared/tmp/narrow-fix-probe.sh`, captures under
`/home/shared/tmp/feature-trees/`): starting from the baseline lock,
remove ONLY the `"getrandom 0.3.4",` line from `ahash`'s dependency list
(a strict subset of the sanctioned edge moves — `tempfile` keeps its
`getrandom 0.3.4` edge untouched). Results:

- `cargo metadata --locked` exits 0: the edited lock still satisfies the
  manifests (ahash's optional edge `>=0.3.1, <0.5` and its wasm edge
  `^0.4` are both satisfied by the already-present `0.4.4`), so cargo
  accepts it without re-resolution.
- Configuration-preserving workspace-root comparison vs baseline:
  **IDENTICAL** — no configuration is lost or gained at any protected
  lens; the scope-stop delta (`getrandom v0.3.4 []` loss) never occurs
  because `tempfile` remains a `0.3.4 []` consumer.
- The actual fix works: `cargo check -p camel-processor --target
  wasm32-unknown-unknown` with the wasm_js cfg exits 0 with zero E0464
  under this lock.
- Lock diff vs baseline: ONE line (the ahash edge), versus the committed
  fix's three lines (ahash edge + tempfile edge flip).

Interpretation question for the gate: the spec sanctions "the
`cargo update -p ahash` result in which `ahash` drops its `getrandom
0.3.4` edge and `tempfile` moves its `getrandom` edge from `0.3.4` to
`0.4.4`". The narrow variant achieves the sanctioned ahash edge drop
while OMITTING the tempfile half (a strict subset of the permitted
mutation, satisfying "only the ahash/tempfile getrandom edges differ" as
an upper bound). Whether the narrow variant falls inside the permitted
end-state — or whether the owner prefers the canonical cargo-update
result with an explicit ruling on its configuration delta — is the
decision this change parks for.

**RESOLVED by owner ruling (2026-12-26): Option B REJECTED.** The
one-line variant requires a hand edit to `Cargo.lock`, violating the
rc-u5tld cargo-only rule (lock changes come only from `cargo update`);
the next `cargo update -p ahash` would wipe it; and its only gain is
keeping a regression. The committed two-edge fix stands; the measured
configuration delta is an allowed consequence (see the Owner ruling
section above).

## Why not the alternatives

- Disable/skip/`continue-on-error` the job: forbidden by owner directive;
  would delete coverage.
- Revert rc-u5tld (`b1dbf1750`): re-introduces RUSTSEC-2026-0459 and reverts
  source code; an owner-ruling contract change.
- Pin/patch ahash (e.g. `[patch]`, vendored fork): heavier, adds a source
  override where a lock re-resolution suffices.
- `cargo update` whole-lock: mass re-resolution, violates the
  closure-stability requirement.

## Local toolchain note (verification fidelity)

CI runs stable 1.101.0 (rustc AND cargo) with both wasm targets. The local
run is a mixed toolchain: **rustc 1.101.0** (CI-exact, via the temporary
merged sysroot `/home/shared/tmp/wasm32-101-sysroot`: host std +
`wasm32-unknown-unknown` std + `wasm32-wasip2` std, all from `/nix/store`
1.101.0 packages) driven by **cargo 1.100.1** from the nix devShell. Cargo
resolves the same frozen lock for both; the compiler and std are exactly
CI's. If any command had been unrunnable locally, it is reported as
not-run rather than passing; none were skipped.

## Verification plan

1. Baseline failure log (already captured): command 2 exit 101 with E0464;
   command 1 exit 0 (ahash absent from its wasm32 graph).
2. After fix: run all eight job commands in sequence with the 1.101.0
   wrapper; require exit 0 for each. Transcript kept at
   `/home/shared/tmp/wasm32-checks.log`.
3. `cargo metadata --locked` exits 0 (manifest/lock consistency).
4. Package-set invariance: compare `name = ...` stanza counts and the list
   of package names between baseline and fixed lock (must be identical);
   show the two-edge diff.
5. Gates: `cargo build --workspace`, `cargo test --workspace --lib`,
   `cargo audit`, `bash scripts/gates-local.sh` (N/A gates enumerated:
   doc-guide-test is CI-owned/network-skipped per script default; no Rust
   source changed, so per-crate lanes still run as declared — the sweep
   decides), `cargo fmt --check --all`, clippy is a no-op target (no
   `.rs` changes; `Cargo.lock` only) — recorded as such.
6. `openspec validate wasm32-getrandom-rmeta-fix --type change --json`.

## Risks

- tempfile moving to getrandom 0.4.4 changes its native RNG dependency;
  its single call site (`getrandom::u64()`, name-collision reseeding) is
  API-stable across both versions and tempfile's manifest admits `0.4.x`
  by construction. Workspace `--lib` tests cover tempfile paths
  (dev-dep usage) locally.
- Native closure drift: assessed with the locked before/after feature-tree
  comparisons above (workspace, `camel-auth`, both CLI roots — all
  IDENTICAL), NOT with package counts or build success; the single
  documented per-root divergence (standalone native `camel-processor`
  losing `getrandom 0.3.4` via the ahash edge move) is an intended
  consequence of the sanctioned edges, not drift. `cargo build
  --workspace` is run as a build gate, not as closure evidence.
