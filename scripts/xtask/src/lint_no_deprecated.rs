//! Enforce ADR-0090: the pre-1.0 policy is delete, not hide. No
//! `#[deprecated]` attribute, bare or nested in `#[cfg_attr(.., deprecated)]`,
//! may appear anywhere in workspace Rust sources. Test files are in
//! scope: a hidden API is a hidden API regardless of where it is declared.
//!
//! The same rule covers the other half of the policy: silencing a
//! deprecation warning in place of removing the deprecated call. An
//! `#[allow(deprecated)]` or `#[expect(deprecated)]` attribute (including
//! `#[cfg_attr(.., allow(deprecated))]` forms) is a suppression. A
//! suppression is a violation unless it carries the inline marker
//! `// allow-deprecated: <reason>` with a non-empty reason on the first
//! source line of the attribute, or on the comment-only line directly
//! above it. The marker must be a line comment in code context: marker text
//! inside a string literal or a block comment is not a marker. One marker
//! line belongs to one suppression. A suppression takes the marker on its
//! own line first. The declaration check and the suppression check run
//! independently. A marker never suppresses a declaration.
//!
//! The scan is a `syn` AST walk. A declaration counts when its path is
//! `deprecated`, or when a `cfg_attr` carries `deprecated` in its payload
//! at any nesting depth. A raw identifier is the same identifier. An
//! attribute that a macro body spells is out of scope (bd rc-12g39).
//! Mentions in comments, doc prose, and string literals are not attribute paths and
//! therefore never match.
//! A `cfg_attr` payload that does not parse is reported as a violation.
//! An attribute in front of an item that `syn` keeps as tokens is checked too.
//!
//! Marked suppressions are counted against an exact-count ratchet in
//! `scripts/xtask/ratchet-allow-deprecated.max`. A count above the value
//! fails. A count below the value fails as stale. A missing or malformed
//! ratchet file is an error. The file must hold one data line. Per-site
//! violations come first: the ratchet is read only when the scan reports
//! no violation.

use crate::Violation;
use crate::scan_state::ScanState;
use crate::scan_state::scan_line;
use proc_macro2::TokenStream;
use proc_macro2::TokenTree;
use std::path::Component;
use std::path::Path;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use walkdir::WalkDir;

/// True when `path` is the single identifier `name`. A raw identifier
/// (`r#name`) is the same identifier.
fn path_is(path: &syn::Path, name: &str) -> bool {
    path.get_ident().is_some_and(|ident| ident.unraw() == name)
}

/// True when `meta` is the declaration `deprecated`, also with arguments.
fn meta_declares_deprecated(meta: &syn::Meta) -> bool {
    path_is(meta.path(), "deprecated")
}

/// True when `meta` is `allow(..)` or `expect(..)` with a nested `deprecated`
/// path, i.e. the attribute suppresses a deprecated use. Raw identifiers are
/// the same identifiers.
fn meta_suppresses_deprecated(meta: &syn::Meta) -> bool {
    if !(path_is(meta.path(), "allow") || path_is(meta.path(), "expect")) {
        return false;
    }
    nested_meta(meta)
        .is_some_and(|items| items.iter().any(|item| path_is(item.path(), "deprecated")))
}

/// The attributes that the `cfg_attr` list in `tokens` carries after its
/// condition. The condition ends at the first top-level comma. `syn` parses
/// the payload as comma-separated `Meta` values, so a `<` inside one item
/// (`f::<u8, u16>()`, `1 < 2`) is not a separator. Returns `None` when the
/// payload does not parse.
fn cfg_attr_payload(tokens: &TokenStream) -> Option<Vec<syn::Meta>> {
    use syn::parse::Parser;
    let mut payload = TokenStream::new();
    let mut trees = tokens.clone().into_iter();
    for tree in trees.by_ref() {
        if let TokenTree::Punct(punct) = &tree
            && punct.as_char() == ','
        {
            break;
        }
    }
    payload.extend(trees);
    let metas = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(payload)
        .ok()?;
    Some(metas.into_iter().collect())
}

/// `Some(matches)` when `leaf` holds for `meta`, or for one attribute that
/// a `cfg_attr` list carries after its condition, at any nesting depth.
/// `None` when the payload of such a list does not parse: the lint cannot
/// check the attribute.
fn meta_matches(meta: &syn::Meta, leaf: fn(&syn::Meta) -> bool) -> Option<bool> {
    if leaf(meta) {
        return Some(true);
    }
    let syn::Meta::List(list) = meta else {
        return Some(false);
    };
    if !path_is(&list.path, "cfg_attr") {
        return Some(false);
    }
    let mut unparsable = false;
    for item in cfg_attr_payload(&list.tokens)? {
        match meta_matches(&item, leaf) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unparsable = true,
        }
    }
    if unparsable { None } else { Some(false) }
}

/// Inline marker that adjudicates one `allow(deprecated)` suppression.
pub const ALLOW_MARKER: &str = "// allow-deprecated:";

/// Suffix that a suppression violation appends to its source line, so each
/// reported line shows the required marker format.
const REMEDY: &str = "[needs // allow-deprecated: <reason> on the attribute's first source line or on the comment-only line directly above it, with a non-empty reason; one marker line per suppression, the own-line marker first]";

/// Suffix for an attribute whose `cfg_attr` payload does not parse. The
/// lint cannot check that attribute, so it reports it.
const UNPARSABLE_CFG_ATTR: &str =
    "[cfg_attr payload does not parse: lint-no-deprecated cannot check this attribute]";

/// Name of the ratchet file inside `scripts/xtask/`.
pub const RATCHET_FILE: &str = "ratchet-allow-deprecated.max";

