//! Lint every relative Markdown link under `docs/src`.
//!
//! The `adr/<NNNN>-*.md` publish rule mirrors `mdbook-adrs.py`: only
//! `^\d{4}-.*\.md$` files under `docs/adr/` are copied into the book, so a
//! link to any other `docs/adr/` file is dangling. The anchor algorithm is
//! the mdBook 0.5.2 heading-id slug.
//!
//! Fenced code blocks, inline code spans, and HTML comments are masked to
//! spaces before link extraction so example links are not linted. All masks
//! are byte-for-byte length-preserving: every `\n` is preserved and a `\r`
//! is blanked like any other byte, so line numbers and byte offsets stay
//! accurate.

use crate::Violation;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use walkdir::WalkDir;

/// Hoisted inline-link regex. Captures the target in group 2.
static LINK_RE: OnceLock<Regex> = OnceLock::new();

/// Hoisted inline-code-span regex.
static INLINE_CODE_RE: OnceLock<Regex> = OnceLock::new();

/// Hoisted ATX-heading regex. Captures the heading text in group 2.
static HEADING_RE: OnceLock<Regex> = OnceLock::new();

/// Hoisted inline-link/image regex used while slugging heading text.
static HEADING_LINK_RE: OnceLock<Regex> = OnceLock::new();

/// Hoisted HTML-tag regex used while slugging heading text.
static HEADING_TAG_RE: OnceLock<Regex> = OnceLock::new();

/// Hoisted smart-punctuation regexes: a run of two or more dashes, and `...`.
static DASH_RUN_RE: OnceLock<Regex> = OnceLock::new();
static ELLIPSIS_RE: OnceLock<Regex> = OnceLock::new();

/// Hoisted HTML-comment regex (multi-line comments included).
static HTML_COMMENT_RE: OnceLock<Regex> = OnceLock::new();

fn link_re() -> &'static Regex {
    LINK_RE.get_or_init(|| Regex::new(r"\[([^\]]*)\]\(([^)\s]+)\)").expect("link regex compiles")) // allow-unwrap
}

fn inline_code_re() -> &'static Regex {
    INLINE_CODE_RE.get_or_init(|| Regex::new(r"`[^`\n]*`").expect("inline code regex compiles")) // allow-unwrap
}

fn heading_re() -> &'static Regex {
    HEADING_RE.get_or_init(|| {
        Regex::new(r"(?m)^ {0,3}(#{1,6})[ \t]+(.*?)[ \t]*$").expect("heading regex compiles") // allow-unwrap
    })
}

fn heading_link_re() -> &'static Regex {
    HEADING_LINK_RE.get_or_init(|| {
        Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").expect("heading link regex compiles") // allow-unwrap
    })
}

fn heading_tag_re() -> &'static Regex {
    HEADING_TAG_RE.get_or_init(|| Regex::new(r"<[^>]+>").expect("heading tag regex compiles")) // allow-unwrap
}

fn dash_run_re() -> &'static Regex {
    DASH_RUN_RE.get_or_init(|| Regex::new(r"-{2,}").expect("dash regex compiles")) // allow-unwrap
}

fn ellipsis_re() -> &'static Regex {
    ELLIPSIS_RE.get_or_init(|| Regex::new(r"\.\.\.").expect("ellipsis regex compiles")) // allow-unwrap
}

fn html_comment_re() -> &'static Regex {
    HTML_COMMENT_RE.get_or_init(|| {
        Regex::new(r"(?s)<!--.*?-->").expect("html comment regex compiles") // allow-unwrap
    })
}

/// Byte ranges of HTML comments in `content`.
fn html_comment_ranges(content: &str) -> Vec<(usize, usize)> {
    html_comment_re()
        .find_iter(content)
        .map(|m| (m.start(), m.end()))
        .collect()
}

/// Blank every byte in `ranges` except `\n`, preserving byte offsets and
/// line terminators.
fn blank_ranges(content: &str, ranges: &[(usize, usize)]) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(content.len());
    let mut last = 0usize;
    for &(start, end) in ranges {
        out.extend_from_slice(&content.as_bytes()[last..start]);
        for byte in &content.as_bytes()[start..end] {
            out.push(if *byte == b'\n' { b'\n' } else { b' ' });
        }
        last = end;
    }
    out.extend_from_slice(&content.as_bytes()[last..]);
    String::from_utf8(out).expect("masking preserves utf8") // allow-unwrap
}

