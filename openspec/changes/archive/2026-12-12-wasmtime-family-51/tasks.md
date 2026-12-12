# Tasks: wasmtime-family-51

Never merge or push from this worktree; parking at the merge gate is the terminal state. Bind every gate result to the final candidate state: if any edit or lock drift happens after a gate ran, rerun the affected gates before parking.

## Dependency move

### Task 1.1: Move the wasmtime family to 51.0.1 and refresh the lock

**Files:**
- `Cargo.toml` (modified)
- `Cargo.lock` (modified)

**Steps:**
0. Verify the audit baseline exists at `/home/shared/tmp/wasmtime-family-51/audit-before.txt`; if absent, STOP before any lock change (the pre-move warning set cannot be regenerated after re-lock). Snapshot the pre-move lock: `cp Cargo.lock /home/shared/tmp/wasmtime-family-51/Cargo.lock.before`.
1. In `Cargo.toml` line 314, change `wasmtime = { version = "=50.0.4", default-features = false, features = [...] }` to `version = "=51.0.1"` keeping the feature list byte-identical (no feature edits permitted).
2. In `Cargo.toml` line 315, change `wasmtime-wasi = "=50.0.4"` to `wasmtime-wasi = "=51.0.1"`.
3. From the worktree root run `TMPDIR=/home/shared/tmp cargo update -p wasmtime -p wasmtime-wasi` (the `=` reqs drive the precision; do not pass `--precise` per-package, the manifest reqs are the single source of truth).
4. Run the duplicate-aware multiset comparison against the pre-move snapshot. Executable method (copy as-is; exits nonzero on any unapproved delta):

   ```bash
   python3 - <<'EOF'
   import re, collections, subprocess, sys
   def bag(path):
       c, name = collections.Counter(), None
       for line in open(path):
           m = re.match(r'name = "(.+)"', line)
           if m: name = m.group(1); continue
           m = re.match(r'version = "(.+)"', line)
           if m and name: c[(name, m.group(1))] += 1; name = None
       return c
   before = bag('/home/shared/tmp/wasmtime-family-51/Cargo.lock.before')
   after  = bag('/home/shared/rust-camel-worktrees/wasmtime-family-51/Cargo.lock')
   removed = before - after   # directional Counter deltas: duplicates count
   added   = after - before
   family = ["wasmtime","wasmtime-wasi","wasmtime-environ","wasmtime-wasi-io","pulley-interpreter","pulley-macros","wiggle","wiggle-generate","wiggle-macro"] + [f"wasmtime-internal-{x}" for x in ["component-macro","component-util","core","cranelift","fiber","jit-debug","jit-icache-coherence","unwinder","versioned-export-macros","wit-bindgen"]]
   cl = subprocess.run(["grep","-oP",r'(?<=^name = "cranelift-)[a-z0-9-]+',"/home/shared/tmp/wasmtime-family-51/Cargo.lock.before"],capture_output=True,text=True)
   assert cl.returncode == 0, "cranelift discovery grep failed"
   cl_names = sorted(set(cl.stdout.split()))
   assert len(cl_names) == 13, f"expected 13 cranelift crates, got {len(cl_names)}: {cl_names}"
   wasmtools = ["wasm-compose","wasm-metadata","wasmprinter","wit-component","wit-parser","wasmparser","wasm-encoder"]
   expected_removed = collections.Counter()
   expected_added   = collections.Counter()
   for p in family:
       expected_removed[(p,"50.0.4")] += 1; expected_added[(p,"51.0.1")] += 1
   for c in cl_names:
       expected_removed[(f"cranelift-{c}","0.137.4")] += 1; expected_added[(f"cranelift-{c}","0.138.1")] += 1
   for p in wasmtools:
       expected_removed[(p,"0.261.0")] += 1; expected_added[(p,"0.263.0")] += 1
   print("REMOVED-EXTRA:", sorted((removed - expected_removed).elements()))
   print("REMOVED-MISSING:", sorted((expected_removed - removed).elements()))
   print("ADDED-EXTRA:", sorted((added - expected_added).elements()))
   print("ADDED-MISSING:", sorted((expected_added - added).elements()))
   ok = removed == expected_removed and added == expected_added
   print("EXACT-MATCH:", ok)
   sys.exit(0 if ok else 1)
   EOF
   ```

   Exact directional equality is the pass condition: every one of the 39 old-version pairs (19 family @50.0.4 + 13 cranelift @0.137.4 + 7 wasm-tools @0.261.0) must be REMOVED and every one of the 39 new-version pairs (51.0.1 / 0.138.1 / 0.263.0) must be ADDED — nothing else, no duplicates. The unmoved entries (`wasmparser`/`wasm-encoder` 0.264.0, `wat` 1.264.0, `wasmtimer` 0.4.3, `wasm-bindgen` 0.2.130) are deliberately NOT in the expected sets: dropping or duplicating one surfaces as REMOVED-EXTRA/ADDED-EXTRA and fails. A retained `wasmtime 50.0.4` (mixed family) fails as REMOVED-MISSING; a stale `wasmparser 0.261.0` kept while 0.264.0 is dropped fails as REMOVED-EXTRA. Cranelift names come from the PRE-MOVE snapshot only (grep return code and exactly 13 names asserted), so a newly-appearing `cranelift-*` crate cannot self-approve. Any nonzero exit → STOP and report `lock-delta-deviation: <package> <old> -> <new>`; never adapt the lock by hand.
