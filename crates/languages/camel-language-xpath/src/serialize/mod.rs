//! Serialization helpers for `NodesetSerialization::SubtreeXml`.

use std::collections::{BTreeMap, HashMap};

use camel_api::ExpressionErrorClass;
use camel_language_api::LanguageError;
use sxd_document::dom::Attribute;
use sxd_document::dom::ChildOfElement;
use sxd_document::dom::Element;
use sxd_xpath::nodeset::Node;

/// Why a subtree serialization was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SerializeRefusal {
    InvalidChar,
    CarriageReturn,
    ColonPiTarget,
    ReservedPair,
    BudgetExceeded,
}

impl SerializeRefusal {
    pub(crate) fn to_language_error(self) -> LanguageError {
        let (class, detail) = match self {
            Self::InvalidChar => (
                ExpressionErrorClass::Runtime,
                "serialized content contains a character not valid in XML 1.0",
            ),
            Self::CarriageReturn => (
                ExpressionErrorClass::Runtime,
                "comment or processing-instruction data contains a carriage return",
            ),
            Self::ColonPiTarget => (
                ExpressionErrorClass::Runtime,
                "processing-instruction target is not an NCName",
            ),
            Self::ReservedPair => (
                ExpressionErrorClass::Runtime,
                "namespace binding uses a reserved prefix or namespace URI",
            ),
            Self::BudgetExceeded => (
                ExpressionErrorClass::Limit,
                "serialized subtree output exceeds maximum allowed size",
            ),
        };
        LanguageError::EvalFailure {
            class,
            position: None,
            detail: Some(detail.into()),
        }
    }
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// Test-only observation instruments. Each counter is thread-local so tests
/// can inspect one another's call sites without sharing state.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::RefCell;

    thread_local! {
        static CHARGE_LOG: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
        static APPENDED: RefCell<String> = const { RefCell::new(String::new()) };
        static MATERIALIZATIONS: RefCell<usize> = const { RefCell::new(0) };
    }

    /// Handle to the per-thread charge log.
    pub(crate) struct ChargeHook;

    impl ChargeHook {
        pub(crate) fn reset(&self) {
            CHARGE_LOG.with(|log| log.borrow_mut().clear());
        }

        pub(crate) fn record(&self, len: usize) {
            CHARGE_LOG.with(|log| log.borrow_mut().push(len));
        }

        pub(crate) fn log(&self) -> Vec<usize> {
            CHARGE_LOG.with(|log| log.borrow().clone())
        }

        pub(crate) fn sum(&self) -> usize {
            CHARGE_LOG.with(|log| log.borrow().iter().sum())
        }
    }

    pub(crate) fn charge_hook() -> ChargeHook {
        ChargeHook
    }

    /// Handle to the per-thread append observer.
    pub(crate) struct AppendObserver;

    impl AppendObserver {
        pub(crate) fn reset(&self) {
            APPENDED.with(|buf| buf.borrow_mut().clear());
        }

        pub(crate) fn record(&self, s: &str) {
            APPENDED.with(|buf| buf.borrow_mut().push_str(s));
        }

        pub(crate) fn snapshot(&self) -> String {
            APPENDED.with(|buf| buf.borrow().clone())
        }
    }

    pub(crate) fn append_observer() -> AppendObserver {
        AppendObserver
    }

    /// Handle to the per-thread non-element materialization counter.
    pub(crate) struct MaterializationHook;

    impl MaterializationHook {
        pub(crate) fn reset(&self) {
            MATERIALIZATIONS.with(|count| *count.borrow_mut() = 0);
        }

        pub(crate) fn record(&self) {
            MATERIALIZATIONS.with(|count| *count.borrow_mut() += 1);
        }

        pub(crate) fn read(&self) -> usize {
            MATERIALIZATIONS.with(|count| *count.borrow())
        }
    }

    pub(crate) fn materialization_hook() -> MaterializationHook {
        MaterializationHook
    }
}

/// Byte budget for one subtree serialization.
pub(crate) struct Budget {
    remaining: usize,
    charged: usize,
}

