# Tasks: delivery-completion-contract

Docs-only verification plan. The deliverable (proposal, design, capability spec,
and component canon pointer deltas) is authored and spec-blessed at hash
`sha256:9ffc20207cf573be6109277210856541a362b31365a4ea3d315d12cf03ee1b58`.
This change implements no runtime behavior; the capability spec's
implementation scenarios are delivered by the follow-up missions recorded in
`design.md` § Per-component implementation split. These tasks verify the frozen
blessed bytes and the repository gates. No bd filing, no ADR authoring, no code.

## Verification

### Task 1.1: Verify spec validity and frozen blessed hash

**Files:**
- none (verification only; the checkbox in `openspec/changes/delivery-completion-contract/tasks.md` is updated by the conductor)

**Steps:**
1. Run the task inside the Nix dev shell (`nix develop -c` only when `$IN_NIX_SHELL` is unset) so `openspec`, the hasher's Cargo fallback, and `python3` are available. From the worktree root `/home/shared/rust-camel-worktrees/delivery-completion-contract`, run `openspec validate delivery-completion-contract --type change --json` and save the JSON. Parse it and assert `.items[0].valid == true` and `.summary.totals.failed == 0` (do not only print it). Record the exit code.
2. The canonical hasher `scripts/bless-hash.sh` hashes the whole change directory including `tasks.md` and `.openspec.yaml`, so the task must hash only the blessed artifact set. Build a scratch copy under the worktree root containing exactly `.openspec.yaml`, `proposal.md`, `design.md`, and `specs/` (excluding `tasks.md` and `.bless.json`), run `bash /home/kenny/dev/rust-camel/scripts/bless-hash.sh "$SCRATCH"`, read the last output line, and remove the scratch directory in a trap.
3. Compare the recomputed hash to `sha256:9ffc20207cf573be6109277210856541a362b31365a4ea3d315d12cf03ee1b58` (`$EXPECTED`). On mismatch, STOP, print `blocked: hash-drift expected=$EXPECTED actual=$ACTUAL` with both hashes, and exit non-zero; do not edit any spec file to make it match.
4. Confirm the blessed bytes were not edited after the spec-bless commit `3a0afb5a1fd3b7acd53b01081fc9277312cd9393` (pinned as `$BLESS_COMMIT`; never resolve it from the latest `.bless.json` commit, which later plan blessing moves) by running both `git diff --cached --exit-code "$BLESS_COMMIT" -- openspec/changes/delivery-completion-contract/.openspec.yaml openspec/changes/delivery-completion-contract/proposal.md openspec/changes/delivery-completion-contract/design.md openspec/changes/delivery-completion-contract/specs` and `git diff --exit-code "$BLESS_COMMIT" -- openspec/changes/delivery-completion-contract/.openspec.yaml openspec/changes/delivery-completion-contract/proposal.md openspec/changes/delivery-completion-contract/design.md openspec/changes/delivery-completion-contract/specs`; together these cover committed changes, staged-but-reverted index edits, and unstaged edits, and fail when git itself fails. Do not edit `proposal.md`, `design.md`, `specs/**`, or `.bless.json`.

