//! Shared literal/comment-aware line scanner for the xtask lints.
//!
//! Extracted from `lint_unwrap_src` (rc-4fs) by rc-drcgf so every
//! line-based lint counts braces by the same rules: a `{` or `}` inside a
//! string literal, char literal, raw string, line comment, or block
//! comment is NOT a brace event. Before this module, `lint_cancel_tokens`
//! counted raw characters, so a `"}"` in a test mod closed the test scope
//! early (spurious sites) and a `// {` comment pinned it open (missed
//! sites).
//!
//! The state persists ACROSS lines and is owned by the caller: pass the
//! same `&mut ScanState` for every line of the file. `StringLit`,
//! `CharLit`, `BlockComment`, and `RawStr` can span lines; `LineComment`
//! ends at the newline (reset inside [`scan_line_events`]).
//!
//! [`scan_line_events`] is the token-level API (braces, identifiers, line
//! comments); [`scan_line`] forwards it and keeps only the brace events.

/// Character-level scan state. Persists across the lines of one file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScanState {
    Normal,
    StringLit,
    CharLit,
    LineComment,
    /// Inside a block comment, with the nesting depth still open.
    BlockComment(usize),
    RawStr(usize),
}

/// A brace seen in normal code context (never inside a literal/comment).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Brace {
    Open,
    Close,
}