impl Budget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            charged: 0,
        }
    }

    /// Charge `len` bytes. Refuses without mutating when `len` exceeds the
    /// remaining budget; an exact fit or a zero-byte chunk is allowed.
    pub(crate) fn charge(&mut self, len: usize) -> Result<(), SerializeRefusal> {
        let remaining = self
            .remaining
            .checked_sub(len)
            .ok_or(SerializeRefusal::BudgetExceeded)?;
        let charged = self
            .charged
            .checked_add(len)
            .ok_or(SerializeRefusal::BudgetExceeded)?;
        self.remaining = remaining;
        self.charged = charged;
        #[cfg(test)]
        hooks::charge_hook().record(len);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn charged(&self) -> usize {
        self.charged
    }
}

/// Single funnel for output writes; the append observer sees every write.
fn append(out: &mut String, s: &str) {
    #[cfg(test)]
    hooks::append_observer().record(s);
    out.push_str(s);
}

/// Escaped byte length of `s` as text content.
fn escaped_len_text(s: &str) -> Result<usize, SerializeRefusal> {
    let mut len = s.len();
    for c in s.chars() {
        let delta = match c {
            '&' | '\r' => 4,
            '<' | '>' => 3,
            _ => continue,
        };
        len = len
            .checked_add(delta)
            .ok_or(SerializeRefusal::BudgetExceeded)?;
    }
    Ok(len)
}

/// Escaped byte length of `s` as a double-quoted attribute value.
fn escaped_len_attr(s: &str) -> Result<usize, SerializeRefusal> {
    let mut len = s.len();
    for c in s.chars() {
        let delta = match c {
            '&' | '\r' | '\n' | '\t' => 4,
            '"' => 5,
            '<' => 3,
            _ => continue,
        };
        len = len
            .checked_add(delta)
            .ok_or(SerializeRefusal::BudgetExceeded)?;
    }
    Ok(len)
}

/// Append `s` escaped as XML text content.
fn write_escaped_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => append(out, "&amp;"),
            '<' => append(out, "&lt;"),
            '>' => append(out, "&gt;"),
            '\r' => append(out, "&#xD;"),
            other => {
                let mut buf = [0u8; 4];
                append(out, other.encode_utf8(&mut buf));
            }
        }
    }
}

/// Append `s` escaped as a double-quoted attribute value.
fn write_escaped_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => append(out, "&amp;"),
            '<' => append(out, "&lt;"),
            '"' => append(out, "&quot;"),
            '\n' => append(out, "&#xA;"),
            '\r' => append(out, "&#xD;"),
            '\t' => append(out, "&#x9;"),
            other => {
                let mut buf = [0u8; 4];
                append(out, other.encode_utf8(&mut buf));
            }
        }
    }
}

/// `Char` production of XML 1.0.
fn is_xml_1_0_char(c: char) -> bool {
    matches!(
        c as u32,
        0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

/// Refuse on the first character not valid in XML 1.0.
fn check_chars(s: &str) -> Result<(), SerializeRefusal> {
    if s.chars().any(|c| !is_xml_1_0_char(c)) {
        return Err(SerializeRefusal::InvalidChar);
    }
    Ok(())
}

// --- Element serializer (Task 1.4) ---

/// Logically equal URIs: pooled DOM strings compare by `(ptr, len)` identity
/// (the Package string pool interns by content, probe fact 1); the non-pooled
/// `XML_NS` constant compares bytewise (fixed length, O(1)).
fn uri_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if std::ptr::eq(a.as_ptr(), b.as_ptr()) {
        return true;
    }
    a.len() == XML_NS.len() && a == XML_NS && b == XML_NS
}

fn binding_matches(current: Option<&str>, desired: &str) -> bool {
    match current {
        Some(active) => uri_eq(active, desired),
        None => false,
    }
}

/// Reserved-pair rule: fail closed before emission.
fn check_reserved_pair(prefix: Option<&str>, uri: &str) -> Result<(), SerializeRefusal> {
    match prefix {
        Some("xml") => {
            if uri != XML_NS {
                return Err(SerializeRefusal::ReservedPair);
            }
        }
        Some("xmlns") => return Err(SerializeRefusal::ReservedPair),
        Some(_) | None => {
            if uri == XML_NS || uri == XMLNS_NS {
                return Err(SerializeRefusal::ReservedPair);
            }
        }
    }
    Ok(())
}

enum DefaultDecl<'d> {
    Set(&'d str),
    Reset,
}

enum Undo<'d> {
    Prefix { key: &'d str, old: Option<&'d str> },
    Default(Option<&'d str>),
}

struct Frame<'d> {
    element: Element<'d>,
    children: Vec<ChildOfElement<'d>>,
    next: usize,
    undo: Vec<Undo<'d>>,
}

