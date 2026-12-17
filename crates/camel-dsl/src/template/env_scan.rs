//! Read-only pre-pass-1 scan of raw template-body text.
//!
//! SYNC: the `${env:NAME}` splice grammar is mirrored from
//! `crates/camel-dsl/src/env_interpolation.rs:78` (ENV_RE); crate purity
//! forbids depending on that module's regex from this scanner (same mirror
//! pattern as the camel-lint mirror noted at the top of `env_interpolation.rs`).
//! Update both together.

// serde_yml migrated to noyalib (compat-serde-yaml shim) — closes RUSTSEC-2025-0068.
// Module alias preserves call-site paths byte-for-byte.
use noyalib::compat::serde_yaml as serde_yml;

const ENV_PREFIX: &str = "{env:";

/// Find the next templated `${env:NAME}` token that follows the required
/// name segment grammar and is immediately followed by `{{`.
pub(crate) fn find_unescaped_templated_env_token(body: &str) -> Option<(usize, String)> {
    scan(body, |dollars| dollars % 2 == 1)
}

/// Identical to [`find_unescaped_templated_env_token`], except the `$` run
/// length is ignored while still required: one or more dollars, odd or even.
pub(crate) fn find_templated_env_token_any_parity(body: &str) -> Option<(usize, String)> {
    scan(body, |dollars| dollars > 0)
}

fn scan(body: &str, accept_run: impl Fn(usize) -> bool) -> Option<(usize, String)> {
    let bytes = body.as_bytes();
    for (prefix_idx, _) in body.match_indices(ENV_PREFIX) {
        let mut run_start = prefix_idx;
        while run_start > 0 && bytes[run_start - 1] == b'$' {
            run_start -= 1;
        }
        if !accept_run(prefix_idx - run_start) {
            continue;
        }
        let name_start = prefix_idx + ENV_PREFIX.len();
        let Some(&first) = bytes.get(name_start) else {
            continue;
        };
        if !(first.is_ascii_alphabetic() || first == b'_') {
            continue;
        }
        let mut name_end = name_start + 1;
        while let Some(&byte) = bytes.get(name_end) {
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                name_end += 1;
            } else {
                break;
            }
        }
        if bytes.get(name_end..name_end + 2) == Some(b"{{".as_slice()) {
            let token_end = name_end + 2;
            return Some((run_start, body[run_start..token_end].to_string()));
        }
    }
    None
}

