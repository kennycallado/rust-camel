//! Log-redaction lint (ADR-0076): flags sensitive value identifiers reaching
//! tracing/log sinks without a `redact*` helper.
//!
//! Detection is span-bounded to collected macro invocations. Escape hatches:
//! `// allow-log-redaction` on the reporting line and
//! `scripts/xtask/allowlist-log-redaction.txt`. Allowlist hygiene per
//! `openspec/specs/log-redaction-lint/spec.md` ("Allowlist entry hygiene").

use std::path::Path;

use crate::{MacroSpanCollector, Violation, is_test_file};

/// Sensitive value identifiers for [`lint_log_redaction`]: a tracing/log
/// macro field, shorthand (`?ident`/`%ident`), bare argument, or inline
/// `{ident}` message capture named one of these must pass through a
/// `redact*` helper (e.g. `camel_api::redact::redact_url`,
/// `redact_url_for_diagnostics`, `to_redacted_string`) before it reaches a
/// log sink (audit 2026-08-31 R2 / rc-sn7i5). Credential keywords
/// (password/token/...) stay owned by `lint-secrets`. Matching is
/// exact-identifier and leaf-or-standalone: object position
/// (`config.topic`) is not a hit unless the chain terminates in a
/// value-exposing method call (see
/// [`LOG_REDACTION_VALUE_EXPOSING_METHODS`]); field name, shorthand,
/// standalone value, member leaf, and `{ident}` capture are. The
/// rc-redactstrict change extended the original url/uri-config set with
/// the network-locator names `endpoint`, `address`, `host`, and
/// `remote`.
const LOG_REDACTION_SENSITIVE: &[&str] = &[
    "url",
    "uri",
    "base_url",
    "db_url",
    "jdbc_url",
    "broker_url",
    "connection_string",
    "dsn",
    "config",
    "endpoint",
    "address",
    "host",
    "remote",
];

/// Log/tracing macros whose spans [`lint_log_redaction`] checks.
const LOG_REDACTION_MACROS: &[&str] = &["error", "warn", "info", "debug", "trace", "event"];

/// Message-capture pattern for [`lint_log_redaction`]: `{url}`-style
/// captures inside a log message literal. Capture group 1 is the optional
/// format-sign prefix (`[?#!]?`), group 2 the captured identifier name —
/// the binding key resolved against the macro's argument segments.
const LOG_REDACTION_CAPTURE_PATTERN: &str = r"\{\s*([?#!]?)((?:url|uri|base_url|db_url|jdbc_url|broker_url|connection_string|dsn|config|endpoint|address|host|remote))(?::[^}]*)?\}";

/// Methods whose call on an object-position sensitive identifier returns
/// or exposes the value itself — identity-preserving: a copy, a view, a
/// handle, or a direct conversion, never a transformation or an
/// aggregate. A chain of `.`-linked exposing calls ending the argument
/// segment (`self.url.clone()`, `url.as_str().to_string()`) flows the
/// sensitive value to the sink, so the lint treats it as a hit
/// (bd rc-cgen3 / mission 141). Bounded by design: value-transforming
/// methods (`to_lowercase`, `replace`) and non-exposing queries (`len`,
/// `is_empty`) are not in the set, and a chain containing such a link
/// (`url.as_str().len()`) is not a hit — the logged value there is a
/// derived aggregate, not the sensitive value.
const LOG_REDACTION_VALUE_EXPOSING_METHODS: &[&str] = &[
    "clone",      // owned duplicate of the value
    "to_owned",   // owned duplicate (str/Cow semantics)
    "into_owned", // owned duplicate (Cow::into_owned)
    "to_string",  // full Display rendering of the value
    "as_str",     // &str content view
    "as_bytes",   // byte-content view
    "to_vec",     // owned byte-content copy
    "as_ref",     // reference/handle to the value (AsRef)
    "borrow",     // reference/handle to the value (Borrow)
    "deref",      // explicit Deref view
    "into",       // conversion carrying the value into another type
];

