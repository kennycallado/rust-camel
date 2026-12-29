# Tasks: reload-watcher-flake

Single phase (no `## Phase N` headings). Test-only: everything lands inside
the `#[cfg(test)]` module of
`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`.
Blessed design: `design.md` §Fix (hash `sha256:c7d931f58ec4ea1509b037b4ff8f20cb33272f724cfc3dd13b77ead08ca46416`).
No assertion, warm-up fence, measurement window, or production code changes.

## camel-core reload_watcher test edit seam

### Task 1.1: Single-write edit helper and deterministic one-edit test

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified, `#[cfg(test)]` module only)

**Steps:**
1. Add `fn overwrite_single_write(path: &Path, body: &[u8])` to the
   `#[cfg(test)] mod tests` near `seed_65_route_folders` (`:5003`). Its doc
   comment states: overwrite an existing file in place with ONE
   `Write::write` syscall and NO `O_TRUNC`; on Linux inotify `O_TRUNC` open
   emits its own `Modify` before the write's `Modify`, and under scheduler
   delay those two reload-kind events can straddle the 20 ms debounce and
   run a second pass (`design.md` §Probe, §Fix); callers must not shrink the
   file. Body: `let mut file = fs::OpenOptions::new().write(true).open(path).expect("open for single-write edit");`
   then `let written = file.write(body).expect("single-write edit");` then
   `assert_eq!(written, body.len(), "single-write edit must complete in one write syscall");`
   then `drop(file);` then
   `assert_eq!(fs::read(path).expect("read back single-write edit"), body, "single-write edit must leave exactly the requested bytes");`.
   Use `Write::write` (the trait is already imported at `:1407`), NOT
   `write_all`; do not retry a short write.
2. In `one_edit_runs_exactly_one_pass_over_65_folders`, replace the warm-up
   write at `:5210` (`fs::write(&tracked_path, &warmup_body).expect("warm-up write");`)
   with `overwrite_single_write(&tracked_path, warmup_body.as_bytes());`.
3. In the same test, replace the route edit at `:5263`
   (`fs::write(&route_files[7], "routes: []\nedited: true").expect("edit one route yaml");`)
   with `overwrite_single_write(&route_files[7], b"routes: []\nedited: true");`
   preserving the payload bytes exactly.
4. Append this line to the test's doc comment (`:5077-5102` block): "One
   logical edit is one write syscall (`overwrite_single_write`): no
   truncate-open Modify split on Linux inotify; the exact one-pass and
   one-discovery counts apply to the route edit, not the template warm-up
   (design.md §Fix); the 828 fence stays unchanged."
5. Add two helper unit tests in the same `mod tests`:
   - `overwrite_single_write_replaces_bytes_in_place`: `let tmp = tempfile::tempdir().expect("temp dir"); let path = tmp.path().join("route.yaml"); fs::write(&path, b"routes: []").expect("seed");`
     then `overwrite_single_write(&path, b"routes: []\nedited: true");` then
     `assert_eq!(fs::read(&path).expect("read"), b"routes: []\nedited: true");`.
   - `#[should_panic(expected = "single-write edit must leave exactly the requested bytes")]`
     `overwrite_single_write_rejects_shrinking_body`: `let tmp = tempfile::tempdir().expect("temp dir"); let path = tmp.path().join("route.yaml"); fs::write(&path, b"routes: []\nedited: true").expect("seed");`
     then `overwrite_single_write(&path, b"edited: true");` — the 12 B
     write over the 23 B file leaves an 11 B stale tail, so the read-back
     assertion panics.
6. Do not touch any assertion, the warm-up fence, the 2 s quiet window, the
   500 ms observation window, `spawn_idle_watch_watcher_with_idle_tx`, or any
   non-test code. Confirm `git diff` shows exactly the helper, the two call
   replacements, the doc-comment line, and the two helper tests.

**Tests:**
- `hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders`
  — setup: seeded 65-folder temp tree, watcher started with idle seam;
  action:
  `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders -- --exact`;
  assert: `1 passed; 0 failed`; expected: green before and after (existing
  test; the fix removes the scheduler-split event path).
- `hot_reload::adapters::reload_watcher::tests::overwrite_single_write_replaces_bytes_in_place`
  — setup: temp file containing `b"routes: []"`; action: helper called with
  `b"routes: []\nedited: true"`; assert: file bytes equal the new payload;
  command:
  `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher::tests::overwrite_single_write_replaces_bytes_in_place -- --exact`;
  expected: exactly 1 passed / 0 failed after implementation.