#[derive(Debug, Clone)]
pub(crate) struct ScanOffense {
    pub template_id: String,
    pub location: String,
    pub offset: usize,
    pub token: String,
    pub tagged_band: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct JsonScanOutcome {
    pub offenses: Vec<ScanOffense>,
    pub scan_complete: bool,
}

pub(crate) fn scan_raw_json(raw: &str) -> JsonScanOutcome {
    let mut parser = JsonParser::new(raw);
    let root = parser.parse_document();
    let stopped_at = parser.stopped;
    let mut offenses = Vec::new();
    collect_json_offenses(&root, raw, &mut offenses);
    if let Some(stopped_at) = stopped_at {
        tracing::debug!(
            stopped_at = stopped_at,
            "template env scan stopped at non-spliceable fragment; strings after it are not scanned (owner-accepted miss class)"
        );
        return JsonScanOutcome {
            offenses,
            scan_complete: false,
        };
    }
    JsonScanOutcome {
        offenses,
        scan_complete: true,
    }
}

#[derive(Debug)]
enum JsonNode {
    String {
        decoded: String,
        wire_start: usize,
        wire_end: usize,
    },
    Object(Vec<(String, JsonNode)>),
    Array(Vec<JsonNode>),
    Other,
}

const MAX_JSON_DEPTH: usize = 128;

struct JsonParser<'a> {
    raw: &'a str,
    bytes: &'a [u8],
    pos: usize,
    stopped: Option<usize>,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            bytes: raw.as_bytes(),
            pos: 0,
            stopped: None,
            depth: 0,
        }
    }

    fn stop(&mut self) {
        if self.stopped.is_none() {
            self.stopped = Some(self.pos);
        }
    }

    fn skip_trivia(&mut self) -> bool {
        let mut skipped = false;
        loop {
            while matches!(self.bytes.get(self.pos), Some(b' ' | b'\n' | b'\r' | b'\t')) {
                self.pos += 1;
            }
            if let Some(len) = splice_len(self.bytes, self.pos) {
                self.pos += len;
                skipped = true;
            } else {
                break;
            }
        }
        skipped
    }

    fn parse_document(&mut self) -> JsonNode {
        let node = self.parse_value();
        if self.stopped.is_none() {
            self.skip_trivia();
            if self.pos != self.bytes.len() {
                self.stop();
            }
        }
        node
    }

    fn parse_value(&mut self) -> JsonNode {
        if self.stopped.is_some() {
            return JsonNode::Other;
        }
        let skipped = self.skip_trivia();
        if self.stopped.is_some() {
            return JsonNode::Other;
        }
        let Some(&byte) = self.bytes.get(self.pos) else {
            self.stop();
            return JsonNode::Other;
        };
        match byte {
            b'"' => self.parse_string_node(),
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b',' | b'}' | b']' if skipped => JsonNode::Other,
            b't' if self.bytes.get(self.pos..self.pos + 4) == Some(b"true".as_slice()) => {
                self.pos += 4;
                JsonNode::Other
            }
            b'f' if self.bytes.get(self.pos..self.pos + 5) == Some(b"false".as_slice()) => {
                self.pos += 5;
                JsonNode::Other
            }
            b'n' if self.bytes.get(self.pos..self.pos + 4) == Some(b"null".as_slice()) => {
                self.pos += 4;
                JsonNode::Other
            }
            b'-' | b'0'..=b'9' => {
                self.skip_number();
                JsonNode::Other
            }
            _ => {
                self.stop();
                JsonNode::Other
            }
        }
    }

    fn skip_number(&mut self) {
        let start = self.pos;
        let bytes = self.bytes;
        let mut pos = start;
        if bytes.get(pos) == Some(&b'-') {
            pos += 1;
        }
        match bytes.get(pos) {
            Some(b'0') => pos += 1,
            Some(b'1'..=b'9') => {
                pos += 1;
                while matches!(bytes.get(pos), Some(b'0'..=b'9')) {
                    pos += 1;
                }
            }
            _ => {
                self.pos = start;
                self.stop();
                return;
            }
        }
        if bytes.get(pos) == Some(&b'.') {
            pos += 1;
            if !matches!(bytes.get(pos), Some(b'0'..=b'9')) {
                self.pos = start;
                self.stop();
                return;
            }
            while matches!(bytes.get(pos), Some(b'0'..=b'9')) {
                pos += 1;
            }
        }
        if matches!(bytes.get(pos), Some(b'e' | b'E')) {
            pos += 1;
            if matches!(bytes.get(pos), Some(b'+' | b'-')) {
                pos += 1;
            }
            if !matches!(bytes.get(pos), Some(b'0'..=b'9')) {
                self.pos = start;
                self.stop();
                return;
            }
            while matches!(bytes.get(pos), Some(b'0'..=b'9')) {
                pos += 1;
            }
        }
        self.pos = pos;
    }

    fn parse_string_node(&mut self) -> JsonNode {
        match self.parse_string() {
            Some((decoded, wire_start, wire_end)) => JsonNode::String {
                decoded,
                wire_start,
                wire_end,
            },
            None => JsonNode::Other,
        }
    }

    fn parse_string(&mut self) -> Option<(String, usize, usize)> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            self.stop();
            return None;
        }
        self.pos += 1;
        let wire_start = self.pos;
        let mut decoded = String::new();
        loop {
            let Some(&byte) = self.bytes.get(self.pos) else {
                self.stop();
                return None;
            };
            if byte == b'"' {
                let wire_end = self.pos;
                self.pos += 1;
                return Some((decoded, wire_start, wire_end));
            }
            if byte == b'\\' {
                self.pos += 1;
                let Some(&escape) = self.bytes.get(self.pos) else {
                    self.stop();
                    return None;
                };
                match escape {
                    b'"' => {
                        decoded.push('"');
                        self.pos += 1;
                    }
                    b'\\' => {
                        decoded.push('\\');
                        self.pos += 1;
                    }
                    b'/' => {
                        decoded.push('/');
                        self.pos += 1;
                    }
                    b'b' => {
                        decoded.push('\u{0008}');
                        self.pos += 1;
                    }
                    b'f' => {
                        decoded.push('\u{000c}');
                        self.pos += 1;
                    }
                    b'n' => {
                        decoded.push('\n');
                        self.pos += 1;
                    }
                    b'r' => {
                        decoded.push('\r');
                        self.pos += 1;
                    }
                    b't' => {
                        decoded.push('\t');
                        self.pos += 1;
                    }
                    b'u' => {
                        self.pos += 1;
                        let Some(codepoint) = parse_hex4(self.bytes, self.pos) else {
                            self.stop();
                            return None;
                        };
                        self.pos += 4;
                        let decoded_char = self.decode_unicode(codepoint);
                        decoded.push(decoded_char);
                    }
                    _ => {
                        self.stop();
                        return None;
                    }
                }
                continue;
            }
            if byte < 0x20 {
                self.stop();
                return None;
            }
            if byte < 0x80 {
                decoded.push(char::from(byte));
                self.pos += 1;
            } else {
                let Some(ch) = self.raw[self.pos..].chars().next() else {
                    self.stop();
                    return None;
                };
                decoded.push(ch);
                self.pos += ch.len_utf8();
            }
        }
    }

    fn decode_unicode(&mut self, codepoint: u32) -> char {
        let combined = if (0xD800..=0xDBFF).contains(&codepoint) {
            if self.bytes.get(self.pos) == Some(&b'\\')
                && self.bytes.get(self.pos + 1) == Some(&b'u')
            {
                match parse_hex4(self.bytes, self.pos + 2) {
                    Some(low) if (0xDC00..=0xDFFF).contains(&low) => {
                        self.pos += 6;
                        Some(0x10000 + ((codepoint - 0xD800) << 10) + (low - 0xDC00))
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else if (0xDC00..=0xDFFF).contains(&codepoint) {
            None
        } else {
            Some(codepoint)
        };
        combined.and_then(char::from_u32).unwrap_or('\u{fffd}')
    }

    fn parse_object(&mut self) -> JsonNode {
        if self.depth >= MAX_JSON_DEPTH {
            self.stop();
            return JsonNode::Object(Vec::new());
        }
        self.depth += 1;
        let node = self.parse_object_body();
        self.depth -= 1;
        node
    }

    fn parse_object_body(&mut self) -> JsonNode {
        self.pos += 1;
        let mut members = Vec::new();
        let mut first = true;
        loop {
            if self.stopped.is_some() {
                return JsonNode::Object(members);
            }
            self.skip_trivia();
            if self.stopped.is_some() {
                return JsonNode::Object(members);
            }
            let Some(&byte) = self.bytes.get(self.pos) else {
                self.stop();
                return JsonNode::Object(members);
            };
            if first && byte == b'}' {
                self.pos += 1;
                return JsonNode::Object(members);
            }
            if byte != b'"' {
                self.stop();
                return JsonNode::Object(members);
            }
            let Some((key, _, _)) = self.parse_string() else {
                return JsonNode::Object(members);
            };
            self.skip_trivia();
            if self.stopped.is_some() {
                return JsonNode::Object(members);
            }
            if self.bytes.get(self.pos) != Some(&b':') {
                self.stop();
                return JsonNode::Object(members);
            }
            self.pos += 1;
            let value = self.parse_value();
            if self.stopped.is_some() {
                return JsonNode::Object(members);
            }
            members.push((key, value));
            self.skip_trivia();
            if self.stopped.is_some() {
                return JsonNode::Object(members);
            }
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                    first = false;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return JsonNode::Object(members);
                }
                _ => {
                    self.stop();
                    return JsonNode::Object(members);
                }
            }
        }
    }

    fn parse_array(&mut self) -> JsonNode {
        if self.depth >= MAX_JSON_DEPTH {
            self.stop();
            return JsonNode::Array(Vec::new());
        }
        self.depth += 1;
        let node = self.parse_array_body();
        self.depth -= 1;
        node
    }

    fn parse_array_body(&mut self) -> JsonNode {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_trivia();
        if self.stopped.is_some() {
            return JsonNode::Array(items);
        }
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return JsonNode::Array(items);
        }
        loop {
            if self.stopped.is_some() {
                return JsonNode::Array(items);
            }
            let value = self.parse_value();
            if self.stopped.is_some() {
                return JsonNode::Array(items);
            }
            items.push(value);
            self.skip_trivia();
            if self.stopped.is_some() {
                return JsonNode::Array(items);
            }
            match self.bytes.get(self.pos) {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return JsonNode::Array(items);
                }
                _ => {
                    self.stop();
                    return JsonNode::Array(items);
                }
            }
        }
    }
}