/// Scan all workspace `src/**/*.rs` files for tracing/log calls that embed
/// a sensitive identifier value — the full sensitive identifier set
/// (see [`LOG_REDACTION_SENSITIVE`]) —
/// without routing it through a `redact*` helper
/// (audit 2026-08-31 R2 / rc-sn7i5; complements `lint-secrets` and
/// `lint-log-levels`).
///
/// Detection is span-bounded like `lint-secrets`: the file is parsed with
/// `syn`, every macro's argument span collected, and each top-level
/// comma-separated argument of a log macro tokenized. An argument is a
/// violation when it references a sensitive identifier (as field name,
/// shorthand, bare value, member access, or `{ident}` capture inside a
/// message literal) and is not redeemed. Redemption is call-shape and
/// span-local: the segment must invoke a redact-named helper with a
/// parenthesized argument list (free fn, path-qualified fn, or method
/// call). Message-literal captures are redeemed only by their own binding
/// segment (`url = <expr>` with a redact call); implicit captures (no
/// binding segment) are unredeemable. A pre-redacted local bound outside
/// the macro must be wrapped at the call site (`%redact_url(&u)`) or
/// logged via an escape hatch.
///
/// Escape hatches: append `// allow-log-redaction` to the line (for a
/// multi-line invocation the marker goes on the macro's first-argument
/// line — the same line the lint reports in violations and the allowlist
/// key uses), or list `<relative path>:<line>` in
/// `scripts/xtask/allowlist-log-redaction.txt`. `scripts/xtask/` itself is
/// skipped (the lint would self-flag on its own patterns and fixtures).
/// Known blind spots (out of scope by design): `span!`/`*_span!` field
/// sets, aliased macro imports (`use tracing::warn as w;`), and
/// non-tracing sinks (`println!`/`format!` into errors — the latter is
/// covered per-site by hand, see rc-a67at). Also documented, not
/// detected: sensitive idents in object position of value-TRANSFORMING
/// method chains (`url.to_lowercase()`); exposure chains BROKEN by a
/// non-exposing link (`url.as_str().len()` — the logged value is a
/// derived aggregate); turbofish call forms
/// (`url.into::<String>()` — the `::Ty` tokens sit between method and
/// group); exposure chains continued by further segment tokens
/// (binary-operator continuation, e.g. `self.url.clone() + "/health"`);
/// values nested in parenthesized groups; `{ident}` captures
/// nested in `format!` args; dotted captures (`{conn.url}`); and
/// redemption breadth — any redact-named call (e.g. `should_redact(x)`)
/// redeems its segment (see bd rc-cgen3). DETECTED (bd rc-cgen3 /
/// mission 141): a sensitive ident in object position of a TERMINAL
/// value-exposing call CHAIN — every `.`-link an exposing method call
/// and the final group ending the segment (`self.url.clone()`,
/// `url.as_str().to_string()`) — IS a violation: the chain returns the
/// value itself, so it flows to the sink (see
/// [`LOG_REDACTION_VALUE_EXPOSING_METHODS`]).
pub fn lint_log_redaction(workspace_root: &Path) -> Result<Vec<Violation>, String> {
    use regex::Regex;
    use std::path::Component;
    use walkdir::WalkDir;

    let capture_re = Regex::new(LOG_REDACTION_CAPTURE_PATTERN).expect("valid regex"); // allow-unwrap

    let allowlist_path = workspace_root
        .join("scripts")
        .join("xtask")
        .join("allowlist-log-redaction.txt");
    let allowlist_raw = match std::fs::read_to_string(&allowlist_path) {
        Ok(contents) => contents,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("Cannot read {}: {e}", allowlist_path.display())),
    };
    // (raw line, parsed (path, line) or None when malformed). Parsed valid
    // keys are exact `format!("{path}:{line}")` strings, never normalized.
    type AllowlistEntry = (String, Option<(String, usize)>);
    let mut entries: Vec<AllowlistEntry> = Vec::new();
    let mut allowlist: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in allowlist_raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let raw = trimmed.to_string();
        let parsed = parse_allowlist_entry(&raw);
        if let Some((path, line_no)) = &parsed {
            allowlist.insert(format!("{path}:{line_no}"));
        }
        entries.push((raw, parsed));
    }
    let mut consumed: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut scanned: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    let mut violations = Vec::new();
    for entry in crate::walk::propagate_walk_errors(
        workspace_root,
        WalkDir::new(workspace_root).follow_links(false).into_iter(),
    ) {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        if is_test_file(path) {
            continue;
        }
        if !path
            .components()
            .any(|c| c == Component::Normal("src".as_ref()))
        {
            continue;
        }
        let rel = path.strip_prefix(workspace_root).unwrap_or(path);
        if rel.components().any(|c| {
            c == Component::Normal("target".as_ref())
                || c == Component::Normal(".worktrees".as_ref())
                || c == Component::Normal("xtask".as_ref())
        }) {
            continue;
        }

        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        let file_rel = rel.to_string_lossy().to_string();
        if entry.file_type().is_file() {
            scanned.insert(file_rel.clone(), content.lines().count());
        }

        let parsed = match syn::parse_file(&content) {
            Ok(f) => f,
            // Unparseable files are outside this lint's contract; other
            // gates (clippy, build) own parse failures.
            Err(_) => continue,
        };
        let mut collector = MacroSpanCollector::new(&content);
        syn::visit::visit_file(&mut collector, &parsed);

        for (name, start, end) in collector.finish() {
            if !LOG_REDACTION_MACROS.contains(&name.as_str()) {
                continue;
            }
            let span = &content[start..end];
            if let Some(reason) = redaction_violation_reason(span, &capture_re) {
                let line = content[..start].matches('\n').count() + 1;
                let key = format!("{file_rel}:{line}");
                if allowlist.contains(&key) {
                    consumed.insert(key);
                    continue;
                }
                let line_text = content.lines().nth(line - 1).unwrap_or("");
                if line_text.contains("// allow-log-redaction") {
                    continue;
                }
                violations.push(Violation {
                    file: file_rel.clone(),
                    line,
                    snippet: format!("{}  ({reason})", span.split('\n').next().unwrap_or(span)),
                });
            }
        }
    }

    // Allowlist hygiene pass, in file order: malformed lines are reported
    // as-is; valid entries not redeemed by any violation are stale.
    for (raw, entry) in &entries {
        match entry {
            None => violations.push(Violation {
                file: crate::IGNORE_ALLOWLIST_SENTINEL_FILE.to_string(),
                line: 0,
                snippet: format!(
                    "log-redaction:allowlist-malformed: {raw}  (expected <relative path>:<line>)"
                ),
            }),
            Some((path, line)) => {
                let key = format!("{path}:{line}");
                if !consumed.contains(&key) {
                    let cause = allowlist_stale_cause(&scanned, workspace_root, path, *line);
                    violations.push(Violation {
                        file: path.clone(),
                        line: *line,
                        snippet: format!("log-redaction:allowlist-stale: {raw}  ({cause})"),
                    });
                }
            }
        }
    }
    Ok(violations)
}

