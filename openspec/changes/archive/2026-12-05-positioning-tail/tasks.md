# Tasks: positioning-tail

Single phase, one task block (design.md has no `## Phases`). All paths
repo-relative to the worktree root. Build profile everywhere is the
declared camel-cli lane: `--no-default-features --features
flavor-regular,exec`, with
`CARGO_TARGET_DIR=/home/shared/tmp/positioning-tail/target`.
The task lands NO commit — the conductor commits after review and gates,
so no committed state is ever red (blessed design, landing order).

## camel-cli guard + claim reword

### Task 1.1: Add the no_module_doc_claims_apache_camel guard; reword the five claim lines

**Files:**
- `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs` (new)
- `crates/languages/camel-language-js/src/lib.rs` (modified, line 1 only)
- `crates/dataformats/camel-dataformat-protobuf/src/lib.rs` (modified, line 1 only)
- `crates/platforms/camel-platform-kubernetes/README.md` (modified, lines 3 and 7 only)
- `crates/platforms/camel-platform-kubernetes/src/lib.rs` (modified, line 1 only)

**Steps:**

1. Write `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs`
   with EXACTLY the source in the Tests block below (module doc comment
   included, one `#[test]` fn named `no_module_doc_claims_apache_camel`).
   The file must hash to `sha256:94ede702713be757968673ad0d6588425a65999c4eefe9bffbd1b72a5eb10504`
   (raw `sha256sum`; verified rustfmt-clean under the repo config).
   Do not add other test files or dependencies. Do not run `cargo fmt`.
2. Create the evidence dir: `mkdir -p /home/shared/tmp/positioning-tail/evidence`.
3. RED-BEFORE run (the five claim lines are still unfixed):
   `mkdir -p /home/shared/tmp/positioning-tail/evidence` then
   `CARGO_TARGET_DIR=/home/shared/tmp/positioning-tail/target cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test no_module_doc_claims_apache_camel > /home/shared/tmp/positioning-tail/evidence/red-before.txt 2>&1; echo "exit=$?"`
   → must print `exit=101` (test failure). The failure list is the block
   between the `positioning claim literals found` header line and the
   `note: run with` line; extract it with
   `awk '/^positioning claim literals found/{f=1;next} /^note: run with/{f=0} f' /home/shared/tmp/positioning-tail/evidence/red-before.txt`
   → must list EXACTLY these five entries (sorted) and NO
   `help_positioning_test.rs` entry (the `panicked at` harness line is a
   location, not a hit):
   - `crates/dataformats/camel-dataformat-protobuf/src/lib.rs:1`
   - `crates/languages/camel-language-js/src/lib.rs:1`
   - `crates/platforms/camel-platform-kubernetes/README.md:3`
   - `crates/platforms/camel-platform-kubernetes/README.md:7`
   - `crates/platforms/camel-platform-kubernetes/src/lib.rs:1`
   If the test PASSES, STOP and report `red-before-violation`.
4. Apply the five rewords — pure substring swaps
   (`Apache Camel Rust` → `rust-camel`), every other byte unchanged:
   - `crates/languages/camel-language-js/src/lib.rs:1`
     before: `//! JavaScript language plugin for Apache Camel Rust.`
     after:  `//! JavaScript language plugin for rust-camel.`
   - `crates/dataformats/camel-dataformat-protobuf/src/lib.rs:1`
     before: `//! camel-dataformat-protobuf — Protobuf DataFormat for Apache Camel Rust.`
     after:  `//! camel-dataformat-protobuf — Protobuf DataFormat for rust-camel.`
   - `crates/platforms/camel-platform-kubernetes/README.md:3`
     before: `> Kubernetes platform integration for Apache Camel Rust`
     after:  `> Kubernetes platform integration for rust-camel`
   - `crates/platforms/camel-platform-kubernetes/README.md:7`
     before: `Kubernetes platform integration for Apache Camel Rust.`
     after:  `Kubernetes platform integration for rust-camel.`
   - `crates/platforms/camel-platform-kubernetes/src/lib.rs:1`
     before: `//! Kubernetes platform integration for Apache Camel Rust.`
     after:  `//! Kubernetes platform integration for rust-camel.`
5. GREEN run: re-run the exact command from step 3, redirecting to
   `/home/shared/tmp/positioning-tail/evidence/green-after.txt` → must
   print `exit=0` and show `1 passed`.
6. Verify the tracked tree is clean of the claim outside the nominative
   sites: `git grep -n -e "Apache Camel Rust" -e "Apache Camel in Rust" -- crates docs/src ':(exclude)crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs'`
   → must print exactly two lines:
   `crates/camel-cli/tests/help_positioning_test.rs:2` and
   `crates/camel-cli/tests/help_positioning_test.rs:28`
   (the exclude keeps the count stable before and after any commit).
7. Run `cargo fmt --check --all` → must pass (the pinned source is
   rustfmt-clean under the repo config).
8. Run `CARGO_TARGET_DIR=/home/shared/tmp/positioning-tail/target cargo clippy -p camel-cli -- -D warnings` → must pass. Also run
   `CARGO_TARGET_DIR=/home/shared/tmp/positioning-tail/target cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings`
   → must pass.

**Tests:**

- name: `no_module_doc_claims_apache_camel`
- setup: repo checked out at the task's base; the five claim lines present
  (red) or reworded (green); repo root resolved two parents above
  `CARGO_MANIFEST_DIR`.
- action: walk `crates/` and `docs/src/`, scan every regular file
  (skip non-UTF-8, prune `target`/`.git`, never follow symlinks), match
  the two needles line-locally, drop the two allowlisted paths, collect
  `path:line`.