fn write_qname(prefix: Option<&str>, local: &str, out: &mut String) {
    if let Some(p) = prefix {
        append(out, p);
        append(out, ":");
    }
    append(out, local);
}

fn qname_len(prefix: Option<&str>, local: &str) -> Result<usize, SerializeRefusal> {
    match prefix {
        Some(p) => add_checked(add_checked(p.len(), 1)?, local.len()),
        None => Ok(local.len()),
    }
}

fn rollback<'d>(
    undo: Vec<Undo<'d>>,
    bindings: &mut HashMap<&'d str, Option<&'d str>>,
    default: &mut Option<&'d str>,
) {
    for entry in undo.into_iter().rev() {
        match entry {
            Undo::Prefix { key, old } => match old {
                Some(uri) => {
                    bindings.insert(key, Some(uri));
                }
                None => {
                    bindings.remove(key);
                }
            },
            Undo::Default(old) => *default = old,
        }
    }
}

fn add_checked(len: usize, extra: usize) -> Result<usize, SerializeRefusal> {
    len.checked_add(extra)
        .ok_or(SerializeRefusal::BudgetExceeded)
}

fn emit_default_decl<'d>(
    decl: DefaultDecl<'d>,
    default: &mut Option<&'d str>,
    budget: &mut Budget,
    out: &mut String,
    undo: &mut Vec<Undo<'d>>,
) -> Result<(), SerializeRefusal> {
    match decl {
        DefaultDecl::Set(uri) => {
            let escaped = escaped_len_attr(uri)?;
            let total = add_checked(9, escaped)?;
            budget.charge(total)?;
            let old = *default;
            append(out, " xmlns=\"");
            write_escaped_attr(uri, out);
            append(out, "\"");
            *default = Some(uri);
            undo.push(Undo::Default(old));
        }
        DefaultDecl::Reset => {
            budget.charge(9)?;
            let old = *default;
            append(out, " xmlns=\"");
            append(out, "\"");
            *default = None;
            undo.push(Undo::Default(old));
        }
    }
    Ok(())
}

fn emit_prefix_decl<'d>(
    prefix: &'d str,
    uri: &'d str,
    bindings: &mut HashMap<&'d str, Option<&'d str>>,
    budget: &mut Budget,
    out: &mut String,
    undo: &mut Vec<Undo<'d>>,
) -> Result<(), SerializeRefusal> {
    let escaped = escaped_len_attr(uri)?;
    let total = add_checked(add_checked(10, prefix.len())?, escaped)?;
    budget.charge(total)?;
    let old = bindings.insert(prefix, Some(uri)).flatten();
    append(out, " xmlns:");
    append(out, prefix);
    append(out, "=\"");
    write_escaped_attr(uri, out);
    append(out, "\"");
    undo.push(Undo::Prefix { key: prefix, old });
    Ok(())
}

fn emit_attribute(
    attr: Attribute<'_>,
    budget: &mut Budget,
    out: &mut String,
) -> Result<(), SerializeRefusal> {
    let prefix = attr.preferred_prefix();
    let local = attr.name().local_part();
    let value = attr.value();
    let escaped = escaped_len_attr(value)?;
    let name_len = qname_len(prefix, local)?;
    let total = add_checked(
        add_checked(add_checked(add_checked(1, name_len)?, 2)?, escaped)?,
        1,
    )?;
    budget.charge(total)?;
    append(out, " ");
    write_qname(prefix, local, out);
    append(out, "=\"");
    write_escaped_attr(value, out);
    append(out, "\"");
    Ok(())
}