/// Parse one trimmed, non-comment allowlist line into `(path, line)`.
///
/// Returns `None` on any malformed shape: empty path, empty / `.` / `..`
/// path segments, absolute or prefixed path, or a line that is not canonical
/// decimal (ASCII digits only, no leading zero unless `"0"`, parseable
/// `usize`). The raw `/`-segmented path is validated before
/// `Path::components`, because `components()` normalizes interior `.` away.
fn parse_allowlist_entry(raw: &str) -> Option<(String, usize)> {
    let (path, line_str) = raw.rsplit_once(':')?;
    if path.is_empty() {
        return None;
    }
    if path
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return None;
    }
    if std::path::Path::new(path).components().any(|c| {
        matches!(
            c,
            std::path::Component::RootDir | std::path::Component::Prefix(_)
        )
    }) {
        return None;
    }
    if line_str.is_empty() || !line_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if line_str.len() > 1 && line_str.starts_with('0') {
        return None;
    }
    let line = line_str.parse::<usize>().ok()?;
    Some((path.to_string(), line))
}

/// Diagnose why an allowlist entry is stale, using only metadata and the
/// already-collected line counts. Never opens or reads the target file.
fn allowlist_stale_cause(
    scanned: &std::collections::HashMap<String, usize>,
    workspace_root: &Path,
    path: &str,
    line: usize,
) -> String {
    match std::fs::symlink_metadata(workspace_root.join(path)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            "target file does not exist".to_string()
        }
        // Any non-NotFound metadata failure keeps the generic cause even when
        // the path was scanned: no out-of-range claim without metadata.
        Err(_) => format!(
            "no unredeemed sensitive-value log call at {path}:{line} (fixed, moved, or line drifted)"
        ),
        Ok(_) => match scanned.get(path) {
            Some(&count) if line == 0 || line > count => {
                format!("line {line} out of range (file has {count} lines)")
            }
            _ => format!(
                "no unredeemed sensitive-value log call at {path}:{line} (fixed, moved, or line drifted)"
            ),
        },
    }
}

