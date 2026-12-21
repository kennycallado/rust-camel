use super::*;

fn reset_all() {
    hooks::charge_hook().reset();
    hooks::append_observer().reset();
    hooks::materialization_hook().reset();
}

#[test]
fn budget_charges_before_copy_and_refuses_exact() {
    reset_all();
    let mut budget = Budget::new(2);
    assert_eq!(budget.charge(2), Ok(()));
    assert_eq!(budget.charged(), 2);

    let mut budget = Budget::new(2);
    assert_eq!(budget.charge(3), Err(SerializeRefusal::BudgetExceeded));
    assert_eq!(budget.charged(), 0);
    assert_eq!(hooks::charge_hook().log(), vec![2]);
    assert_eq!(budget.charge(2), Ok(()));
    assert_eq!(budget.charged(), 2);
    assert_eq!(hooks::charge_hook().log(), vec![2, 2]);
}

#[test]
fn budget_is_pure_accounting() {
    reset_all();
    let mut budget = Budget::new(0);
    assert_eq!(budget.charge(0), Ok(()));
    assert_eq!(budget.charged(), 0);
}

#[test]
fn hooks_count_independently() {
    reset_all();
    let mut budget = Budget::new(10);
    assert_eq!(budget.charge(5), Ok(()));
    hooks::append_observer().record("x");
    hooks::materialization_hook().record();
    assert_eq!(hooks::charge_hook().log(), vec![5]);
    assert_eq!(hooks::charge_hook().sum(), 5);
    assert_eq!(hooks::append_observer().snapshot().len(), 1);
    assert_eq!(hooks::materialization_hook().read(), 1);
}

#[test]
fn escape_text_escapes_amp_lt_gt_and_cr() {
    let mut out = String::new();
    write_escaped_text("a & <b>\r", &mut out);
    assert_eq!(out, "a &amp; &lt;b&gt;&#xD;");
}

#[test]
fn escape_attr_escapes_quotes_and_ctrls() {
    let mut out = String::new();
    write_escaped_attr("\"&<>\n\r\t", &mut out);
    assert_eq!(out, "&quot;&amp;&lt;>&#xA;&#xD;&#x9;");
}

#[test]
fn escaped_len_matches_written_bytes() {
    let mut text_out = String::new();
    write_escaped_text("a & <b>\r", &mut text_out);
    assert_eq!(escaped_len_text("a & <b>\r"), Ok(text_out.len()));

    let mut attr_out = String::new();
    write_escaped_attr("\"&<>\n\r\t", &mut attr_out);
    assert_eq!(escaped_len_attr("\"&<>\n\r\t"), Ok(attr_out.len()));
}

#[test]
fn char_validity_refuses_control_chars() {
    assert_eq!(check_chars("a\u{0}b"), Err(SerializeRefusal::InvalidChar));
    assert_eq!(check_chars("a\tb\nc\rd"), Ok(()));
}

#[test]
fn error_table_classes_and_details() {
    let cases = [
        (
            SerializeRefusal::InvalidChar,
            ExpressionErrorClass::Runtime,
            "serialized content contains a character not valid in XML 1.0",
        ),
        (
            SerializeRefusal::CarriageReturn,
            ExpressionErrorClass::Runtime,
            "comment or processing-instruction data contains a carriage return",
        ),
        (
            SerializeRefusal::ColonPiTarget,
            ExpressionErrorClass::Runtime,
            "processing-instruction target is not an NCName",
        ),
        (
            SerializeRefusal::ReservedPair,
            ExpressionErrorClass::Runtime,
            "namespace binding uses a reserved prefix or namespace URI",
        ),
        (
            SerializeRefusal::BudgetExceeded,
            ExpressionErrorClass::Limit,
            "serialized subtree output exceeds maximum allowed size",
        ),
    ];
    for (refusal, expected_class, expected_detail) in cases {
        match refusal.to_language_error() {
            LanguageError::EvalFailure { class, detail, .. } => {
                assert_eq!(class, expected_class, "class for {refusal:?}");
                assert_eq!(detail.as_deref(), Some(expected_detail));
            }
            other => panic!("expected EvalFailure for {refusal:?}, got {other:?}"),
        }
    }
}

// --- Task 1.4: element serializer pins ---

use sxd_document::dom::{ChildOfElement, ChildOfRoot, Document, Element};

const RESERVED_DETAIL: &str = "namespace binding uses a reserved prefix or namespace URI";
const INVALID_CHAR_DETAIL: &str = "serialized content contains a character not valid in XML 1.0";

fn parse_doc(xml: &str) -> sxd_document::Package {
    sxd_document::parser::parse(xml).expect("fixture parses")
}

fn first_root_element<'d>(doc: Document<'d>) -> Element<'d> {
    doc.root()
        .children()
        .into_iter()
        .find_map(|c| match c {
            ChildOfRoot::Element(e) => Some(e),
            _ => None,
        })
        .expect("fixture has a root element")
}

fn child_element<'d>(element: Element<'d>) -> Element<'d> {
    element
        .children()
        .into_iter()
        .find_map(|c| match c {
            ChildOfElement::Element(e) => Some(e),
            _ => None,
        })
        .expect("fixture has a child element")
}