fn parse_hex4(bytes: &[u8], start: usize) -> Option<u32> {
    let mut value = 0u32;
    for offset in 0..4 {
        let byte = *bytes.get(start + offset)?;
        let digit = match byte {
            b'0'..=b'9' => u32::from(byte - b'0'),
            b'a'..=b'f' => u32::from(byte - b'a') + 10,
            b'A'..=b'F' => u32::from(byte - b'A') + 10,
            _ => return None,
        };
        value = (value << 4) | digit;
    }
    Some(value)
}

/// Hand lexer mirroring the ENV_RE alternatives at
/// `crates/camel-dsl/src/env_interpolation.rs:78` (lexically only, never
/// resolved). Returns the matched span length at `pos`, if any.
fn splice_len(bytes: &[u8], pos: usize) -> Option<usize> {
    // Alternative 1: `$${(?:env|arg):[^}]*}`
    if bytes.get(pos..pos + 3) == Some(b"$${".as_slice()) {
        if let Some(ns_len) = match_namespace_colon(bytes, pos + 3) {
            let mut end = pos + 3 + ns_len;
            while let Some(&byte) = bytes.get(end) {
                if byte == b'}' {
                    return Some(end + 1 - pos);
                }
                end += 1;
            }
        }
        // Alternative 2: `$$`
        return Some(2);
    }
    // Alternative 3: `${(env|arg):[A-Za-z_][A-Za-z0-9_]*(?::-([^}]*))?\}`
    if bytes.get(pos..pos + 2) == Some(b"${".as_slice()) {
        let ns_len = match_namespace_colon(bytes, pos + 2)?;
        let name_start = pos + 2 + ns_len;
        let first = *bytes.get(name_start)?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        let mut end = name_start + 1;
        while let Some(&byte) = bytes.get(end) {
            if byte.is_ascii_alphanumeric() || byte == b'_' {
                end += 1;
            } else {
                break;
            }
        }
        if bytes.get(end) == Some(&b'}') {
            return Some(end + 1 - pos);
        }
        if bytes.get(end..end + 2) == Some(b":-".as_slice()) {
            let mut close = end + 2;
            while let Some(&byte) = bytes.get(close) {
                if byte == b'}' {
                    return Some(close + 1 - pos);
                }
                close += 1;
            }
            return None;
        }
    }
    if bytes.get(pos..pos + 2) == Some(b"$$".as_slice()) {
        return Some(2);
    }
    None
}