5. If the comparison exits nonzero, STOP with `lock-delta-deviation`. Do not proceed to consumers with a mixed or drifted family.

**Tests:**
- `lock_inventory_matches_blessed_probe`: setup — post-update `Cargo.lock` plus the pre-move snapshot → action — run the multiset comparison script → assert — script exits 0 (`EXACT-MATCH: true`, empty REMOVED-EXTRA/REMOVED-MISSING/ADDED-EXTRA/ADDED-MISSING), and `git diff -U0 Cargo.lock | { grep -c '^-name' || true; }` prints `0` with exit 0 (bare `grep -c` exits 1 when the count is 0 — never chain it with `&&`); command — the step-4 script + the grep; expected — exit 0 after step 3, nonzero on main's 50.0.4 lock.
- `workspace_resolves`: setup — updated manifest → action — `TMPDIR=/home/shared/tmp cargo metadata --format-version 1 > /dev/null` → assert — exit 0, no resolution errors; command — `cargo metadata --format-version 1`; expected — pass.

**Acceptance:**
- `git diff Cargo.toml` shows exactly two line changes (314, 315), version reqs only.
- Multiset comparison passes with zero unapproved deltas; no package removed or added.
- `cargo metadata` exits 0.

- [ ] 1.1

### Task 1.2: API check — compile and test the WASM consumer lanes

**Files:**
- `crates/components/camel-component-wasm/src/**` (modified ONLY if 51 API breaks mechanically require it; otherwise none)
- `crates/components/camel-component-wasm/tests/**` (same rule — `tests/hardening.rs` and `tests/error_abi.rs` import `wasmtime::*` directly)
- `crates/camel-integration-test/src/**` (same rule)

**Steps:**
1. Compile BOTH consumer surfaces so `tests/` and `cfg(test)` are actually type-checked (`cargo build` never compiles tests/, and `--no-run` is not a `cargo build` flag — use `cargo test`): `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target cargo test --tests --no-run -p camel-component-wasm` and `... cargo test --tests --no-run -p camel-integration-test --features wasm`. A compile failure in EITHER: count the distinct call sites the 51 API break touches, cumulatively across both crates and all later diagnostics. More than 5 sites → discard any trial adaptations, restore with `git checkout -- <files>`, and STOP with `api-break-inventory: <file:line list>` without migrating.
2. If compile errors exist and are ≤ 5 sites, fix each mechanically (adapt to the 51 API; no refactors, no new abstractions, no `Cargo.toml`/feature edits in consumer crates) and record each site as `file:line — old call → new call` in the task report.
3. Run `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target cargo test -p camel-component-wasm` (compiles own tests/ + src cfg(test)).
4. Run `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target cargo test -p camel-integration-test --features wasm` (the lane `.github/workflows/integration-wasm.yml` runs in CI).
5. Compile failures follow the step-1 cap rule. Runtime test failures on wasmtime behavior (not API shape) are a separate path: capture the failing test names and output; do not patch test expectations to force green — report `behavior-drift: <test>` and stop.

