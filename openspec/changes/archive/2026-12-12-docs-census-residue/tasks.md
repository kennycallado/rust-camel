# Tasks: docs-census-residue

Single-phase docs-only change. Worker dispatches use `cwd: /home/shared/rust-camel-worktrees/docs-census-residue` (the worktree). Task 1.4 is conductor-executed bd bookkeeping (bd must run from the repo root; workers never leave the worktree). Conductor gate set after all tasks (per proposal acceptance): `cargo xtask lint-context-citations`, `cargo xtask lint-doc-links`, `cd docs && mdbook test`, `cargo fmt --check --all`, `openspec validate docs-census-residue --type change`. Per-task acceptance lists the gate the worker itself must see green before reporting.

Before editing Tasks 1.1 and 1.2, compare the live census with the design. If it differs, stop before applying the fixed tables and report the mismatch to the conductor. Mark any ambiguous site `unclassified` in the verification report and have the conductor file a follow-up bd rather than guessing.

## crates/camel-cli

### Task 1.1: Correct the camel-cli CONTEXT.md ADR-0012 log-policy site table to the census (19 sites)

**Files:**
- `crates/camel-cli/CONTEXT.md` (modified)

**Steps:**
1. Replace the section intro (the paragraph beginning "This crate keeps eleven ADR-0012 `error!` sites." through the sentence ending "See `crates/camel-bundles/CONTEXT.md`.", i.e. current lines 8-20) with:

```markdown
The table is the full census of `// log-policy:` markers in `crates/camel-cli/src/`
(`grep -rn "log-policy:" crates/camel-cli/src/`, 22 hits, bd `rc-n5d4l`): 19 annotated
`error!` call sites plus three doc-comment mentions of the convention
(`commands/errors.rs` module docs, `commands/run.rs` module doc), which are not sites.
All sites are class **system-broken**: CLI/bootstrap/shutdown lifecycle failures where
no `ErrorHandler` exists to own the ERROR. Per the ADR-0012 taxonomy (§ Taxonomy, l.19)
these fall under letter-code **(d) CLI, bootstrap, application startup/shutdown**,
distinct from the route-lifecycle code **(c)** (`consumer_management.rs` /
`route_controller.rs`). Both codes share the `system-broken` class. `error!` is
preserved and each call site carries a `// log-policy: system-broken` annotation.
Sites are cited by enclosing symbol. Line numbers are current-HEAD positions and are
secondary to the symbol.

