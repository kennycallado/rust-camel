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