- `hot_reload::adapters::reload_watcher::tests::overwrite_single_write_rejects_shrinking_body`
  — setup: temp file containing `b"routes: []\nedited: true"`; action: helper
  called with shorter `b"edited: true"`; assert: panics with message
  containing `single-write edit must leave exactly the requested bytes`;
  command:
  `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher::tests::overwrite_single_write_rejects_shrinking_body -- --exact`;
  expected: exactly 1 passed / 0 failed after implementation.

**Acceptance:**
- `git diff --stat` for this task lists only
  `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (plus the
  change-dir commits made by the conductor).
- `rg -n "fn overwrite_single_write\(" crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`
  returns one hit; `overwrite_single_write` uses `Write::write` with the
  exact count assert (no `write_all`, no retry).
- `rg -n "fs::write\(&route_files\[7\]|fs::write\(&tracked_path, &warmup_body" crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`
  returns zero hits (both replaced).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher`
  exits 0 with all tests passing (baseline filter-suite count + 2 new helper
  tests; record the exact observed count).
- `cargo xtask lint-test-sleep` and `cargo xtask lint-unbounded-wait` exit 0
  (no new sleep introduced; waits unchanged).

- [x] 1.1

### Task 1.2: Targeted stress proof, camel-core lanes, workspace and registry gates

**Files:** none (verification only; no file modified in this task).

**Steps:**
1. Build the camel-core lib-test binary once and select its executable from
   cargo JSON, rejecting build failures and non-unique matches:
   ```bash
   cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher \
     --no-run --message-format=json > /tmp/857-build.json || { echo "build failed"; exit 1; }
   BIN=$(python3 - <<'PY'
   import json
   seen = []
   for line in open("/tmp/857-build.json"):
       m = json.loads(line)
       t = m.get("target") or {}
       if (m.get("reason") == "compiler-artifact"
               and t.get("name") == "camel_core"
               and t.get("kind") == ["lib"]
               and (m.get("profile") or {}).get("test") is True
               and m.get("executable")):
           seen.append(m["executable"])
   if len(seen) != 1:
       raise SystemExit(f"expected exactly one camel_core lib-test executable, got {seen}")
   print(seen[0])
   PY
   )
   test -x "$BIN"
   ```
   Use `CARGO_TARGET_DIR=/home/shared/tmp/reload-watcher-flake/target` and
   `TMPDIR=/home/shared/tmp` for every command in this task; wrap with
   `nix develop -c` only if `IN_NIX_SHELL` is unset. Run these bash steps
   with `set -o pipefail`.
2. Sequential stress: run the targeted test 80 times against `$BIN` with the
   fully qualified name and `--exact`. A run passes only when the executable
   exits zero AND prints `test result: ok. 1 passed; 0 failed`; retain
   failure logs and fail loud:
   ```bash
   seq_fail=0
   for i in $(seq 1 80); do
     if out=$(TMPDIR=/home/shared/tmp "$BIN" hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders --exact 2>&1); then
       echo "$out" | grep -q "test result: ok. 1 passed; 0 failed" || { seq_fail=$((seq_fail+1)); echo "$out" > /tmp/857-seq-$i.log; }
     else
       seq_fail=$((seq_fail+1)); echo "$out" > /tmp/857-seq-$i.log
     fi
   done
   echo "sequential pass=$((80-seq_fail)) fail=$seq_fail"
   test "$seq_fail" -eq 0 || exit 1
   ```