fn write_start_tag<'d>(
    element: Element<'d>,
    bindings: &mut HashMap<&'d str, Option<&'d str>>,
    default: &mut Option<&'d str>,
    budget: &mut Budget,
    out: &mut String,
    undo: &mut Vec<Undo<'d>>,
) -> Result<Vec<ChildOfElement<'d>>, SerializeRefusal> {
    let name = element.name();
    let tag_prefix = element.preferred_prefix();
    let tag_local = name.local_part();
    let attributes = element.attributes();

    // Default declaration (unprefixed element only).
    let default_decl = if tag_prefix.is_none() {
        match name.namespace_uri() {
            Some(uri) => {
                check_reserved_pair(None, uri)?;
                let current = *default;
                if binding_matches(current, uri) {
                    None
                } else {
                    check_chars(uri)?;
                    Some(DefaultDecl::Set(uri))
                }
            }
            None => {
                if default.is_some() {
                    Some(DefaultDecl::Reset)
                } else {
                    None
                }
            }
        }
    } else {
        None
    };

    // Required prefixed bindings from the tag and its attributes.
    let mut required: Vec<(&'d str, &'d str)> = Vec::new();
    if let Some(prefix) = tag_prefix
        && let Some(uri) = name.namespace_uri()
    {
        required.push((prefix, uri));
    }
    for attr in &attributes {
        if let Some(prefix) = attr.preferred_prefix()
            && let Some(uri) = attr.name().namespace_uri()
        {
            required.push((prefix, uri));
        }
    }

    let mut emit_prefixes: BTreeMap<&'d str, &'d str> = BTreeMap::new();
    for &(prefix, uri) in &required {
        check_reserved_pair(Some(prefix), uri)?;
        let current = emit_prefixes
            .get(prefix)
            .copied()
            .or_else(|| bindings.get(prefix).copied().flatten());
        if !binding_matches(current, uri) {
            emit_prefixes.insert(prefix, uri);
        }
    }
    for uri in emit_prefixes.values() {
        check_chars(uri)?;
    }

    // Validate attribute payloads before emitting any bytes of the tag.
    for attr in &attributes {
        check_chars(attr.value())?;
    }

    let children = element.children();
    let empty = children.is_empty();
    let has_decls = default_decl.is_some() || !emit_prefixes.is_empty();
    let has_attrs = !attributes.is_empty();
    let tag_name_len = qname_len(tag_prefix, tag_local)?;
    let close = if empty { "/>" } else { ">" };

    if !has_decls && !has_attrs {
        let total = add_checked(add_checked(1, tag_name_len)?, close.len())?;
        budget.charge(total)?;
        append(out, "<");
        write_qname(tag_prefix, tag_local, out);
        append(out, close);
    } else {
        let fragment_len = add_checked(1, tag_name_len)?;
        budget.charge(fragment_len)?;
        append(out, "<");
        write_qname(tag_prefix, tag_local, out);

        if let Some(decl) = default_decl {
            emit_default_decl(decl, default, budget, out, undo)?;
        }
        for (&prefix, &uri) in &emit_prefixes {
            emit_prefix_decl(prefix, uri, bindings, budget, out, undo)?;
        }
        for attr in attributes {
            emit_attribute(attr, budget, out)?;
        }

        budget.charge(close.len())?;
        append(out, close);
    }

    Ok(children)
}

fn write_text(text: &str, budget: &mut Budget, out: &mut String) -> Result<(), SerializeRefusal> {
    check_chars(text)?;
    let len = escaped_len_text(text)?;
    budget.charge(len)?;
    write_escaped_text(text, out);
    Ok(())
}

fn write_comment(
    text: &str,
    budget: &mut Budget,
    out: &mut String,
) -> Result<(), SerializeRefusal> {
    check_chars(text)?;
    if text.contains('\r') {
        return Err(SerializeRefusal::CarriageReturn);
    }
    let len = add_checked(text.len(), 7)?;
    budget.charge(len)?;
    append(out, "<!--");
    append(out, text);
    append(out, "-->");
    Ok(())
}

