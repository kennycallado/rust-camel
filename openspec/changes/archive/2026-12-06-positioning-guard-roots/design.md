# Design: positioning-guard-roots

Bd: rc-0m11p. Test-only change; `skip_specs: true` — the durable contract is
ADR-0046 plus the guard test itself, not an OpenSpec capability.

## Probe results (this worktree, base 5ce27a979, 2026-12-06)

Grepped `Apache Camel Rust` / `Apache Camel in Rust` (fixed strings) over each
new surface:

| Root            | Hits | Files | Size  |
|-----------------|------|-------|-------|
| `examples`      | 0    | 391   | 2.5M  |
| `docs/adr`      | 0    | 104   | 1.1M  |
| `site`          | 0    | 3     | 24K   |
| `fuzz`          | 0    | 46    | 356K  |
| root `*.md`     | 0    | 5 (+README) | — |

The extension lands green. Walk cost is ~550 files — trivial next to the
existing `crates/` walk.

## Root set and README decision

New roots: `examples`, `docs/adr`, `site`, `fuzz`, plus repo-root `*.md`
files. The order lists root `*.md` "except `README.md`" and requires the
exclusion to be justified: "already covered by another guard or intentionally
exempt; if it is neither, include it".

Evidence:

- `git grep -lF` for both needles over the tree returns two test files — this
  guard and `crates/camel-cli/tests/help_positioning_test.rs` (asserts on
  `camel --help` output, not on files) — plus archived `openspec/changes/**`
  docs outside every root. `scripts/` and `.github/` hold neither needle nor a
  positioning scanner. No test scans README as a file.
- No documented exemption: ADR-0046 codifies the positioning decision and
  names no README carve-out (its only README mention is the documentation-
  authority note at `:106`); the guard's own doc header lists root `*.md` as
  a blind spot, not an exemption.
- README.md itself contains zero needles today (exact and case-insensitive).

The exclusion premise fails both branches of the order's test, so
**`README.md` is included**. This is the fail-closed reading: an affiliation
claim on the project's front door is the most damaging variant.

## Skip list: no widening

The walk prunes directories named `target` or `.git` at any depth, which
already covers `fuzz/target` and `examples/**/target` if a future build
creates them. Probe found no `site/node_modules`, no `fuzz/target`, no
`examples/**/target` today; the build dirs the repo anticipates are proven by
`fuzz/.gitignore:1` (`target`), `examples/wasm-source-webhook/guest/.gitignore:1`
and `examples/wasm-streaming-plugin/guest/.gitignore:1` (`target/`) — all
pruned by name if they materialize. Adding a speculative `node_modules` prune
for a
toolchain the repo does not have would be dead allowlist surface; the order
forbids allowlists beyond build/tool dirs and the reviewer must refuse a
widened root that silently skips a source-holding directory. Decision:
prune list stays exactly `target` + `.git`.

## Implementation shape

- Extract the current walk into `fn collect_hits(repo_root: &Path) -> Vec<String>`:
  roots `["crates", "docs/src"]` extended to
  `["crates", "docs/src", "examples", "docs/adr", "site", "fuzz"]`, then a
  root-markdown pass: `fs::read_dir(repo_root)` (fail-closed, same panic
  contract), keep entries selected by `DirEntry::file_type().is_file()` — not
  `Path::is_file()`, so a symlinked root `*.md` is never followed, matching
  the documented symlink rule — whose extension is `md`, scanned with the
  existing `scan_file` (allowlist and message untouched; root files never
  match the 4-component allowlist entries, which is correct — no root file
  is a nominative-use site).
- `collect_hits` sorts before returning (the `hits.sort()` moves inside it);
  the assertion text is unchanged:
  `positioning claim literals found (bd rc-y7wug, ADR-0046):\n{}`.
- Doc header updated: root list and the retired "Known blind spots" line.

## Non-vacuity test (red-first)

`reports_hits_in_every_new_root_shape`:

- Arrange: `tempfile::tempdir()` (tempfile is a camel-cli dependency at
  `crates/camel-cli/Cargo.toml:45`, used by `compile_asset_test.rs`). Each
  planted file carries a needle on line 1:
  - one hit per new root shape: `examples/readme.md`, `docs/adr/0001-x.md`,
    `site/index.html`, `fuzz/fuzz_targets/x.rs`, `README.md` at the tree root;
  - needle-free filler under the old roots: `crates/app/src/lib.rs`,
    `docs/src/guide.md`;
  - needle-bearing prune probes inside new roots, at the build-dir shapes the
    repo anticipates: `examples/app/guest/target/plant.md` and
    `fuzz/target/plant.md`.
- Act: `collect_hits(tmp.path())`.
- Assert: the result equals `["README.md:1", "docs/adr/0001-x.md:1",
  "examples/readme.md:1", "fuzz/fuzz_targets/x.rs:1", "site/index.html:1"]`.
  Neither `target/plant.md` probe appears; both sit under a walked root, so
  only the `target` name prune keeps them out.

`empty_control_tree_reports_no_hits`:

- Arrange: same tree shape, no needles anywhere.
- Act + assert: `collect_hits` returns empty.

Red-first proof: with the fixture tests added but the root list still
`["crates", "docs/src"]`, `reports_hits_in_every_new_root_shape` fails
(planted hits under `examples`/`docs/adr`/`site`/`fuzz`/root-md are invisible
to the old root set) while the control passes. Both new tests live in the
guard file, so the needle literals stay inside the existing allowlist entry.
Recorded before the root extension lands; then the extension turns it green.
The repo tree test is not weakened — it still walks the real repo and the
probe guarantees zero hits.

## Gates

`cargo test -p camel-cli --test no_module_doc_claims_apache_camel` ·
`cargo clippy -p camel-cli --all-targets -- -D warnings` ·
`cargo fmt --check --all` · `bash scripts/gates-local.sh` under a transient
`systemd-run --user --unit=gates-positioning-guard-roots --collect` unit polled
in-turn · `openspec validate positioning-guard-roots --type change --json`.
Rust gates with no `.rs` diff would be N/A; the diff has one `.rs` file, so
all Rust gates run.
