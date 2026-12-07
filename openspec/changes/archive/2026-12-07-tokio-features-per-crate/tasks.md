# Tasks: tokio-features-per-crate

Environment for every task: worktree
`/home/shared/rust-camel-worktrees/tokio-features-per-crate`,
`export CARGO_TARGET_DIR=/home/shared/tmp/tokio-features-per-crate/target`,
`export TMPDIR=/tmp`. Evidence files go under
`/home/shared/tmp/tokio-features-per-crate/` (raw) and
`openspec/changes/tokio-features-per-crate/` (durable: audit table, closure
comparison). Never edit `examples/*/Cargo.toml` beyond adding `full`; never
touch `.opencode/*`, CI workflows, or any `*.rs` file. Commit discipline:
do NOT commit between Task 2.1 and Task 2.4 — the workspace intentionally
does not compile in that window (workspace `full` already dropped, member
declarations still landing); commit the whole manifest set only after Task
3.2 is green.

## Audit

### Task 1.1: Produce the per-crate audit table (evidence, no manifest edits)

**Files:**
- `openspec/changes/tokio-features-per-crate/audit.md` (new)

**Steps:**
1. Enumerate the audited population from `cargo metadata --format-version 1
   --no-deps`: every member outside `examples/` and `benchmarks/` whose
   manifest declares tokio in any `[dependencies]`/`[dev-dependencies]`
   section (dispatch measurement: 63 members, 42 bare; the 3 `benchmarks/`
   members pin tokio directly, inherit nothing, and stay outside the
   population). Also enumerate examples: bare `tokio.workspace = true`
   (75), explicit non-`full` (20), explicit `full` (12), tokio-less (1).
2. For each of the 63: record current declaration lines (exact text, section)
   and grep each API family over that crate's whole directory:
   `tokio::(fs|process|net|signal|time|sync|spawn|task|io|runtime)` plus
   `tokio::(select|join|try_join)!` (the `macros` triggers of the design.md
   API-to-feature mapping) plus
   `#\[tokio::(main|test)` (note `flavor = "..."` arguments) plus
   `parking_lot` under `tokio::sync::`. Split hits by location: `src/`
   (non-cfg-test) vs `tests/`, `#[cfg(test)]`, `benches/`, doctests.
3. Derive the target set per crate per section: `[dependencies]` gets the
   features used outside test-only code — including `macros` whenever
   `tokio::select!`/`join!`/`try_join!` appears there (dispatch
   measurement: 26 non-kernel, non-`camel-cli` crates, for example
   `camel-component-mqtt` `src/consumer.rs:251`; 17 of them would still
   pass `cargo check --all-targets` through dev-dependency or third-party
   unification, so this grep is their only proof);
   `[dev-dependencies]` gets test-only features (`macros`, `rt`,
   `rt-multi-thread` for
   `#[tokio::test]`/doctest `#[tokio::main]`, `test-util` where
   pause/auto-advance is used). Do not copy another crate's list; do not
   add features with no grep hit.
4. Kernel proof: run
   `grep -rEn 'tokio::(spawn|time|sync|select|io|fs|net)' crates/camel-api crates/camel-core crates/components/camel-component-api crates/camel-processor`
   and record every hit in the table with the feature that covers it.
5. Record the three stale-comment locations to fix in Task 2.2
   (`crates/camel-cli/Cargo.toml:147`) and in Task 2.3
   (`crates/camel-integration-test/Cargo.toml:96-97`,
   `crates/components/camel-rabbitmq/Cargo.toml:52-53`).

**Tests:**
- `audit-table-complete`: setup — table written; act — count rows; assert —
  exactly 63 non-example rows, each with current declaration, grep hits,
  derived `[dependencies]` set, derived `[dev-dependencies]` set, and the 4
  example-class counts (75/20/12/1); `grep -c '^| camel' audit.md` matches.
- `kernel-grep-coverage`: setup — kernel grep output saved; act — join hits
  to declared features; assert — every hit names a covering feature or the
  row is marked as a deviation for Task 2.2 to resolve.