/// Inspect one log-macro token span; return the violation reason or `None`.
///
/// Redemption is **call-shape and span-local**: an argument segment is
/// redeemed only when it contains a redact-named identifier immediately
/// followed by its parenthesized argument group — a free function
/// (`redact_url(&u)`), path-qualified function
/// (`camel_api::redact::redact_url(&u)`), or method call
/// (`u.to_redacted_string()`). A bare identifier merely named like a
/// helper (`%redacted_url`), a function-pointer reference
/// (`map(redact_url)`), a call in a different argument segment, or a
/// pre-redacted local bound outside the macro are NOT redemption.
///
/// Message captures (`"... {url} ..."`) are redeemed only by the argument
/// segment that binds the captured identifier (`url = <expr>`) itself
/// satisfying the call-shape predicate; each capture resolves against its
/// own binding independently. A sensitive capture with no binding segment
/// (implicit capture of a local) is unredeemable. To log an already
/// redacted local, wrap at the call site (`%redact_url(&u)`) or use one of
/// the escape hatches.
fn redaction_violation_reason(span: &str, capture_re: &regex::Regex) -> Option<&'static str> {
    let tokens: Vec<proc_macro2::TokenTree> = match span.parse::<proc_macro2::TokenStream>() {
        Ok(ts) => ts.into_iter().collect(),
        // `event!(Level::DEBUG, ...)`-style spans still tokenize; a
        // failure here means something exotic — skip rather than
        // false-positive.
        Err(_) => return None,
    };
    if tokens.is_empty() {
        return None;
    }

    // Split into top-level comma-separated arguments (nested Groups keep
    // their commas internal — they are single TokenTrees).
    let mut segments: Vec<Vec<&proc_macro2::TokenTree>> = vec![Vec::new()];
    for t in &tokens {
        match t {
            proc_macro2::TokenTree::Punct(p) if p.as_char() == ',' => {
                segments.push(Vec::new());
            }
            other => segments.last_mut().expect("non-empty").push(other), // allow-unwrap
        }
    }

    for seg in &segments {
        let seg_has_redact_call = has_redact_call(seg);

        // 1. Identifier references, leaf-or-standalone only:
        //    - field name (`url = ...`), shorthand (`?config`/`%url`),
        //      bare value (`debug!("{}", url)`) — standalone;
        //    - member chains ENDING in a sensitive name (`config.uri`,
        //      `self.base_url`) — leaf.
        //    Object position (`config.topic`, `producer.config.operation`)
        //    is NOT a hit: the sensitive object merely qualifies a benign
        //    leaf, and flagging it would fire on every config-sourced
        //    number/name in the tree. EXCEPTION (bd rc-cgen3): a
        //    TERMINAL value-exposing call CHAIN (`self.url.clone()`,
        //    `url.as_str().to_string()`) returns the sensitive value
        //    itself — every `.`-link is an exposing method call and the
        //    final group ends the segment — so the value flows to the
        //    sink and it IS a hit. A non-exposing link
        //    (`url.as_str().len()`) breaks the chain: the logged value
        //    is a derived aggregate, not the value.
        let is_punct_dot = |t: Option<&&proc_macro2::TokenTree>| matches!(t, Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '.');
        let mut sensitive_use = false;
        for (idx, t) in seg.iter().enumerate() {
            if let proc_macro2::TokenTree::Ident(i) = t
                && LOG_REDACTION_SENSITIVE.contains(&i.to_string().as_str())
            {
                let object_position = is_punct_dot(seg.get(idx + 1));
                let terminal_exposing_chain = object_position && {
                    let mut j = idx + 1;
                    loop {
                        if !is_punct_dot(seg.get(j)) {
                            break false;
                        }
                        let exposing = matches!(
                            seg.get(j + 1),
                            Some(proc_macro2::TokenTree::Ident(m))
                                if LOG_REDACTION_VALUE_EXPOSING_METHODS
                                    .contains(&m.to_string().as_str())
                        );
                        if !exposing {
                            break false;
                        }
                        match seg.get(j + 2) {
                            Some(proc_macro2::TokenTree::Group(g))
                                if g.delimiter() == proc_macro2::Delimiter::Parenthesis => {}
                            _ => break false,
                        }
                        j += 3;
                        if j == seg.len() {
                            break true;
                        }
                    }
                };
                if !object_position || terminal_exposing_chain {
                    sensitive_use = true;
                    break;
                }
            }
        }
        if sensitive_use && !seg_has_redact_call {
            return Some(
                "sensitive value identifier not wrapped in a redact_* helper — see ADR-0076",
            );
        }

        // 2. Inline message captures (`"... {url} ..."`): redeemed only by
        //    the argument segment binding the captured identifier
        //    (`url = <expr>`) itself satisfying the call-shape predicate;
        //    each capture resolves independently. Implicit captures (no
        //    binding segment) are unredeemable.
        for t in seg {
            if let proc_macro2::TokenTree::Literal(l) = t
                && let Ok(s) = unquote_string_literal(&l.to_string())
            {
                for cap in capture_re.captures_iter(&s) {
                    let Some(bound) = cap.get(2).map(|m| m.as_str()) else {
                        continue;
                    };
                    let redeemed = segments.iter().any(|binding| {
                        matches!(
                            (binding.first(), binding.get(1)),
                            (
                                Some(proc_macro2::TokenTree::Ident(i)),
                                Some(proc_macro2::TokenTree::Punct(p))
                            ) if *i == *bound && p.as_char() == '='
                        ) && has_redact_call(binding)
                    });
                    if !redeemed {
                        return Some(
                            "message captures a sensitive value identifier not wrapped in a redact_* helper — see ADR-0076",
                        );
                    }
                }
            }
        }
    }
    None
}

/// True when the segment contains a redact-named identifier immediately
/// followed by a parenthesized argument group (call shape: free fn,
/// path-qualified fn, or method call). A bare redact-named identifier or
/// one passed as a value inside a group (`map(redact_url)`) does not
/// match — nested tokens are invisible to the top-level segment scan.
fn has_redact_call(seg: &[&proc_macro2::TokenTree]) -> bool {
    seg.iter().enumerate().any(|(idx, t)| {
        let proc_macro2::TokenTree::Ident(i) = t else {
            return false;
        };
        if !i.to_string().to_lowercase().contains("redact") {
            return false;
        }
        matches!(
            seg.get(idx + 1),
            Some(proc_macro2::TokenTree::Group(g))
                if g.delimiter() == proc_macro2::Delimiter::Parenthesis
        )
    })
}