**Tests:**
- `wasm_component_suite`: setup — family at 51.0.1 → action — run the full `camel-component-wasm` test suite → assert — exit 0; `#[ignore]`d prebuilt-guest suites stay skipped locally (CI-owned; recorded as integration-verification-deferred-to-CI); command — `cargo test -p camel-component-wasm`; expected — pass (baseline behavior preserved).
- `integration_test_wasm_feature`: setup — family at 51.0.1 → action — run `camel-integration-test` with the `wasm` feature → assert — exit 0; command — `cargo test -p camel-integration-test --features wasm`; expected — pass.

**Acceptance:**
- Both test commands exit 0.
- Any source diff is ≤ 5 call sites, each a mechanical API adaptation, each inventoried in the task report.
- `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target cargo clippy -p camel-component-wasm -p camel-integration-test --features camel-integration-test/wasm --all-targets -- -D warnings` exits 0 (run it; fix only mechanical fallout; the `wasm` feature gate is required — `tests/wasm_boot_test.rs` is `#![cfg(feature = "wasm")]` and vanishes from a default-feature clippy run).

- [ ] 1.2

### Task 1.3: Closure oracle — regenerate the feature_profiles fixture

**Files:**
- `crates/camel-cli/tests/fixtures/default-deptree.txt` (modified by regeneration)
- `crates/camel-cli/tests/feature_profiles.rs` (must remain UNCHANGED — the oracle source is not edited)