**Acceptance:**
- `audit.md` exists with the exact pinned headings `## Non-example tokio
  declarers` (63 rows, each with current declaration text, derived
  `[dependencies]` set, derived `[dev-dependencies]` set) and
  `## Examples` (the four classes with their exact path lists) and
  `## Left bare`; kernel grep section lists every hit with its covering
  feature; the table closes with the explicit root conclusion: the
  workspace root keeps NO tokio features (or names the member that needs an
  undeclarable one).

- [x] 1.1

## Manifests

### Task 2.1: Drop the workspace tokio "full"

**Files:**
- `Cargo.toml` (modified, root)

**Steps:**
1. Before editing, capture the attribution view of the unedited closure —
   `CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev
   --locked` (default prefix) — to
   `/home/shared/tmp/tokio-features-per-crate/before-cli-tree-full.txt`
   (byte-identical to `bless-probe-before-cli-tree-full.txt`, captured at
   plan blessing on the unedited tree).
2. Change line 152 from `tokio = { version = "1", features = ["full"] }` to
   `tokio = { version = "1" }`. Keep the comment column intact if the line
   carries one; touch nothing else in the file.

**Tests:**
- `root-decl-featureless`: setup — edit applied; act —
  `grep -n '^tokio' Cargo.toml`; assert — the workspace tokio line contains
  no `features` key and the file still parses
  (`cargo metadata --format-version 1 --no-deps >/dev/null` exits 0).

**Acceptance:**
- Workspace tokio dependency retains `version = "1"` with no features;
  `cargo metadata` exits 0.

- [x] 2.1

### Task 2.2: Kernel + camel-cli declarations (source-derived)

**Files:**
- `crates/camel-api/Cargo.toml` (modified)
- `crates/camel-core/Cargo.toml` (modified)
- `crates/components/camel-component-api/Cargo.toml` (modified)
- `crates/camel-processor/Cargo.toml` (modified)
- `crates/camel-cli/Cargo.toml` (modified)

**Steps:**
1. For each kernel crate, apply the Task 1.1 derived sets: extend the
   existing tokio declaration line in `[dependencies]` (bare
   `tokio.workspace = true` / brace form, or already carrying features —
   `camel-api` already declares `["sync"]`; never replace or reorder an
   existing features list, only append); add or extend the
   `[dev-dependencies]` tokio line with test-only features.
   Known from the ticket: `camel-core` gains `fs` in `[dependencies]`
   (`src/cache/disk_offload.rs:80`, module not target-gated).
2. `camel-cli`: set its `[dependencies]` tokio line to
   `tokio = { workspace = true, features = ["full"] }` (the one deliberate
   `full`); keep the dev `test-util` line; fix the stale comment at
   `crates/camel-cli/Cargo.toml:147` so it no longer references the
   workspace `full`.
3. Do NOT add features with no audit-table grep hit; do not reorder
   unrelated lines.

**Tests:**
- `kernel-decls-match-audit`: setup — Task 1.1 table; act — diff each of
  the four kernel manifests' tokio lines against the table's derived sets;
  assert — equal (`camel-cli` is not compared: its `full` is deliberate and
  is checked by `cli-full-explicit`).
- `cli-full-explicit`: setup — edit applied; act —
  `grep -n 'tokio = { workspace = true, features = \["full"\] }' crates/camel-cli/Cargo.toml`;
  assert — exactly one hit, in `[dependencies]`.

**Acceptance:**
- The four kernel manifests carry exactly the audit-derived sets;
  `camel-cli` declares `full` in `[dependencies]`; stale camel-cli comment
  corrected.

- [x] 2.2

### Task 2.3: Remaining non-example members (38 bare + 20 explicit, audit-driven)

**Files:**
- Every remaining non-example member manifest that declares tokio — the
  exact enumerated path list is `audit.md` §"Non-example tokio declarers"
  (63 rows with exact repo-relative paths, produced by Task 1.1 step 1)
  (modified or verified-unchanged)