fn pick_root<'d>(doc: Document<'d>) -> Element<'d> {
    first_root_element(doc)
}

fn pick_first_child<'d>(doc: Document<'d>) -> Element<'d> {
    child_element(first_root_element(doc))
}

fn serialize_picked(
    xml: &str,
    pick: for<'d> fn(Document<'d>) -> Element<'d>,
) -> Result<String, SerializeRefusal> {
    reset_all();
    let package = parse_doc(xml);
    let doc = package.as_document();
    let element = pick(doc);
    let mut budget = Budget::new(usize::MAX);
    let mut out = String::new();
    serialize_element(element, &mut budget, &mut out)?;
    Ok(out)
}

fn serialize_root(xml: &str) -> Result<String, SerializeRefusal> {
    serialize_picked(xml, pick_root)
}

fn serialize_child(xml: &str) -> Result<String, SerializeRefusal> {
    serialize_picked(xml, pick_first_child)
}

fn assert_serializes_root(xml: &str, expected: &str) {
    assert_eq!(serialize_root(xml), Ok(expected.to_owned()));
}

fn assert_runtime_detail(result: Result<String, SerializeRefusal>, expected_detail: &str) {
    let refusal = match result {
        Ok(s) => panic!("expected refusal, got Ok({s:?})"),
        Err(r) => r,
    };
    match refusal.to_language_error() {
        LanguageError::EvalFailure { class, detail, .. } => {
            assert_eq!(class, ExpressionErrorClass::Runtime);
            assert_eq!(detail.as_deref(), Some(expected_detail));
        }
        other => panic!("expected EvalFailure, got {other:?}"),
    }
}

#[test]
fn subtree_serializes_tags_attrs_in_dom_order_not_source_order() {
    assert_serializes_root("<a v='1' u='2'>t<x/></a>", "<a u=\"2\" v=\"1\">t<x/></a>");
}

#[test]
fn empty_element_self_closes_without_space() {
    assert_serializes_root("<r><x/></r>", "<r><x/></r>");
}

#[test]
fn namespace_declare_at_use_emits_needed_only() {
    assert_serializes_root(
        "<r xmlns:p='urn:t'><p:x/></r>",
        "<r><p:x xmlns:p=\"urn:t\"/></r>",
    );
}

#[test]
fn xml_prefix_builtin_never_redeclared() {
    assert_serializes_root("<r xml:lang='en'/>", "<r xml:lang=\"en\"/>");
}

#[test]
fn reset_with_own_declaration_pin() {
    assert_serializes_root(
        "<r xmlns=\"urn:a\"><x xmlns=\"\"/></r>",
        "<r xmlns=\"urn:a\"><x xmlns=\"\"/></r>",
    );
}

#[test]
fn descendant_beneath_reset_mirrors_dom() {
    assert_serializes_root(
        "<r xmlns=\"urn:a\"><x xmlns=\"\"><y/></x></r>",
        "<r xmlns=\"urn:a\"><x xmlns=\"\"><y xmlns=\"urn:a\"/></x></r>",
    );
}

#[test]
fn redeclaration_shadow_emits_inner_declaration() {
    assert_serializes_root(
        "<p:r xmlns:p='urn:a'><p:x xmlns:p='urn:b'><p:y/></p:x></p:r>",
        "<p:r xmlns:p=\"urn:a\"><p:x xmlns:p=\"urn:b\"><p:y/></p:x></p:r>",
    );
}

#[test]
fn undo_journal_restores_bindings_for_sibling() {
    assert_serializes_root(
        "<p:r xmlns:p='urn:a'><p:x xmlns:p='urn:b'><p:y/></p:x><p:z/></p:r>",
        "<p:r xmlns:p=\"urn:a\"><p:x xmlns:p=\"urn:b\"><p:y/></p:x><p:z/></p:r>",
    );
}

#[test]
fn default_reset_rolled_back_for_sibling() {
    assert_serializes_root(
        "<r xmlns='urn:a'><x xmlns=''/><y/></r>",
        "<r xmlns=\"urn:a\"><x xmlns=\"\"/><y/></r>",
    );
}

#[test]
fn extracted_root_declares_only_when_needed() {
    let xml = "<p:r xmlns:p='urn:a'><p:x xmlns:p='urn:b'><p:y/></p:x></p:r>";
    assert_eq!(
        serialize_child(xml),
        Ok("<p:x xmlns:p=\"urn:b\"><p:y/></p:x>".to_owned())
    );
}

#[test]
fn non_uri_namespace_name_emitted_verbatim() {
    assert_serializes_root(
        "<p:x xmlns:p='urn:bad uri'/>",
        "<p:x xmlns:p=\"urn:bad uri\"/>",
    );
}

#[test]
fn reserved_pair_element_alias_refused() {
    let xml = format!("<p:x xmlns:p='{XML_NS}'/>");
    assert_runtime_detail(serialize_root(&xml), RESERVED_DETAIL);
}