**Tests:** (executable spec — name, setup, action, assert)
- `spec-validate-and-hash-frozen`:
  - setup: the blessed spec is committed at HEAD in the worktree; `tasks.md` and `.bless.json` may exist and are excluded from the scratch copy.
  - action: run `openspec validate delivery-completion-contract --type change --json`, parse the JSON, and hash a scratch copy of `.openspec.yaml`, `proposal.md`, `design.md`, and `specs/` with `scripts/bless-hash.sh`.
  - assert: `.items[0].valid == true` and `.summary.totals.failed == 0`; the last bless-hash line equals `$EXPECTED` (`sha256:9ffc20207cf573be6109277210856541a362b31365a4ea3d315d12cf03ee1b58`), and a mismatch prints `blocked: hash-drift expected=$EXPECTED actual=$ACTUAL`; both `git diff --cached --exit-code "$BLESS_COMMIT"` and `git diff --exit-code "$BLESS_COMMIT"` for `.openspec.yaml`, `proposal.md`, `design.md`, and `specs/` exit 0 against the pinned `$BLESS_COMMIT` (covers committed, staged, and unstaged edits); the scratch directory is removed.
  - command:
    ```bash
    set -euo pipefail
    cd /home/shared/rust-camel-worktrees/delivery-completion-contract
    CHANGE=openspec/changes/delivery-completion-contract
    EXPECTED=sha256:9ffc20207cf573be6109277210856541a362b31365a4ea3d315d12cf03ee1b58
    BLESS_COMMIT=3a0afb5a1fd3b7acd53b01081fc9277312cd9393
    PATHSPEC=("$CHANGE/.openspec.yaml" "$CHANGE/proposal.md" "$CHANGE/design.md" "$CHANGE/specs")
    VALIDATE_JSON="$(mktemp)"
    SCRATCH="$(mktemp -d "$PWD/.bless-hash-scratch.XXXXXX")"
    trap 'rm -rf "$SCRATCH"; rm -f "$VALIDATE_JSON"' EXIT
    openspec validate delivery-completion-contract --type change --json > "$VALIDATE_JSON"
    python3 -c 'import json, sys; d=json.load(open(sys.argv[1])); assert d["items"][0]["valid"] is True; assert d["summary"]["totals"]["failed"] == 0' "$VALIDATE_JSON"
    cp "$CHANGE/.openspec.yaml" "$CHANGE/proposal.md" "$CHANGE/design.md" "$SCRATCH/"
    cp -r "$CHANGE/specs" "$SCRATCH/"
    ACTUAL="$(bash /home/kenny/dev/rust-camel/scripts/bless-hash.sh "$SCRATCH" | tail -1)"
    if [ "$ACTUAL" != "$EXPECTED" ]; then echo "blocked: hash-drift expected=$EXPECTED actual=$ACTUAL" >&2; exit 1; fi
    git diff --cached --exit-code "$BLESS_COMMIT" -- "${PATHSPEC[@]}"
    git diff --exit-code "$BLESS_COMMIT" -- "${PATHSPEC[@]}"
    ```
  - expected: passes before and after Task 1.1; a failure means the spec bytes drifted from the blessing or validation is not clean.

**Acceptance:**
- `openspec validate delivery-completion-contract --type change --json` exits 0 with `.items[0].valid == true` and `.summary.totals.failed == 0`.
- The recomputed scratch-copy hash equals `sha256:9ffc20207cf573be6109277210856541a362b31365a4ea3d315d12cf03ee1b58`.
- No tracked or staged change exists under `openspec/changes/delivery-completion-contract/{.openspec.yaml,proposal.md,design.md,specs}` relative to the pinned spec-bless commit `3a0afb5a1fd3b7acd53b01081fc9277312cd9393`.
- No scratch directory remains in the worktree; the scratch directory is created with `mktemp -d` under the worktree and never uses an existing fixed path.
- No spec, design, proposal, or `.bless.json` edit is made by this task.

- [x] 1.1

### Task 1.2: Run documentation lints and the local gate sweep

**Files:**
- none (verification only)

**Steps:**
1. From the worktree root, inside the Nix dev shell (`nix develop -c` only when `$IN_NIX_SHELL` is unset), run each documentation lint separately and record its exit code:
   - `cargo xtask lint-doc-links`
   - `cargo xtask lint-context-citations`
   - `cargo xtask lint-metric-labels`