fn match_namespace_colon(bytes: &[u8], pos: usize) -> Option<usize> {
    for namespace in [b"env:".as_slice(), b"arg:".as_slice()] {
        if bytes.get(pos..pos + namespace.len()) == Some(namespace) {
            return Some(namespace.len());
        }
    }
    None
}

fn object_get<'a>(members: &'a [(String, JsonNode)], key: &str) -> Option<&'a JsonNode> {
    members
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn is_minijinja_mapping(members: &[(String, JsonNode)]) -> bool {
    matches!(
        object_get(members, "language"),
        Some(JsonNode::String { decoded, .. }) if decoded == "minijinja"
    ) && matches!(object_get(members, "source"), Some(JsonNode::String { .. }))
}

fn collect_json_offenses(root: &JsonNode, raw: &str, offenses: &mut Vec<ScanOffense>) {
    let JsonNode::Object(root_members) = root else {
        return;
    };
    let Some(JsonNode::Array(templates)) = object_get(root_members, "templates") else {
        return;
    };
    for template in templates {
        let JsonNode::Object(members) = template else {
            continue;
        };
        let template_id = match object_get(members, "id") {
            Some(JsonNode::String { decoded, .. }) => decoded.clone(),
            _ => String::new(),
        };
        if let Some(routes) = object_get(members, "routes") {
            walk_json_value(routes, "routes", &template_id, raw, offenses);
        }
    }
}