/// Read the exact ratchet value from the file at `path`. The file must hold
/// exactly one data line: a trimmed line that is neither empty nor starts
/// with `#`, and it must parse as an integer. A missing or unreadable file,
/// a file without a data line, and a file with a second data line are all
/// errors: an accidentally deleted or hand-extended ratchet must not silently
/// pass.
fn read_ratchet_max(path: &Path) -> Result<usize, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let one_line = || format!("{} must contain one integer line", path.display());
    let mut data_lines = content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let max = data_lines
        .next()
        .and_then(|l| l.parse::<usize>().ok())
        .ok_or_else(one_line)?;
    if data_lines.next().is_some() {
        return Err(one_line());
    }
    Ok(max)
}

/// Compare the marked count against the exact ratchet value under
/// `workspace_root`. An equal count passes; a higher count fails as a new
/// suppression; a lower count fails as a stale ratchet.
fn check_ratchet(marked: usize, workspace_root: &Path) -> Result<(), String> {
    let path = workspace_root
        .join("scripts")
        .join("xtask")
        .join(RATCHET_FILE);
    let max = read_ratchet_max(&path)?;
    if marked == max {
        return Ok(());
    }
    if marked > max {
        return Err(format!(
            "{}: suppressions: {marked}; ratchet value: {max}. Remove the new suppression (ADR-0090: delete, not hide), or raise the value in that file only under an approved bd issue.",
            path.display()
        ));
    }
    Err(format!(
        "{}: suppressions: {marked}; ratchet value: {max}. Stale ratchet: shrink the file to {marked}.",
        path.display()
    ))
}

/// Comma-separated `Meta` items nested in a list attribute, such as the
/// `deprecated` inside `allow(deprecated)`. Returns `None` when `meta` is not
/// a list or its tokens do not parse as comma-separated `Meta` values.
fn nested_meta(meta: &syn::Meta) -> Option<Vec<syn::Meta>> {
    use syn::parse::Parser;
    let syn::Meta::List(list) = meta else {
        return None;
    };
    let items = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(list.tokens.clone())
        .ok()?;
    Some(items.into_iter().collect())
}

/// Scanner state at the start of each source line. Element `i` is the
/// state before 0-based line `i`, so a line inside a block comment or a
/// multi-line string literal does not start in `Normal`.
/// When `shebang` is true, the first line is not scanned, so the line after a shebang starts in `Normal`.
fn line_start_states(lines: &[&str], shebang: bool) -> Vec<ScanState> {
    let mut states = Vec::with_capacity(lines.len() + 1);
    let mut state = ScanState::Normal;
    states.push(state);
    for (index, line) in lines.iter().enumerate() {
        if !(shebang && index == 0) {
            scan_line(line, &mut state, &mut |_| {});
        }
        states.push(state);
    }
    states
}

/// Byte offset of the line comment that opens on this line in code
/// context, given the scanner state at the start of the line. `None` when
/// the line opens no line comment: it is code only, or it lies inside a
/// block comment or a string literal.
/// Limitation: the shared scanner does not track nested block comments
/// (bd rc-1vwdr). A line comment after the inner close of a nested block
/// comment counts as code context.
fn line_comment_start(text: &str, start: ScanState) -> Option<usize> {
    let mut from = 0;
    while let Some(offset) = text[from..].find("//") {
        let idx = from + offset;
        let mut state = start;
        scan_line(&text[..idx], &mut state, &mut |_| {});
        if state == ScanState::Normal {
            return Some(idx);
        }
        from = idx + 1;
    }
    None
}

/// True when the line comment at byte offset `idx` is a marker with a
/// non-empty reason.
fn marker_at(text: &str, idx: usize) -> bool {
    text[idx..].starts_with(ALLOW_MARKER) && !text[idx + ALLOW_MARKER.len()..].trim().is_empty()
}

/// Marker line when the attribute's own source line carries a valid
/// marker. `line` is 1-based.
fn own_marker(lines: &[&str], starts: &[ScanState], line: usize) -> Option<usize> {
    let text = lines.get(line.checked_sub(1)?)?;
    let idx = line_comment_start(text, *starts.get(line - 1)?)?;
    marker_at(text, idx).then_some(line)
}

/// Marker line when the comment-only line directly above the attribute
/// carries a valid marker.
fn above_marker(lines: &[&str], starts: &[ScanState], line: usize) -> Option<usize> {
    if line < 2 {
        return None;
    }
    let text = lines.get(line - 2)?;
    let idx = line_comment_start(text, *starts.get(line - 2)?)?;
    (text[..idx].trim().is_empty() && marker_at(text, idx)).then_some(line - 1)
}

/// Visitor flagging every forbidden `deprecated` declaration and every
/// suppression without a free valid marker. The two checks are independent:
/// an attribute that both declares and suppresses reports both.
struct DeprecatedVisitor<'a> {
    file_path: &'a str,
    lines: Vec<&'a str>,
    starts: Vec<ScanState>,
    violations: Vec<Violation>,
    marked: usize,
    /// Marker lines already claimed by an earlier suppression.
    used_markers: std::collections::BTreeSet<usize>,
}

