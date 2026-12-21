//! Executable probe facts for the `SubtreeXml` serializer contract.
//!
//! These tests pin sxd-document 0.3.2 behaviors that the serializer design in
//! `openspec/changes/xpath-nodeset-subtree/design.md` relies on as settled
//! facts (e_opus ruling 787, decision 3a). Each test name states the fact it
//! pins. They are pure sxd observations — no serializer logic lives here.

use sxd_document::parser;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// Fact 1 (ruling 3a.1): two elements declaring the same URI string in
/// separate `xmlns:*` declarations yield QName `namespace_uri` `&str` with
/// equal `as_ptr()` — the Package string pool interns by content, so pooled
/// URIs compare equal by `(ptr, len)` identity in O(1).
///
/// If this fact ever fails, `design.md` mandates the bytewise-comparison
/// fallback with the narrowed cap wording (ruling 3d).
#[test]
fn fact1_same_uri_in_separate_declarations_share_pointer_identity() {
    let package = parser::parse("<a:r xmlns:a='urn:t'><a:x xmlns:a='urn:t'/></a:r>")
        .expect("fact1 fixture must parse");
    let doc = package.as_document();
    let root = doc.root();
    let children = root.children();
    let r = match children.first() {
        Some(sxd_document::dom::ChildOfRoot::Element(e)) => e,
        other => panic!("fact1: expected element child, got {other:?}"),
    };
    let r_children = r.children();
    let x = match r_children.first() {
        Some(sxd_document::dom::ChildOfElement::Element(e)) => e,
        other => panic!("fact1: expected element child, got {other:?}"),
    };

    let r_uri = r
        .name()
        .namespace_uri()
        .expect("fact1: prefixed element must carry a namespace URI");
    let x_uri = x
        .name()
        .namespace_uri()
        .expect("fact1: prefixed element must carry a namespace URI");

    assert_eq!(r_uri, "urn:t");
    assert_eq!(x_uri, "urn:t");
    assert_eq!(
        r_uri.as_ptr(),
        x_uri.as_ptr(),
        "fact1: URIs from separate declarations must be interned to one pooled string (equal as_ptr)"
    );
    assert_eq!(r_uri.len(), x_uri.len());
}

/// Fact 2 (ruling 3a.2): sxd accepts all four namespace-ill-formed reserved
/// shapes. Recorded actual outcomes (e_opus ruling 787 probe):
/// - `<p:x xmlns:p="XML_NS"/>` parses; QName URI = XML_NS, prefix "p".
/// - `<xml:x xmlns:xml="urn:bad"/>` parses; QName URI = "urn:bad" (reserved
///   prefix bound to a foreign URI is honored literally).
/// - `<xmlns:x xmlns:xmlns="urn:x"/>` parses; QName URI = "urn:x", prefix
///   "xmlns".
/// - `<p:x xmlns:p="XMLNS_NS"/>` parses; QName URI = XMLNS_NS.
#[test]
fn fact2_reserved_pair_documents_are_accepted() {
    // (a) ordinary prefix -> XML namespace URI
    let package = parser::parse("<p:x xmlns:p='http://www.w3.org/XML/1998/namespace'/>")
        .expect("fact2a: sxd accepts xmlns:p bound to the XML namespace URI");
    let doc = package.as_document();
    let x = root_element_of(&doc);
    assert_eq!(x.name().namespace_uri(), Some(XML_NS), "fact2a URI");
    assert_eq!(x.preferred_prefix(), Some("p"), "fact2a prefix");

    // (b) reserved xml prefix -> foreign URI
    let package = parser::parse("<xml:x xmlns:xml='urn:bad'/>")
        .expect("fact2b: sxd accepts the reserved xml prefix bound to a foreign URI");
    let doc = package.as_document();
    let x = root_element_of(&doc);
    assert_eq!(x.name().namespace_uri(), Some("urn:bad"), "fact2b URI");
    assert_eq!(x.preferred_prefix(), Some("xml"), "fact2b prefix");

    // (c) xmlns used as an element prefix
    let package = parser::parse("<xmlns:x xmlns:xmlns='urn:x'/>")
        .expect("fact2c: sxd accepts xmlns as an element prefix");
    let doc = package.as_document();
    let x = root_element_of(&doc);
    assert_eq!(x.name().namespace_uri(), Some("urn:x"), "fact2c URI");
    assert_eq!(x.preferred_prefix(), Some("xmlns"), "fact2c prefix");

    // (d) ordinary prefix -> XMLNS namespace URI
    let package = parser::parse("<p:x xmlns:p='http://www.w3.org/2000/xmlns/'/>")
        .expect("fact2d: sxd accepts a prefix bound to the XMLNS namespace URI");
    let doc = package.as_document();
    let x = root_element_of(&doc);
    assert_eq!(x.name().namespace_uri(), Some(XMLNS_NS), "fact2d URI");
    assert_eq!(x.preferred_prefix(), Some("p"), "fact2d prefix");
}

/// Fact 3 (ruling 3a.3): sxd accepts a namespace "name" that is not a valid
/// URI reference. The stored string is reproduced verbatim (design contract:
/// no URI-reference validation — documented limitation).
#[test]
fn fact3_non_uri_namespace_name_is_accepted_verbatim() {
    let package = parser::parse("<p:x xmlns:p='urn:bad uri'/>")
        .expect("fact3: sxd accepts a namespace name with a space");
    let doc = package.as_document();
    let x = root_element_of(&doc);
    assert_eq!(
        x.name().namespace_uri(),
        Some("urn:bad uri"),
        "fact3: the non-URI namespace name is stored verbatim"
    );
    assert_eq!(x.preferred_prefix(), Some("p"));
}

fn root_element_of<'d>(doc: &sxd_document::dom::Document<'d>) -> sxd_document::dom::Element<'d> {
    let children = doc.root().children();
    match children.first() {
        Some(sxd_document::dom::ChildOfRoot::Element(e)) => *e,
        other => panic!("expected a root element, got {other:?}"),
    }
}