/// Build heading source text with HTML comments blanked but inline code
/// kept. Comments are located on an inline-code-masked copy (so a prose
/// `` `<!--` `` span cannot open a comment), then those byte ranges are
/// applied to the fence-masked text.
fn comment_free_heading_source(content: &str) -> String {
    let fence_masked = mask_fenced_blocks(content);
    let ranges = html_comment_ranges(&mask_inline_code(&fence_masked));
    blank_ranges(&fence_masked, &ranges)
}

/// Collect the heading ids mdBook would generate for `markdown`.
///
/// Fenced code blocks are masked first; inline code is kept, so a heading
/// such as ``## The `redis:` del action`` slugs from its code-span text.
/// Callers blank real HTML comments before calling
/// (`comment_free_heading_source`); inline code stays visible there too.
/// Duplicate ids get `-1`, `-2`, … suffixes in document order; the first
/// occurrence keeps the bare slug.
fn heading_ids(markdown: &str) -> BTreeSet<String> {
    let masked = mask_fenced_blocks(markdown);
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for cap in heading_re().captures_iter(&masked) {
        let Some(text) = cap.get(2) else {
            continue;
        };
        let base = slugify_heading(strip_closing_hashes(text.as_str()));
        let id = match seen.get_mut(&base) {
            Some(next) => {
                let id = format!("{base}-{next}");
                *next += 1;
                id
            }
            None => {
                seen.insert(base.clone(), 1);
                base
            }
        };
        ids.insert(id);
    }
    ids
}

/// Strip a CommonMark ATX closing sequence from heading text: a trailing
/// `[ \t]+#+`, or the whole text when it is only hashes. Hashes with no
/// separating whitespace are content and stay (`Foo###`).
fn strip_closing_hashes(text: &str) -> &str {
    let without_hashes = text.trim_end_matches('#');
    if without_hashes.is_empty() {
        return "";
    }
    if without_hashes.len() == text.len() {
        return text;
    }
    let head = without_hashes.trim_end_matches([' ', '\t']);
    if head.len() == without_hashes.len() {
        return text;
    }
    head
}

/// Slug a heading the way mdBook 0.5.2 does.
///
/// Inline links/images keep their text, HTML tags are dropped, `--`+ and
/// `...` become em dash/ellipsis (which the character filter then drops),
/// the text is lowercased, and only Unicode alphanumerics, `-`, and `_`
/// survive; each whitespace character becomes `-`. Leading and trailing
/// dashes are kept, matching mdBook.
fn slugify_heading(text: &str) -> String {
    let text = heading_link_re().replace_all(text, "$1");
    let text = heading_tag_re().replace_all(&text, "");
    let text = dash_run_re().replace_all(&text, "\u{2014}");
    let text = ellipsis_re().replace_all(&text, "\u{2026}");
    let mut out = String::with_capacity(text.len());
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('-');
        }
    }
    out
}

/// Return the ids an anchor on `book_path` is checked against, or `None`
/// when the target is not checked (non-Markdown or unreadable).
fn anchor_ids(book_path: &str, resolved: &Path) -> Option<BTreeSet<String>> {
    if book_path == "adr/index.md" {
        return Some(BTreeSet::from(
            ["architecture-decision-records".to_string()],
        ));
    }
    if !book_path.ends_with(".md") {
        return None;
    }
    std::fs::read_to_string(resolved)
        .ok()
        .map(|text| heading_ids(&comment_free_heading_source(&text)))
}

/// Aggregate result of a `docs/src` link scan.
pub(crate) struct Report {
    pub pages: usize,
    pub links: usize,
    pub violations: Vec<crate::Violation>,
}