2. Run `scripts/gates-local.sh` ONCE in the foreground with default gate selectors: `env -u GATES_ONLY -u GATES_SKIP -u GATES_LANES bash scripts/gates-local.sh`. Do not use `nohup`, `&`, a detached process, or a background unit; read the exit code in the same turn. Capture the full output and record its registry summary (`passed:`, `failed:`, `skipped:`, `ran:`) and lane summary (`lanes passed/failed/skipped`, `no-lane`).
3. Reject a partial sweep: the output MUST NOT contain `PARTIAL`, `failed:` MUST be `0`, and the skipped list MUST be the four default CI-owned skips (`lint-commits`, `lint-bridge-releases`, `doc-guide-test`, `cargo-audit`). If inherited selector variables changed the scope, report the failure and rerun with the `env -u` invocation above.
4. Enumerate the N/A gates. Resolve the merge base first (`BASE="$(git merge-base HEAD main)"`, non-empty) and check every Git command's exit status before counting; never mask Git failures with `|| true`. Collect changed paths across committed (`git diff --name-only --no-renames "$BASE"`), unstaged (`git diff --name-only --no-renames`), staged (`git diff --cached --name-only --no-renames`), and untracked (`git ls-files --others --exclude-standard`) changes, and count paths ending in `.rs` or `Cargo.toml`. The count MUST be `0`, so name these registry Rust/cargo gates separately as `"N/A — no Rust changed"` by mission rule: `fmt check`, `clippy`, `lint-unwrap`, `lint-glob-imports`, `lint-unsafe-safety`, `lint-missing-docs-ratchet`, `lint-secrets`, `lint-single-source`, `lint-non-exhaustive`, `lint-log-levels`, `lint-log-redaction`, `lint-cancel-tokens`, `lint-test-sleep`, `lint-no-free-port`, `lint-no-raw-http-test-server`, `lint-no-env-mutation-unguarded`, `lint-unbounded-wait`, `lint-ignore`, `lint-publish-cycles`, `lint-publish-registration`, `lint-component-deps`, `lint-bridge-versions`, `lint-gate-forwarding`, `lint-gate-parity`, `lint-no-deprecated`, `lint-context-citations`, `lint-doc-links`, `lint-metric-labels`, `lint-gates-lanes`, `schema-check`, `doc-build`. Record these N/A annotations separately from the actual `scripts/gates-local.sh` `PASS` results; the sweep still executes the full registry and must exit 0.

