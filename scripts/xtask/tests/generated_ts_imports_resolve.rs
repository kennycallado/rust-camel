//! Guard: every relative type import under `schemas/ts/` resolves to a file.
//!
//! `ts-rs` regenerates the `*.ts` tree in place from a derive-driven walk. A
//! step type that is emitted but not re-exported (or a hand-edited barrel that
//! drifted) leaves a `from "./SomeStep"` edge with no target file. Nothing in
//! the gate compiles the generated TypeScript, so this test stands in for
//! `tsc --noEmit`: it walks the tree and asserts that each relative import
//! resolves to an existing `<target>.ts` next to the importing file.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|e| panic!("read entry in {}: {e}", dir.display()))
            .path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "ts") {
            out.push(path);
        }
    }
}

/// Collect the module specifier of every `from "..."` / `from '...'` on `line`.
fn import_targets(line: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let mut offset = 0;
    while let Some(pos) = line[offset..].find("from ") {
        let start = offset + pos + "from ".len();
        let quote = match line.as_bytes().get(start) {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            _ => {
                offset = start;
                continue;
            }
        };
        let body = &line[start + 1..];
        match body.find(quote) {
            Some(end) => {
                targets.push(&body[..end]);
                offset = start + 1 + end + 1;
            }
            None => break,
        }
    }
    targets
}

#[test]
fn generated_ts_imports_all_resolve() {
    let ws_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let ts_dir = ws_root.join("schemas/ts");

    let mut files = Vec::new();
    walk(&ts_dir, &mut files);
    assert!(
        !files.is_empty(),
        "no .ts files found under schemas/ts/ (walk root: {})",
        ts_dir.display()
    );

    let mut failures = Vec::new();
    for file in &files {
        let contents =
            fs::read_to_string(file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        let parent = file.parent().unwrap();
        for (idx, line) in contents.lines().enumerate() {
            for target in import_targets(line) {
                if !target.starts_with("./") {
                    continue;
                }
                let resolved = parent.join(format!("{target}.ts"));
                if !resolved.exists() {
                    failures.push(format!("{}:{} -> {}", file.display(), idx + 1, target));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "dangling TS type imports in schemas/ts:\n{}",
        failures.join("\n")
    );
}