/// Scan every `.md` page under `workspace_root/docs/src`.
pub(crate) fn lint_doc_links(workspace_root: &Path) -> Result<Report, String> {
    let src = workspace_root.join("docs/src");
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in
        crate::walk::propagate_walk_errors(&src, WalkDir::new(&src).follow_links(false).into_iter())
    {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type().is_file() && path.extension().and_then(|e| e.to_str()) == Some("md") {
            files.push(path.to_path_buf());
        }
    }
    files.sort();

    let mut pages = 0usize;
    let mut links = 0usize;
    let mut violations: Vec<Violation> = Vec::new();

    for path in &files {
        pages += 1;
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let fence_masked = mask_fenced_blocks(&content);
        let link_base = mask_inline_code(&fence_masked);
        let comment_ranges = html_comment_ranges(&link_base);
        let masked = blank_ranges(&link_base, &comment_ranges);
        let heading_source = blank_ranges(&fence_masked, &comment_ranges);
        let rel = path
            .strip_prefix(&src)
            .map_err(|e| format!("cannot relativize {}: {e}", path.display()))?;
        let page_path = rel.to_string_lossy().replace('\\', "/");
        let page_dir = page_path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        let file_label = format!("docs/src/{page_path}");
        let page_ids = heading_ids(&heading_source);

        for cap in link_re().captures_iter(&masked) {
            let Some(whole_match) = cap.get(0) else {
                continue;
            };
            let Some(target_match) = cap.get(2) else {
                continue;
            };
            let target = target_match.as_str();
            if has_scheme(target) || target.starts_with('/') {
                continue;
            }
            let (path_part, anchor) = match target.split_once('#') {
                Some((path, anchor)) => (path, Some(anchor)),
                None => (target, None),
            };
            let line = 1 + masked[..whole_match.start()].matches('\n').count();
            if path_part.is_empty() {
                if let Some(anchor) = anchor
                    && !page_ids.contains(anchor)
                {
                    violations.push(Violation {
                        file: file_label.clone(),
                        line,
                        snippet: format!("missing-anchor: {target}"),
                    });
                }
                continue;
            }
            links += 1;

            match resolve_book_path(page_dir, path_part) {
                None => violations.push(Violation {
                    file: file_label.clone(),
                    line,
                    snippet: format!("escapes-book: {target}"),
                }),
                Some(book_path) => match resolve_target(workspace_root, &book_path) {
                    None => violations.push(Violation {
                        file: file_label.clone(),
                        line,
                        snippet: format!("missing-file: {target}"),
                    }),
                    Some(resolved) => {
                        if let Some(anchor) = anchor
                            && let Some(ids) = anchor_ids(&book_path, &resolved)
                            && !ids.contains(anchor)
                        {
                            violations.push(Violation {
                                file: file_label.clone(),
                                line,
                                snippet: format!("missing-anchor: {target}"),
                            });
                        }
                    }
                },
            }
        }
    }

    Ok(Report {
        pages,
        links,
        violations,
    })
}