- assert: hits empty; on failure the panic message lists sorted
  forward-slash repo-relative `path:line` entries.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/positioning-tail/target cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test no_module_doc_claims_apache_camel`
- expected: FAIL before step 4 (exactly the five entries above), PASS
  after step 4.

EXACT SOURCE of `crates/camel-cli/tests/no_module_doc_claims_apache_camel.rs`:

```rust
//! Repo-wide positioning guard (bd rc-y7wug, ADR-0046): no source or doc
//! surface under `crates/` or `docs/src/` may claim this runtime is
//! "Apache Camel Rust" or "Apache Camel in Rust". Apache Camel is a
//! design-inspiration corpus, not an affiliation; rust-camel is an
//! independent runtime.
//!
//! Semantics (blessed design):
//! - Roots: exactly `<repo>/crates` and `<repo>/docs/src`. A missing or
//!   unreadable root fails the test.
//! - Every regular file is scanned; only non-UTF-8 files are skipped.
//!   Directories named `target` or `.git` are pruned. Symlinks are never
//!   followed.
//! - Two exact-path allowlist entries, compared component-wise:
//!   `crates/camel-cli/tests/help_positioning_test.rs` (negative
//!   assertions — nominative use) and this file (it embeds the literals
//!   as match patterns).
//! - Known blind spots by design (bd rc-0m11p): `examples/**`,
//!   `docs/adr/**`, `site/**`, `fuzz/**`, root `*.md` outside the roots.
//! - Known limits: wrapped lines and case variants of the claim are not
//!   caught (blessed design, "Known limits").

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const NEEDLES: [&str; 2] = ["Apache Camel Rust", "Apache Camel in Rust"];

/// Repo-relative component lists of the two nominative-use sites.
const ALLOWLIST: [[&str; 4]; 2] = [
    ["crates", "camel-cli", "tests", "help_positioning_test.rs"],
    [
        "crates",
        "camel-cli",
        "tests",
        "no_module_doc_claims_apache_camel.rs",
    ],
];

#[test]
fn no_module_doc_claims_apache_camel() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|crates_dir| crates_dir.parent())
        .expect("CARGO_MANIFEST_DIR must sit two levels below the repo root");

    let mut hits: Vec<String> = Vec::new();
    for root in ["crates", "docs/src"] {
        let root_path = repo_root.join(root);
        walk(&root_path, repo_root, &mut hits);
    }

    hits.sort();
    assert!(
        hits.is_empty(),
        "positioning claim literals found (bd rc-y7wug, ADR-0046):\n{}",
        hits.join("\n")
    );
}

/// Fails closed: any traversal or read error other than non-UTF-8 file
/// content panics instead of silently passing.
fn walk(dir: &Path, repo_root: &Path, hits: &mut Vec<String>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("walk root unreadable: {}: {err}", dir.display()));
    for entry in entries {
        let entry =
            entry.unwrap_or_else(|err| panic!("walk entry unreadable in {}: {err}", dir.display()));
        let file_type = entry
            .file_type()
            .unwrap_or_else(|err| panic!("file_type failed for {}: {err}", entry.path().display()));
        let path = entry.path();
        if file_type.is_dir() {
            let name = path.file_name().expect("dir entry must have a name");
            if name == "target" || name == ".git" {
                continue;
            }
            walk(&path, repo_root, hits);
        } else if file_type.is_file() {
            // Symlinks are skipped implicitly: DirEntry::file_type reports
            // the link itself, whose is_file() is false.
            scan_file(&path, repo_root, hits);
        }
    }
}

fn scan_file(path: &Path, repo_root: &Path, hits: &mut Vec<String>) {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::InvalidData => return, // non-UTF-8
        Err(err) => panic!("unreadable file {}: {err}", path.display()),
    };

    let rel = path
        .strip_prefix(repo_root)
        .expect("walked path must descend from the repo root");
    if ALLOWLIST
        .iter()
        .any(|allowed| components_match(rel, allowed))
    {
        return;
    }
    for (idx, line) in content.lines().enumerate() {
        if NEEDLES.iter().any(|needle| line.contains(needle)) {
            hits.push(format!("{}:{}", relative_slash(rel), idx + 1));
        }
    }
}

fn components_match(path: &Path, allowed: &[&str; 4]) -> bool {
    let actual: Vec<_> = path
        .components()
        .map(|component| component.as_os_str().to_owned())
        .collect();
    actual.len() == allowed.len()
        && actual
            .iter()
            .zip(allowed.iter())
            .all(|(a, b)| a == OsStr::new(*b))
}

/// Forward-slash rendering of a repo-relative path, independent of the
/// host separator.
fn relative_slash(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
```

**Acceptance:**

- `/home/shared/tmp/positioning-tail/evidence/red-before.txt` exists and
  its failure list contains exactly the five `path:line` entries from
  step 3 (no `help_positioning_test.rs` entry).
- `/home/shared/tmp/positioning-tail/evidence/green-after.txt` exists and
  shows the test passing.
- The step-6 `git grep` prints exactly the two
  `help_positioning_test.rs` lines.
- The five reworded lines are byte-exact per the step-4 after-lines.
  `git status --porcelain -- crates` prints exactly four ` M` entries (the
  four modified files in **Files**) and one `??` entry (the new test
  file). `git diff --stat` reports
  `4 files changed, 5 insertions(+), 5 deletions(-)` with reword-only
  hunks.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli -- -D warnings` exits 0 and
  `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings`
  exits 0.
- No new dependency in any Cargo.toml (`git diff --name-only` must not
  list Cargo.toml or Cargo.lock).

- [x] 1.1