#[test]
fn reserved_pair_attribute_alias_refused() {
    let xml = format!("<e p:a='1' xmlns:p='{XML_NS}'/>");
    assert_runtime_detail(serialize_root(&xml), RESERVED_DETAIL);
}

#[test]
fn reserved_pair_xml_prefix_foreign_uri_refused() {
    let xml = "<xml:x xmlns:xml='urn:bad'/>";
    assert_runtime_detail(serialize_root(xml), RESERVED_DETAIL);
}

#[test]
fn reserved_pair_xmlns_prefix_refused() {
    let xml = "<xmlns:x xmlns:xmlns='urn:x'/>";
    assert_runtime_detail(serialize_root(xml), RESERVED_DETAIL);
}

#[test]
fn reserved_pair_xmlns_uri_refused() {
    let xml = format!("<p:x xmlns:p='{XMLNS_NS}'/>");
    assert_runtime_detail(serialize_root(&xml), RESERVED_DETAIL);
}

#[test]
fn reserved_pair_xml_uri_as_default_refused() {
    let xml = format!("<x xmlns='{XML_NS}'/>");
    assert_runtime_detail(serialize_root(&xml), RESERVED_DETAIL);
}

#[test]
fn cr_in_comment_refused() {
    assert_eq!(
        serialize_root("<r><!--a\rb--></r>"),
        Err(SerializeRefusal::CarriageReturn)
    );
}

#[test]
fn cr_in_pi_refused() {
    assert_eq!(
        serialize_root("<r><?p a\rb?></r>"),
        Err(SerializeRefusal::CarriageReturn)
    );
}

#[test]
fn literal_cr_text_entity_preserved_verbatim() {
    assert_serializes_root(
        "<r><!--a&#xD;b--><?p c&#xD;d?></r>",
        "<r><!--a&#xD;b--><?p c&#xD;d?></r>",
    );
}

#[test]
fn colon_pi_target_refused() {
    assert_eq!(
        serialize_root("<r><?p:x d?></r>"),
        Err(SerializeRefusal::ColonPiTarget)
    );
}

#[test]
fn invalid_char_in_namespace_uri_refused() {
    assert_runtime_detail(
        serialize_root("<p:x xmlns:p='urn:&#0;'/>"),
        INVALID_CHAR_DETAIL,
    );
}

#[test]
fn declaration_order_default_first_then_prefixed_sorted_then_attrs() {
    assert_serializes_root(
        "<r xmlns='urn:d' xmlns:b='urn:b' xmlns:a='urn:a' b:x='1' a:y='2'/>",
        "<r xmlns=\"urn:d\" xmlns:a=\"urn:a\" xmlns:b=\"urn:b\" a:y=\"2\" b:x=\"1\"/>",
    );
}

#[test]
fn attribute_only_declaration_emitted_on_owning_element() {
    let xml = "<r xmlns:p='urn:t'><e p:a='2'/></r>";
    assert_eq!(
        serialize_child(xml),
        Ok("<e xmlns:p=\"urn:t\" p:a=\"2\"/>".to_owned())
    );
}

#[test]
fn shared_prefix_declaration_emitted_once_and_uri_attr_escaped() {
    assert_serializes_root(
        "<p:e xmlns:p='urn:a&amp;b' p:a='1'/>",
        "<p:e xmlns:p=\"urn:a&amp;b\" p:a=\"1\"/>",
    );
}

#[test]
fn invalid_xml_char_refused_payload_free() {
    let result = serialize_root("<r>QQ&#0;ZZ</r>");
    let refusal = match result {
        Ok(s) => panic!("expected refusal, got Ok({s:?})"),
        Err(r) => r,
    };
    let error = refusal.to_language_error();
    match error {
        LanguageError::EvalFailure { class, detail, .. } => {
            assert_eq!(class, ExpressionErrorClass::Runtime);
            let detail = detail.expect("detail present");
            assert_eq!(detail, INVALID_CHAR_DETAIL);
            assert!(!detail.contains("QQ"));
            assert!(!detail.contains("ZZ"));
        }
        other => panic!("expected EvalFailure, got {other:?}"),
    }
}

#[test]
fn attribute_value_ctrl_chars_escape() {
    assert_serializes_root("<e a='x&quot;y&#10;z'/>", "<e a=\"x&quot;y&#xA;z\"/>");
}

#[test]
fn pi_absent_vs_empty_data_preserved() {
    assert_eq!(
        serialize_root("<r><?p?><?p ?></r>"),
        Ok("<r><?p?><?p ?></r>".to_owned())
    );
    assert_eq!(hooks::charge_hook().log(), vec![3, 5, 6, 4]);
}

#[test]
fn budget_refuses_before_writing_chunk() {
    reset_all();
    let package = parse_doc("<r><ab/></r>");
    let doc = package.as_document();
    let root = first_root_element(doc);
    let mut budget = Budget::new(7);
    let mut out = String::new();
    let result = serialize_element(root, &mut budget, &mut out);
    assert_eq!(result, Err(SerializeRefusal::BudgetExceeded));
    assert_eq!(hooks::append_observer().snapshot(), "<r>");
}