/// Strip the surrounding quotes (and `r#`/raw prefixes) from a literal's
/// token rendering; best-effort for the capture scan.
fn unquote_string_literal(tok: &str) -> Result<String, ()> {
    let s = tok.trim();
    let s = s.strip_prefix('r').unwrap_or(s);
    let s = s.strip_prefix('#').unwrap_or(s);
    let s = s.strip_prefix('"').ok_or(())?;
    let s = s.strip_suffix('"').ok_or(())?;
    Ok(s.to_string())
}

#[cfg(test)]
mod lint_log_redaction_tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp_workspace_redaction(files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "xtask-log-redaction-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        for (rel_path, content) in files {
            let full = dir.join(rel_path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(&full, content).unwrap();
        }
        fs::create_dir_all(dir.join("bridges")).unwrap();
        fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
        dir
    }

    fn violations_for(files: &[(&str, &str)]) -> Vec<Violation> {
        let ws = tmp_workspace_redaction(files);
        let violations = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        violations
    }

    fn write_allowlist(ws: &std::path::Path, entries: &str) {
        fs::create_dir_all(ws.join("scripts/xtask")).unwrap();
        fs::write(
            ws.join("scripts/xtask/allowlist-log-redaction.txt"),
            entries,
        )
        .unwrap();
    }

    #[test]
    fn flags_bare_shorthand_config_dump() {
        // Audit F3-1 shape: debug!(?config) is a cleartext config dump.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(?config, \"cfg\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert!(vs[0].file.contains("foo/src/lib.rs"), "{vs:?}");
    }

    #[test]
    fn flags_unredacted_url_field() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_member_chain_ending_in_sensitive_leaf() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(c: &Cfg) { tracing::debug!(uri = c.uri, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_object_position_config_member() {
        // config.topic: sensitive object qualifying a benign leaf — no hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(topic = config.topic, \"sub\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_redacted_url_field() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::debug!(url = %redact_url(u), \"req\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_to_redacted_string_helper() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(uri: &Uri) { tracing::warn!(uri = %uri.to_redacted_string(&cat), \"bad\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn flags_inline_message_capture() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::warn!(\"failed {}\", url); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_inline_capture_with_redacted_binding() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::warn!(\"failed {url}\", url = redact_url(u)); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn inline_marker_escapes() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); } // allow-log-redaction",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn multiline_marker_on_first_arg_line_escapes() {
        // The lint reports the macro's first-argument line
        // (MacroSpanCollector records the argument-token span), so the
        // inline marker must sit on that line; a marker on the
        // `tracing::debug!(` start line does NOT escape.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) {\n    tracing::debug!(\n        url = url, // allow-log-redaction\n        \"req\"\n    );\n}\n",
        )]);
        assert!(vs.is_empty(), "{vs:?}");

        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) {\n    tracing::debug!( // allow-log-redaction\n        url = url,\n        \"req\"\n    );\n}\n",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allowlist_file_escapes() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        fs::create_dir_all(ws.join("scripts/xtask")).unwrap();
        fs::write(
            ws.join("scripts/xtask/allowlist-log-redaction.txt"),
            "crates/foo/src/lib.rs:1\n",
        )
        .unwrap();
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn skips_test_files_and_non_log_macros() {
        let vs = violations_for(&[
            ("crates/foo/src/lib.rs", "fn g() { println!(\"{url}\"); }"),
            (
                "crates/foo/tests/t.rs",
                "fn h(url: &str) { tracing::debug!(url = url); }",
            ),
        ]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn redact_named_ident_no_longer_redeems() {
        // Bare ident named like a helper is NOT call shape (spec: call-shape
        // redemption is span-local).
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(redacted_url: &str) { tracing::debug!(url = %redacted_url, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn fn_pointer_does_not_redeem() {
        // Regression guard: nested tokens inside a parenthesized Group are
        // invisible to the top-level segment scan, so `map(redact_url)` is
        // already flagged; this pins that against a future recursive-
        // redemption regression.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &[String]) { tracing::debug!(url = %u.iter().map(redact_url).count(), \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn binding_with_redact_named_ident_no_longer_redeems_capture() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(redacted_url: &str) { tracing::warn!(\"failed {url}\", url = redacted_url); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn implicit_capture_not_redeemed_by_unrelated_call() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(x: i32) { tracing::debug!(\"at {url}\", other = redact_seed(x)); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn pre_redacted_local_outside_macro_flagged() {
        // Span-local contract: `let url = redact_url(u)` outside the macro
        // is invisible; the call site must wrap or use an escape hatch.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { let url = redact_url(u); tracing::debug!(url = %url, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn path_qualified_call_redeems() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::debug!(url = %camel_api::redact::redact_url(u), \"req\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn captures_resolve_independently() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str, r: &str) { tracing::debug!(\"{url} {uri}\", url = redact_url(u), uri = r); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn bound_raw_not_redeemed_by_unrelated_call() {
        // Verbatim spec scenario: raw binding AND an unrelated redact call.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(r: &str, x: i32) { tracing::debug!(\"at {url}\", url = r, other = redact_seed(x)); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn event_level_segment_survives() {
        let flagged = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::event!(tracing::Level::DEBUG, url = %u); }",
        )]);
        assert_eq!(flagged.len(), 1, "{flagged:?}");
        let redeemed = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str) { tracing::event!(tracing::Level::DEBUG, url = %redact_url(u)); }",
        )]);
        assert!(redeemed.is_empty(), "{redeemed:?}");
    }

    #[test]
    fn flags_endpoint_field_name() {
        // Extended sensitive set (spec "Sensitive identifier set").
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(v: &str) { tracing::debug!(endpoint = %v, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_host_leaf_access() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &Srv) { tracing::debug!(host = %s.host, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_address_capture_without_binding() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f() { tracing::warn!(\"bound to {address}\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_qualified_sensitive_leaf() {
        // `config.host`-shape: `host` is the sensitive leaf; the object
        // merely qualifies it.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(c: &Cfg) { tracing::debug!(host = %c.host, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn suffixed_variants_not_caught() {
        // Exact-identifier matching: remote_addr/host_name/endpoint_id are
        // distinct identifiers, not sensitive hits.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(a: &str, n: &str, e: &str) { tracing::debug!(remote_addr = %a, host_name = %n, endpoint_id = %e, \"req\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn prose_words_do_not_fire() {
        // Message-literal detection is `{ident}`-capture-regex only, never
        // substring word matching — English prose mentioning the words is
        // not a hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(n: &str) { tracing::info!(\"direct endpoint created\"); tracing::debug!(\"MCP remote '{name}' rejected\", name = n); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn object_position_not_caught() {
        // Sensitive object qualifying a benign leaf stays a non-hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(topic = config.topic, \"sub\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn sensitive_set_and_capture_re_parity() {
        // The capture-regex alternation must equal the sensitive set as
        // whole tokens in BOTH directions — a plain `contains(name)`
        // substring check would false-pass (`url` is a substring of
        // `base_url`).
        let pat = LOG_REDACTION_CAPTURE_PATTERN;
        let start = pat.find("(?:").expect("alternation group present") + "(?:".len();
        let rest = &pat[start..];
        let end = rest.find(')').expect("alternation group closed");
        let tokens: Vec<&str> = rest[..end].split('|').collect();
        let alt: std::collections::HashSet<&str> = tokens.iter().copied().collect();
        assert_eq!(
            tokens.len(),
            alt.len(),
            "duplicate alternation tokens: {tokens:?}"
        );
        let sensitive: std::collections::HashSet<&str> =
            LOG_REDACTION_SENSITIVE.iter().copied().collect();
        assert_eq!(
            alt, sensitive,
            "capture-regex alternation must equal the sensitive set"
        );
    }

    // --- Value-exposing method calls on object-position sensitive idents ---

    #[test]
    fn flags_clone_exposing_sensitive_object_value() {
        // Mission 141 shape 1 (benign-key variant): the sensitive value
        // flows through clone() — object position no longer shields it.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %self.url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_to_string_on_bare_argument() {
        // Mission 141 shape 2: bare argument segment, value rendered via
        // to_string().
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::info!(\"connecting {}\", url.to_string()); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_as_str_exposing_sensitive_value() {
        // Mission 141 shape 3 (benign-key variant).
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::info!(location = %url.as_str(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn flags_clone_on_sensitive_member_leaf() {
        // Leaf variant: `base_url` is the sensitive leaf; cloning it
        // exposes the value.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %s.base_url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn sensitive_key_with_exposed_value_still_fires() {
        // Pin: a sensitive binding key (`url = ...`) fires via rule 1
        // regardless of value shape — this held before mission 141.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(url = %self.url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_benign_method_on_sensitive_object() {
        // `config.len()`-class: the method does not return the value.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(count = %config.len(), \"cfg\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_nonterminal_exposure_in_chain() {
        // `url.as_str().len()`: the exposure is not the chain terminus —
        // the logged value is the derived length, not the string.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(len = %url.as_str().len(), \"len\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allows_benign_leaf_method_on_sensitive_object() {
        // `config.topic()`: method on a benign leaf — object position
        // exclusion unchanged for non-exposing shapes.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(config: &Cfg) { tracing::debug!(topic = config.topic(), \"sub\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn redemptive_wrapper_around_exposed_value_stays_clean() {
        // `redacted_url(self.url.clone())`: redact call shape still
        // redeems; the group interior is span-invisible to the scan and
        // the top-level call is redact-named either way.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %redacted_url(self.url.clone()), \"ok\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn redact_call_redeems_terminal_exposure_shape() {
        // Same segment carries BOTH a top-level terminal exposure
        // (`self.url.clone()`) and a top-level redact call — redemption
        // wins (existing rule: sensitive_use && !seg_has_redact_call).
        // Token-level precedence pin; redemption breadth is documented.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(u: &str, s: &S) { tracing::info!(location = redact_url(&u) + self.url.clone(), \"ok\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn flags_chained_identity_exposures() {
        // r_glm finding: chained exposing links flow the value too.
        // Every `.`-link after the sensitive ident is exposing and the
        // final group terminates the segment → hit.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(s: &S) { tracing::info!(location = %self.url.clone().as_str(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::info!(\"at {}\", url.as_str().to_string()); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn allows_chain_broken_by_non_exposing_link() {
        // `url.clone().len()`: a non-exposing link breaks the chain —
        // the logged value is the derived length.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(len = %url.clone().len(), \"len\"); }",
        )]);
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn flags_into_owned_exposure() {
        // r_glm finding: into_owned is the Cow twin of to_owned.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: Cow<str>) { tracing::info!(location = %url.into_owned(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn terminal_exposure_in_non_final_segment_still_fires() {
        // Segment-local terminus: the exposure's group ends ITS segment
        // even when more comma-separated arguments follow.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str, ctx: &str) { tracing::info!(\"connecting {}\", url.clone(), ctx); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn debug_shorthand_terminal_exposure_fires() {
        // `?url.clone()` shorthand prefix tokens precede the ident; the
        // chain walk starts at the sensitive ident itself.
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(location = ?url.clone(), \"hit\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
    }

    #[test]
    fn generalized_reason_string_in_violation() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(host: &str) { tracing::debug!(%host, \"req\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert!(
            vs[0].snippet.contains(
                "sensitive value identifier not wrapped in a redact_* helper — see ADR-0076"
            ),
            "{vs:?}"
        );
    }

    #[test]
    fn generalized_reason_string_in_message_capture() {
        let vs = violations_for(&[(
            "crates/foo/src/lib.rs",
            "fn f(address: &str) { tracing::debug!(\"at {address}\"); }",
        )]);
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert!(
            vs[0].snippet.contains(
                "message captures a sensitive value identifier not wrapped in a redact_* helper — see ADR-0076"
            ),
            "{vs:?}"
        );
    }

    // --- Allowlist hygiene pass ---

    #[test]
    fn allowlist_valid_entry_suppresses_cleanly() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        write_allowlist(&ws, "crates/foo/src/lib.rs:1\n");
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert!(vs.is_empty(), "{vs:?}");
    }

    #[test]
    fn allowlist_stale_entry_no_violation_at_key() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn a() {}\nfn b() {}\nfn c() {}\n",
        )]);
        write_allowlist(&ws, "crates/foo/src/lib.rs:3\n");
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert_eq!(vs[0].file, "crates/foo/src/lib.rs", "{vs:?}");
        assert_eq!(vs[0].line, 3, "{vs:?}");
        assert!(
            vs[0].snippet.starts_with("log-redaction:allowlist-stale:"),
            "{vs:?}"
        );
        assert!(
            vs[0]
                .snippet
                .contains("no unredeemed sensitive-value log call"),
            "{vs:?}"
        );
    }

    #[test]
    fn allowlist_stale_missing_file() {
        let ws = tmp_workspace_redaction(&[]);
        write_allowlist(&ws, "crates/foo/src/gone.rs:5\n");
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert_eq!(vs[0].file, "crates/foo/src/gone.rs", "{vs:?}");
        assert_eq!(vs[0].line, 5, "{vs:?}");
        assert!(
            vs[0].snippet.contains("log-redaction:allowlist-stale:"),
            "{vs:?}"
        );
        assert!(
            vs[0].snippet.contains("target file does not exist"),
            "{vs:?}"
        );
    }

    #[test]
    fn allowlist_stale_line_out_of_range() {
        let body = "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\nfn e() {}\nfn f() {}\nfn g() {}\nfn h() {}\nfn i() {}\nfn j() {}\n";
        let ws = tmp_workspace_redaction(&[("crates/foo/src/lib.rs", body)]);
        write_allowlist(&ws, "crates/foo/src/lib.rs:999\ncrates/foo/src/lib.rs:0\n");
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(vs.len(), 2, "{vs:?}");
        assert_eq!(vs[0].line, 999, "{vs:?}");
        assert_eq!(vs[1].line, 0, "{vs:?}");
        for v in &vs {
            assert!(
                v.snippet.contains("log-redaction:allowlist-stale:"),
                "{v:?}"
            );
            assert!(v.snippet.contains("out of range"), "{v:?}");
        }
    }

    #[test]
    fn allowlist_stale_excluded_target() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/tests/foo.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        write_allowlist(&ws, "crates/foo/tests/foo.rs:1\n");
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(vs.len(), 1, "{vs:?}");
        assert!(
            vs[0].snippet.contains("log-redaction:allowlist-stale:"),
            "{vs:?}"
        );
        assert!(
            vs[0]
                .snippet
                .contains("no unredeemed sensitive-value log call"),
            "{vs:?}"
        );
        assert!(
            !vs[0].snippet.contains("target file does not exist"),
            "{vs:?}"
        );
    }

    #[test]
    fn allowlist_multiline_key_is_first_argument_line() {
        let body = "fn f(url: &str) {\n    tracing::debug!(\n        url = url,\n        \"req\"\n    );\n}\n";
        let ws_opener = tmp_workspace_redaction(&[("crates/foo/src/lib.rs", body)]);
        write_allowlist(&ws_opener, "crates/foo/src/lib.rs:2\n");
        let vs_opener = lint_log_redaction(&ws_opener).unwrap();
        fs::remove_dir_all(&ws_opener).unwrap();
        assert_eq!(vs_opener.len(), 2, "{vs_opener:?}");
        assert!(
            vs_opener
                .iter()
                .any(|v| v.line == 3 && !v.snippet.starts_with("log-redaction:allowlist-")),
            "{vs_opener:?}"
        );
        assert!(
            vs_opener
                .iter()
                .any(|v| v.line == 2 && v.snippet.starts_with("log-redaction:allowlist-stale:")),
            "{vs_opener:?}"
        );

        let ws_arg = tmp_workspace_redaction(&[("crates/foo/src/lib.rs", body)]);
        write_allowlist(&ws_arg, "crates/foo/src/lib.rs:3\n");
        let vs_arg = lint_log_redaction(&ws_arg).unwrap();
        fs::remove_dir_all(&ws_arg).unwrap();
        assert!(vs_arg.is_empty(), "{vs_arg:?}");
    }

    #[test]
    fn allowlist_malformed_entries_reported() {
        let malformed = [
            "crates/foo/src/lib.rs",
            "crates/foo/src/lib.rs:notanumber",
            "crates/foo/src/lib.rs:01",
            "crates/foo/src/lib.rs:+1",
            ":5",
            "crates/foo/src/./lib.rs:5",
            "crates/foo/src/lib.rs:99999999999999999999999",
        ];
        let ws = tmp_workspace_redaction(&[]);
        write_allowlist(&ws, &format!("{}\n", malformed.join("\n")));
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(vs.len(), malformed.len(), "{vs:?}");
        for (v, raw) in vs.iter().zip(malformed) {
            assert_eq!(v.file, crate::IGNORE_ALLOWLIST_SENTINEL_FILE, "{vs:?}");
            assert_eq!(v.line, 0, "{vs:?}");
            assert!(
                v.snippet.starts_with("log-redaction:allowlist-malformed:"),
                "{vs:?}"
            );
            assert!(v.snippet.contains(raw), "raw {raw:?} missing from {v:?}");
        }
    }

    #[test]
    fn allowlist_valid_entry_among_malformed_ones() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        write_allowlist(
            &ws,
            "crates/foo/src/lib.rs:1\ncrates/foo/src/lib.rs:01\n:5\n",
        );
        let vs = lint_log_redaction(&ws).unwrap();
        fs::remove_dir_all(&ws).unwrap();
        assert_eq!(vs.len(), 2, "{vs:?}");
        for v in &vs {
            assert!(
                v.snippet.starts_with("log-redaction:allowlist-malformed:"),
                "{v:?}"
            );
        }
    }

    #[test]
    fn empty_allowlist_no_hygiene_violations() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        for allowlist in ["# comments only\n", ""] {
            write_allowlist(&ws, allowlist);
            let vs = lint_log_redaction(&ws).unwrap();
            assert_eq!(vs.len(), 1, "{allowlist:?}: {vs:?}");
            assert!(
                vs.iter()
                    .all(|v| !v.snippet.contains("log-redaction:allowlist-")),
                "{allowlist:?}: {vs:?}"
            );
        }
        fs::remove_dir_all(&ws).unwrap();
    }

    #[test]
    fn unreadable_allowlist_fails_the_lint() {
        let ws = tmp_workspace_redaction(&[(
            "crates/foo/src/lib.rs",
            "fn f(url: &str) { tracing::debug!(url = url, \"req\"); }\n",
        )]);
        fs::create_dir_all(ws.join("scripts/xtask/allowlist-log-redaction.txt")).unwrap();
        let result = lint_log_redaction(&ws);
        fs::remove_dir_all(&ws).unwrap();
        let err = result.expect_err("directory allowlist must fail the lint");
        assert!(err.contains("allowlist-log-redaction.txt"), "{err}");
    }
}