fn walk_json_value(
    node: &JsonNode,
    path: &str,
    template_id: &str,
    raw: &str,
    offenses: &mut Vec<ScanOffense>,
) {
    match node {
        JsonNode::String {
            wire_start,
            wire_end,
            ..
        } => {
            let Some(body) = raw.get(*wire_start..*wire_end) else {
                return;
            };
            if let Some((offset, token)) = find_unescaped_templated_env_token(body) {
                offenses.push(ScanOffense {
                    template_id: template_id.to_string(),
                    location: path.to_string(),
                    offset,
                    token,
                    tagged_band: false,
                });
            }
        }
        JsonNode::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let child_path = format!("{path}[{index}]");
                walk_json_value(item, &child_path, template_id, raw, offenses);
            }
        }
        JsonNode::Object(members) => {
            let exempt_plain_source = is_minijinja_mapping(members);
            for (key, value) in members {
                if exempt_plain_source && key == "source" {
                    continue;
                }
                let child_path = format!("{path}.{key}");
                walk_json_value(value, &child_path, template_id, raw, offenses);
            }
        }
        JsonNode::Other => {}
    }
}

#[derive(Debug, Clone)]
pub(crate) struct YamlScanOutcome {
    pub offenses: Vec<ScanOffense>,
    pub parse_ok: bool,
}

pub(crate) fn scan_raw_yaml(raw: &str) -> YamlScanOutcome {
    let Ok(root) = serde_yml::from_str::<serde_yml::Value>(raw) else {
        return YamlScanOutcome {
            offenses: Vec::new(),
            parse_ok: false,
        };
    };
    let tagged_band = yaml_contains_tagged(&root);
    let mut candidates = Vec::new();
    collect_yaml_candidates(&root, &mut candidates);
    let offenses = candidates
        .into_iter()
        .filter_map(|candidate| {
            let hit = if tagged_band {
                find_templated_env_token_any_parity(&candidate.scalar)
            } else {
                find_unescaped_templated_env_token(&candidate.scalar)
            };
            hit.map(|(offset, token)| ScanOffense {
                template_id: candidate.template_id,
                location: candidate.location,
                offset,
                token,
                tagged_band,
            })
        })
        .collect();
    YamlScanOutcome {
        offenses,
        parse_ok: true,
    }
}

struct YamlCandidate {
    template_id: String,
    location: String,
    scalar: String,
}

fn yaml_contains_tagged(value: &serde_yml::Value) -> bool {
    match value {
        serde_yml::Value::Tagged(_) => true,
        serde_yml::Value::Mapping(map) => map.iter().any(|(_, value)| yaml_contains_tagged(value)),
        serde_yml::Value::Sequence(sequence) => sequence.iter().any(yaml_contains_tagged),
        _ => false,
    }
}

fn yaml_untag(value: &serde_yml::Value) -> &serde_yml::Value {
    let mut current = value;
    while let serde_yml::Value::Tagged(tagged) = current {
        current = tagged.value();
    }
    current
}