Five former `camel run` sites moved to the boot cascade crate (ADR-0069 section 10);
see the log-policy note in `crates/camel-bundles/CONTEXT.md`.
```

2. Replace the table header row and body (`| Symbol | File:Line | Code / class | Description |` plus all 16 rows, including the five rows whose File:Line cites `crates/camel-bundles/src/lib.rs`) with the header and exactly these 19 rows, in this order:

```markdown
| Symbol | File:Line | Code / class | Description |
|--------|-----------|--------------|-------------|
| `fn maybe_instrument_routes` | `commands/bench_instrument.rs:207` | (d) system-broken | route carries BENCH_WINDOW sentinel Log steps but `BENCH_LATENCY_FILE` is unset; sentinels are route-mode-only markers — route left unchanged |
| `fn maybe_instrument_routes` | `commands/bench_instrument.rs:222` | (d) system-broken | cannot open `BENCH_LATENCY_FILE` |
| `fn pair_wrap_defs` | `commands/bench_instrument.rs:265` | (d) system-broken | route carries BENCH_WINDOW sentinel Log steps but `BENCH_LATENCY_MODE=route` is not selected — route left uninstrumented |
| `fn route_anchor_defs` | `commands/bench_instrument.rs:294` | (d) system-broken | non-timer route carries BENCH_WINDOW sentinel Log steps; sentinels are only valid in timer-sourced routes under `BENCH_LATENCY_MODE=route` |
| `fn inject_sentinel_anchored` | `commands/bench_instrument.rs:378` | (d) system-broken | timer route carries nested BENCH_WINDOW sentinel Log step(s) inside container steps; sentinels are valid only at the top level |
| `fn inject_sentinel_anchored` | `commands/bench_instrument.rs:394` | (d) system-broken | invalid BENCH_WINDOW sentinel layout: expected exactly one start Log before exactly one end Log |
| `async fn add_routes_fail_closed` | `commands/run.rs:264` | (d) system-broken | failed to add route definition |
| `async fn drive_lifecycle` | `commands/run.rs:502` | (d) system-broken | `CamelContext` start failed |
| `async fn drive_lifecycle` | `commands/run.rs:575` | (d) system-broken | file watcher failed |
| `pub async fn run` | `commands/run.rs:754` | (d) system-broken | route discovery failed: template materialization failed |
| `pub async fn run` | `commands/run.rs:759` | (d) system-broken | route discovery failure detail: path, template, route (shared failure arm) |
| `pub async fn run` | `commands/run.rs:769` | (d) system-broken | route discovery failure detail: path, template, error (shared failure arm) |
| `pub async fn run` | `commands/run.rs:781` | (d) system-broken | route discovery failed |
| `async fn run_scenario_full_boot` | `commands/test/scenario.rs:840` | (d) system-broken | scenario boot shutdown failed |
| `async fn execute_job` | `commands/job/mod.rs:1476` | (d) system-broken | `camel job`: component cascade boot failed |
| `async fn execute_job` | `commands/job/mod.rs:1562` | (d) system-broken | `camel job`: send apparatus failure (producer/endpoint, not a pipeline verdict) |
| `async fn setup_booted_job` | `commands/job/mod.rs:1719` | (d) system-broken | `camel job`: route loading failed |
| `async fn setup_booted_job` | `commands/job/mod.rs:1807` | (d) system-broken | `camel job`: failed to add route definition |
| `async fn setup_booted_job` | `commands/job/mod.rs:1815` | (d) system-broken | `camel job`: `CamelContext` start failed |
```

Do not touch any other section of the file. No row may be added, dropped, or reworded beyond this block.

**Tests:** (executable verification specs)
- `census-count-matches-table`: setup = worktree at task start → action = `grep -rn "log-policy:" crates/camel-cli/src/ | wc -l` and `grep -rn "log-policy:" crates/camel-cli/src/ | grep -cE ':[0-9]+:(//!|///)'` → assert 22 hits, 3 doc-comment mentions; then `` grep -c '^| `' `` on the replaced table region → assert 19 backtick-led data rows (header `| Symbol |` does not start with a backtick).
- `every-cited-line-carries-the-marker`: setup = edited CONTEXT.md → action = for each `File:Line` cite in the new table, `sed -n '<line>p' crates/camel-cli/src/<file>` → assert each cited line contains `// log-policy: system-broken`.
- `rule-b-symbols-resolve`: setup = edited CONTEXT.md → command = `cargo xtask lint-context-citations` → assert exit 0 (validates the plain-`fn` rows; `async fn` tokens are not matched by symbol_re). Complement: for each of the six distinct async symbols — `add_routes_fail_closed`, `drive_lifecycle`, `run`, `run_scenario_full_boot`, `execute_job`, `setup_booted_job` — `grep -rE "fn <ident>\(" crates/camel-cli/src/` → assert each is found.
- `census-output-matches-design`: action = diff `grep -rn "log-policy:" crates/camel-cli/src/` output against `design.md` § "camel-cli census" → assert identical.

**Acceptance:**
- `cargo xtask lint-context-citations` exits 0.
- `grep -rn "log-policy:" crates/camel-cli/src/ | wc -l` still prints 22 (the task edits no source).
- Table has exactly 19 data rows; the five rows citing `crates/camel-bundles/src/lib.rs` are gone; intro no longer contains the word "eleven".

- [x] 1.1

## crates/camel-dsl

### Task 1.2: Correct the camel-dsl CONTEXT.md ADR-0012 log-policy site table to the census (5 sites)

**Files:**
- `crates/camel-dsl/CONTEXT.md` (modified)