**Steps:**
1. For each of the 38 bare members not handled in Task 2.2 (the 42 bare
   minus `camel-core`, `camel-component-api`, `camel-processor`,
   `camel-cli`; `camel-api` is explicit, not one of the 42): replace the
   **featureless workspace-inherited tokio declaration** — whichever form
   it uses: shorthand `tokio.workspace =
   true`, or a brace form `tokio = { workspace = true }` (exact/name-aligned
   spacing variants both exist; audit.md records the exact current line per
   crate) — with
   `tokio = { workspace = true, features = [<derived set>] }` in
   `[dependencies]` (preserving the line's position and the file's
   alignment style) and add/extend the `[dev-dependencies]` line per the
   audit table. Exception — a member that declares tokio only in
   `[dev-dependencies]` (`camel-builder` at dispatch; test-only usage):
   put its derived set on that `[dev-dependencies]` line only and never
   add a `[dependencies]` entry (no dependency add).
2. For each of the 20 explicit members not handled in Task 2.2 (the 21
   minus `camel-api`): compare its declared sets against the audit table.
   If the audit derived a feature absent from the
   declaration, add it; if the declaration has a feature with no grep hit,
   report it in the audit table as a deviation and leave the line unchanged
   (removing features is out of scope); touch nothing else.
3. Fix the two remaining stale comments:
   `crates/camel-integration-test/Cargo.toml:96-97` and
   `crates/components/camel-rabbitmq/Cargo.toml:52-53` so they no longer
   reference the workspace `full`.
4. Leave genuinely-unused declarations bare ONLY if the audit found zero
   feature usage; list each such crate in `audit.md` under
   `## Left bare` with one-line justification.
5. If `## Left bare` is non-empty after step 4, create ONE follow-up issue:
   `(cd /home/kenny/dev/rust-camel && bd create "tokio: members with featureless inherited tokio declarations" --description="Crates whose audit found no tokio feature usage beyond default: <names from ## Left bare>" -t task -p 3 --deps discovered-from:rc-kbu4x.1 --json)`
   and record the returned id in `audit.md` §"Left bare".

**Tests:**
- `no-bare-inheritance-left`: setup — all edits applied; act — run the
  Task 1.1 enumeration again; assert — the bare list equals the `## Left
  bare` list and is empty or consists of audited-zero crates.
- `deps-vs-devdeps-split`: setup — audit table; act — for each edited
  manifest, extract tokio lines per section; assert — `[dependencies]`
  features cover non-test grep hits, `[dev-dependencies]` cover test-only
  hits.

**Acceptance:**
- `cargo metadata --format-version 1 --no-deps` exits 0; every non-example
  tokio declarer either carries its derived set or is listed under
  `## Left bare`; stale comments fixed; no line outside tokio declarations
  and the two comments changed (`git diff --stat` shows only expected
  manifests).

- [x] 2.3

### Task 2.4: Examples bulk edit (95 manifests gain `full`)

**Files:**
- The 75 example manifests with bare `tokio.workspace = true` (modified)
- The 20 example manifests with explicit non-`full` tokio (modified)

**Steps:**
1. From the Task 1.1 enumeration, write the exact 95-path list with each
   manifest's exact current tokio line to
   `/home/shared/tmp/tokio-features-per-crate/example-edits.txt`.
2. For each bare manifest: replace the featureless workspace-inherited
   declaration (any form: `tokio.workspace = true`, brace
   `tokio = { workspace = true }`, aligned variants — the exact current
   line per example is recorded in `example-edits.txt`) with
   `tokio = { workspace = true, features = ["full"] }` on the same line.
3. For each explicit non-`full` manifest: append `, "full"` inside the
   existing features list of its `[dependencies]` tokio line (no
   substitution, no reordering).
4. Verify the 12 explicit-`full` examples, the 1 tokio-less example, and
   the 3 benchmark members are untouched.

**Tests:**
- `example-edit-count`: setup — edits applied; act —
  `git diff --name-only | grep -c '^examples/'`; assert — 95.
- `examples-all-full`: setup — edits applied; act — re-run the Task 1.1
  example enumeration; assert — 107 tokio-declaring examples all list
  `full`; benchmarks still byte-identical
  (`git diff --name-only | grep -c '^benchmarks/'` prints 0).

**Acceptance:**
- Exactly 95 example manifests changed, each only on its tokio
  declaration line; benchmarks and the tokio-less example untouched.