**Steps:**
1. Snapshot the current fixture: `cp crates/camel-cli/tests/fixtures/default-deptree.txt /home/shared/tmp/wasmtime-family-51/default-deptree.before.txt`.
2. Regenerate to a TEMPORARY file first — the documented pipeline must never truncate the live fixture before its exit status is known (the `> fixture` redirect destroys the golden file even when `cargo tree` fails):

   ```bash
   set -o pipefail
   CARGO_TERM_COLOR=never TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target \
     cargo tree -p camel-cli -e features,no-dev --prefix none --locked \
     | sed -E 's| \(/[^)]*\)||g; s| \(\*\)||g; s| \[\*\]||g' | LC_ALL=C sort -u \
     > /home/shared/tmp/wasmtime-family-51/default-deptree.new.txt
   rc=$?; [ "$rc" -eq 0 ] || { echo "GENERATOR FAILED rc=$rc — fixture untouched"; exit 1; }
   ```

   (`set -o pipefail` makes `rc` cover all pipeline stages, including `cargo tree`.) Run it at the POST-MOVE WORKTREE STATE (updated `Cargo.lock`; the header's "from a clean tree at the base commit" line is stale authoring guidance — do NOT checkout the base commit). The fixture stores concrete versions and the test canonicalizes at runtime (`canonicalize_version`, feature_profiles.rs:214), so the raw diff contains version churn from the 39 bumps — expected.
3. Evaluate the CANONICAL delta before replacing the fixture: apply the same normalization the test's `canonicalize_version` applies (read it at `crates/camel-cli/tests/feature_profiles.rs:214` and mirror it with a small sed/python transform) to BOTH the before-snapshot and the new file; sort and dedupe each canonical form (`sort -u` — the baseline carries 61 duplicate lines after canonicalization); diff the two canonical forms. The ONLY acceptable result is exactly ONE added line — the `wasmprinter feature "features"` edge — and ZERO removed lines. An empty canonical delta, a missing expected edge, or any other addition/removal → STOP and report `fixture-delta-investigation: <entries>`; never rubber-stamp. Only after this passes: `mv /home/shared/tmp/wasmtime-family-51/default-deptree.new.txt crates/camel-cli/tests/fixtures/default-deptree.txt`.
4. Run `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target cargo test -p camel-cli --test feature_profiles`.

**Tests:**
- `feature_profiles_oracle`: setup — regenerated fixture → action — run the closure-oracle test (it canonicalizes both sides) → assert — exit 0; command — `cargo test -p camel-cli --test feature_profiles`; expected — pass after regeneration, fail if the fixture is stale.
- `canonical_delta_is_exactly_wasmprinter_edge`: setup — before-snapshot vs the regenerated temp file, both run through the test's `canonicalize_version` transform, sorted and deduped → action — diff the canonical forms → assert — exactly one added line (`wasmprinter feature "features"` edge), zero removed lines, and only then is the temp file moved over the fixture; command — the step-3 canonical diff; expected — pass.

**Acceptance:**
- `cargo test -p camel-cli --test feature_profiles` exits 0.
- Canonical delta is exactly the one expected edge; generator exit verified; oracle source untouched (`git diff -- crates/camel-cli/tests/feature_profiles.rs` is empty).

- [ ] 1.3

### Task 1.4: Invariants, audit-after, and the order gate table

**Files:**
- none (verification-only task)

**Steps:**
1. ADR-0106 ring invariant: run `TMPDIR=/home/shared/tmp cargo tree --workspace --locked -e features` (record its exit code — it MUST be 0), then `| grep -c 'rustls feature "ring"'` — must print `0`.
2. Anti-vacuous cross-check: `cargo tree --workspace --locked --all-features -e features` (exit code MUST be 0), then `| grep -c 'rustls feature'` — must print a value > 0 (rustls edges exist in this graph), and the same tree `| grep -c 'rustls feature "ring"'` — must print `0`.
3. WASM provider invariant: `TMPDIR=/home/shared/tmp cargo tree -p camel-api --target wasm32-unknown-unknown --locked -e features` — exit code MUST be 0 and the output must contain no TLS provider: `grep -E '(^| )(rustls|ring|aws-lc-rs) (v|feature)'` finds nothing (anchor to crate/feature tokens — an unanchored `grep ring` false-fails on `web-sys feature "CanvasRenderingContext2d"`).
4. Audit after: confirm the audit policy file is untouched (`git diff --exit-code -- .cargo/audit.toml`); run `TMPDIR=/home/shared/tmp cargo audit 2>&1` (stderr carries the summary — capture it); save full output to `/home/shared/tmp/wasmtime-family-51/audit-after.txt`. Compare warning identities as (kind, crate, version, advisory-ID-where-present) tuples against `audit-before.txt` — the sets must be IDENTICAL (9 unmaintained + 5 yanked, same crate/version/advisory IDs; matching crate/version pairs alone is not sufficient — a new informational advisory on an already-warned pair is a mismatch). Audit exit code MUST be 0. Any mismatch → STOP and report `audit-regression: <delta>`; this is a park, not a retry.
5. Order gate table, each command recorded with its exit code (all with `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target SCCACHE_CACHE_SIZE=12G`):
   - `cargo build --workspace` (here);
   - `cargo test --workspace --lib` (here);
   - `cargo test -p camel-component-wasm` — run in Task 1.2, copy its exit code here;
   - `cargo test -p camel-integration-test --features wasm` — run in Task 1.2, copy its exit code here;
   - `cargo test -p camel-cli --test feature_profiles` — run in Task 1.3, copy its exit code here;
   - `cargo audit` — step 4 above;
   - `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target cargo clippy -p camel-component-wasm -p camel-integration-test --features camel-integration-test/wasm -p camel-cli --all-targets -- -D warnings` (here), plus the AGENTS.md clippy variants for `camel-cli` no-default-features flavor-regular,exec if the sweep does not already cover them;
   - the full registry sweep: first check for RUNNING sweep units (`systemctl --user list-units --state=running 'fleet-*gates*' 'gates-*'` — mission units are `fleet-*` too and are NOT sweeps) and wait for any active sweep; verify 20 G target headroom on `/home/shared/tmp` (`df -h /home/shared/tmp`) before launching; then launch with the launching shell's environment FORWARDED — the systemd user manager's default PATH lacks `cargo`/`rustc`/`python3`/`sccache`/`pkg-config` (verified live: without it `scripts/gates-local.sh:61` exits 2 before any gate runs, and missing `PKG_CONFIG_PATH`/`RUSTC_WRAPPER`/`SCCACHE_DIR` break libxml detection and make `SCCACHE_CACHE_SIZE` inert): `systemd-run --user --unit=fleet-wasmtime-family-51-gates --collect --same-dir --wait --setenv="PATH=$PATH" --setenv="PKG_CONFIG_PATH=$PKG_CONFIG_PATH" --setenv="RUSTC_WRAPPER=$RUSTC_WRAPPER" --setenv="SCCACHE_DIR=$SCCACHE_DIR" --setenv="NIX_CFLAGS_COMPILE_FOR_BUILD=$NIX_CFLAGS_COMPILE_FOR_BUILD" -p Environment=TMPDIR=/home/shared/tmp -p Environment=CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target -p Environment=SCCACHE_CACHE_SIZE=12G bash scripts/gates-local.sh` with a large timeout (30 min) — `--wait` blocks until the unit finishes in this turn and its own exit code is the authoritative status (`--collect` unloads the unit immediately afterwards, so a follow-up `show -p ExecMainStatus` query can return a misleading `0`/`not-found` for a FAILED unit — do not use it as evidence). Capture the sweep report from the journal right after the launcher returns: `journalctl --user -u fleet-wasmtime-family-51-gates --since "40 minutes ago" --no-pager` — tie that excerpt to this launcher invocation, require the launcher exit code `0`, and reject a PARTIAL sweep (any registry gate not run or skipped without a valid N/A/exemption reason);
   - `openspec validate wasmtime-family-51 --type change --json` (here).
6. Record every exit code in the task report; any failure → loop back to the owning task and RERUN the affected gates after the fix; never exempt a gate without a pre-existing-failure proof (verified on main) + bd follow-up.
7. Pre-park hygiene: record the final target size (`du -sh /home/shared/tmp/wasmtime-family-51/target` — the 20 G cap must not have been exceeded) and, after the park JSON is written, DELETE `/home/shared/tmp/wasmtime-family-51/target` (a second mission is flying; three concurrent workspace builds filled the volume on 2026-12-11).

**Tests:**
- `ring_count_zero_default_tree`: setup — family at 51.0.1 → action — default-features feature-tree grep → assert — count prints exactly 0 and the tree command exited 0; command — `cargo tree --workspace -e features | grep -c 'rustls feature "ring"'`; expected — 0.
- `ring_count_zero_all_features_tree`: setup — same → action — all-features tree greps → assert — `rustls feature` count > 0 AND `rustls feature "ring"` count = 0, tree exit 0; command — `cargo tree --workspace --all-features -e features | grep -c ...`; expected — as asserted.
- `wasm_target_no_tls_provider`: setup — same → action — wasm32-unknown-unknown tree for camel-api → assert — no `rustls`/`ring`/`aws-lc-rs` lines, tree exit 0; command — `cargo tree -p camel-api --target wasm32-unknown-unknown -e features`; expected — as asserted.
- `audit_identity_match`: setup — post-move lock, saved `audit-after.txt` → action — tuple comparison of (kind, crate, version, advisory-ID) vs `audit-before.txt` → assert — identical sets, exit 0; command — `cargo audit`; expected — pass.

**Acceptance:**
- All four invariant checks assert as specified, with tree command exit codes recorded.
- `cargo audit` exit 0, identical (kind, crate, version, advisory-ID) set to baseline.
- Every order gate recorded with exit code bound to the final candidate state; `gates-local.sh` sweep launcher exit code `0` with its journal report captured, no partial sweep.

- [ ] 1.4