fn is_minijinja_yaml_mapping(map: &serde_yml::Mapping) -> bool {
    matches!(
        map.get("language"),
        Some(serde_yml::Value::String(language)) if language == "minijinja"
    ) && matches!(map.get("source"), Some(serde_yml::Value::String(_)))
}

fn collect_yaml_candidates(root: &serde_yml::Value, candidates: &mut Vec<YamlCandidate>) {
    let serde_yml::Value::Mapping(root_map) = yaml_untag(root) else {
        return;
    };
    let Some(serde_yml::Value::Sequence(templates)) = root_map.get("templates").map(yaml_untag)
    else {
        return;
    };
    for template in templates {
        let serde_yml::Value::Mapping(members) = yaml_untag(template) else {
            continue;
        };
        let template_id = match members.get("id").map(yaml_untag) {
            Some(serde_yml::Value::String(id)) => id.clone(),
            _ => String::new(),
        };
        if let Some(routes) = members.get("routes") {
            collect_yaml_value(routes, "routes", &template_id, candidates);
        }
    }
}

fn collect_yaml_value(
    value: &serde_yml::Value,
    path: &str,
    template_id: &str,
    candidates: &mut Vec<YamlCandidate>,
) {
    match value {
        serde_yml::Value::String(scalar) => candidates.push(YamlCandidate {
            template_id: template_id.to_string(),
            location: path.to_string(),
            scalar: scalar.clone(),
        }),
        serde_yml::Value::Sequence(sequence) => {
            for (index, item) in sequence.iter().enumerate() {
                let child_path = format!("{path}[{index}]");
                collect_yaml_value(item, &child_path, template_id, candidates);
            }
        }
        serde_yml::Value::Mapping(map) => {
            let exempt_plain_source = is_minijinja_yaml_mapping(map);
            for (key, member) in map.iter() {
                if exempt_plain_source && key == "source" {
                    continue;
                }
                let child_path = format!("{path}.{key}");
                collect_yaml_value(member, &child_path, template_id, candidates);
            }
        }
        serde_yml::Value::Tagged(tagged) => {
            collect_yaml_value(tagged.value(), path, template_id, candidates);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        find_templated_env_token_any_parity, find_unescaped_templated_env_token, scan_raw_json,
        scan_raw_yaml,
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn odd_runs_detected_with_byte_offsets() {
        assert_eq!(
            find_unescaped_templated_env_token("{env:X_{{p}}"),
            None,
            "run 0 is not a token"
        );
        assert_eq!(
            find_unescaped_templated_env_token("${env:X_{{p}}"),
            Some((0, "${env:X_{{".to_string())),
            "run 1 is unescaped"
        );
        assert_eq!(
            find_unescaped_templated_env_token("$${env:X_{{p}}"),
            None,
            "run 2 is escaped"
        );
        assert_eq!(
            find_unescaped_templated_env_token("$$${env:X_{{p}}"),
            Some((0, "$$${env:X_{{".to_string())),
            "run 3 is unescaped"
        );
        assert_eq!(
            find_unescaped_templated_env_token("$$$${env:X_{{p}}"),
            None,
            "run 4 is escaped"
        );
        assert_eq!(
            find_unescaped_templated_env_token("$$$$${env:X_{{p}}"),
            Some((0, "$$$$${env:X_{{".to_string())),
            "run 5 is unescaped"
        );
        assert_eq!(
            find_unescaped_templated_env_token("a ${env:N_{{x}}}"),
            Some((2, "${env:N_{{".to_string())),
            "offset points at the dollar run start"
        );
    }

    #[test]
    fn any_parity_requires_at_least_one_dollar() {
        assert_eq!(
            find_templated_env_token_any_parity("${env:A_{{b}}"),
            Some((0, "${env:A_{{".to_string())),
            "run 1 accepted"
        );
        assert_eq!(
            find_templated_env_token_any_parity("$${env:A_{{b}}"),
            Some((0, "$${env:A_{{".to_string())),
            "run 2 accepted"
        );
        assert_eq!(
            find_templated_env_token_any_parity("{env:A_{{b}}"),
            None,
            "zero dollars is not a token"
        );
    }

    #[test]
    fn name_segment_grammar() {
        for body in ["${env:X-Y{{p}}", "${env:{{p}}}", "${env:X_}"] {
            assert_eq!(
                find_unescaped_templated_env_token(body),
                None,
                "unescaped scan rejects {body:?}"
            );
            assert_eq!(
                find_templated_env_token_any_parity(body),
                None,
                "any-parity scan rejects {body:?}"
            );
        }
    }

    #[test]
    fn json_wire_byte_parity() {
        let raw = r#"{"templates": [{"id": "t", "routes": [{"from": "\u0024${env:X_{{p}}}"}]}]}"#;
        let outcome = scan_raw_json(raw);
        assert!(outcome.scan_complete, "structural scan must complete");
        assert_eq!(outcome.offenses.len(), 1, "wire has one literal $");
        let offense = &outcome.offenses[0];
        assert_eq!(offense.template_id, "t");
        assert_eq!(offense.location, "routes[0].from");
        let wire = r#"\u0024${env:X_{{p}}}"#;
        assert_eq!(offense.offset, 6, "offset points at the wire $");
        assert_eq!(wire.as_bytes()[offense.offset], b'$');
        assert_eq!(offense.token, "${env:X_{{");
        assert!(!offense.tagged_band, "JSON has no tagged band");
    }

    #[test]
    fn json_escaped_no_wire_dollar_not_offense() {
        let raw = r#"{"templates": [{"id": "t", "routes": [{"from": "\u0024{env:X_{{p}}}"}]}]}"#;
        let outcome = scan_raw_json(raw);
        assert!(outcome.scan_complete, "structural scan must complete");
        assert!(outcome.offenses.is_empty(), "wire has no literal $");
    }

    #[test]
    fn json_spliceable_fragments_skipped() {
        let raws = [
            r#"{"port": ${env:PORT:-8084}, "templates": [{"id": "t", "routes": [{"from": "${env:X_{{p}}}"}]}]}"#,
            r#"{ ${env:EMPTY:-} "templates": [{"id": "t", "routes": [{"from": "${env:X_{{p}}}"}]}]}"#,
        ];
        for raw in raws {
            let outcome = scan_raw_json(raw);
            assert!(
                outcome.scan_complete,
                "spliceable fragments skipped structurally in {raw:?}"
            );
            assert_eq!(
                outcome.offenses.len(),
                1,
                "one offense after skipped fragment in {raw:?}"
            );
            assert_eq!(outcome.offenses[0].location, "routes[0].from");
            assert_eq!(outcome.offenses[0].template_id, "t");
        }
    }

    #[test]
    fn json_stops_at_first_non_spliceable_fragment() {
        let raw = r#"{"$schema": ${env:Q}$x${env:Q}, "templates": [{"id": "t", "routes": [{"from": "${env:X_{{p}}}"}]}]}"#;
        let (outcome, events) = capture_debugs(|| scan_raw_json(raw));
        assert!(
            outcome.offenses.is_empty(),
            "no strings scanned before stop"
        );
        assert!(!outcome.scan_complete, "scanner stopped at $x");
        assert_eq!(events.len(), 1, "exactly one stop debug event");
        assert!(
            events[0].contains(
                "template env scan stopped at non-spliceable fragment; strings after it are not scanned"
            ),
            "unexpected debug event: {}",
            events[0]
        );
    }

    #[test]
    fn json_minijinja_source_skipped_sibling_scanned() {
        let raw = r#"{"templates": [{"id": "t", "routes": [{"steps": [{"language": "minijinja", "source": "${env:X_{{p}} ok", "note": "${env:X_{{p}}"}]}]}]}"#;
        let outcome = scan_raw_json(raw);
        assert!(outcome.scan_complete, "structural scan must complete");
        assert_eq!(outcome.offenses.len(), 1, "only the note sibling offends");
        assert_eq!(outcome.offenses[0].location, "routes[0].steps[0].note");
        assert_eq!(outcome.offenses[0].template_id, "t");
    }

    #[test]
    fn json_deep_nesting_stops_not_crashes() {
        let raw = "[".repeat(500);
        let outcome = scan_raw_json(&raw);
        assert!(!outcome.scan_complete, "deep nesting stops scanning");
        assert!(outcome.offenses.is_empty(), "no strings in nested arrays");
    }

    #[test]
    fn yaml_decoded_scan_catches_escaped_spelling() {
        let raw =
            "templates:\n  - id: t\n    routes:\n      - from: \"timer:${\\u0065nv:X_{{p}}}\"";
        let outcome = scan_raw_yaml(raw);
        assert!(outcome.parse_ok, "raw YAML tree parses");
        assert_eq!(
            outcome.offenses.len(),
            1,
            "escaped spelling decoded to token"
        );
        let offense = &outcome.offenses[0];
        assert_eq!(offense.template_id, "t");
        assert_eq!(offense.location, "routes[0].from");
        assert_eq!(offense.offset, 6, "offset is into the decoded scalar");
        assert_eq!(offense.token, "${env:X_{{");
        assert!(!offense.tagged_band, "untagged document stays out of band");
    }

    #[test]
    fn yaml_tagged_document_sets_band_and_rejects_any_parity() {
        let raw = "templates:\n  - id: t\n    routes:\n      - from: !custom \"timer:\\u0024${env:X_{{p}}}\"";
        let outcome = scan_raw_yaml(raw);
        assert!(outcome.parse_ok, "raw YAML tree parses");
        assert_eq!(
            outcome.offenses.len(),
            1,
            "any-parity rule catches the token"
        );
        let offense = &outcome.offenses[0];
        assert_eq!(offense.template_id, "t");
        assert_eq!(offense.location, "routes[0].from");
        assert!(offense.tagged_band, "tagged document sets the band flag");
    }

    #[test]
    fn yaml_minijinja_source_skipped_sibling_scanned() {
        let raw = "templates:\n  - id: t\n    routes:\n      - script:\n          language: minijinja\n          source: \"${env:X_{{p}} ok\"\n          note: \"${env:X_{{p}}}\"\n";
        let outcome = scan_raw_yaml(raw);
        assert!(outcome.parse_ok, "raw YAML tree parses");
        assert_eq!(outcome.offenses.len(), 1, "only the note sibling offends");
        assert_eq!(outcome.offenses[0].location, "routes[0].script.note");
        assert_eq!(outcome.offenses[0].template_id, "t");
    }

    #[test]
    fn yaml_unparseable_raw_tree_skips() {
        let raw = "templates: [unclosed";
        let outcome = scan_raw_yaml(raw);
        assert!(!outcome.parse_ok, "unparseable raw tree skips the scan");
        assert!(outcome.offenses.is_empty());
    }

    struct DebugMessageVisitor<'a>(&'a mut Option<String>);

    impl tracing::field::Visit for DebugMessageVisitor<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                *self.0 = Some(format!("{value:?}"));
            }
        }
    }

    struct DebugCaptureLayer {
        events: Arc<Mutex<Vec<String>>>,
    }

    impl<S> tracing_subscriber::Layer<S> for DebugCaptureLayer
    where
        S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if *event.metadata().level() != tracing::Level::DEBUG {
                return;
            }
            let mut slot = None;
            event.record(&mut DebugMessageVisitor(&mut slot));
            if let Some(message) = slot {
                self.events.lock().expect("capture lock").push(message);
            }
        }
    }

    fn capture_debugs<T>(body: impl FnOnce() -> T) -> (T, Vec<String>) {
        use tracing_subscriber::prelude::*;
        crate::test_support::ensure_global_tracing_default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let guard = tracing_subscriber::registry()
            .with(DebugCaptureLayer {
                events: Arc::clone(&events),
            })
            .set_default();
        let out = body();
        drop(guard);
        let captured = events.lock().expect("capture lock").clone();
        (out, captured)
    }
}