- [x] 2.4

## Proof

### Task 3.1: Per-crate proof sweep (all 63 non-example declarers)

**Files:**
- `openspec/changes/tokio-features-per-crate/proof-per-crate.md` (new)

**Steps:**
1. For each of the 63 non-example tokio-declaring members (Task 1.1 list),
   run `cargo check -p <crate> --all-targets` and
   `cargo test -p <crate> --doc --locked` with the mission CARGO_TARGET_DIR.
2. Record exit codes in `proof-per-crate.md`. On failure
   ("feature `X` is not enabled" / missing-feature diagnostics; a
   `cannot find macro` diagnostic for `tokio::select!`/`join!`/`try_join!`
   names `macros`): add the
   named feature to that crate's matching section, re-run that crate's
   two commands until green, update that crate's row in `audit.md`, and
   note every such correction in `proof-per-crate.md`. A failure that
   reproduces identically on the unedited baseline (manifest edits
   stashed) is pre-existing, not a tokio-feature gap: record the
   reproduction and one bd follow-up id; it does not block.
3. `camel-component-kafka`: if the host cannot build librdkafka, record the
   two commands as CI-owned (CI runs
   `cargo clippy -p camel-component-kafka --all-targets`) and mark the rows
   `CI-OWNED` instead of inventing local exemptions.
4. Lane coverage for ALL touched declarers: enumerate every crate whose
   manifest this change modified against the AGENTS.md `## COMPONENT
   LANES` table (do not hardcode a list — run
   `git diff --name-only $(git merge-base HEAD main)` and map each touched
   crate to its lane rows the way the lane phase of
   `scripts/gates-local.sh` does; `scripts/gates-lanes-test.sh` only tests
   that phase).
   For every touched crate with NO lane row that has an integration
   surface (a `tests/**/*.rs` file or explicit `[[test]]` target), add one
   `local` row in sibling-row style (`cargo test -p <crate>`) to AGENTS.md
   `## COMPONENT LANES` and run it now, recording exit codes in
   `proof-per-crate.md` (dispatch expectation: 12 crates — `camel-bean`,
   `camel-bridge`, `camel-component-exec`, `camel-component-keycloak`,
   `camel-component-log`, `camel-component-mqtt`, `camel-component-timer`,
   `camel-function`, `camel-language-minijinja`, `camel-lsp`,
   `camel-master`, `camel-template`; no example has an integration
   surface). A `#![cfg(feature = "...")]`-gated suite gets its gating
   feature in the row per the AGENTS.md lane guidance — a
   default-features row over gated files is vacuous (the rc-2co7z class);
   at dispatch only `camel-function` is gated (`runner-tests` spawns
   `deno`, `docker-tests` spawns `docker`), so its two rows — `cargo test
   -p camel-function --features runner-tests` and `cargo test -p
   camel-function --features docker-tests` — are `docker` rows, not a
   vacuous default-features `local` row; record them run or infra-skipped
   exactly as the lane phase does. Crates with no integration
   surface just print the NO LANE notice and do not block.
5. Mark the four rc-kbu4x.1 AC 3 rows explicitly in `proof-per-crate.md`
   with a `TICKET-AC3` tag: `camel-api` doctests,
   `camel-component-http` tests, `camel-component-api` `test-support`,
   `camel-cli` `parking_lot` (golden).

**Tests:**
- `per-crate-proof-complete`: setup — sweep done; act — count rows in
  `proof-per-crate.md`; assert — 63 rows, each with two exit codes or an
  explicit `CI-OWNED` marker; zero unexplained failures.

**Acceptance:**
- All recorded exit codes are 0, explicitly `CI-OWNED`, or a proven
  pre-existing failure carrying its bd follow-up id; every
  mid-sweep declaration correction is documented; lane entries for every
  touched NO-LANE crate with an integration surface added and run
  (camel-bridge, camel-lsp, camel-template included); the four
  `TICKET-AC3` rows present.

- [x] 3.1

### Task 3.2: Shipped-closure + golden-fixture proof

**Files:**
- `openspec/changes/tokio-features-per-crate/closure-comparison.md` (new)