**Steps:**
1. Replace the intro paragraph (the paragraph beginning "All three sites in this crate are **system-broken**" and ending with "`// log-policy: system-broken` annotation.", i.e. current lines 8-10) with:

```markdown
The table is the census of `// log-policy:` markers in `crates/camel-dsl/src/`
(`grep -rn "log-policy:" crates/camel-dsl/src/`, 5 hits, bd `rc-n5d4l`). All five sites
are **system-broken** — DSL compile/parse failures that occur before any route
ErrorHandler exists. The `error!` level is preserved; every call site carries a
`// log-policy: system-broken` annotation.
```

2. Replace the three table rows with exactly these five rows (existing column format unchanged):

```markdown
| `yaml.rs` | 193 | system-broken | `// log-policy: system-broken` — YAML parse failure (`parse_yaml_to_declarative_inner`) |
| `yaml.rs` | 211 | system-broken | `// log-policy: system-broken` — YAML parse failure (`extract_rest_blocks`) |
| `yaml.rs` | 2779 | system-broken | `// log-policy: system-broken` — routes file load failure (`load_from_file_with_env`) |
| `yaml.rs` | 2925 | system-broken | `// log-policy: system-broken` — routes file load failure (`extract_rest_blocks_from_file_with_env`) |
| `yaml.rs` | 2961 | system-broken | `// log-policy: system-broken` — JSON parse failure (`extract_rest_blocks_from_file_with_env`) |
```

3. Replace the trailing note (the two-line blockquote beginning "> Line numbers are illustrative;" and ending "Re-verify with `rg -n '// log-policy' src/yaml.rs`.") with:

```markdown
> Line numbers are current-HEAD census positions and are secondary to the symbol; the
> `// log-policy: system-broken` annotation is the durable marker. Re-verify with
> `rg -n '// log-policy' src/yaml.rs`.
```

Do not touch any other section of the file.

**Tests:** (executable verification specs)
- `census-count-matches-table`: setup = worktree at task start → action = `grep -rn "log-policy:" crates/camel-dsl/src/ | wc -l` → assert 5; `` grep -c '^| `' `` on the replaced table → assert 5 backtick-led data rows (header `| File |` does not start with a backtick).
- `every-cited-line-carries-the-marker`: setup = edited CONTEXT.md → action = `sed -n '193p;211p;2779p;2925p;2961p' crates/camel-dsl/src/yaml.rs` → assert all five lines contain `// log-policy: system-broken`.
- `dsl-symbols-resolve`: setup = edited CONTEXT.md → action = `for sym in parse_yaml_to_declarative_inner extract_rest_blocks load_from_file_with_env extract_rest_blocks_from_file_with_env; do grep -qE "fn ${sym}\(" crates/camel-dsl/src/yaml.rs || exit 1; done` → assert exit 0.
- `census-output-matches-design`: action = diff `grep -rn "log-policy:" crates/camel-dsl/src/` output against `design.md` § "camel-dsl census" → assert identical.

**Acceptance:**
- `cargo xtask lint-context-citations` exits 0.
- Table has exactly 5 data rows; intro no longer contains "All three sites"; the note no longer contains "illustrative".

- [x] 1.2

## docs/adr

### Task 1.3: Correct ADR-0093 TLS provider prose to the landed seam posture (status prose only)

**Files:**
- `docs/adr/0093-mail-component-posture-and-header-classes.md` (modified)

**Steps:**
1. Replace lines 49-50 (exact current text: "IMAP TLS uses rustls with the ring provider; SMTP (lettre) uses the process-default rustls provider and falls back to ring. The component adds no aws-lc\ndependency edge.") with:

```markdown
IMAP TLS uses the process provider from the shared seam. SMTP (lettre) honors an
installed process default and otherwise uses the rustls aws-lc-rs feature default.
The component uses aws-lc-rs through the workspace TLS dependencies.
```

2. In the "Known limitation." paragraph (lines 52-60), replace ONLY the five sentences from "The SMTP side therefore uses the process default" through "bd rc-2bofp." — keeping "Known limitation." and the `lettre` 0.11 no-injection-point sentence (ending "(verified\nagainst 0.11.23).") untouched. Replace with:

```markdown
The SMTP side therefore uses the process default
provider and, when none is installed, the rustls aws-lc-rs feature
default. `camel-cli` installs aws-lc-rs through the seam at startup
(ADR-0106). IMAP builds its rustls configurations through the same seam
provider, so IMAP and SMTP use the same provider. The process-level fix
landed on 2026-12-10 as `1f7bf14c9` (bd rc-2bofp).
```

3. In the limitations list, replace the list item (exact current text: "- Under a non-ring process default provider, SMTP TLS follows that\n  provider until bd rc-2bofp lands.") with:

```markdown
- Under a process default provider installed by an embedding host, SMTP
  TLS follows that provider (the shared seam honors an installed
  default; ADR-0106).
```

4. Do NOT touch: the Status line (still true; line 47 already carries the ADR-0106 supersede pointer), the "(verified against 0.11.23)" parenthetical (historical verification record, still-true limitation), any decision text, the header-class or send-semantics sections, ADR-0106 itself.

**Tests:** (executable verification specs)
- `no-pre-seam-provider-prose`: setup = edited ADR → action = `grep -nE '\bring provider|falls back to ring|installs ring|\bring-only|non-ring' docs/adr/0093-mail-component-posture-and-header-classes.md` → assert zero hits.
- `landed-posture-present`: action = `grep -c 'installs aws-lc-rs through the seam' docs/adr/0093-mail-component-posture-and-header-classes.md` → assert ≥ 1; `grep -c 'landed on 2026-12-10' docs/adr/0093-mail-component-posture-and-header-classes.md` → assert ≥ 1.
- `decision-text-untouched`: action = `git diff docs/adr/0093-mail-component-posture-and-header-classes.md` → assert the diff touches only the three locations above (lines ~49-50, ~52-60, ~289); no header/class/decision section appears in the diff.
- `doc-links-resolve`: command = `cargo xtask lint-doc-links` → assert exit 0.

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0.
- The three replacement blocks are in place verbatim; the `lettre` limitation sentence and Status line are byte-identical to before.
- `cd docs && mdbook test` exits 0 (run from `docs/`; the change edits `docs/**`).

- [x] 1.3

## bd bookkeeping (conductor-executed)

### Task 1.4: File the census-residue follow-up bd

Conductor-executed from the repo root (bd never runs from a worktree; no file edits). Filing happens after the worker tasks are reviewed, before the park, so the park can cite the id.

**Files:**
- none (bd record only)

**Steps:**
1. From `/home/kenny/dev/rust-camel`: `bd create "log-policy census residue beyond camel-cli/camel-dsl: camel-bundles markers untabled + stale anchors in the old camel-cli table; ~25 crates carry markers with no CONTEXT table" -t task -p 3 --deps discovered-from:rc-n5d4l --description="Follow-up of rc-n5d4l (mission 714). The camel-cli/camel-dsl tables landed; the census stopped at those two crates per the mission order. Residue: (a) crates/camel-bundles/src/ carries log-policy markers (lib.rs:146/155/170/188/447/460/494 at 2026-12-12 HEAD) with no ADR-0012 site table in its CONTEXT.md (only a prose mention at CONTEXT.md:161), and the pre-714 camel-cli table cited five stale bundles anchors (lib.rs:306/329/103/111/123); (b) camel-core and ~25 more crates carry markers with no CONTEXT table at all (recorded in rc-n5d4l as the weaker concern). Needs the same mechanical census + table correction method as rc-zmj25/rc-n5d4l, crate by crate." --json`
2. Record the created id in the mission park.
3. Before parking, record each conductor gate's exit code. For ADR-0093, record every changed line with its evidence from the design verdict table, and record why the still-true sentences were retained.

**Tests:**
- `bd-create-succeeds`: action = re-run `bd show <new-id> --json` → assert status open, dependency `discovered-from:rc-n5d4l` present.

**Acceptance:**
- The follow-up bd id appears in the park report with its dependency link.

- [x] 1.4
