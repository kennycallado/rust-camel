# Tasks: libsqlite3-patched-upgrade

<!-- Single-phase change: design.md has no ## Phases section. All tasks are
     verification-heavy, file-light: one lockfile bump, one audit-rationale
     edit, one SQL-lane verification pass. Scope rules from the blessed
     proposal apply to every task: a lock diff wider than one entry, or a
     test that needs a Cargo.toml/source edit, STOPS the change for
     reporting before scope widens. -->

<!-- Mission 833 §Gates note: the wider gate sweep (cargo build --workspace,
     cargo test --workspace --lib, clippy -p camel-component-sql, fmt,
     gates-local.sh, openspec validate) is NOT task-owned; it runs at park
     time (STAGE 4) by the conductor and its exit-code table goes into the
     park report. -->

## Workspace lock and audit policy

### Task 1.1: Bump libsqlite3-sys to 0.40.0 in Cargo.lock

**Files:**
- `Cargo.lock` (modified)

**Steps:**
1. Save the pre-update baseline: `cp Cargo.lock /home/shared/tmp/libsqlite3-sys-upgrade/Cargo.lock.baseline`.
2. In the worktree root, with `CARGO_TARGET_DIR=/home/shared/tmp/libsqlite3-sys-upgrade/target`, run `cargo update -p libsqlite3-sys` (no `--dry-run`).
3. If `cargo update -p libsqlite3-sys` or `cargo metadata --locked` (step 5) fails, restore the baseline with `cp /home/shared/tmp/libsqlite3-sys-upgrade/Cargo.lock.baseline Cargo.lock`, report `lock-update-failed: <error>` in the task result, and do NOT start Task 1.2.
4. Run the `lock-diff-allowlist` test below. If it fails, restore the baseline the same way, report `lock-diff-too-wide: <what differs>` in the task result, and do NOT start Task 1.2. Do not hand-edit Cargo.lock.
   AMENDMENT (owner ruling 2026-12-26, e_opus delegated authority — `reference/ruling-eopus-rc-u5tld-2026-12-26.md` in this change dir): probes proved the getrandom edge ripple is pre-existing lock drift (the `--precise 0.30.1` no-op re-lock reproduces both flips; `--precise 0.39.0` and 0.40.0 ripple identically). The byte-exact rule is amended to a 3-hunk allowlist: the allowed `Cargo.lock` diff is EXACTLY (a) libsqlite3-sys version 0.30.1→0.40.0 plus its checksum, (b) the ahash edge addition `getrandom 0.3.4`, (c) the tempfile edge swap `getrandom 0.4.4`→`0.3.4`. Any other byte still fails this test. The lock comes only from `cargo update -p libsqlite3-sys`; hand-editing stays forbidden.
5. Run `cargo metadata --locked --format-version 1 > /home/shared/tmp/libsqlite3-sys-upgrade/metadata-after.json` and confirm exit 0.

**Tests:** (executable spec — free-form names, shell assertions)
- `lock-resolves-patched`: worktree at task start → run `cargo metadata --locked --format-version 1` → exit 0 and the `packages` array contains exactly one `libsqlite3-sys` entry with `version == "0.40.0"`.
  - command: `cargo metadata --locked --format-version 1 | python3 -c "import json,sys; d=json.load(sys.stdin); vs=[p['version'] for p in d['packages'] if p['name']=='libsqlite3-sys']; assert vs==['0.40.0'], vs; print('OK')"`
  - expected: pass after the update (fails before it: lock resolves 0.30.1).
