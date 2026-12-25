//! Canonical WIT contracts for rust-camel WASM guests.
//!
//! This crate publishes the `camel:plugin` WIT package as embedded strings
//! ([`PLUGIN_WIT`], [`BEAN_WIT`], [`SOURCE_WIT`], [`FULL_WIT`]) and includes
//! the raw `.wit` files in the published crate package, so non-Rust guest
//! authors can consume the contract with their own WIT toolchain. See the crate
//! README for the multi-language guest quickstart. Package versioning follows
//! ADR-0053 (`camel:plugin@1.1.0`).

/// WIT source for the `plugin` world (standalone file).
pub const PLUGIN_WIT: &str = include_str!("../wit/camel-plugin.wit");

/// WIT source for the `bean` world (standalone file, same package as PLUGIN_WIT).
pub const BEAN_WIT: &str = include_str!("../wit/camel-bean.wit");

/// WIT source for the `source` world (standalone file, same package as PLUGIN_WIT).
pub const SOURCE_WIT: &str = include_str!("../wit/camel-source.wit");

/// Combined WIT package containing every world in a single document.
pub const FULL_WIT: &str = include_str!("../wit/camel-all.wit");

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::path::PathBuf;

    use super::*;

    // ── WIT-002: Tests for WIT definitions ──────────────────────────────────

    #[test]
    fn test_plugin_wit_is_non_empty() {
        assert!(!PLUGIN_WIT.is_empty(), "PLUGIN_WIT should not be empty");
    }

    #[test]
    fn test_bean_wit_is_non_empty() {
        assert!(!BEAN_WIT.is_empty(), "BEAN_WIT should not be empty");
    }

    #[test]
    fn test_full_wit_is_non_empty() {
        assert!(!FULL_WIT.is_empty(), "FULL_WIT should not be empty");
    }

    #[test]
    fn test_wit_constants_contain_package_declaration() {
        assert!(PLUGIN_WIT.contains("package camel:plugin@1.1.0"));
        assert!(BEAN_WIT.contains("package camel:plugin@1.1.0"));
        assert!(FULL_WIT.contains("package camel:plugin@1.1.0"));
        assert!(SOURCE_WIT.contains("package camel:plugin@1.1.0"));
    }

    #[test]
    fn test_wit_exchange_has_route_and_message_id_fields() {
        // WIT-005: verify route-id and message-id fields are present
        assert!(
            FULL_WIT.contains("route-id"),
            "wasm-exchange should contain route-id field"
        );
        assert!(
            FULL_WIT.contains("message-id"),
            "wasm-exchange should contain message-id field"
        );
        assert!(
            PLUGIN_WIT.contains("route-id"),
            "plugin WIT should contain route-id field"
        );
        assert!(
            PLUGIN_WIT.contains("message-id"),
            "plugin WIT should contain message-id field"
        );
    }

    #[test]
    fn test_plugin_wit_contains_authorization_policy_world() {
        assert!(
            PLUGIN_WIT.contains("world authorization-policy"),
            "PLUGIN_WIT should contain 'world authorization-policy'"
        );
    }

    #[test]
    fn test_plugin_wit_authorization_policy_has_evaluate() {
        assert!(
            PLUGIN_WIT.contains("export evaluate: func(exchange: wasm-exchange) -> result<option<string>, wasm-error>"),
            "PLUGIN_WIT should contain evaluate export"
        );
    }

    #[test]
    fn test_plugin_wit_authorization_policy_has_init_with_config() {
        assert!(
            PLUGIN_WIT.contains(
                "export init: func(config: list<tuple<string, string>>) -> result<_, string>"
            ),
            "PLUGIN_WIT should contain init with config parameter"
        );
    }

    #[test]
    fn test_full_wit_contains_authorization_policy_world() {
        assert!(
            FULL_WIT.contains("world authorization-policy"),
            "FULL_WIT should contain 'world authorization-policy'"
        );
    }

    fn strip_comments(wit: &str) -> String {
        wit.lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }

    #[test]
    fn test_example_bean_wit_matches_canonical() {
        let example_dir = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/wasm-bean-example/wit"
        ));
        if !example_dir.exists() {
            return;
        }
        let example_bean = std::fs::read_to_string(example_dir.join("camel-bean.wit"))
            .expect("read example bean wit");
        let canonical_stripped = strip_comments(BEAN_WIT);
        let example_stripped = strip_comments(&example_bean);
        assert_eq!(
            canonical_stripped, example_stripped,
            "examples/wasm-bean-example/wit/camel-bean.wit must match canonical without comments"
        );
    }

    #[test]
    fn test_example_plugin_wit_has_route_id_and_message_id() {
        let example_dir = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/wasm-bean-example/wit"
        ));
        if !example_dir.exists() {
            return;
        }
        let example_plugin = std::fs::read_to_string(example_dir.join("camel-plugin.wit"))
            .expect("read example plugin wit");
        assert!(
            example_plugin.contains("route-id"),
            "example camel-plugin.wit must contain route-id"
        );
        assert!(
            example_plugin.contains("message-id"),
            "example camel-plugin.wit must contain message-id"
        );
        assert!(
            example_plugin.contains("world authorization-policy"),
            "example camel-plugin.wit must contain authorization-policy world"
        );
        assert!(
            example_plugin.contains(
                "export init: func(config: list<tuple<string, string>>) -> result<_, string>"
            ),
            "example camel-plugin.wit must contain init(config) in bean world"
        );
    }

    #[test]
    fn test_full_wit_has_all_worlds() {
        // FULL_WIT (canonical camel-all.wit) is the merged reference document
        // containing every world. The example wit dir intentionally ships only
        // camel-plugin.wit + camel-bean.wit (compile-ready subset, no world
        // overlap) because wit-bindgen 0.58 rejects duplicate world
        // declarations across files in the same package.
        assert!(
            FULL_WIT.contains("world plugin"),
            "FULL_WIT must contain plugin world"
        );
        assert!(
            FULL_WIT.contains("world bean"),
            "FULL_WIT must contain bean world"
        );
        assert!(
            FULL_WIT.contains("world authorization-policy"),
            "FULL_WIT must contain authorization-policy world"
        );
    }

    #[test]
    fn test_host_wit_matches_canonical() {
        let host_wit_dir = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../components/camel-component-wasm/wit"
        ));
        assert!(
            host_wit_dir.exists(),
            "camel-component-wasm/wit/ must exist — drift cannot be detected if the directory is missing"
        );

        for (name, canonical) in [
            ("camel-plugin.wit", PLUGIN_WIT),
            ("camel-bean.wit", BEAN_WIT),
            ("camel-source.wit", SOURCE_WIT),
        ] {
            let host = std::fs::read_to_string(host_wit_dir.join(name))
                .unwrap_or_else(|_| panic!("read host {}", name));
            let canonical_stripped = strip_comments(canonical);
            let host_stripped = strip_comments(&host);
            assert_eq!(
                canonical_stripped, host_stripped,
                "camel-component-wasm/wit/{} must match canonical without comments",
                name
            );
        }
    }

    fn strip_tool_comments(source: &str) -> String {
        let mut in_tool_comment = false;
        let mut kept: Vec<&str> = Vec::new();
        for line in source.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("// TODO(WIT-001)") {
                in_tool_comment = true;
                continue;
            }
            if in_tool_comment && trimmed.starts_with("// ") {
                continue;
            }
            in_tool_comment = false;
            kept.push(line);
        }
        kept.join("\n")
    }

    fn load_package(files: &[(&str, &str)]) -> (wit_parser::Resolve, wit_parser::PackageId) {
        let mut map = wit_parser::SourceMap::default();
        for (path, contents) in files {
            map.push_str(path, strip_tool_comments(contents));
        }
        let group = map
            .parse()
            .map_err(|(map, e)| e.render(&map))
            .expect("parse wit package");
        let mut resolve = wit_parser::Resolve::default();
        let pkg = resolve.push_group(group).expect("resolve wit package");
        (resolve, pkg)
    }

    fn print_wit(resolve: &wit_parser::Resolve, pkg: wit_parser::PackageId) -> String {
        let mut printer = wit_component::WitPrinter::new(wit_component::OutputToString::default());
        printer.emit_docs(true);
        printer.print(resolve, pkg, &[]).expect("print wit package");
        printer.output.to_string()
    }

    fn trim_block(lines: &[&str]) -> String {
        let start = lines
            .iter()
            .position(|line| !line.trim().is_empty())
            .unwrap_or(0);
        let end = lines
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map_or(lines.len(), |index| index + 1);
        lines[start..end].join("\n")
    }

    fn split_blocks(text: &str) -> (String, std::collections::BTreeMap<String, String>) {
        let mut blocks = std::collections::BTreeMap::new();
        let mut header: Vec<&str> = Vec::new();
        let mut pending: Vec<&str> = Vec::new();
        let mut current: Option<(String, Vec<&str>)> = None;
        for line in text.lines() {
            if let Some((_, lines)) = current.as_mut() {
                lines.push(line);
                if line == "}" {
                    let (key, lines) = current.take().expect("block is open");
                    blocks.insert(key, trim_block(&lines));
                }
                continue;
            }
            if line.starts_with("interface ") || line.starts_with("world ") {
                let key = line.trim_end_matches('{').trim().to_string();
                let mut lines = pending.split_off(0);
                lines.push(line);
                current = Some((key, lines));
            } else if line.starts_with("package ") {
                header.append(&mut pending);
                header.push(line);
            } else if !line.trim().is_empty() {
                pending.push(line);
            }
        }
        (trim_block(&header), blocks)
    }

    fn line_presence_diff(left: &str, right: &str) -> Vec<String> {
        let left_lines: Vec<&str> = left.lines().collect();
        let right_lines: Vec<&str> = right.lines().collect();
        let mut out = Vec::new();
        for line in &left_lines {
            if !right_lines.contains(line) {
                out.push(format!("- {}", line));
            }
        }
        for line in &right_lines {
            if !left_lines.contains(line) {
                out.push(format!("+ {}", line));
            }
        }
        out
    }

    fn line_count_diff(left: &str, right: &str) -> Vec<String> {
        let mut counts: std::collections::BTreeMap<&str, i64> = std::collections::BTreeMap::new();
        for line in left.lines() {
            *counts.entry(line).or_insert(0) += 1;
        }
        for line in right.lines() {
            *counts.entry(line).or_insert(0) -= 1;
        }
        let mut out = Vec::new();
        for (line, delta) in counts {
            if delta > 0 {
                out.extend((0..delta).map(|_| format!("- {}", line)));
            } else if delta < 0 {
                out.extend((0..-delta).map(|_| format!("+ {}", line)));
            }
        }
        out
    }

    fn block_difference(key: &str, left: &str, right: &str) -> String {
        let differing = line_presence_diff(left, right);
        if !differing.is_empty() {
            let mut entry = vec![format!("DIFF {}:", key)];
            entry.extend(differing);
            return entry.join("\n");
        }
        let mut left_sorted: Vec<&str> = left.lines().collect();
        let mut right_sorted: Vec<&str> = right.lines().collect();
        left_sorted.sort_unstable();
        right_sorted.sort_unstable();
        if left_sorted == right_sorted {
            return format!("DIFF {}: lines reordered", key);
        }
        let mut entry = vec![format!("DIFF {}:", key)];
        entry.extend(line_count_diff(left, right));
        entry.join("\n")
    }

    fn collect_differences(
        left: &wit_parser::Resolve,
        left_pkg: wit_parser::PackageId,
        right: &wit_parser::Resolve,
        right_pkg: wit_parser::PackageId,
    ) -> Vec<String> {
        let (left_header, left_blocks) = split_blocks(&print_wit(left, left_pkg));
        let (right_header, right_blocks) = split_blocks(&print_wit(right, right_pkg));
        let mut diffs = Vec::new();
        if left_header != right_header {
            diffs.push(block_difference(
                "package header",
                &left_header,
                &right_header,
            ));
        }
        let mut keys: Vec<&String> = left_blocks.keys().chain(right_blocks.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            match (left_blocks.get(key), right_blocks.get(key)) {
                (Some(left_block), None) => {
                    let mut entry = vec![format!("DIFF {}: only in camel-all.wit", key)];
                    entry.extend(left_block.lines().map(|line| format!("- {}", line)));
                    diffs.push(entry.join("\n"));
                }
                (None, Some(right_block)) => {
                    let mut entry = vec![format!("DIFF {}: missing from camel-all.wit", key)];
                    entry.extend(right_block.lines().map(|line| format!("+ {}", line)));
                    diffs.push(entry.join("\n"));
                }
                (Some(left_block), Some(right_block)) if left_block != right_block => {
                    diffs.push(block_difference(key, left_block, right_block));
                }
                _ => {}
            }
        }
        diffs
    }

    #[test]
    fn test_full_wit_structurally_matches_split_files() {
        let (left, left_pkg) = load_package(&[("camel-all.wit", FULL_WIT)]);
        let (right, right_pkg) = load_package(&[
            ("camel-plugin.wit", PLUGIN_WIT),
            ("camel-bean.wit", BEAN_WIT),
            ("camel-source.wit", SOURCE_WIT),
        ]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        if !diffs.is_empty() {
            panic!(
                "camel-all.wit differs from split files:\n{}",
                diffs.join("\n")
            );
        }
    }

    #[test]
    fn test_parity_detects_record_doc_drift() {
        let left_source = r#"package probe:parity@1.0.0;

interface api {
    /// Merged doc.
    record shape { x: u32 }
}
"#;
        let right_source = r#"package probe:parity@1.0.0;

interface api {
    /// Split doc.
    record shape { x: u32 }
}
"#;
        let (left, left_pkg) = load_package(&[("left.wit", left_source)]);
        let (right, right_pkg) = load_package(&[("right.wit", right_source)]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        let joined = diffs.join("\n");
        assert!(!diffs.is_empty(), "record doc drift should be detected");
        assert!(joined.contains("interface api"), "output:\n{joined}");
        assert!(joined.contains("Merged doc."), "output:\n{joined}");
        assert!(joined.contains("Split doc."), "output:\n{joined}");
    }

    #[test]
    fn test_parity_detects_world_item_since_drift() {
        let left_source = r#"package probe:parity@1.2.0;

world api {
    export run: func();
}
"#;
        let right_source = r#"package probe:parity@1.2.0;

world api {
    @since(version = 1.2.0)
    export run: func();
}
"#;
        let (left, left_pkg) = load_package(&[("left.wit", left_source)]);
        let (right, right_pkg) = load_package(&[("right.wit", right_source)]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        let joined = diffs.join("\n");
        assert!(
            !diffs.is_empty(),
            "world item @since drift should be detected"
        );
        assert!(joined.contains("world api"), "output:\n{joined}");
        assert!(
            joined.contains("@since(version = 1.2.0)"),
            "output:\n{joined}"
        );
    }

    #[test]
    fn test_parity_detects_world_use_retarget() {
        let left_source = r#"package probe:parity@1.0.0;

interface types {
    record wasm-exchange { x: u32 }
    record wasm-message { y: u32 }
}

world source {
    import types;
    use types.{wasm-exchange};
    export run: func();
}
"#;
        let right_source = r#"package probe:parity@1.0.0;

interface types {
    record wasm-exchange { x: u32 }
    record wasm-message { y: u32 }
}

world source {
    import types;
    use types.{wasm-message as wasm-exchange};
    export run: func();
}
"#;
        let (left, left_pkg) = load_package(&[("left.wit", left_source)]);
        let (right, right_pkg) = load_package(&[("right.wit", right_source)]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        let joined = diffs.join("\n");
        assert!(!diffs.is_empty(), "world use retarget should be detected");
        assert!(joined.contains("world source"), "output:\n{joined}");
        assert!(
            joined.contains("use types.{wasm-exchange}"),
            "output:\n{joined}"
        );
        assert!(
            joined.contains("wasm-message as wasm-exchange"),
            "output:\n{joined}"
        );
    }

    #[test]
    fn test_parity_detects_removed_world_export() {
        let left_source = r#"package probe:parity@1.0.0;

world api {
    export run: func();
    export stop: func();
}
"#;
        let right_source = r#"package probe:parity@1.0.0;

world api {
    export run: func();
}
"#;
        let (left, left_pkg) = load_package(&[("left.wit", left_source)]);
        let (right, right_pkg) = load_package(&[("right.wit", right_source)]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        let joined = diffs.join("\n");
        assert!(!diffs.is_empty(), "removed world export should be detected");
        assert!(joined.contains("world api"), "output:\n{joined}");
        assert!(joined.contains("export stop"), "output:\n{joined}");
    }

    #[test]
    fn test_parity_detects_block_add_and_remove() {
        let left_source = r#"package probe:parity@1.0.0;

interface kept { a: func(); }
interface extra { b: func(); }
"#;
        let right_source = r#"package probe:parity@1.0.0;

interface kept { a: func(); }
interface gone { c: func(); }
"#;
        let (left, left_pkg) = load_package(&[("left.wit", left_source)]);
        let (right, right_pkg) = load_package(&[("right.wit", right_source)]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        let joined = diffs.join("\n");
        assert!(!diffs.is_empty(), "block add/remove should be detected");
        assert!(joined.contains("interface extra"), "output:\n{joined}");
        assert!(
            joined.contains("only in camel-all.wit"),
            "output:\n{joined}"
        );
        assert!(joined.contains("interface gone"), "output:\n{joined}");
        assert!(
            joined.contains("missing from camel-all.wit"),
            "output:\n{joined}"
        );
    }

    #[test]
    fn test_parity_ignores_top_level_order() {
        let left_source = r#"package probe:parity@1.0.0;

interface a { f: func(); }
interface b { g: func(); }
world w { import a; }
"#;
        let right_source = r#"package probe:parity@1.0.0;

world w { import a; }
interface b { g: func(); }
interface a { f: func(); }
"#;
        let (left, left_pkg) = load_package(&[("left.wit", left_source)]);
        let (right, right_pkg) = load_package(&[("right.wit", right_source)]);
        let diffs = collect_differences(&left, left_pkg, &right, right_pkg);
        assert!(diffs.is_empty(), "unexpected differences: {diffs:?}");
    }

    fn collect_example_wit_copies(
        dir: &Path,
        examples_root: &Path,
        found: &mut BTreeMap<String, PathBuf>,
    ) {
        let entries = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("read examples dir {}: {}", dir.display(), error));
        for entry in entries {
            let entry =
                entry.unwrap_or_else(|error| panic!("read entry in {}: {}", dir.display(), error));
            let path = entry.path();
            if path.is_dir() {
                collect_example_wit_copies(&path, examples_root, found);
                continue;
            }
            let file_name = match path.file_name().and_then(|name| name.to_str()) {
                Some(name) => name,
                None => continue,
            };
            if file_name != "camel-plugin.wit"
                && file_name != "camel-bean.wit"
                && file_name != "camel-source.wit"
            {
                continue;
            }
            let relative = path
                .strip_prefix(examples_root)
                .expect("example copy is under the examples root")
                .to_string_lossy()
                .replace('\\', "/");
            found.insert(relative, path);
        }
    }

    #[test]
    fn test_example_wit_copies_match_canonical() {
        let examples_root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"));
        assert!(
            examples_root.is_dir(),
            "examples/ must exist at {} — example copies cannot be verified if the directory is missing",
            examples_root.display()
        );
        let mut copies = BTreeMap::new();
        collect_example_wit_copies(examples_root, examples_root, &mut copies);
        let expected: BTreeSet<&str> = [
            "security-wasm-policy/guest-init-check/wit/camel-plugin.wit",
            "security-wasm-policy/guest/wit/camel-plugin.wit",
            "wasm-bean-example/wit/camel-bean.wit",
            "wasm-bean-example/wit/camel-plugin.wit",
            "wasm-example/guest/wit/camel-plugin.wit",
            "wasm-source-webhook/wit/camel-plugin.wit",
            "wasm-source-webhook/wit/camel-source.wit",
            "wasm-streaming-plugin/guest/wit/camel-plugin.wit",
        ]
        .into_iter()
        .collect();
        let found: BTreeSet<&str> = copies.keys().map(String::as_str).collect();
        assert_eq!(
            found, expected,
            "example .wit copies must match the exact expected set"
        );
        for (relative, path) in &copies {
            let contents = std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("read example {relative}: {error}"));
            let basename = relative.rsplit('/').next().expect("relative path basename");
            let canonical = match basename {
                "camel-plugin.wit" => PLUGIN_WIT,
                "camel-bean.wit" => BEAN_WIT,
                "camel-source.wit" => SOURCE_WIT,
                other => panic!("unexpected example copy basename: {other}"),
            };
            assert_eq!(
                contents, canonical,
                "examples/{relative} must be byte-equal to the canonical split file"
            );
        }
    }
}
