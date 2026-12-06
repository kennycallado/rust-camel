//! Repo-wide positioning guard (bd rc-y7wug, ADR-0046): no source or doc
//! surface under `crates/`, `docs/src/`, `examples/`, `docs/adr/`, `site/`,
//! `fuzz/`, or the repo-root `*.md` files may claim this runtime is
//! "Apache Camel Rust" or "Apache Camel in Rust". Apache Camel is a
//! design-inspiration corpus, not an affiliation; rust-camel is an
//! independent runtime.
//!
//! Semantics (blessed design):
//! - Roots: exactly `<repo>/crates`, `<repo>/docs/src`, `<repo>/examples`,
//!   `<repo>/docs/adr`, `<repo>/site`, `<repo>/fuzz`, plus the repo-root
//!   `*.md` files. A missing or unreadable root fails the test.
//! - Every regular file is scanned; only non-UTF-8 files are skipped.
//!   Directories named `target` or `.git` are pruned. Symlinks are never
//!   followed.
//! - Two exact-path allowlist entries, compared component-wise:
//!   `crates/camel-cli/tests/help_positioning_test.rs` (negative
//!   assertions — nominative use) and this file (it embeds the literals
//!   as match patterns).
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

    let hits = collect_hits(repo_root);
    assert!(
        hits.is_empty(),
        "positioning claim literals found (bd rc-y7wug, ADR-0046):\n{}",
        hits.join("\n")
    );
}

/// Collects sorted `relative/path:line` hits. Fails closed like `walk`.
fn collect_hits(repo_root: &Path) -> Vec<String> {
    let mut hits: Vec<String> = Vec::new();
    for root in ["crates", "docs/src", "examples", "docs/adr", "site", "fuzz"] {
        let root_path = repo_root.join(root);
        walk(&root_path, repo_root, &mut hits);
    }

    let entries = fs::read_dir(repo_root).unwrap_or_else(|err| {
        panic!(
            "root markdown dir unreadable: {}: {err}",
            repo_root.display()
        )
    });
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| {
            panic!(
                "root markdown entry unreadable in {}: {err}",
                repo_root.display()
            )
        });
        let file_type = entry
            .file_type()
            .unwrap_or_else(|err| panic!("file_type failed for {}: {err}", entry.path().display()));
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension() == Some(OsStr::new("md")) {
            scan_file(&path, repo_root, &mut hits);
        }
    }

    hits.sort();
    hits
}

#[test]
fn reports_hits_in_every_new_root_shape() {
    let tmp = tempfile::tempdir().expect("tempdir must be creatable");
    let root = tmp.path();
    plant_tree(root, true);

    assert_eq!(
        collect_hits(root),
        [
            "README.md:1",
            "docs/adr/0001-x.md:1",
            "examples/readme.md:1",
            "fuzz/fuzz_targets/x.rs:1",
            "site/index.html:1",
        ]
        .map(str::to_owned)
    );
}

#[test]
fn empty_control_tree_reports_no_hits() {
    let tmp = tempfile::tempdir().expect("tempdir must be creatable");
    let root = tmp.path();
    plant_tree(root, false);

    assert_eq!(collect_hits(root), Vec::<String>::new());
}

/// The single planted tree shape both tests share: `(relative_path,
/// needle_index)`, where `None` marks filler content. Single-sourcing the
/// list keeps the hit and empty-control trees in lockstep when a root is
/// added.
const PLANTED_TREE: [(&str, Option<usize>); 9] = [
    ("examples/readme.md", Some(0)),
    ("docs/adr/0001-x.md", Some(1)),
    ("site/index.html", Some(0)),
    ("fuzz/fuzz_targets/x.rs", Some(1)),
    ("README.md", Some(0)),
    ("crates/app/src/lib.rs", None),
    ("docs/src/guide.md", None),
    ("examples/app/guest/target/plant.md", Some(0)),
    ("fuzz/target/plant.md", Some(1)),
];

const FILLER_LINE: &str = "no claim here";

/// Plants the shared nine-entry tree. With `needles == false` every path
/// receives the needle-free filler line, yielding the empty control tree.
fn plant_tree(root: &Path, needles: bool) {
    for (rel, needle_idx) in PLANTED_TREE {
        let first_line = match (needles, needle_idx) {
            (true, Some(idx)) => NEEDLES[idx],
            _ => FILLER_LINE,
        };
        plant_file(root, rel, first_line);
    }
}

/// Writes a one-line fixture file, creating its parent directories.
fn plant_file(repo_root: &Path, rel: &str, first_line: &str) {
    let path = repo_root.join(rel);
    let parent = path.parent().expect("planted file must have a parent");
    fs::create_dir_all(parent)
        .unwrap_or_else(|err| panic!("fixture dir uncreatable {}: {err}", parent.display()));
    fs::write(&path, format!("{first_line}\n"))
        .unwrap_or_else(|err| panic!("fixture file unwritable {}: {err}", path.display()));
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