3. Parallel stress under CPU load: use a fresh `mktemp -d` run directory so
   stale counts cannot stand in; start 24 burner processes and keep them
   alive until ALL workers finish (trap-kill on exit). Run 12 workers × 10
   iterations = 120 runs, each run passing only when the executable exits
   zero AND prints `test result: ok. 1 passed; 0 failed`; every worker writes
   its own `runs fail` count file only after its loop completes; require
   `xargs` exit 0, all 12 count files present with `runs == 10`, total runs
   120, total fail 0:
   ```bash
   set -o pipefail
   RUN_DIR=$(mktemp -d /tmp/857-par.XXXXXX)
   burners=()
   cleanup() { for p in "${burners[@]}"; do kill "$p" 2>/dev/null; done; }
   trap cleanup EXIT
   for i in $(seq 1 24); do (while :; do :; done) & burners+=($!); done
   worker() {
     w=$1; dir=$2; fail=0; done_runs=0
     for i in $(seq 1 10); do
       done_runs=$((done_runs+1))
       if out=$(TMPDIR=/home/shared/tmp "$BIN" hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders --exact 2>&1); then
         echo "$out" | grep -q "test result: ok. 1 passed; 0 failed" || { fail=$((fail+1)); echo "$out" > "$dir/fail-$w-$i.log"; }
       else
         fail=$((fail+1)); echo "$out" > "$dir/fail-$w-$i.log"
       fi
     done
     echo "$done_runs $fail" > "$dir/worker-$w.count"
   }
   export -f worker; export BIN RUN_DIR
   seq 1 12 | xargs -P 12 -I{} bash -c 'worker {} "$RUN_DIR"'; xargs_rc=$?
   total_fail=0; total_runs=0; workers=0
   for w in $(seq 1 12); do
     f="$RUN_DIR/worker-$w.count"
     test -f "$f" || { echo "worker $w reported no count"; cleanup; exit 1; }
     read -r runs fail < "$f"
     test "$runs" -eq 10 || { echo "worker $w runs=$runs != 10"; cleanup; exit 1; }
     workers=$((workers+1)); total_runs=$((total_runs+runs)); total_fail=$((total_fail+fail))
   done
   echo "parallel workers=$workers runs=$total_runs fail=$total_fail"
   cleanup; trap - EXIT
   test "$xargs_rc" -eq 0 || exit 1
   test "$workers" -eq 12 || exit 1
   test "$total_runs" -eq 120 || exit 1
   test "$total_fail" -eq 0 || exit 1
   ```
   Total stress runs = 80 sequential + 120 parallel = 200.
4. Filter suite: `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher`
   exits 0; record its exact `test result:` line and count (must equal Task
   1.1's observed count).
5. Camel-core order gates:
   `cargo test -p camel-core --lib --features test-support hot_reload` exits 0;
   `cargo test -p camel-core --lib --features test-support` exits 0;
   `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders -- --exact`
   and
   `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher::tests::over_64_folders_settles_zero_passes_in_quiet_window -- --exact`
   exit 0.
6. Workspace build/tests: `cargo build --workspace` exits 0;
   `cargo test --workspace --lib` exits 0 (record any pre-existing failure
   line if one appears; a flake repeat must be re-run and recorded).
7. `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   exits 0.
8. `openspec validate reload-watcher-flake --type change --json` exits 0
   with `"valid": true` and `skip_specs` info.
9. Registry sweep from the worktree root: `bash scripts/gates-local.sh` (run
   foreground with a large timeout or as a transient
   `systemd-run --user --wait --collect --unit=gates-reload-watcher-flake`
   unit inside `nix develop -c` with `CARGO_TARGET_DIR`/`TMPDIR` set and
   `cd` to the worktree; poll inside the same turn) exits 0. Record every
   gate exit code and every camel-core lane row that ran (hexagonal
   boundaries, sql_deadline_ordering, master_wrapped_security, etc.),
   explicitly enumerating default/CI-owned skips and N/A rows.
10. Record for the park report: the baseline mutation probe (`left: 2 /
    right: 1` when truncate-open and write are separated 100 ms, design.md
    §Mutation reproduction), the fixed-shape one-event/one-pass probe, and
    all stress/gate results. Do NOT land any mutation test in the repo. Do
    NOT merge, archive, or push.

**Tests:** the commands in steps 2-9 ARE the executable spec; expected
outcome is exit 0 and zero failed results for every command, and a
`1 passed; 0 failed` result line for each of the 200 stress runs.

**Acceptance:**
- Sequential stress: 80/80 pass, 0 failures (`test "$seq_fail" -eq 0`).
- Parallel stress under load: 12 workers × 10 runs each complete (120/120 pass, 0 failures), `xargs` exit 0, burners cleaned up.
- `cargo test -p camel-core --lib --features test-support hot_reload::adapters::reload_watcher`
  exits 0; count equals Task 1.1's observed filter-suite count.
- `cargo test -p camel-core --lib --features test-support hot_reload` exits 0.
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo build --workspace` exits 0; `cargo test --workspace --lib` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `openspec validate reload-watcher-flake --type change --json` exits 0 with `"valid": true`.
- `bash scripts/gates-local.sh` exits 0 with camel-core lanes executed; N/A
  and CI-owned/default-skip rows enumerated in the recorded report.

- [x] 1.2