fn write_pi(
    target: &str,
    value: Option<&str>,
    budget: &mut Budget,
    out: &mut String,
) -> Result<(), SerializeRefusal> {
    check_chars(target)?;
    if target.contains(':') {
        return Err(SerializeRefusal::ColonPiTarget);
    }
    match value {
        None => {
            let len = add_checked(target.len(), 4)?;
            budget.charge(len)?;
            append(out, "<?");
            append(out, target);
            append(out, "?>");
        }
        Some(data) => {
            check_chars(data)?;
            if data.contains('\r') {
                return Err(SerializeRefusal::CarriageReturn);
            }
            let len = add_checked(add_checked(target.len(), 5)?, data.len())?;
            budget.charge(len)?;
            append(out, "<?");
            append(out, target);
            append(out, " ");
            append(out, data);
            append(out, "?>");
        }
    }
    Ok(())
}

fn write_end_tag(
    element: Element<'_>,
    budget: &mut Budget,
    out: &mut String,
) -> Result<(), SerializeRefusal> {
    let prefix = element.preferred_prefix();
    let local = element.name().local_part();
    let name_len = qname_len(prefix, local)?;
    let len = add_checked(add_checked(2, name_len)?, 1)?;
    budget.charge(len)?;
    append(out, "</");
    write_qname(prefix, local, out);
    append(out, ">");
    Ok(())
}

/// Serialize `element` and its descendants as XML (declare-at-use namespaces).
pub(crate) fn serialize_element<'d>(
    element: Element<'d>,
    budget: &mut Budget,
    out: &mut String,
) -> Result<(), SerializeRefusal> {
    let mut bindings: HashMap<&'d str, Option<&'d str>> = HashMap::new();
    bindings.insert("xml", Some(XML_NS));
    let mut default: Option<&'d str> = None;
    let mut stack: Vec<Frame<'d>> = Vec::new();

    let mut undo: Vec<Undo<'d>> = Vec::new();
    let children = write_start_tag(element, &mut bindings, &mut default, budget, out, &mut undo)?;
    if children.is_empty() {
        rollback(undo, &mut bindings, &mut default);
    } else {
        stack.push(Frame {
            element,
            children,
            next: 0,
            undo,
        });
    }

    while let Some(frame) = stack.last_mut() {
        if frame.next < frame.children.len() {
            let child = frame.children[frame.next];
            frame.next += 1;
            match child {
                ChildOfElement::Element(child_element) => {
                    let mut child_undo: Vec<Undo<'d>> = Vec::new();
                    let grandchildren = write_start_tag(
                        child_element,
                        &mut bindings,
                        &mut default,
                        budget,
                        out,
                        &mut child_undo,
                    )?;
                    if grandchildren.is_empty() {
                        rollback(child_undo, &mut bindings, &mut default);
                    } else {
                        stack.push(Frame {
                            element: child_element,
                            children: grandchildren,
                            next: 0,
                            undo: child_undo,
                        });
                    }
                }
                ChildOfElement::Text(text) => {
                    write_text(text.text(), budget, out)?;
                }
                ChildOfElement::Comment(comment) => {
                    write_comment(comment.text(), budget, out)?;
                }
                ChildOfElement::ProcessingInstruction(pi) => {
                    write_pi(pi.target(), pi.value(), budget, out)?;
                }
            }
        } else {
            let Some(finished) = stack.pop() else {
                break;
            };
            write_end_tag(finished.element, budget, out)?;
            rollback(finished.undo, &mut bindings, &mut default);
        }
    }

    Ok(())
}

/// Project the XPath 1.0 §5.1 string-value of a document root by
/// concatenating its descendant text nodes in document order. Iterative via an
/// explicit stack; each text chunk is charged (UTF-8 bytes) before it is
/// appended, so the value is never materialized ahead of the budget.
pub(crate) fn project_root_string(
    package: &sxd_document::Package,
    budget: &mut Budget,
    out: &mut String,
) -> Result<(), SerializeRefusal> {
    let mut stack = vec![Node::Root(package.as_document().root())];
    while let Some(node) = stack.pop() {
        match node {
            Node::Text(text) => {
                let chunk = text.text();
                budget.charge(chunk.len())?;
                append(out, chunk);
            }
            _ => {
                let mut children = node.children();
                children.reverse();
                stack.extend(children);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