impl DeprecatedVisitor<'_> {
    /// Flag one attribute when it declares `deprecated`, carries a
    /// suppression without a free valid marker, or wraps an unparsable
    /// `cfg_attr` payload.
    fn check_attribute(&mut self, attr: &syn::Attribute) {
        let line = attr.span().start().line;
        let source = self
            .lines
            .get(line.saturating_sub(1))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let declared = meta_matches(&attr.meta, meta_declares_deprecated);
        let suppressed = meta_matches(&attr.meta, meta_suppresses_deprecated);
        if declared == Some(true) {
            self.violations.push(Violation {
                file: self.file_path.to_string(),
                line,
                snippet: source.clone(),
            });
        }
        if suppressed == Some(true) {
            let candidates = [
                own_marker(&self.lines, &self.starts, line),
                above_marker(&self.lines, &self.starts, line),
            ];
            let free = candidates
                .into_iter()
                .flatten()
                .find(|marker| !self.used_markers.contains(marker));
            match free {
                Some(marker) => {
                    self.used_markers.insert(marker);
                    self.marked += 1;
                }
                None => {
                    self.violations.push(Violation {
                        file: self.file_path.to_string(),
                        line,
                        snippet: format!("{source} {REMEDY}"),
                    });
                }
            }
        }
        if declared.is_none() || suppressed.is_none() {
            self.violations.push(Violation {
                file: self.file_path.to_string(),
                line,
                snippet: format!("{source} {UNPARSABLE_CFG_ATTR}"),
            });
        }
    }

    /// Leading outer attributes of a node that `syn` could not parse and
    /// kept as tokens (a `Verbatim` variant). The default walk does not enter
    /// that token stream, so the attributes in front of the node stay unseen.
    fn check_verbatim(&mut self, tokens: &TokenStream) {
        use syn::parse::Parser;
        // `Parser::parse2` rejects a stream with left-over tokens, so the
        // item's remaining tokens are consumed after the outer attributes.
        let attrs = (|input: syn::parse::ParseStream<'_>| {
            let attrs = syn::Attribute::parse_outer(input)?;
            input.parse::<TokenStream>()?;
            Ok(attrs)
        })
        .parse2(tokens.clone());
        if let Ok(attrs) = attrs {
            for attr in &attrs {
                self.check_attribute(attr);
            }
        }
    }
}

impl syn::visit::Visit<'_> for DeprecatedVisitor<'_> {
    fn visit_attribute(&mut self, attr: &syn::Attribute) {
        self.check_attribute(attr);
        syn::visit::visit_attribute(self, attr);
    }