**Steps:**
1. Re-run the oracle:
   `CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev --locked --prefix none`
   saving to `/home/shared/tmp/tokio-features-per-crate/after-cli-closure-full.txt`,
   and the attribution view of Task 2.1 step 1
   (`CARGO_TERM_COLOR=never cargo tree -p camel-cli -e features,no-dev
   --locked`, default prefix) saving to
   `/home/shared/tmp/tokio-features-per-crate/after-cli-tree-full.txt`.
2. Compare bilaterally with the before capture using the golden pipeline:
   strip ANSI codes, strip ` (/path)` suffixes, strip ` (*)` and ` [*]`
   markers, canonicalize ` vX.Y.Z` to ` v*`, `LC_ALL=C sort -u` both sides,
   `diff` the sets. Save the diff to the evidence dir.
3. Write `closure-comparison.md`: resolved-record-set result (must be
   identical), the attribution-only diff explained, and the tokio feature
   list before vs after. Read attribution off the two tree captures as the
   direct enablers (parent nodes) of `tokio feature "full"`: before = 49
   workspace members through workspace dependency inheritance (`camel-api`
   among them); after = `camel-cli` alone, explicitly. List the before
   set, and assert the after set equals `{camel-cli}`.
4. Run `cargo test -p camel-cli --test feature_profiles
   default_closure_matches_golden` (fixture stays unregenerated) and
   `cargo check --workspace`.
5. Verify examples resolve their current set: for three spot examples
   (`rabbitmq-example`, `aggregator`, `showcase`), run
   `cargo tree -p <name> -e features --locked` and confirm tokio resolves
   with `full` from the crate's own declaration.

**Tests:**
- `resolved-set-identical`: setup — both captures; act — normalized set
  diff; assert — empty diff (attribution-only lines explained in
  `closure-comparison.md` do not appear in the normalized record set).
- `golden-unregenerated`: setup — fixture untouched
  (`git diff --quiet crates/camel-cli/tests/fixtures/default-deptree.txt`);
  act — run the test; assert — `default_closure_matches_golden` passes.

**Acceptance:**
- `closure-comparison.md` written with identical resolved sets and the
  attribution explanation; golden test passes without fixture changes;
  `cargo check --workspace` exits 0; three example spot-checks show tokio
  `full` resolved from their own declarations.

- [x] 3.2

## Gates

### Task 4.1: Gate sweep (record every exit code)

**Files:**
- `openspec/changes/tokio-features-per-crate/gate-table.md` (new)

**Steps:**
1. `cargo build --workspace`; `cargo check --workspace`;
   `cargo test --workspace --lib`;
   `cargo fmt --check --all`;
   `cargo check -p camel-cli --no-default-features --features flavor-slim`;
   `cargo check -p camel-cli --no-default-features --features flavor-full`
   (ticket AC 7; both flavor features verified to exist at
   `crates/camel-cli/Cargo.toml`; if the host cannot build a flavor, record
   that row `CI-OWNED` in `gate-table.md` — same pattern as kafka in Task
   3.1);
   `cargo clippy --workspace --all-features --exclude camel-cli --exclude
   camel-component-kafka --exclude security-keycloak --exclude
   security-wasm-policy --all-targets -- -D warnings` plus the three
   registry clippy follow-ups for `camel-component-kafka` and `camel-cli`.
2. Run `bash scripts/gates-local.sh` under
   `systemd-run --user --unit=gates-tokio-features --collect` and poll the
   unit to completion inside the same session; record its exit code.
3. `openspec validate tokio-features-per-crate --type change --json`.
4. Write every gate name + exit code to `gate-table.md`; any failure loops
   back to the owning task before this task completes.

**Tests:**
- `gate-table-complete`: setup — sweep done; act — compare
  `gate-table.md` against the AGENTS.md `## QUALITY GATES` registry;
  assert — every registry gate has an exit code or an explicit N/A /
  conductor-deviation note; no silent skips.

**Acceptance:**
- `gate-table.md` complete with all exit codes 0 (or documented
  N/A/pre-existing exemptions with bd follow-up ids); gates-local.sh exit 0;
  openspec validate passes.

- [x] 4.1