- `lock-diff-allowlist`: post-update worktree → byte-compare `Cargo.lock` against the saved baseline rebuilt with EXACTLY the three allowed changes — reads BYTES (`read_bytes()`, byte regexes) so a line-ending flip or any non-allowlisted byte fails. Allowed: (a) libsqlite3-sys stanza `version`→`0.40.0` + checksum PINNED to `b06e69070b7e12262b0cd90832f0a7396f142a2b330181255562decf9f0c6215` (the value recorded in the probe diff; a tampered checksum byte fails), (b) ahash stanza gains ` "getrandom 0.3.4",` (one-space indent, this lockfile's format) immediately before its `"getrandom 0.4.4",` line, (c) tempfile stanza's `"getrandom 0.4.4",` line becomes `"getrandom 0.3.4",`.
  - command: `python3 - <<'PY'
import pathlib, re
base = pathlib.Path('/home/shared/tmp/libsqlite3-sys-upgrade/Cargo.lock.baseline').read_bytes()
cur = pathlib.Path('Cargo.lock').read_bytes()
CHK = b'b06e69070b7e12262b0cd90832f0a7396f142a2b330181255562decf9f0c6215'
def stanza(text, name):
    m = re.search(rb'\[\[package\]\]\nname = "' + name.encode() + rb'"\n.*?(?=\[\[package\]\]|\Z)', text, re.S)
    assert m, name.encode() + b' stanza not found'
    return m
# (a) libsqlite3-sys: swap version+checksum only, checksum PINNED (not copied from cur)
b = stanza(base, 'libsqlite3-sys'); c = stanza(cur, 'libsqlite3-sys')
assert b'version = "0.30.1"' in b.group(0), 'baseline stanza is not 0.30.1'
assert b'version = "0.40.0"' in c.group(0), 'current stanza is not 0.40.0'
assert re.search(rb'checksum = "[^"]*"', c.group(0)).group(0) == b'checksum = "' + CHK + b'"', 'checksum not the pinned 0.40.0 value'
es = re.sub(rb'version = "[^"]*"', b'version = "0.40.0"', b.group(0), count=1)
es = re.sub(rb'checksum = "[^"]*"', b'checksum = "' + CHK + b'"', es, count=1)
exp = base[:b.start()] + es + base[b.end():]
# (b) ahash: insert getrandom 0.3.4 edge before its getrandom 0.4.4 edge
a = stanza(exp, 'ahash').group(0)
assert a.count(b'"getrandom 0.3.4",') == 0 and a.count(b'"getrandom 0.4.4",') == 1, 'ahash baseline shape changed'
a_new = a.replace(b' "getrandom 0.4.4",\n', b' "getrandom 0.3.4",\n "getrandom 0.4.4",\n', 1)
exp = exp.replace(a, a_new, 1)
# (c) tempfile: swap its getrandom 0.4.4 edge to 0.3.4
t = stanza(exp, 'tempfile').group(0)
assert t.count(b'"getrandom 0.4.4",') == 1 and t.count(b'"getrandom 0.3.4",') == 0, 'tempfile baseline shape changed'
t_new = t.replace(b' "getrandom 0.4.4",\n', b' "getrandom 0.3.4",\n', 1)
exp = exp.replace(t, t_new, 1)
assert exp == cur, 'lock differs beyond the 3-hunk allowlist'
print('ALLOWED')
PY`
  - expected: prints `ALLOWED`; any other byte difference (new package, version change, other edge, blank line, line-ending flip) fails and triggers `lock-diff-too-wide`.

**Acceptance:**
- `cargo metadata --locked` exits 0 with `libsqlite3-sys` 0.40.0.
- `lock-diff-allowlist` prints `ALLOWED` (baseline + the 3-hunk allowlist only: (a) libsqlite3-sys version+checksum, (b) ahash getrandom 0.3.4 edge, (c) tempfile getrandom edge swap).
- No `Cargo.toml` file is modified (`git status --short Cargo.toml '**/Cargo.toml'` is empty).

- [x] 1.1

### Task 1.2: Remove the RUSTSEC-2026-0459 audit exception

**Files:**
- `.cargo/audit.toml` (modified)

**Steps:**
1. Prerequisite: this task runs only after Task 1.1 succeeds (lock resolves 0.40.0). If Task 1.1 stopped, do not start this task.
2. Save the original audit file for later restoration checks: `cp .cargo/audit.toml /home/shared/tmp/libsqlite3-sys-upgrade/audit.toml.baseline`.
3. Delete the RUSTSEC-2026-0459 comment block from `.cargo/audit.toml` (the block starting `# RUSTSEC-2026-0459 (libsqlite3-sys 0.30.1 via C SQLite CVE-2026-119375,` and ending with the line mentioning bd rc-xobmp, just above the `ignore = ` assignment).
4. Remove the `"RUSTSEC-2026-0459"` token from the `ignore = ` assignment, leaving exactly `ignore = ["RUSTSEC-2023-0071", "RUSTSEC-2026-0387", "RUSTSEC-2026-0620"]`.
5. Run `git diff .cargo/audit.toml` and verify every removed/changed line belongs to the 0459 entry; the RUSTSEC-2023-0071, RUSTSEC-2026-0387 and RUSTSEC-2026-0620 comment blocks and tokens are byte-identical.
6. Clear any stale capture, then run `cargo audit` exactly ONCE, capturing its exit code for both this step and the `audit-passes-without-0459` test, in an `if` so a failed audit still writes the status file even under `bash -e`: `rm -f /home/shared/tmp/libsqlite3-sys-upgrade/audit.exit /home/shared/tmp/libsqlite3-sys-upgrade/audit.log; if cargo audit > /home/shared/tmp/libsqlite3-sys-upgrade/audit.log 2>&1; then echo 0 > /home/shared/tmp/libsqlite3-sys-upgrade/audit.exit; else echo $? > /home/shared/tmp/libsqlite3-sys-upgrade/audit.exit; fi; test -s /home/shared/tmp/libsqlite3-sys-upgrade/audit.log`.
7. If the recorded exit code is non-zero, OR `/home/shared/tmp/libsqlite3-sys-upgrade/audit.exit` is missing or stale (interrupted before the status was written this attempt), OR the captured log is missing or empty, OR the post-edit checks (step 5 boundary, `retained-exceptions-intact`) fail, restore the exception with `cp /home/shared/tmp/libsqlite3-sys-upgrade/audit.toml.baseline .cargo/audit.toml`, verify the file is byte-identical to the baseline (`cmp .cargo/audit.toml /home/shared/tmp/libsqlite3-sys-upgrade/audit.toml.baseline`), report `audit-failed-after-removal: <finding>` in the task result, and do NOT proceed to Task 1.3 — the removal is provisional and the original block and token must be retained unchanged whenever the upgrade cannot land.
8. Clarification for the test expectations: the pinned 0.30.1 lock is expected to fail `cargo audit` only AFTER this ignore is removed (that is exactly what the removal exposes); `audit-passes-without-0459` therefore asserts exit 0 only on the patched lock from Task 1.1.

**Tests:** (executable spec — free-form names, shell assertions)
- `audit-passes-without-0459`: the single audit run captured in step 6 → the status file must exist from THIS attempt (stale files are removed first), record exit 0, and the captured log must be non-empty and free of RUSTSEC-2026-0459 findings and of any `libsqlite3-sys 0.30.1` advisory. A missing status file or empty log fails this test (and step 7's restore branch).
  - command: `test -f /home/shared/tmp/libsqlite3-sys-upgrade/audit.exit && test "$(cat /home/shared/tmp/libsqlite3-sys-upgrade/audit.exit)" -eq 0 && test -s /home/shared/tmp/libsqlite3-sys-upgrade/audit.log && ! grep -q "RUSTSEC-2026-0459" /home/shared/tmp/libsqlite3-sys-upgrade/audit.log && echo OK`
  - expected: `OK` (fails before Task 1.1 lands: the advisory matches the pinned 0.30.1 once the ignore is gone).
- `retained-exceptions-intact`: post-edit worktree → grep assertions on `.cargo/audit.toml` → `"RUSTSEC-2023-0071"`, `"RUSTSEC-2026-0387"`, `"RUSTSEC-2026-0620"` each appear exactly once in the `ignore` list, and `"RUSTSEC-2026-0459"` appears zero times anywhere in the file.
  - command: `for t in RUSTSEC-2023-0071 RUSTSEC-2026-0387 RUSTSEC-2026-0620; do test "$(grep -c "\"$t\"" .cargo/audit.toml)" -eq 1 || exit 1; done; test "$(grep -c "RUSTSEC-2026-0459" .cargo/audit.toml)" -eq 0 || exit 1; echo OK`
  - expected: `OK`.

**Acceptance:**
- `cargo audit` exits 0 with no 0459 ignore present.
- The three retained advisory comment blocks are byte-identical to the pre-change file (`git diff .cargo/audit.toml` touches only 0459 lines).

- [x] 1.2

### Task 1.3: Verify SQL component lanes on the patched SQLite

**Files:**
- none (verification-only task; `crates/components/camel-sql/**` may NOT be edited — a failure there triggers the stop-and-report rule)

**Steps:**
1. Prerequisite: this task runs only after Tasks 1.1 and 1.2 succeed. If either stopped, do not start this task.
2. Run `cargo test -p camel-component-sql` and record the pass/fail counts in the task result.
3. Run `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` and record the counts.
4. If either lane fails or cannot be verified, restore the audit exception: `cp /home/shared/tmp/libsqlite3-sys-upgrade/audit.toml.baseline .cargo/audit.toml` and byte-check with `cmp .cargo/audit.toml /home/shared/tmp/libsqlite3-sys-upgrade/audit.toml.baseline` — the proposal requires the original audit block and token to be retained unchanged whenever the upgrade cannot land. Then classify the failure: if it is attributable to the bundled SQLite version bump (compile error in libsqlite3-sys bindings, runtime SQLite behavior change), report `sqlite-upgrade-breakage: <suite> <error>`; if it is anything else, report `lane-failed-cause-unattributed: <suite> <error>` without guessing. Either way do NOT mark this task complete and do NOT edit any manifest or source file.
5. Record the two deferrals verbatim for the park report (do not run them, do not claim them): `integration-deferred-to-CI: x86_64-unknown-linux-musl release-matrix leg (target std absent locally)` and `integration-deferred-to-CI: Docker SQL suites sql_transacted_test + test_scenario_cli_e2e (CI-owned)`. Note for STAGE 4: if a non-exempt Stage 4 gate failure blocks landing the upgrade, the audit exception from Task 1.2 must be restored (same baseline copy and byte check) before parking.

**Tests:** (executable spec — the lane commands themselves)
- `sql-component-lane`: worktree with the patched lock → `cargo test -p camel-component-sql` → exit 0, all test binaries report 0 failed.
  - command: `cargo test -p camel-component-sql`
  - expected: pass on the patched lock (expected to pass before too — the assertion is it still passes after).
- `sql-deadline-ordering-lane`: worktree with the patched lock → `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` → exit 0, `test result: ok` for the suite.
  - command: `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`
  - expected: pass on the patched lock.

**Acceptance:**
- Both lane commands exit 0.
- No file outside `Cargo.lock` and `.cargo/audit.toml` is modified by this task (`git status --short` shows nothing beyond the two allowed paths and the openspec change dir).
- The two deferral strings appear verbatim in the task result.
- If either lane failed: `.cargo/audit.toml` is byte-identical to `audit.toml.baseline` (exception restored) and the failure is reported with the matching stop string.

- [x] 1.3