    fn visit_item(&mut self, item: &syn::Item) {
        if let syn::Item::Verbatim(tokens) = item {
            self.check_verbatim(tokens);
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_foreign_item(&mut self, item: &syn::ForeignItem) {
        if let syn::ForeignItem::Verbatim(tokens) = item {
            self.check_verbatim(tokens);
        }
        syn::visit::visit_foreign_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &syn::ImplItem) {
        if let syn::ImplItem::Verbatim(tokens) = item {
            self.check_verbatim(tokens);
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_trait_item(&mut self, item: &syn::TraitItem) {
        if let syn::TraitItem::Verbatim(tokens) = item {
            self.check_verbatim(tokens);
        }
        syn::visit::visit_trait_item(self, item);
    }

    fn visit_expr(&mut self, expr: &syn::Expr) {
        if let syn::Expr::Verbatim(tokens) = expr {
            self.check_verbatim(tokens);
        }
        syn::visit::visit_expr(self, expr);
    }
}

/// Scan one source file and report its violations together with the number
/// of suppressions a marker adjudicated. Parse failures are hard errors: a
/// file the lint cannot parse must not silently pass.
/// A leading byte-order mark is removed first, so it does not sit in front of a marker on the
/// first line.
fn scan_src(src: &str, file_path: &str) -> Result<(Vec<Violation>, usize), String> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let file = syn::parse_file(src).map_err(|e| format!("Cannot parse {file_path}: {e}"))?;
    let lines: Vec<&str> = src.lines().collect();
    let mut vis = DeprecatedVisitor {
        file_path,
        starts: line_start_states(&lines, file.shebang.is_some()),
        lines,
        violations: Vec::new(),
        marked: 0,
        used_markers: std::collections::BTreeSet::new(),
    };
    syn::visit::visit_file(&mut vis, &file);
    Ok((vis.violations, vis.marked))
}

/// Scan one source file (unit-testable core). Parse failures are hard
/// errors: a file the lint cannot parse must not silently pass.
#[cfg(test)]
pub fn lint_no_deprecated_src(src: &str, file_path: &str) -> Result<Vec<Violation>, String> {
    scan_src(src, file_path).map(|(violations, _marked)| violations)
}

/// Member roots scanned by [`lint_no_deprecated`], relative to the workspace
/// root.
const MEMBER_ROOTS: &[&str] = &[
    "crates",
    "bridges",
    "scripts",
    "examples",
    "benchmarks",
    "fuzz",
];

/// Walk `crates/`, `bridges/`, `scripts/`, `examples/`, `benchmarks/`, and
/// `fuzz/` for `.rs` files and aggregate violations. A root directory that does
/// not exist is skipped and is not an error. Excluded directories: `target/`,
/// `.worktrees/`, `node_modules/`, `archive/`.
pub fn lint_no_deprecated(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    let mut violations = Vec::new();
    let mut marked = 0usize;
    let roots: Vec<_> = MEMBER_ROOTS
        .iter()
        .map(|name| workspace_root.join(name))
        .filter(|root| root.is_dir())
        .collect();
    for root in roots {
        for entry in WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !is_excluded_dir(e, workspace_root))
        {
            let entry = entry.map_err(|e| {
                let affected = e
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| root.display().to_string());
                format!("cannot walk {affected}: {e}")
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let content = std::fs::read_to_string(path)
                .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
            let rel = path
                .strip_prefix(workspace_root)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();
            let (file_violations, file_marked) = scan_src(&content, &rel)?;
            violations.extend(file_violations);
            marked += file_marked;
        }
    }
    if !violations.is_empty() {
        return Ok(violations);
    }
    check_ratchet(marked, workspace_root)?;
    Ok(violations)
}

/// Prune excluded directories at the `WalkDir` level (relative-path
/// comparison so a worktree root living under an excluded-named path is not
/// vacuously skipped).
fn is_excluded_dir(entry: &walkdir::DirEntry, workspace_root: &Path) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    const EXCLUDED: &[&str] = &["target", ".worktrees", "node_modules", "archive"];
    let rel = entry
        .path()
        .strip_prefix(workspace_root)
        .unwrap_or(entry.path());
    rel.components()
        .any(|c| matches!(c, Component::Normal(s) if EXCLUDED.iter().any(|e| s == *e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a ratchet file with the value `max` into a throwaway root.
    fn seed_ratchet(root: &Path, max: usize) {
        seed_ratchet_text(root, &format!("# ratchet\n{max}\n"));
    }

    /// Write `text` as the ratchet file of a throwaway root.
    fn seed_ratchet_text(root: &Path, text: &str) {
        let xtask = root.join("scripts").join("xtask");
        std::fs::create_dir_all(&xtask).expect("create scripts/xtask");
        std::fs::write(xtask.join(RATCHET_FILE), text).expect("write ratchet file");
    }

    /// Write `src` to the path `rel` under a throwaway root.
    fn seed_source(root: &Path, rel: &str, src: &str) {
        let path = root.join(rel);
        let parent = path.parent().expect("rel has a parent directory");
        std::fs::create_dir_all(parent).expect("create source directory");
        std::fs::write(&path, src).expect("write source file");
    }

    /// `n` marked suppressions, one function each, three lines per function:
    /// marker line, attribute line, function line.
    fn marked_suppressions(n: usize) -> String {
        (0..n)
            .map(|i| {
                format!(
                    "// allow-deprecated: seeded site {i}\n#[allow(deprecated)]\npub fn s{i}() {{}}\n"
                )
            })
            .collect()
    }

    #[test]
    fn deprecated_bare_is_flagged() {
        let src = "#[deprecated]\nfn old() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(v.len(), 1, "bare deprecated must be flagged: {v:?}");
        assert!(
            v[0].snippet.contains("deprecated"),
            "snippet must contain the attribute: {:?}",
            v[0].snippet
        );
    }

    #[test]
    fn deprecated_with_args_is_flagged() {
        let src = "#[deprecated(since = \"0.1.0\", note = \"use X\")]\nfn old() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(v.len(), 1, "deprecated with args must be flagged: {v:?}");
    }

    #[test]
    fn cfg_attr_bare_deprecated_is_flagged() {
        let src = "#[cfg_attr(feature = \"x\", deprecated)]\nfn old() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "cfg_attr bare deprecated must be flagged: {v:?}"
        );
    }

    #[test]
    fn cfg_attr_deprecated_with_args_is_flagged() {
        let src = "#[cfg_attr(feature = \"x\", deprecated(since = \"0.1.0\"))]\nfn old() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(v.len(), 1, "cfg_attr deprecated with args: {v:?}");
    }

    /// Guard: every declaration form stays flagged, and a
    /// `// allow-deprecated: <reason>` marker never suppresses a declaration.
    #[test]
    fn deprecated_declaration_still_flagged() {
        let src = "pub fn a() {}\n// allow-deprecated: keep\n#[deprecated]\npub fn b() {}\n#[deprecated(since = \"0.1.0\")]\npub fn c() {}\n#[cfg_attr(feature = \"x\", deprecated)]\npub fn d() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        let lines: Vec<usize> = v.iter().map(|x| x.line).collect();
        assert_eq!(
            lines,
            vec![3, 5, 7],
            "three declaration forms on their own lines; a marker does not suppress a declaration: {v:?}"
        );
    }

    /// An `#[allow(deprecated)]` with no `// allow-deprecated: <reason>` marker
    /// on its own line or on the line directly above it is a violation.
    #[test]
    fn unmarked_allow_deprecated_is_flagged() {
        let src = "pub fn a() {}\n#[allow(deprecated)]\npub fn b() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "unmarked allow(deprecated) must be flagged: {v:?}"
        );
        assert_eq!(v[0].file, "synthetic.rs", "file must be reported: {v:?}");
        assert_eq!(v[0].line, 2, "attribute is on line 2: {v:?}");
        assert!(
            v[0].snippet.contains("// allow-deprecated: <reason>"),
            "snippet must show the marker format: {:?}",
            v[0].snippet
        );
    }

    /// A suppression is accepted when the `// allow-deprecated: <reason>`
    /// marker sits on the attribute line or on the line directly above it.
    #[test]
    fn marked_allow_deprecated_passes() {
        let src = "// allow-deprecated: legacy re-export\n#[allow(deprecated)]\npub fn a() {}\n#[allow(deprecated)] // allow-deprecated: legacy test\npub fn b() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert!(v.is_empty(), "marked suppressions must pass: {v:?}");
    }

    /// A marker with nothing after the colon is not a reason, so the
    /// suppression it would justify stays a violation.
    #[test]
    fn empty_reason_does_not_suppress() {
        let src = "#[allow(deprecated)] // allow-deprecated:\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(v.len(), 1, "empty reason must not suppress: {v:?}");
        assert_eq!(v[0].line, 1, "attribute is on line 1: {v:?}");
    }

    /// A marked `cfg_attr(.., allow(deprecated))` suppression passes.
    #[test]
    fn cfg_attr_marked_allow_deprecated_passes() {
        let src = "// allow-deprecated: cfg-gated legacy call\n#[cfg_attr(feature = \"x\", allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "marked cfg_attr allow(deprecated) must pass: {v:?}"
        );
    }

    /// An unmarked `cfg_attr(.., allow(deprecated))` suppression is a
    /// violation.
    #[test]
    fn cfg_attr_unmarked_allow_deprecated_is_flagged() {
        let src = "#[cfg_attr(feature = \"x\", allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "unmarked cfg_attr allow(deprecated) must be flagged: {v:?}"
        );
        assert_eq!(v[0].line, 1, "attribute is on line 1: {v:?}");
    }

    /// An unmarked `#[expect(deprecated)]` is a violation; `expect` hides a
    /// deprecated use exactly as `allow` does.
    #[test]
    fn expect_deprecated_is_flagged() {
        let src = "#[expect(deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "unmarked expect(deprecated) must be flagged: {v:?}"
        );
        assert_eq!(v[0].line, 1, "attribute is on line 1: {v:?}");
    }

    /// One marker line adjudicates exactly one suppression: a second adjacent
    /// suppression, whether on the next line or on the same line, is flagged.
    #[test]
    fn marker_marks_one_suppression() {
        let src = "// allow-deprecated: first\n#[allow(deprecated)]\n#[allow(deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a marker above marks only the next suppression: {v:?}"
        );
        assert_eq!(v[0].line, 3, "second suppression is on line 3: {v:?}");