**Tests:** (executable spec — name, setup, action, assert)
- `docs-lints-and-local-gates`:
  - setup: Task 1.1 verified the frozen blessed spec in the worktree.
  - action: run the three documentation lints, then one foreground `env -u GATES_ONLY -u GATES_SKIP -u GATES_LANES bash scripts/gates-local.sh`.
  - assert: each command exits 0; the gates-local command prints its registry and lane summary lines before cleanup (and on failure prints the full log and exits with the gate's own status); the output has no `PARTIAL`, reports `failed: 0` and `ran: 31 of 35` (31 executed of 35 registry gates), and lists only the four default CI-owned skips; the changed Rust/cargo path count across committed, staged, unstaged, and untracked paths is 0, counted only after every Git command exited 0.
  - command:
    ```bash
    set -euo pipefail
    cd /home/shared/rust-camel-worktrees/delivery-completion-contract
    BASE="$(git merge-base HEAD main)"
    test -n "$BASE"
    LOG="$(mktemp)"
    CHANGED="$(mktemp)"
    trap 'rm -f "$LOG" "$CHANGED"' EXIT
    cargo xtask lint-doc-links
    cargo xtask lint-context-citations
    cargo xtask lint-metric-labels
    set +e
    env -u GATES_ONLY -u GATES_SKIP -u GATES_LANES bash scripts/gates-local.sh > "$LOG" 2>&1
    GATES_RC=$?
    set -e
    if [ "$GATES_RC" -ne 0 ]; then
      cat "$LOG"
      exit "$GATES_RC"
    fi
    grep -E '^(passed:|failed:|skipped:|ran:|lanes passed:|lanes failed:|lanes skipped:|no-lane:)' "$LOG"
    if grep -q 'PARTIAL' "$LOG"; then echo 'partial sweep rejected' >&2; exit 1; fi
    grep -qE '^failed:[[:space:]]+0$' "$LOG"
    grep -qE '^ran:[[:space:]]+31 of 35$' "$LOG"
    grep -qE '^skipped: 4 — lint-commits lint-bridge-releases doc-guide-test cargo-audit$' "$LOG"
    {
      git diff --name-only --no-renames "$BASE"
      git diff --name-only --no-renames
      git diff --cached --name-only --no-renames
      git ls-files --others --exclude-standard
    } > "$CHANGED"
    COUNT="$(python3 - "$CHANGED" <<'PY'
import pathlib, sys
paths = [p for p in pathlib.Path(sys.argv[1]).read_text().splitlines() if p.strip()]
print(sum(1 for p in paths if p.endswith(".rs") or p.endswith("Cargo.toml")))
PY
)"
    test "$COUNT" = "0"
    ```
  - expected: passes before and after Task 1.2 because the change adds no Rust files; any non-zero exit or selector deviation is a real gate failure.

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0.
- `cargo xtask lint-context-citations` exits 0.
- `cargo xtask lint-metric-labels` exits 0.
- `env -u GATES_ONLY -u GATES_SKIP -u GATES_LANES bash scripts/gates-local.sh` runs once in the foreground, exits 0, prints its registry and lane summaries before cleanup (a failure prints the full log and preserves the gate's exit status), has no `PARTIAL`, reports `failed: 0`, `ran: 31 of 35`, and the four default CI-owned skips, with registry and lane summaries recorded.
- The changed Rust/cargo path count across committed, staged, unstaged, and untracked paths is 0; every registry Rust/cargo gate is enumerated by name as `"N/A — no Rust changed"` separately from its actual gates-local `PASS` result.
- No detached build or test process remains.

- [x] 1.2

### Task 1.3: Verify the changed-path allowlist

**Files:**
- none (verification only)

**Steps:**
1. Run the task inside the Nix dev shell (`nix develop -c` only when `$IN_NIX_SHELL` is unset) so `python3` is available. Resolve the merge base first with `BASE="$(git merge-base HEAD main)"` and assert it is non-empty. From the worktree root, run the `changed-paths-allowlist` command exactly as written in `specs/delivery-completion-semantics/spec.md` line 761:
   ```bash
   { git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only --no-renames; git ls-files --others --exclude-standard; }
   ```
2. Feed the list into a temporary file created with `mktemp` (removed via `trap`), drop blank lines, and check for any non-empty path that does NOT start with `openspec/changes/delivery-completion-contract/`. Both the committed `.bless.json` and the untracked `tasks.md` are inside the approved prefix and MUST be accepted.
3. A zero-match out-of-prefix filter is a PASS, not an error: do not let `grep` exit 1 abort a passing check. If any out-of-prefix path exists (for example `docs/**`, `docs/adr/**`, `crates/**`, `.github/**`, `.opencode/**`, `flake.*`), report it and stop. Do not edit any file.

**Tests:** (executable spec — name, setup, action, assert)
- `changed-paths-allowlist`:
  - setup: the spec is blessed and committed in the worktree, `.bless.json` is committed inside the change dir, and `tasks.md` is present (tracked or untracked).
  - action: run the exact spec.md:761 command into a `mktemp` file and filter out paths starting with `openspec/changes/delivery-completion-contract/`.
  - assert: no non-empty path outside the prefix exists; the out-of-prefix list is empty; the checked merge-base preflight and the three top-level Git commands in the exact spec command are not swallowed.
  - command:
    ```bash
    set -euo pipefail
    cd /home/shared/rust-camel-worktrees/delivery-completion-contract
    BASE="$(git merge-base HEAD main)"
    test -n "$BASE"
    OUT="$(mktemp)"
    trap 'rm -f "$OUT"' EXIT
    { git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only --no-renames; git ls-files --others --exclude-standard; } > "$OUT"
    python3 - "$OUT" <<'PY'
import pathlib, sys
base = "openspec/changes/delivery-completion-contract/"
paths = [p for p in pathlib.Path(sys.argv[1]).read_text().splitlines() if p.strip()]
bad = [p for p in paths if not p.startswith(base)]
if bad:
    print("out-of-scope paths:", *bad, sep="\n", file=sys.stderr)
    sys.exit(1)
PY
    ```
  - expected: passes before and after Task 1.3; a non-empty out-of-scope set fails with the offending paths named.

**Acceptance:**
- The changed-path list from the exact spec.md:761 command contains only paths starting with `openspec/changes/delivery-completion-contract/`, including `.bless.json` and `tasks.md`.
- The out-of-prefix check finds zero paths and exits 0; it reads the full captured list once with `python3` and does not use a `grep -q` pipeline that can die on SIGPIPE.
- `git merge-base HEAD main` is resolved and checked non-empty in the preflight before the exact spec command runs; the preflight and the three top-level Git commands in the exact spec command are not swallowed (the nested `git merge-base` command substitution inside the exact spec command is not independently checked because the shell can mask its failure; the preflight covers it).
- No file is edited by this task.

- [x] 1.3