/// Token-level event emitted for characters in normal code context.
/// Columns are CHAR indices (matching `UnsafeSite.col` and
/// `LineComment.col` consumers); slicing uses byte offsets internally.
pub enum ScanEvent<'a> {
    /// `{` / `}` at char column `usize`.
    ///
    /// The column keeps the event shape uniform with [`ScanEvent::Ident`] and
    /// [`ScanEvent::LineComment`]; brace consumers only count open/close, so
    /// it is intentionally unread today.
    #[allow(dead_code)]
    Brace(Brace, usize),
    /// An ASCII identifier run (`[A-Za-z_][A-Za-z0-9_]*`) with its start char column.
    Ident(&'a str, usize),
    /// A `//` line comment: char column of the first `/` and the text after `//`.
    LineComment(usize, &'a str),
}

/// Raw-string opener at byte offset `start`: `r` followed by `#`* and `"`.
/// Returns `(hash_count, byte offset after the opening quote)`.
fn raw_opener_at(line: &str, start: usize) -> Option<(usize, usize)> {
    let mut rest = line.get(start..)?.chars();
    if rest.next() != Some('r') {
        return None;
    }
    let mut hashes = 0usize;
    let mut consumed = 1usize;
    loop {
        match rest.next() {
            Some('#') => {
                hashes += 1;
                consumed += 1;
            }
            Some('"') => return Some((hashes, start + consumed + 1)),
            _ => return None,
        }
    }
}

/// Advance `state` over one line, invoking `on_event` for every token in
/// normal code context: `{` / `}` braces, ASCII identifier runs, and `//`
/// line comments. Literal and comment interiors emit nothing. Callers pass
/// their trimmed line, matching the original inline scanners.
///
/// Iteration is by BYTE offset so slices stay on char boundaries, while
/// every emitted column is a CHAR index maintained incrementally alongside
/// the byte cursor: each advance site adds the number of CHARS it consumed
/// (a multi-byte char still counts as ONE char), so a token-dense line stays
/// linear instead of recounting the prefix per event.
pub fn scan_line_events<'a>(
    line: &'a str,
    state: &mut ScanState,
    on_event: &mut impl FnMut(ScanEvent<'a>),
) {
    let mut byte = 0usize;
    // Char column of `byte`. Byte lengths never enter this counter.
    let mut char_col = 0usize;
    while byte < line.len() {
        let Some(ch) = line[byte..].chars().next() else {
            break;
        };
        let next_byte = byte + ch.len_utf8();
        let rest = &line[next_byte..];
        let next = rest.chars().next();

        match *state {
            ScanState::Normal => match ch {
                '{' => {
                    on_event(ScanEvent::Brace(Brace::Open, char_col));
                    byte = next_byte;
                    char_col += 1;
                }
                '}' => {
                    on_event(ScanEvent::Brace(Brace::Close, char_col));
                    byte = next_byte;
                    char_col += 1;
                }
                '/' if next == Some('/') => {
                    on_event(ScanEvent::LineComment(char_col, &line[next_byte + 1..]));
                    *state = ScanState::LineComment;
                    byte = line.len();
                }
                '/' if next == Some('*') => {
                    *state = ScanState::BlockComment(1);
                    byte = next_byte + 1;
                    char_col += 2;
                }
                '"' => {
                    *state = ScanState::StringLit;
                    byte = next_byte;
                    char_col += 1;
                }
                '\'' => {
                    // Distinguish char literal ('a', '\n') from lifetime
                    // ('a, 'static, '_). The identifier test is
                    // Unicode-alphabetic (a near-superset of `XID_Start`;
                    // `char::is_xid_start` is not on stable rustc), not ASCII.
                    let after_next = next.and_then(|c| rest[c.len_utf8()..].chars().next());
                    let is_lifetime = next.map(|c| c.is_alphabetic() || c == '_').unwrap_or(false)
                        && !matches!(after_next, Some('\'') | Some('\\'));
                    if !is_lifetime {
                        *state = ScanState::CharLit;
                    }
                    byte = next_byte;
                    char_col += 1;
                }
                c if c.is_ascii_alphabetic() || c == '_' => {
                    // Identifier run. A raw-string opener inside the run ends
                    // it: `br"..."` / `cr"..."` stay raw strings and emit no
                    // identifier for the run prefix, while `r#unsafe` emits
                    // `r` and `unsafe` so the caller can see the raw ident.
                    let start = byte;
                    let mut end = byte;
                    let mut opener = None;
                    while let Some(run_ch) = line[end..].chars().next() {
                        if run_ch == 'r'
                            && let Some(found) = raw_opener_at(line, end)
                        {
                            opener = Some(found);
                            break;
                        }
                        if end > start
                            && !(run_ch.is_ascii_alphabetic()
                                || run_ch.is_ascii_digit()
                                || run_ch == '_')
                        {
                            break;
                        }
                        end += run_ch.len_utf8();
                    }
                    match opener {
                        Some((hashes, after_quote)) => {
                            *state = ScanState::RawStr(hashes);
                            // `r`, the `#`s and `"` are one-byte chars, so
                            // the byte span is also the char span.
                            char_col += after_quote - byte;
                            byte = after_quote;
                        }
                        None => {
                            on_event(ScanEvent::Ident(&line[start..end], char_col));
                            // The run is ASCII, so bytes consumed == chars.
                            char_col += end - start;
                            byte = end;
                        }
                    }
                }
                _ => {
                    byte = next_byte;
                    char_col += 1;
                }
            },
            ScanState::StringLit => {
                if ch == '\\' {
                    let escaped = rest.chars().next();
                    byte = escaped.map_or(line.len(), |escaped| next_byte + escaped.len_utf8());
                    // `\` plus one escaped char (any byte length) is 2 chars.
                    char_col += if escaped.is_some() { 2 } else { 1 };
                } else {
                    if ch == '"' {
                        *state = ScanState::Normal;
                    }
                    byte = next_byte;
                    char_col += 1;
                }
            }
            ScanState::CharLit => {
                if ch == '\\' {
                    let escaped = rest.chars().next();
                    byte = escaped.map_or(line.len(), |escaped| next_byte + escaped.len_utf8());
                    // `\` plus one escaped char (any byte length) is 2 chars.
                    char_col += if escaped.is_some() { 2 } else { 1 };
                } else {
                    if ch == '\'' {
                        *state = ScanState::Normal;
                    }
                    byte = next_byte;
                    char_col += 1;
                }
            }
            ScanState::LineComment => {
                // Consume remaining chars; state resets at EOL below. No
                // further events, so the char column is not read again.
                byte = line.len();
            }
            ScanState::BlockComment(depth) => {
                if ch == '/' && next == Some('*') {
                    *state = ScanState::BlockComment(depth + 1);
                    byte = next_byte + 1;
                    char_col += 2;
                } else if ch == '*' && next == Some('/') {
                    let remaining = depth - 1;
                    *state = if remaining == 0 {
                        ScanState::Normal
                    } else {
                        ScanState::BlockComment(remaining)
                    };
                    byte = next_byte + 1;
                    char_col += 2;
                } else {
                    byte = next_byte;
                    char_col += 1;
                }
            }
            ScanState::RawStr(n) => {
                if ch == '"' {
                    let mut count = 0usize;
                    let mut after_hashes = next_byte;
                    for hash in rest.chars() {
                        if hash == '#' {
                            count += 1;
                            after_hashes += hash.len_utf8();
                        } else {
                            break;
                        }
                    }
                    if count >= n {
                        *state = ScanState::Normal;
                        byte = after_hashes;
                        // The closing `"` plus the `count` `#`s, all ASCII.
                        char_col += 1 + count;
                    } else {
                        byte = next_byte;
                        char_col += 1;
                    }
                } else {
                    byte = next_byte;
                    char_col += 1;
                }
            }
        }
    }

    // Line comments end at the newline boundary.
    if *state == ScanState::LineComment {
        *state = ScanState::Normal;
    }
}

/// Advance `state` over one line, invoking `on_brace` for every `{` / `}`
/// in normal code context. Forwards [`scan_line_events`] and keeps only the
/// brace events. Callers pass their trimmed line, matching the original
/// inline scanners.
pub fn scan_line(line: &str, state: &mut ScanState, on_brace: &mut impl FnMut(Brace)) {
    scan_line_events(line, state, &mut |event| {
        if let ScanEvent::Brace(brace, _) = event {
            on_brace(brace);
        }
    });
}

/// True for attribute lines that open a test scope: `#[cfg(test)]`,
/// `#[test]`, the attribute-form test markers `#[tokio::test]`, `#[rstest]`,
/// and `#[test_case]` (with or without argument lists — prefix match, so
/// `#[tokio::test(flavor = "multi_thread")]` counts), and
/// `#[cfg(all(...))]` / `#[cfg(any(...))]`
/// conjunctions whose DIRECT predicate list contains `test` (e.g.
/// `#[cfg(all(test, feature = "llm"))]`, used by camel-component-api).
///
/// `#[cfg_attr(<predicate-list>, <payload attrs...>)]` also opens test
/// scope when the predicate list (the first top-level comma segment) has a
/// direct `test` predicate AND a payload attribute is a test-opener: the
/// delimited `test` path (so `testify` payloads are not swept in) or the
/// `tokio::test` / `rstest` / `test_case` prefixes, argument lists
/// included. A derive payload does NOT count:
/// `#[cfg_attr(test, derive(Debug))]` only gates the derive — the item
/// itself still exists in production builds and must stay production
/// scope, so opening scope there would mask real production violations.
///
/// Nested predicates do not count: `#[cfg(not(test))]` compiles its body
/// in non-test builds and stays production scope. `#[test]` keeps its
/// closing bracket so lookalikes such as `#[test_x]` are not swept in;
/// the `#[tokio::test` / `#[test_case` prefixes deliberately over-match
/// hypothetical lookalikes (no such real attributes exist).
pub fn is_test_attr_line(trimmed: &str) -> bool {
    trimmed.starts_with("#[cfg(test)]")
        || trimmed.starts_with("#[test]")
        || trimmed.starts_with("#[tokio::test")
        || trimmed.starts_with("#[rstest")
        || trimmed.starts_with("#[test_case")
        || cfg_conjunction_has_direct_test_predicate(trimmed)
        || cfg_attr_has_test_payload(trimmed)
}

/// `#[cfg(...)]` whose predicate list has a direct top-level `test`
/// predicate: the bare `test` predicate or an `all(...)` / `any(...)`
/// conjunction containing it.
fn cfg_conjunction_has_direct_test_predicate(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("#[cfg(") else {
        return false;
    };
    cfg_predicate_list_has_direct_test(rest)
}

/// `test`, or an `all(...)` / `any(...)` conjunction whose top-level
/// predicate list contains exactly `test`. Nested conjunctions (e.g.
/// `all(test, any(...))`) still count — the `test` predicate is direct;
/// `not(test)` does not.
fn cfg_predicate_list_has_direct_test(pred: &str) -> bool {
    let pred = pred.trim();
    if pred == "test" {
        return true;
    }
    let Some(body) = pred
        .strip_prefix("all(")
        .or_else(|| pred.strip_prefix("any("))
    else {
        return false;
    };
    // The conjunction body runs to its matching close paren; predicates
    // are its top-level comma-separated segments.
    let mut depth = 1usize;
    let mut end = body.len();
    for (i, ch) in body.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    body[..end].split(',').any(|pred| pred.trim() == "test")
}

/// `#[cfg_attr(<predicate-list>, <attr>, <attr>, ...)]` where the
/// predicate list (the FIRST top-level comma segment) has a direct `test`
/// predicate and a payload attr is a test-opener. Payload attrs may carry
/// their own paren argument lists (e.g.
/// `tokio::test(flavor = "multi_thread")`), so the argument list is split
/// at depth-1 commas only.
fn cfg_attr_has_test_payload(trimmed: &str) -> bool {
    let Some(body) = trimmed.strip_prefix("#[cfg_attr(") else {
        return false;
    };
    let mut depth = 1usize;
    let mut segments: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut end = body.len();
    for (i, ch) in body.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            ',' if depth == 1 => {
                segments.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    segments.push(&body[start..end]);
    let Some((predicate_list, payload_attrs)) = segments.split_first() else {
        return false;
    };
    cfg_predicate_list_has_direct_test(predicate_list)
        && payload_attrs
            .iter()
            .any(|attr| payload_attr_is_test_opener(attr))
}

/// True when a `cfg_attr` payload attr is a test-opener, mirroring the
/// canonical set of [`is_test_attr_line`]: the `test` path must be
/// delimited (end of segment or a paren argument list) so `testify` /
/// `test_extra` payloads are not swept in; the marker prefixes match the
/// same deliberate over-match as the plain attribute forms.
fn payload_attr_is_test_opener(attr: &str) -> bool {
    let attr = attr.trim();
    attr == "test"
        || attr.starts_with("test(")
        || attr.starts_with("tokio::test")
        || attr.starts_with("rstest")
        || attr.starts_with("test_case")
}

/// Literal/comment-aware test-scope tracker for the line-based lints
/// (rc-xkx42 extraction): [`scan_line`] brace counting plus the
/// pending-test-attribute handshake, previously duplicated verbatim in
/// `lint_unwrap_src`, `lint_cancel_tokens`, and `lint_log_levels` —
/// rc-xkx42 eliminated those copies and all consumers now share this
/// tracker.
///
/// Feed every line's TRIMMED text to [`TestScopeTracker::line_in_test_scope`]
/// in file order; it answers whether the line is exempt from
/// production-scope checks. All consumers share the canonical attribute
/// set of [`is_test_attr_line`].
pub struct TestScopeTracker {
    scan: ScanState,
    pending_test_attr: bool,
    test_scope_entry_depth: Option<i32>,
    brace_depth: i32,
}

impl Default for TestScopeTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl TestScopeTracker {
    /// Fresh tracker for the start of a file.
    pub fn new() -> Self {
        Self {
            scan: ScanState::Normal,
            pending_test_attr: false,
            test_scope_entry_depth: None,
            brace_depth: 0,
        }
    }

    /// Feed one TRIMMED source line; returns `true` when the line is a
    /// test-scope attribute line, the line that opens the test scope, or a
    /// line inside it — i.e. the caller must skip it for production-scope
    /// checks.
    pub fn line_in_test_scope(&mut self, trimmed: &str) -> bool {
        if self.test_scope_entry_depth.is_none() && is_test_attr_line(trimmed) {
            self.pending_test_attr = true;
        }

        // Captured BEFORE the scan: a line that both opens and closes a
        // test scope (one-liner `fn t() { .. }` under the attribute) is
        // itself inside the scope even though the depth balances out.
        let entering = self.pending_test_attr && self.test_scope_entry_depth.is_none();

        let scan = &mut self.scan;
        let pending = &mut self.pending_test_attr;
        let entry = &mut self.test_scope_entry_depth;
        let depth = &mut self.brace_depth;
        scan_line(trimmed, scan, &mut |brace| match brace {
            Brace::Open => {
                *depth += 1;
                if *pending && entry.is_none() {
                    *entry = Some(*depth - 1);
                    *pending = false;
                }
            }
            Brace::Close => {
                *depth -= 1;
                if let Some(e) = *entry
                    && *depth <= e
                {
                    *entry = None;
                }
            }
        });

        // An attribute on a non-block item (`#[test] fn f();`-style) never
        // opens a scope.
        if self.pending_test_attr && self.test_scope_entry_depth.is_none() && trimmed.contains(';')
        {
            self.pending_test_attr = false;
        }

        self.pending_test_attr || entering || self.test_scope_entry_depth.is_some()
    }

    /// The scanner is in normal code context at end of line. Callers use it
    /// to distinguish a pure comment line from one inside a multi-line
    /// block comment.
    pub fn in_normal_context(&self) -> bool {
        self.scan == ScanState::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run `scan_line` over every line of `src` and collect brace events.
    fn events(src: &str) -> Vec<Brace> {
        let mut state = ScanState::Normal;
        let mut ev = Vec::new();
        for line in src.lines() {
            scan_line(line, &mut state, &mut |b| ev.push(b));
        }
        ev
    }

    /// Run `scan_line` over every line of `src`, returning the brace events
    /// and the state left after the last line.
    fn events_and_final_state(src: &str) -> (Vec<Brace>, ScanState) {
        let mut state = ScanState::Normal;
        let mut ev = Vec::new();
        for line in src.lines() {
            scan_line(line, &mut state, &mut |b| ev.push(b));
        }
        (ev, state)
    }

    #[test]
    fn code_braces_reported_in_order() {
        assert_eq!(
            events("fn a() { if x { } }\n"),
            vec![Brace::Open, Brace::Open, Brace::Close, Brace::Close]
        );
    }

    #[test]
    fn string_literal_braces_ignored() {
        assert_eq!(
            events("fn a() { let s = \"{}\"; }\n"),
            vec![Brace::Open, Brace::Close]
        );
    }

    #[test]
    fn escaped_quote_does_not_end_string() {
        // `\"` inside a string keeps the scanner in StringLit; the brace
        // after it is still literal content.
        assert_eq!(events("let s = \"\\\"{\";\n"), vec![]);
    }

    #[test]
    fn char_literal_braces_ignored() {
        assert_eq!(
            events("fn a() { let c = '{'; }\n"),
            vec![Brace::Open, Brace::Close]
        );
    }

    #[test]
    fn lifetime_is_not_char_literal() {
        // `'a` is a lifetime; without the disambiguation the scanner would
        // enter CharLit and swallow the following real brace.
        assert_eq!(
            events("fn a<'a>(x: &'a str) { }\n"),
            vec![Brace::Open, Brace::Close]
        );
    }

    #[test]
    fn line_comment_braces_ignored() {
        assert_eq!(
            events("fn a() {\n    // } closes nothing\n}\n"),
            vec![Brace::Open, Brace::Close]
        );
    }

    #[test]
    fn block_comment_spans_lines() {
        assert_eq!(
            events("fn a() { /* { }\n still comment */ }\n"),
            vec![Brace::Open, Brace::Close]
        );
    }

    #[test]
    fn nested_block_comment_closes_only_at_the_outer_terminator() {
        // The outer `*/` really closes the comment.
        let (ev1, state1) = events_and_final_state("/* /* inner */ still comment */ {");
        assert_eq!(ev1, vec![Brace::Open], "outer close resumes code: {ev1:?}");
        assert_eq!(state1, ScanState::Normal, "outer close ends comment");

        // The brace after the INNER `*/` is still comment content.
        let (ev2, state2) = events_and_final_state("/* /* inner */ { still comment");
        assert_eq!(ev2, vec![], "brace inside outer comment emits nothing");
        assert!(
            !matches!(state2, ScanState::Normal),
            "outer comment is still open: {state2:?}"
        );
    }

    #[test]
    fn token_after_an_inner_terminator_stays_in_comment_context() {
        let (_ev, line_state) = events_and_final_state("/* outer /* inner */ } // not code");
        assert!(
            !matches!(line_state, ScanState::Normal),
            "inner close does not end the outer comment: {line_state:?}"
        );

        let (ev, state) =
            events_and_final_state("/* outer /* inner */ } // not code\n*/\nfn a() { }");
        assert_eq!(
            ev,
            vec![Brace::Open, Brace::Close],
            "the brace after the inner close is not counted"
        );
        assert_eq!(state, ScanState::Normal, "line-2 close ends the comment");
    }

    #[test]
    fn non_ascii_lifetime_is_not_a_char_literal() {
        // `'αβ` is a lifetime: the following string stays string context and
        // its apostrophe never flips the machine into CharLit.
        let (ev, state) = events_and_final_state("fn f<'αβ>(s: &str) { let s = \"'x';\"; }");
        assert_eq!(ev, vec![Brace::Open, Brace::Close], "no brace swallowed");
        assert_eq!(state, ScanState::Normal);
    }

    #[test]
    fn char_literal_forms_are_still_char_literals() {
        // All five forms keep literal classification, so no brace event is
        // emitted anywhere on the line.
        assert_eq!(
            events("let a = '\\n'; let b = 'x'; let c = '\\u{1F600}'; let d = '\\''; let e = '{';"),
            vec![]
        );
    }

    #[test]
    fn ascii_lifetime_and_static_are_still_detected() {
        assert_eq!(
            events("fn a<'a, 'b>(x: &'a str, y: &'static str, z: &'_ str) { }"),
            vec![Brace::Open, Brace::Close]
        );
        assert_eq!(events("let s = 'x';"), vec![]);
    }

    #[test]
    fn raw_string_with_hashes_ignored() {
        assert_eq!(
            events("fn a() { let s = r#\"{\"#; }\n"),
            vec![Brace::Open, Brace::Close]
        );
    }

    #[test]
    fn unterminated_string_carries_state_to_next_line() {
        let mut state = ScanState::Normal;
        let mut ev = Vec::new();
        scan_line("let s = \"}", &mut state, &mut |b| ev.push(b));
        assert_eq!(state, ScanState::StringLit);
        scan_line("}\"; fn a() { }", &mut state, &mut |b| ev.push(b));
        // The `}` before the closing quote is literal; after `"`, code
        // resumes.
        assert_eq!(ev, vec![Brace::Open, Brace::Close]);
        assert_eq!(state, ScanState::Normal);
    }

    /// Feed a whole source through a tracker, returning per-line
    /// in-test-scope flags.
    fn scope_flags(src: &str) -> Vec<bool> {
        let mut t = TestScopeTracker::new();
        src.lines()
            .map(|l| t.line_in_test_scope(l.trim()))
            .collect()
    }

    #[test]
    fn tracker_covers_cfg_test_mod_and_reopens_production() {
        let flags = scope_flags(
            "fn prod() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\nfn after() {}\n",
        );
        // The mod's closing-brace line itself returns false (the scope
        // exits while scanning it) — harmless: no code to flag on it.
        assert_eq!(
            flags,
            vec![false, true, true, true, false, false],
            "attr + mod body skipped; production resumes after the closing brace"
        );
    }

    #[test]
    fn tracker_attr_on_non_block_item_only_skips_attr_line() {
        // The attribute's `;`-terminated target line is skipped (entering),
        // but never OPENS a scope: production resumes on the next line.
        let flags = scope_flags("#[test]\nextern crate foo;\nfn prod() {}\n");
        assert_eq!(flags, vec![true, true, false]);
    }

    #[test]
    fn tracker_recognizes_tokio_test_and_cfg_conjunctions() {
        let flags = scope_flags("#[tokio::test]\nasync fn t() {}\nfn prod() {}\n");
        assert_eq!(flags, vec![true, true, false]);

        let flags = scope_flags("#[cfg(all(test, feature = \"llm\"))]\nmod m {}\nfn prod() {}\n");
        assert_eq!(flags, vec![true, true, false]);
    }

    #[test]
    fn tracker_does_not_treat_not_test_as_test_scope() {
        // `not(test)` compiles its body in production builds.
        let flags = scope_flags("#[cfg(not(test))]\nfn prod_only() {}\nfn prod() {}\n");
        assert_eq!(flags, vec![false, false, false]);
    }

    #[test]
    fn tracker_string_literal_close_brace_does_not_exit_scope() {
        let flags = scope_flags(
            "#[cfg(test)]\nmod tests {\n    let s = \"}\";\n    fn u() {}\n}\nfn prod() {}\n",
        );
        assert_eq!(
            flags,
            vec![true, true, true, true, false, false],
            "literal close-brace must not close the test scope early"
        );
    }

    #[test]
    fn tracker_one_liner_test_fn_line_is_skipped() {
        // Same-line open+close under the attribute: the fn line is still
        // inside the test scope (the pre-scan `entering` capture).
        let flags = scope_flags("#[test]\nfn t() { prod_code(); }\nfn prod() {}\n");
        assert_eq!(flags, vec![true, true, false]);
    }

    #[test]
    fn test_attr_line_covers_paren_tokio_rstest_test_case() {
        // rc-s0yxi: the attribute-form test markers open test scope with or
        // without argument lists — 679 `#[tokio::test(` paren-forms exist
        // in-tree and were invisible to the exact `#[tokio::test]` match.
        assert!(is_test_attr_line("#[tokio::test]"));
        assert!(is_test_attr_line(
            "#[tokio::test(flavor = \"multi_thread\", worker_threads = 2)]"
        ));
        assert!(is_test_attr_line("#[rstest]"));
        assert!(is_test_attr_line("#[rstest(case(1))]"));
        assert!(is_test_attr_line("#[test_case]"));
        assert!(is_test_attr_line("#[test_case(1)]"));
    }

    #[test]
    fn test_attr_line_rejects_lookalikes() {
        // `#[test]` keeps its closing bracket so `#[test_x]`-style user
        // attributes are not swept in; a cfg conjunction without a direct
        // `test` predicate stays production scope.
        assert!(!is_test_attr_line("#[test_x]"));
        assert!(!is_test_attr_line("#[cfg(not(test))]"));
        assert!(!is_test_attr_line("#[cfg(feature = \"llm\")]"));
        assert!(!is_test_attr_line("fn prod() {}"));
    }

    #[test]
    fn test_attr_line_prefix_overmatch_is_deliberate() {
        // The `#[tokio::test` / `#[test_case` prefixes over-match
        // hypothetical lookalikes (no such real attributes exist); the
        // cost is only a skipped line class, the reverse would miss real
        // test fns. Pinned here so the tradeoff stays visible.
        assert!(is_test_attr_line("#[tokio::testify]"));
        assert!(is_test_attr_line("#[test_casey]"));
    }

    #[test]
    fn test_attr_line_cfg_conjunction_positives() {
        assert!(is_test_attr_line("#[cfg(all(test, feature = \"llm\"))]"));
        assert!(is_test_attr_line("#[cfg(any(test, feature = \"llm\"))]"));
        // `test` must be a DIRECT top-level predicate: nested inside
        // `any(...)` (behind another feature) does not count, matching the
        // documented `cfg_conjunction_has_direct_test_predicate` semantics.
        assert!(!is_test_attr_line(
            "#[cfg(all(feature = \"x\", any(test, unix)))]"
        ));
        // `not(test)` and `test` nested behind `not` do not.
        assert!(!is_test_attr_line("#[cfg(not(test))]"));
        assert!(!is_test_attr_line("#[cfg(all(not(test), unix))]"));
    }

    #[test]
    fn test_attr_line_covers_cfg_attr_test_payloads() {
        // rc-w8nra: `#[cfg_attr(<predicate>, <payload>)]` opens test scope
        // when the first top-level comma segment (the predicate list) has a
        // direct `test` predicate AND a payload attribute is a test-opener.
        assert!(is_test_attr_line("#[cfg_attr(test, test)]"));
        assert!(is_test_attr_line("#[cfg_attr(test, tokio::test)]"));
        assert!(is_test_attr_line(
            "#[cfg_attr(test, tokio::test(flavor = \"multi_thread\", worker_threads = 2))]"
        ));
        assert!(is_test_attr_line("#[cfg_attr(test, rstest(case(1)))]"));
        assert!(is_test_attr_line(
            "#[cfg_attr(all(test, feature = \"llm\"), tokio::test)]"
        ));
        assert!(is_test_attr_line(
            "#[cfg_attr(any(test, unix), test_case(1))]"
        ));

        // Load-bearing negatives: a derive payload only gates the derive —
        // the item itself still exists in production builds. A predicate
        // without a direct `test` compiles the payload onto a
        // production-visible item. Payload openers must be delimited, so
        // `testify` is not swept in.
        assert!(!is_test_attr_line("#[cfg_attr(test, derive(Debug))]"));
        assert!(!is_test_attr_line("#[cfg_attr(feature = \"x\", test)]"));
        assert!(!is_test_attr_line("#[cfg_attr(not(test), test)]"));
        assert!(!is_test_attr_line(
            "#[cfg_attr(all(feature = \"x\", any(test, unix)), test)]"
        ));
        assert!(!is_test_attr_line("#[cfg_attr(test, testify)]"));
    }

    #[test]
    fn tracker_opens_scope_for_cfg_attr_tokio_test() {
        let flags = scope_flags(
            "#[cfg_attr(test, tokio::test)]\nasync fn t() { v.unwrap(); }\nfn prod() {}\n",
        );
        assert_eq!(flags, vec![true, true, false]);

        // The derive payload leaves the item production-visible: no scope.
        let flags = scope_flags("#[cfg_attr(test, derive(Debug))]\nstruct S;\nfn prod() {}\n");
        assert!(flags.iter().all(|f| !f), "got: {flags:?}");
    }
}