        let src = "// allow-deprecated: first\n#[allow(deprecated)] #[cfg_attr(feature = \"x\", allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "one marker line does not mark two suppressions: {v:?}"
        );
        assert_eq!(v[0].line, 2, "second suppression is on line 2: {v:?}");
    }

    #[test]
    fn deprecated_in_comment_and_string_passes() {
        let src = r##"
// deprecated: legacy
/// Deprecated since forever.
fn current() {
    let _s = "#[deprecated]";
}
"##;
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "comments, doc prose, and strings must pass: {v:?}"
        );
    }

    #[test]
    fn non_exhaustive_passes() {
        let src = "#[non_exhaustive]\npub enum E { A }\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert!(v.is_empty(), "non_exhaustive must pass: {v:?}");
    }

    #[test]
    fn deprecated_note_ident_is_not_matched() {
        let src = "#[deprecated_note = \"x\"]\nfn f() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert!(v.is_empty(), "deprecated_note is a different path: {v:?}");
    }

    #[test]
    fn file_line_reported() {
        let src = "fn a() {}\nfn b() {}\n#[deprecated]\nfn c() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(v.len(), 1, "exactly one violation: {v:?}");
        assert_eq!(v[0].line, 3, "attribute is on line 3: {v:?}");
        assert_eq!(v[0].file, "synthetic.rs", "file must be reported: {v:?}");
    }

    #[test]
    fn parse_failure_is_error() {
        assert!(
            lint_no_deprecated_src("fn f( {", "synthetic.rs").is_err(),
            "unparsable source must be a hard error"
        );
    }

    /// A marked count above the ratchet value fails, and the error names the
    /// ratchet file and both numbers.
    #[test]
    fn ratchet_exceeded_fails_naming_ratchet_file() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 4);
        seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(5));
        let err = lint_no_deprecated(root.path())
            .expect_err("5 marked suppressions over ratchet 4 must fail");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
        assert!(
            err.contains("suppressions: 5; ratchet value: 4"),
            "error must name both numbers: {err}"
        );
        assert!(
            !err.contains("Stale ratchet"),
            "above the value is not stale: {err}"
        );
    }

    /// A marked count below the ratchet value fails as stale, and the error
    /// names the ratchet file, both numbers, and the shrink instruction.
    #[test]
    fn ratchet_stale_fails_naming_ratchet_file() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 4);
        seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(3));
        let err = lint_no_deprecated(root.path())
            .expect_err("3 marked suppressions under ratchet 4 must fail as stale");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
        assert!(
            err.contains("suppressions: 3; ratchet value: 4"),
            "error must name both numbers: {err}"
        );
        assert!(
            err.contains("shrink the file to 3"),
            "stale ratchet must say to shrink the file: {err}"
        );
    }

    /// A marked count equal to the ratchet value passes with no violation.
    #[test]
    fn ratchet_equal_passes() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 4);
        seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(4));
        let v =
            lint_no_deprecated(root.path()).expect("4 marked suppressions at ratchet 4 must pass");
        assert!(v.is_empty(), "equal count reports no violation: {v:?}");
    }

    /// Per-site violations are reported before the ratchet is read, so a
    /// ratchet mismatch does not hide an unmarked suppression.
    #[test]
    fn violations_reported_before_ratchet_mismatch() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 5);
        seed_source(
            root.path(),
            "crates/x/src/a.rs",
            &format!(
                "{}#[allow(deprecated)]\npub fn extra() {{}}\n",
                marked_suppressions(4)
            ),
        );
        let v = lint_no_deprecated(root.path())
            .expect("per-site violations win over a ratchet mismatch");
        assert_eq!(
            v.len(),
            1,
            "the unmarked suppression is reported first: {v:?}"
        );
        assert_eq!(
            v[0].line, 13,
            "the unmarked suppression is on line 13: {v:?}"
        );
    }

    /// A missing ratchet file is a hard error, not a silent pass.
    #[test]
    fn missing_ratchet_file_is_error() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_source(root.path(), "crates/x/src/a.rs", "pub fn a() {}\n");
        let err = lint_no_deprecated(root.path())
            .expect_err("a missing ratchet file must fail, not pass");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
    }

    /// A ratchet file without a parsable integer line is a hard error.
    #[test]
    fn malformed_ratchet_file_is_error() {
        let root = tempfile::tempdir().expect("temporary dir");
        let xtask = root.path().join("scripts").join("xtask");
        std::fs::create_dir_all(&xtask).expect("create scripts/xtask");
        std::fs::write(xtask.join(RATCHET_FILE), "# only comments\n").expect("write ratchet file");
        seed_source(root.path(), "crates/x/src/a.rs", "pub fn a() {}\n");
        let err = lint_no_deprecated(root.path())
            .expect_err("a ratchet file without an integer must fail");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
    }

    /// Marker text inside a string literal or a block comment is not a
    /// marker, so the suppression it would justify stays a violation.
    #[test]
    fn marker_text_in_literal_or_block_comment_is_not_a_marker() {
        let src = "#[expect(deprecated, reason = \"// allow-deprecated: fake\")]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "marker text inside a string literal is not a marker: {v:?}"
        );
        assert_eq!(v[0].line, 1, "suppression is on line 1: {v:?}");

        let src = "/*\n// allow-deprecated: fake\n*/\n#[allow(deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "marker text inside a block comment is not a marker: {v:?}"
        );
        assert_eq!(v[0].line, 4, "suppression is on line 4: {v:?}");
    }

    /// Two marker lines mark two suppressions that share one source line.
    #[test]
    fn two_markers_mark_two_suppressions_on_one_line() {
        let src = "// allow-deprecated: first\n#[allow(deprecated)] #[cfg_attr(feature = \"x\", allow(deprecated))] // allow-deprecated: second\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "two markers mark two suppressions on one line: {v:?}"
        );
    }

    /// A `cfg_attr` holding both a declaration and a suppression reports
    /// both, because the declaration and suppression checks are independent.
    #[test]
    fn cfg_attr_declaration_and_suppression_report_both() {
        let src = "#[cfg_attr(unix, deprecated, allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            2,
            "a declaration and a suppression report both: {v:?}"
        );
        assert_eq!(v[0].line, 1, "declaration is on line 1: {v:?}");
        assert_eq!(v[1].line, 1, "suppression is on line 1: {v:?}");
        assert_eq!(
            v[0].snippet,
            "#[cfg_attr(unix, deprecated, allow(deprecated))]"
        );
        assert!(v[1].snippet.contains("needs // allow-deprecated"), "{v:?}");
    }

    /// A ratchet file with more than one data line is an error.
    #[test]
    fn ratchet_file_with_extra_data_is_error() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet_text(root.path(), "# ratchet\n4\n5\n");
        seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(4));
        let err = lint_no_deprecated(root.path())
            .expect_err("two data lines in the ratchet file must fail");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
        assert!(err.contains("must contain one integer line"), "{err}");

        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet_text(root.path(), "# ratchet\n4\nlowered by hand\n");
        seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(4));
        let err = lint_no_deprecated(root.path())
            .expect_err("two data lines in the ratchet file must fail");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
        assert!(err.contains("must contain one integer line"), "{err}");
    }

    /// A `cfg_attr` whose condition is a boolean literal still suppresses
    /// `deprecated`, so an unmarked one is a violation.
    #[test]
    fn cfg_attr_boolean_condition_is_flagged() {
        let src = "#[cfg_attr(true, allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a boolean condition does not hide a suppression: {v:?}"
        );
        assert_eq!(v[0].line, 1, "attribute is on line 1: {v:?}");
    }

    /// A marked `cfg_attr` whose condition is a boolean literal passes and
    /// counts as one marked suppression.
    #[test]
    fn cfg_attr_boolean_condition_counts_when_marked() {
        let src =
            "// allow-deprecated: legacy\n#[cfg_attr(false, allow(deprecated))]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marked boolean-condition suppression passes: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "a marked boolean-condition suppression counts: marked {marked}"
        );
    }

    /// A marker that directly follows a block comment on the same line is a
    /// marker: the shared scanner must not skip past it.
    #[test]
    fn marker_after_block_comment_is_a_marker() {
        let src = "#[allow(deprecated)] /*x*/// allow-deprecated: real\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marker directly after a block comment is a marker: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "the marker after a block comment counts: marked {marked}"
        );
    }

    /// A `cfg_attr` whose condition is a boolean literal still declares
    /// `deprecated`. A declaration carries no remedy text.
    #[test]
    fn cfg_attr_boolean_condition_declaration_is_flagged() {
        let src = "#[cfg_attr(true, deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a boolean condition does not hide a declaration: {v:?}"
        );
        assert_eq!(v[0].line, 1, "attribute is on line 1: {v:?}");
        assert!(
            !v[0].snippet.contains("needs //"),
            "a declaration carries no remedy: {:?}",
            v[0].snippet
        );
    }

    /// A raw identifier spelling does not hide a suppression: both
    /// `allow(r#deprecated)` and `r#allow(deprecated)` are flagged.
    #[test]
    fn raw_identifier_suppressions_are_flagged() {
        let src = "#[allow(r#deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a raw identifier does not hide a suppression: {v:?}"
        );
        assert_eq!(v[0].line, 1, "suppression is on line 1: {v:?}");

        let src = "#[r#allow(deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a raw identifier does not hide a suppression: {v:?}"
        );
        assert_eq!(v[0].line, 1, "suppression is on line 1: {v:?}");
    }

    /// A raw identifier spelling does not hide a declaration.
    #[test]
    fn raw_identifier_declaration_is_flagged() {
        let src = "#[r#deprecated]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a raw identifier does not hide a declaration: {v:?}"
        );
        assert_eq!(v[0].snippet, "#[r#deprecated]");
    }

    /// A marked raw identifier suppression passes and counts as one.
    #[test]
    fn raw_identifier_suppression_counts_when_marked() {
        let src = "// allow-deprecated: legacy\n#[r#expect(deprecated)]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marked raw identifier suppression passes: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "a marked raw identifier suppression counts: marked {marked}"
        );
    }

    /// A `cfg_attr` nested in a `cfg_attr` payload follows the same rules: a
    /// suppression is flagged, a declaration is flagged, and both count when
    /// marked.
    #[test]
    fn nested_cfg_attr_forms_follow_the_same_rules() {
        let src = "#[cfg_attr(all(), cfg_attr(all(), allow(deprecated)))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a nested cfg_attr does not hide a suppression: {v:?}"
        );
        assert_eq!(v[0].line, 1, "suppression is on line 1: {v:?}");

        let src = "#[cfg_attr(all(), cfg_attr(all(), deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a nested cfg_attr does not hide a declaration: {v:?}"
        );
        assert_eq!(
            v[0].snippet,
            "#[cfg_attr(all(), cfg_attr(all(), deprecated))]"
        );

        let src = "// allow-deprecated: legacy\n#[cfg_attr(all(), cfg_attr(all(), allow(deprecated)))]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marked nested cfg_attr suppression passes: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "a marked nested cfg_attr suppression counts: marked {marked}"
        );
    }

    /// An attribute that a macro body spells is out of scope: `syn` leaves
    /// macro bodies opaque (bd rc-12g39).
    #[test]
    fn macro_body_attribute_is_out_of_scope() {
        let src = "macro_rules! helper {\n    () => {\n        #[allow(deprecated)]\n        pub fn extra() {}\n    };\n}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a macro body is out of scope (bd rc-12g39): {v:?}"
        );
        assert_eq!(
            marked, 0,
            "a macro body adds no marked suppression: marked {marked}"
        );
    }

    /// A comma inside angle brackets does not split a `cfg_attr` payload
    /// segment, so a sibling suppression or declaration still counts.
    #[test]
    fn cfg_attr_payload_with_angle_bracket_commas_follows_the_same_rules() {
        let src = "#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a payload segment with a comma inside angle brackets does not hide a suppression: {v:?}"
        );

        let src = "#[cfg_attr(any(), doc = f::<u8, u16>(), allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a suppression after such a segment is flagged: {v:?}"
        );

        let src = "// allow-deprecated: legacy\n#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marked suppression in such a payload passes: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "a marked suppression in such a payload counts: marked {marked}"
        );

        let src = "#[cfg_attr(any(), deprecated, doc = f::<u8, u16>())]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a declaration in such a payload is flagged: {v:?}"
        );
        assert_eq!(
            v[0].snippet,
            "#[cfg_attr(any(), deprecated, doc = f::<u8, u16>())]"
        );
    }

    /// The `cfg_attr` payload is parsed by `syn`, so a turbofish or a
    /// comparison inside a payload item is not a separator and a sibling
    /// suppression or declaration still counts.
    #[test]
    fn cfg_attr_payload_uses_the_syn_parser() {
        let src = "#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a turbofish inside a payload item is not a separator: {v:?}"
        );

        let src = "#[cfg_attr(any(), doc = 1 < 2, allow(deprecated))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a comparison inside a payload item is not a separator: {v:?}"
        );
        assert_eq!(v[0].line, 1, "the attribute is on line 1: {v:?}");

        let src = "// allow-deprecated: legacy\n#[cfg_attr(any(), doc = 1 < 2, allow(deprecated))]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marked suppression after a comparison passes: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "a marked suppression after a comparison counts: marked {marked}"
        );

        let src = "#[cfg_attr(any(), doc = 1 < 2, deprecated)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a declaration after a comparison is flagged: {v:?}"
        );
        assert_eq!(
            v[0].snippet, "#[cfg_attr(any(), doc = 1 < 2, deprecated)]",
            "the declaration names the attribute: {v:?}"
        );
    }

    /// A `cfg_attr` payload that does not parse is a violation, because the
    /// lint cannot check the attribute it carries.
    #[test]
    fn unparsable_cfg_attr_payload_is_a_violation() {
        let src = "#[cfg_attr(any(), allow(deprecated) junk)]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a cfg_attr payload that does not parse is a violation: {v:?}"
        );
        assert_eq!(v[0].line, 1, "the attribute is on line 1: {v:?}");
        assert!(
            v[0].snippet.contains("does not parse"),
            "the snippet names the cause: {:?}",
            v[0].snippet
        );

        let src =
            "#[cfg_attr(all(), cfg_attr(any(), doc = 1 2, allow(deprecated)))]\npub fn a() {}\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a cfg_attr payload that does not parse is a violation: {v:?}"
        );
        assert_eq!(v[0].line, 1, "the attribute is on line 1: {v:?}");
        assert!(
            v[0].snippet.contains("does not parse"),
            "the snippet names the cause: {:?}",
            v[0].snippet
        );
    }

    /// A leading byte-order mark is not part of the first line's code, so a
    /// marker on that line still marks the suppression below it.
    #[test]
    fn marker_after_a_leading_bom_is_a_marker() {
        let src =
            "\u{feff}// allow-deprecated: external API\n#[allow(deprecated)]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a leading byte-order mark does not hide a marker: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "the marker after a byte-order mark counts: marked {marked}"
        );
    }

    /// A shebang line is not Rust code, so the scanner state after it stays
    /// `Normal` and a marker on the next line is found.
    #[test]
    fn marker_after_a_shebang_is_a_marker() {
        let src = "#!/usr/bin/env -S 'rust-script'\n// allow-deprecated: external API\n#[allow(deprecated)]\npub fn a() {}\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(v.is_empty(), "a shebang line does not hide a marker: {v:?}");
        assert_eq!(
            marked, 1,
            "the marker after a shebang counts: marked {marked}"
        );
    }

    /// An attribute in front of an item that `syn` keeps as tokens (a
    /// `Verbatim` variant) is checked: an unmarked suppression is flagged, a
    /// marked one passes and counts, and a declaration is flagged.
    #[test]
    fn attribute_on_an_item_kept_as_tokens_is_flagged() {
        let src = "#[allow(deprecated)]\npub use {::std::sync::ONCE_INIT};\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "an attribute on an item that syn keeps as tokens is flagged: {v:?}"
        );
        assert_eq!(v[0].line, 1, "the attribute is on line 1: {v:?}");

        let src = "// allow-deprecated: legacy\n#[allow(deprecated)]\npub use {::std::sync::ONCE_INIT};\n";
        let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");
        assert!(
            v.is_empty(),
            "a marked attribute on such an item passes: {v:?}"
        );
        assert_eq!(
            marked, 1,
            "a marked attribute on such an item counts: marked {marked}"
        );

        let src = "#[deprecated]\npub use {::std::sync::ONCE_INIT};\n";
        let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
        assert_eq!(
            v.len(),
            1,
            "a declaration on an item that syn keeps as tokens is flagged: {v:?}"
        );
        assert_eq!(v[0].snippet, "#[deprecated]");
    }

    /// A fifth unmarked suppression on an item that `syn` keeps as tokens is
    /// reported as a per-site violation, before the ratchet of 4 is read.
    #[test]
    fn fifth_unmarked_suppression_on_such_an_item_fails() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 4);
        seed_source(
            root.path(),
            "crates/x/src/a.rs",
            &format!(
                "{}#[allow(deprecated)]\npub use {{::std::sync::ONCE_INIT}};\n",
                marked_suppressions(4)
            ),
        );
        let v =
            lint_no_deprecated(root.path()).expect("per-site violations come before the ratchet");
        assert_eq!(v.len(), 1, "the fifth suppression is reported: {v:?}");
        assert_eq!(v[0].line, 13, "the fifth suppression is on line 13: {v:?}");
    }

    /// The walk covers every integration root: `crates/`, `bridges/`,
    /// `scripts/`, `examples/`, `benchmarks/`, and `fuzz/`. Reproduce-first:
    /// an unmarked suppression under `examples/` must be reported.
    #[test]
    fn walk_covers_scripts_examples_benchmarks_and_fuzz() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_source(root.path(), "crates/x/src/lib.rs", "pub fn seed() {}\n");
        seed_source(
            root.path(),
            "examples/a.rs",
            "#[allow(deprecated)]\npub fn a() {}\n",
        );
        seed_ratchet(root.path(), 0);
        let v = lint_no_deprecated(root.path()).expect("examples/ must be walked");
        assert_eq!(
            v.len(),
            1,
            "an unmarked suppression under examples/ is reported: {v:?}"
        );
        assert!(
            v[0].file.contains("examples/"),
            "the violation names examples/: {v:?}"
        );

        seed_source(
            root.path(),
            "examples/a.rs",
            "// allow-deprecated: seeded site 0\n#[allow(deprecated)]\npub fn a() {}\n",
        );
        seed_source(root.path(), "crates/x/src/m.rs", &marked_suppressions(1));
        seed_source(root.path(), "bridges/g/src/f.rs", &marked_suppressions(1));
        seed_source(root.path(), "scripts/b.rs", &marked_suppressions(1));
        seed_source(root.path(), "benchmarks/d.rs", &marked_suppressions(1));
        seed_source(root.path(), "fuzz/e.rs", &marked_suppressions(1));
        seed_ratchet(root.path(), 6);
        let v = lint_no_deprecated(root.path())
            .expect("six marked suppressions at ratchet 6 must pass");
        assert!(
            v.is_empty(),
            "one marked suppression in each of the six roots: {v:?}"
        );
    }

    /// An unmarked suppression under `scripts/` is flagged with the marker
    /// remedy, even when `crates/` is absent.
    #[test]
    fn suppressed_deprecation_outside_crates_is_flagged() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 0);
        seed_source(
            root.path(),
            "scripts/tool.rs",
            "#[allow(deprecated)]\npub fn t() {}\n",
        );
        let v = lint_no_deprecated(root.path()).expect("scripts/ must be walked");
        assert_eq!(
            v.len(),
            1,
            "the unmarked suppression under scripts/ is reported: {v:?}"
        );
        assert!(
            v[0].file.contains("scripts/"),
            "the violation names scripts/: {v:?}"
        );
        assert_eq!(v[0].line, 1, "the attribute is on line 1: {v:?}");
        assert!(
            v[0].snippet.contains("// allow-deprecated: <reason>"),
            "the snippet shows the marker format: {:?}",
            v[0].snippet
        );
    }

    /// A `deprecated` declaration under `scripts/` is flagged without the
    /// marker remedy, even when `crates/` is absent.
    #[test]
    fn declared_deprecation_outside_crates_is_flagged() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 0);
        seed_source(
            root.path(),
            "scripts/old.rs",
            "#[deprecated]\npub fn o() {}\n",
        );
        let v = lint_no_deprecated(root.path()).expect("scripts/ must be walked");
        assert_eq!(
            v.len(),
            1,
            "the declaration under scripts/ is reported: {v:?}"
        );
        assert!(
            v[0].file.contains("scripts/"),
            "the violation names scripts/: {v:?}"
        );
        assert!(
            !v[0].snippet.contains("needs //"),
            "a declaration carries no remedy: {:?}",
            v[0].snippet
        );
    }

    /// This file's own fixtures must not trip the lint: attribute shapes in
    /// string literals and `deprecated` prose in doc comments are not
    /// attributes.
    #[test]
    fn lint_own_test_fixtures_do_not_self_flag() {
        let src = include_str!("lint_no_deprecated.rs");
        let v = lint_no_deprecated_src(src, "scripts/xtask/src/lint_no_deprecated.rs")
            .expect("this file must parse");
        assert!(v.is_empty(), "this file must not flag itself: {v:?}");
    }

    /// The ratchet counts marked suppressions across every integration root,
    /// and the exact-count comparison names the across-roots total on both
    /// the above-value and the stale side.
    #[test]
    fn ratchet_counts_suppressions_across_all_roots() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(1));
        seed_source(root.path(), "fuzz/e.rs", &marked_suppressions(1));
        seed_ratchet(root.path(), 2);
        let v = lint_no_deprecated(root.path())
            .expect("two marked suppressions across two roots at ratchet 2 must pass");
        assert!(v.is_empty(), "the count spans crates/ and fuzz/: {v:?}");

        seed_ratchet(root.path(), 1);
        let err = lint_no_deprecated(root.path())
            .expect_err("two marked suppressions over ratchet 1 must fail");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
        assert!(
            err.contains("suppressions: 2; ratchet value: 1"),
            "the count spans both roots: {err}"
        );
        assert!(
            !err.contains("Stale ratchet"),
            "above the value is not stale: {err}"
        );

        seed_ratchet(root.path(), 3);
        let err = lint_no_deprecated(root.path())
            .expect_err("two marked suppressions under ratchet 3 must fail as stale");
        assert!(
            err.contains(RATCHET_FILE),
            "error must name the ratchet file: {err}"
        );
        assert!(
            err.contains("suppressions: 2; ratchet value: 3"),
            "the count spans both roots: {err}"
        );
        assert!(
            err.contains("Stale ratchet"),
            "under the value is stale: {err}"
        );
    }

    /// A missing root directory is not an error: the walk skips roots that do
    /// not exist instead of failing the whole lint.
    #[test]
    fn missing_root_directory_is_not_an_error() {
        let root = tempfile::tempdir().expect("temporary dir");
        seed_ratchet(root.path(), 0);
        seed_source(root.path(), "crates/x/src/a.rs", "pub fn a() {}\n");
        let v = lint_no_deprecated(root.path())
            .expect("absent bridges/ and fuzz/ must not fail the walk");
        assert!(v.is_empty(), "absent roots add no violation: {v:?}");
    }
}