/// True when `target` begins with a URI scheme (`^[A-Za-z][A-Za-z0-9+.-]*:`).
fn has_scheme(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// Resolve `path_part` against the page's directory inside the book.
/// Returns `None` when `..` would climb above the book root.
fn resolve_book_path(page_dir: &str, path_part: &str) -> Option<String> {
    let mut stack: Vec<&str> = Vec::new();
    for segment in page_dir.split('/').chain(path_part.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    Some(stack.join("/"))
}

/// Map a book-relative path to a file on disk. `adr/index.md` is virtual
/// (the mdBook preprocessor generates it); other `adr/` paths must match
/// the `^\d{4}-.*\.md$` publish rule AND exist on disk.
fn resolve_target(workspace_root: &Path, book_path: &str) -> Option<PathBuf> {
    if book_path == "adr/index.md" {
        return Some(workspace_root.join("docs/adr/index.md"));
    }
    if let Some(rest) = book_path.strip_prefix("adr/") {
        if !is_publishable_adr(rest) {
            return None;
        }
        let candidate = workspace_root.join("docs/adr").join(rest);
        return candidate.is_file().then_some(candidate);
    }
    let candidate = workspace_root.join("docs/src").join(book_path);
    candidate.is_file().then_some(candidate)
}

/// True for the `^\d{4}-.*\.md$` ADR file names `mdbook-adrs.py` publishes.
/// Only the top level of `docs/adr/` is listed by the preprocessor, so
/// nested names are rejected.
fn is_publishable_adr(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 8
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && name.ends_with(".md")
        && !name.contains('/')
}

/// Blank fenced code blocks, preserving byte offsets and line terminators.
/// Opener and closer lines are blanked along with the fenced content.
fn mask_fenced_blocks(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut fence: Option<(char, usize)> = None;
    for line in content.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        match fence {
            None => match fence_opener(body) {
                Some(open) => {
                    fence = Some(open);
                    push_blanked(&mut out, line);
                }
                None => out.push_str(line),
            },
            Some((marker, min_len)) => {
                if fence_closer(body, marker, min_len) {
                    fence = None;
                }
                push_blanked(&mut out, line);
            }
        }
    }
    out
}

/// Append `line` with every byte except `\n` replaced by a space, so the
/// output keeps the input's byte length. Every `\n` is preserved; a `\r`
/// is blanked like any other byte.
fn push_blanked(out: &mut String, line: &str) {
    for byte in line.bytes() {
        out.push(if byte == b'\n' { '\n' } else { ' ' });
    }
}

/// Recognize a fence opener: 0–3 leading spaces, then a run of at least
/// three backticks or tildes. The rest of the line is the info string.
fn fence_opener(line: &str) -> Option<(char, usize)> {
    let (spaces, rest) = split_leading_spaces(line);
    if spaces > 3 {
        return None;
    }
    let marker = rest.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let run = rest.chars().take_while(|c| *c == marker).count();
    (run >= 3).then_some((marker, run))
}

/// Recognize a fence closer: 0–3 leading spaces, the same marker, a run at
/// least as long as the opener's, and only trailing whitespace after it.
fn fence_closer(line: &str, marker: char, min_len: usize) -> bool {
    let (spaces, rest) = split_leading_spaces(line);
    if spaces > 3 {
        return false;
    }
    let run = rest.chars().take_while(|c| *c == marker).count();
    run >= min_len && rest[run..].trim().is_empty()
}

/// Split `line` into its leading-space count and the remainder.
fn split_leading_spaces(line: &str) -> (usize, &str) {
    let trimmed = line.trim_start_matches(' ');
    (line.len() - trimmed.len(), trimmed)
}

/// Blank inline code spans, preserving byte offsets and newlines.
fn mask_inline_code(content: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(content.len());
    let mut last = 0usize;
    for m in inline_code_re().find_iter(content) {
        out.extend_from_slice(&content.as_bytes()[last..m.start()]);
        out.extend(std::iter::repeat_n(b' ', m.end() - m.start()));
        last = m.end();
    }
    out.extend_from_slice(&content.as_bytes()[last..]);
    String::from_utf8(out).expect("masking preserves utf8") // allow-unwrap
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a temp repo from `(repo_relative_path, content)` pairs.
    fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::Builder::new()
            .prefix("xtask-doc-links-test-")
            .tempdir()
            .expect("tempdir");
        for (rel_path, content) in files {
            let full = dir.path().join(rel_path);
            std::fs::create_dir_all(full.parent().expect("fixture has a parent")).expect("mkdirs");
            std::fs::write(&full, content).expect("write fixture");
        }
        dir
    }

    #[test]
    fn missing_target_file_is_a_violation() {
        let dir = workspace(&[
            (
                "docs/src/index.md",
                "# Index\n\n[x](missing.md)\n[y](adr/IMPORTANT-FINDINGS-SUMMARY.md)\n",
            ),
            (
                "docs/adr/IMPORTANT-FINDINGS-SUMMARY.md",
                "# Not published\n",
            ),
        ]);

        let report = lint_doc_links(dir.path()).expect("lint runs");

        assert_eq!(
            report.violations.len(),
            2,
            "expected two missing-file violations, got: {:?}",
            report.violations
        );
        let first = &report.violations[0];
        assert_eq!(first.line, 3);
        assert_eq!(first.file, "docs/src/index.md");
        assert_eq!(first.snippet, "missing-file: missing.md");
        let second = &report.violations[1];
        assert_eq!(second.line, 4);
        assert_eq!(
            second.snippet,
            "missing-file: adr/IMPORTANT-FINDINGS-SUMMARY.md"
        );
    }

    #[test]
    fn summary_entry_pointing_nowhere_is_a_violation() {
        let dir = workspace(&[(
            "docs/src/SUMMARY.md",
            "# Summary\n\n- [Missing](missing.md)\n",
        )]);

        let report = lint_doc_links(dir.path()).expect("lint runs");

        assert_eq!(
            report.violations.len(),
            1,
            "expected one violation, got: {:?}",
            report.violations
        );
        let v = &report.violations[0];
        assert_eq!(v.file, "docs/src/SUMMARY.md");
        assert_eq!(v.line, 3);
        assert!(
            v.snippet.contains("missing.md"),
            "snippet must name the missing target: {:?}",
            v.snippet
        );
    }

    #[test]
    fn relative_path_escaping_docs_src_is_a_violation() {
        let dir = workspace(&[
            (
                "docs/src/index.md",
                "# Index\n\n[x](../adr/0001-example.md)\n",
            ),
            ("docs/adr/0001-example.md", "# ADR\n"),
        ]);

        let report = lint_doc_links(dir.path()).expect("lint runs");

        assert_eq!(
            report.violations.len(),
            1,
            "expected one escape violation, got: {:?}",
            report.violations
        );
        let v = &report.violations[0];
        assert_eq!(v.line, 3);
        assert_eq!(v.snippet, "escapes-book: ../adr/0001-example.md");
    }

    #[test]
    fn missing_anchor_is_a_violation() {
        let dir = workspace(&[
            (
                "docs/src/index.md",
                "# Index\n\n[x](other.md#removed)\n[h](adr/index.md#nope)\n[a](adr/0001-example.md#nope)\n",
            ),
            ("docs/src/other.md", "# Other\n\n## Present\n"),
            ("docs/adr/0001-example.md", "# ADR\n\n## Decision\n"),
        ]);

        let report = lint_doc_links(dir.path()).expect("lint runs");

        assert_eq!(
            report.violations.len(),
            3,
            "expected three missing-anchor violations, got: {:?}",
            report.violations
        );
        assert_eq!(
            report.violations[0].snippet,
            "missing-anchor: other.md#removed"
        );
        assert_eq!(
            report.violations[1].snippet,
            "missing-anchor: adr/index.md#nope"
        );
        assert_eq!(
            report.violations[2].snippet,
            "missing-anchor: adr/0001-example.md#nope"
        );
        let v = &report.violations[0];
        assert_eq!(v.file, "docs/src/index.md");
        assert_eq!(v.line, 3);
    }

    #[test]
    fn inline_code_comment_opener_does_not_hide_links() {
        let dir = workspace(&[(
            "docs/src/index.md",
            "Use `<!--` to open.\n\n[y](gone3.md)\n\n<!-- c -->\n",
        )]);

        let report = lint_doc_links(dir.path()).expect("lint runs");

        assert_eq!(
            report.violations.len(),
            1,
            "expected the inline-code comment opener not to hide the link, got: {:?}",
            report.violations
        );
        assert_eq!(report.violations[0].snippet, "missing-file: gone3.md");
    }

    #[test]
    fn valid_relative_links_and_anchors_pass() {
        let dir = workspace(&[
            (
                "docs/src/index.md",
                "# Index\n\n[a](other.md)\n[b](./other.md)\n[c](other.md#the-redis-del-action)\n[d](sub/page.md)\n[e](#same-page)\n[f](adr/0001-example.md)\n[i](adr/index.md#architecture-decision-records)\n\n## Same page\n\n## Foo ##\n\n[j](#foo)\n\n<!-- [broken](nope.md) -->\n\n```\n[broken](nope.md)\n```\n\nInline `[broken](nope.md)` is prose.\n",
            ),
            (
                "docs/src/other.md",
                "# Other\n\n## The `redis:` del action\n",
            ),
            (
                "docs/src/sub/page.md",
                "# Sub\n\n## Consumer\n\n## Consumer\n\n[g](../adr/0001-example.md#decision)\n[h](page.md#consumer-1)\n",
            ),
            ("docs/adr/0001-example.md", "# ADR\n\n## Decision\n"),
        ]);

        let report = lint_doc_links(dir.path()).expect("lint runs");

        assert_eq!(report.pages, 3, "three book pages under docs/src");
        assert_eq!(report.links, 8, "path-bearing relative links");
        assert!(
            report.violations.is_empty(),
            "unexpected violations: {:?}",
            report.violations
        );
    }

    #[test]
    fn current_tree_reports_its_real_count() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = root.canonicalize().expect("workspace root resolves");

        let report = lint_doc_links(&root).expect("lint runs");

        assert!(
            report.violations.is_empty(),
            "expected no violations in the real tree, got: {:#?}",
            report.violations
        );
        assert!(
            report.pages >= 154,
            "expected at least 154 book pages, got {}",
            report.pages
        );
        assert!(
            report.links >= 847,
            "expected at least 847 relative links, got {}",
            report.links
        );
    }

    #[test]
    fn slugify_heading_matches_mdbook_probe() {
        assert_eq!(
            slugify_heading("doTry vs route-level error_handler"),
            "dotry-vs-route-level-error_handler"
        );
        assert_eq!(
            slugify_heading("`cache_peek` / stale-on-miss policy"),
            "cache_peek--stale-on-miss-policy"
        );
        assert_eq!(slugify_heading("A & B (C)"), "a--b-c");
        assert_eq!(slugify_heading("a--b"), "ab");
    }
}
