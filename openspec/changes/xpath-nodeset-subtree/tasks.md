# Tasks: xpath-nodeset-subtree

Single phase, single crate (`camel-language-xpath`). TDD order: every task
writes its specified tests first, verifies they fail, then implements until
green. All pins reference `design.md` (blessed via 759 ruling-close,
@21aa392d8). NEW symbols are introduced exactly as named here; later tasks
must not rename them.

## camel-language-xpath

### Task 1.1: Config knob — `NodesetSerialization` + `XPathConfig` field

**Files:**
- `crates/languages/camel-language-xpath/src/lib.rs` (modified)

**Steps:**
1. Add `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)] pub enum NodesetSerialization { #[default] StringValue, SubtreeXml }` above `XPathConfig` (derived `Default` — a manual `impl Default` trips clippy `derivable_impls` under `-D warnings`) with rustdoc on both variants: `StringValue` = legacy XPath 1.0 §5.1 string-value (default), `SubtreeXml` = subtree XML of the sxd DOM with the documented namespace limitations (see `design.md ## Guarantee scope`).
2. Add field `pub nodeset_serialization: NodesetSerialization` to `XPathConfig`; in `impl Default for XPathConfig` set `nodeset_serialization: NodesetSerialization::default()`. Field rustdoc states: default `StringValue` keeps today's output byte-identical; `SubtreeXml` affects expression result projection only — predicates always map string-value and keep their strict-`Bool` `TypeMismatch` (predicate bypass). Also extend the `max_input_bytes` field rustdoc (plan-bless advisory, non-blocking): it caps the input AND the total `SubtreeXml` output; `None` disables both limits.
3. Migrate the four in-crate struct literals (`lib.rs` tests at lines ~619, ~661, ~755, ~794) to `XPathConfig { max_input_bytes: Some(100), ..Default::default() }` style — assertions unchanged.

**Tests:**
- `default_nodeset_serialization_is_string_value`: setup none → `XPathConfig::default()` → assert `config.nodeset_serialization == NodesetSerialization::StringValue` and `config.max_input_bytes == Some(1_048_576)`.
- `subtreexml_mode_is_selectable`: setup `XPathConfig { nodeset_serialization: NodesetSerialization::SubtreeXml, ..Default::default() }` → assert field round-trips and `max_input_bytes` stays `Some(1_048_576)`.
- existing `expression_rejects_oversized_input` / `predicate_rejects_oversized_input` / `mapped_100kb_size_vs_malformed_distinguishable` / `sentinel_never_enters_mapped_cause` must compile and pass unchanged (literal migration only).
- command: `cargo test -p camel-language-xpath --lib`
- expected: new tests fail (field absent) before step 1; all green after step 3.

**Acceptance:**
- `cargo test -p camel-language-xpath --lib` exits 0.
- `cargo clippy -p camel-language-xpath --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- grep confirms no `XPathConfig {` literal without `..Default::default()` remains in the crate.

- [x] 1.1

### Task 1.2: `serialize` module — refusal type, error table, escaping helpers

**Files:**
- `crates/languages/camel-language-xpath/src/serialize.rs` (new)
- `crates/languages/camel-language-xpath/src/lib.rs` (modified — add `mod serialize;` next to the other module declarations, NOT `#[cfg(test)]`-gated)

**Steps:**
0. Register the module FIRST so the red run is not vacuous (with `mod serialize;` absent, `cargo test --lib serialize::` matches zero tests and exits 0): add `mod serialize;` to `lib.rs` (next to the other module declarations, NOT `#[cfg(test)]`-gated), create `serialize.rs` with ONLY the `#[cfg(test)] mod tests` skeleton carrying the test specs below, and run the red command — it must FAIL (missing symbols), not pass vacuously.
1. Add `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub(crate) enum SerializeRefusal { InvalidChar, CarriageReturn, ColonPiTarget, ReservedPair, BudgetExceeded }` (Copy so by-value methods compose cleanly) and `impl SerializeRefusal { pub(crate) fn to_language_error(self) -> LanguageError }` mapping each variant to `LanguageError::EvalFailure` with the EXACT class + fixed payload-free detail from `design.md ## Error table`: InvalidChar → `ExpressionErrorClass::Runtime`, detail `"serialized content contains a character not valid in XML 1.0"`; CarriageReturn → `Runtime`, `"comment or processing-instruction data contains a carriage return"`; ColonPiTarget → `Runtime`, `"processing-instruction target is not an NCName"`; ReservedPair → `Runtime`, `"namespace binding uses a reserved prefix or namespace URI"`; BudgetExceeded → `ExpressionErrorClass::Limit`, `"serialized subtree output exceeds maximum allowed size"`.
2. Add `const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";` and `const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";`.
3. Add escaping helpers: `fn escaped_len_text(s: &str) -> Result<usize, SerializeRefusal>` and `fn escaped_len_attr(s: &str) -> Result<usize, SerializeRefusal>` (arithmetic length with CHECKED additions — base bytes plus per-substitution deltas; text: `&`→`&amp;` (+4), `<`→`&lt;` (+3), `>`→`&gt;` (+3), `\r`→`&#xD;` (+4); attr adds `"`→`&quot;` (+5), `\n`→`&#xA;` (+4), `\t`→`&#x9;` (+4), sharing the text deltas for `&`/`<`/`\r` — attr escaping per `design.md ## Escaping` — any overflow maps to `Err(BudgetExceeded)`); `fn write_escaped_text(s: &str, out: &mut String)` and `fn write_escaped_attr(s: &str, out: &mut String)` (write the escaped form; substitutions exactly per the tables, no escaping of any other byte).
4. Add `fn is_xml_1_0_char(c: char) -> bool` (`#x9 | #xA | #xD | #x20-#xD7FF | #xE000-#xFFFD | #x10000-#x10FFFF`) and `fn check_chars(s: &str) -> Result<(), SerializeRefusal>` returning `InvalidChar` on the first invalid char.

**Tests:** (in `serialize.rs` `#[cfg(test)] mod tests`)
- `escape_text_escapes_amp_lt_gt_and_cr`: `write_escaped_text("a & <b>\r", &mut out)` → `out == "a &amp; &lt;b&gt;&#xD;"`.
- `escape_attr_escapes_quotes_and_ctrls`: `write_escaped_attr("\"&<>\n\r\t", &mut out)` → `out == "&quot;&amp;&lt;>&#xA;&#xD;&#x9;"` — raw `>`: the frozen escaping table deliberately does NOT escape `>` in attribute values (only `& < " \n \r \t`).
- `escaped_len_matches_written_bytes`: for the two inputs above, `escaped_len_text(s)? == out.len()` and `escaped_len_attr(s)? == out.len()` (checked-length accounting stays honest; assert `Ok`).
- `char_validity_refuses_control_chars`: `check_chars("a\u{0}b")` → `Err(InvalidChar)`; `check_chars("a\tb\nc\rd")` → `Ok(())`.
- `error_table_classes_and_details`: each variant's `to_language_error()` matches the exact class + detail string from the table (match on `LanguageError::EvalFailure { class, detail, .. }`).
- command: `cargo test -p camel-language-xpath --lib serialize::`
- expected: FAIL after step 0 (missing symbols — a compile error, not a vacuous pass); green after steps 1-4.

**Acceptance:**
- `cargo test -p camel-language-xpath --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- No `unwrap()`/`expect()` outside tests (`cargo xtask lint-unwrap` clean).
- Clippy `-D warnings` is DEFERRED to Task 1.5 (the new production code is unused until wiring; intermediate `cargo clippy -p camel-language-xpath --all-targets` may report dead_code — do not add `#[allow(dead_code)]` placeholders to silence it).

- [x] 1.2

### Task 1.3: Budget + test-only observation hooks

**Files:**
- `crates/languages/camel-language-xpath/src/serialize.rs` (modified)

**Steps:**
1. Add `pub(crate) struct Budget { remaining: usize, charged: usize }` with `pub(crate) fn new(limit: usize) -> Self` (`remaining = limit, charged = 0`), `pub(crate) fn charge(&mut self, len: usize) -> Result<(), SerializeRefusal>` — checks `len <= remaining` FIRST using checked arithmetic (`remaining.checked_sub(len)`; any overflow maps to `Err(SerializeRefusal::BudgetExceeded)`), then mutates, returning `Err(SerializeRefusal::BudgetExceeded)` without mutating on refusal (exact fit allowed); `#[cfg(test)] pub(crate) fn charged(&self) -> usize` (test-only accessor — production code never reads it). Under `#[cfg(test)]`, `Budget::charge` records every SUCCESSFUL charge into the charge hook (recording lives inside `charge`, not at call sites — only successful charges appear in the log).
2. Add `#[cfg(test)] pub(crate) mod hooks` with three thread-local counters and accessor fns — EXACTLY these signatures (a bare slice cannot escape a thread-local borrow; return owned snapshots):
   - `charge_hook()`: `reset()`, `log() -> Vec<usize>` (owned snapshot of the per-charge call log — successful charges only, recorded by `Budget::charge`), `sum() -> usize`. Public-path "charged == N" assertions read `sum()`.
   - `append_observer()`: `reset()`, `record(&str)`, `snapshot() -> String` (owned snapshot of the accumulated appended bytes in write order — order- and content-sensitive).
   - `materialization_hook()`: `reset()`, `record()`, `read() -> usize` — counts ONLY borrowed→owned copies of NON-element result items, recorded AFTER the charge succeeded at the copy site (Task 1.5); element items are NOT recorded, so the 1/0 attribute assertions fall out directly.
3. Route ALL output writes through one internal `fn append(out: &mut String, s: &str)` that calls `hooks::append_observer().record(s)` under `#[cfg(test)]` (no-op otherwise) before `out.push_str(s)` — so the append observer sees every write, independent of charging and item materialization.

**Tests:** (in `serialize.rs` tests)
- `budget_charges_before_copy_and_refuses_exact`: `Budget::new(2)`; `charge(2)` → `Ok`, `charged() == 2`; fresh `Budget::new(2)`, `charge(3)` → `Err(BudgetExceeded)` and `charged() == 0` and a subsequent `charge(2)` still succeeds (no mutation on refusal).
- `budget_is_pure_accounting`: `Budget::new(0).charge(0)` → `Ok` (zero-byte chunk at exhausted budget is allowed).
- `hooks_count_independently`: reset all three; a successful `charge(5)` (via `Budget`), an `append_observer().record("x")`, a `materialization_hook().record()` → `log() == vec![5]`, `snapshot()` len 1, `read() == 1` (independence of the three instruments).
- command: `cargo test -p camel-language-xpath --lib serialize::`
- expected: fail before step 1; green after.

**Acceptance:**
- `cargo test -p camel-language-xpath --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- Clippy `-D warnings` deferred to Task 1.5 (see Task 1.2).

- [x] 1.3

### Task 1.4: Element serializer — declare-at-use, reserved-pair rule, pins

**Files:**
- `crates/languages/camel-language-xpath/src/serialize.rs` (modified)

**Steps:**
1. Add `pub(crate) fn serialize_element(element: sxd_document::dom::Element, budget: &mut Budget, out: &mut String) -> Result<(), SerializeRefusal>` implementing the blessed design exactly (descends from the matched element into ALL matched children):
   - **Binding state**: keyed by the POOLED sxd strings — `HashMap<&'d str, Option<&'d str>>` for prefix→declared-URI plus an `Option<&'d str>` default field (lifetimes borrowed from the document; `Box<str>`/`String` copies would lose the `(ptr, len)` pool identity the URI comparison relies on), with **frame-local undo records** storing the borrowed overridden `(key, old_value)` pairs per open element, rolled back on close — never a per-child map clone. **The journal covers BOTH the prefix map AND the separate default-namespace field**: a child's default reset (`xmlns=""`) must be journaled and rolled back on frame exit — including self-closing elements — restoring the prior default before siblings (r3 finding 1; pinned below). Pre-seed `xml` → `XML_NS` (the only non-pooled entry; the constant compares bytewise).
   - **Traversal**: iterative (explicit stack of `(element, phase)` frames with the undo journals) — never recursion.
   - **Per element (declare-at-use from DOM QNames)**: compute needed declarations — its own tag prefix (`preferred_prefix()`) with `name().namespace_uri()`, and each attribute's prefix with its `name().namespace_uri()` — then for each: emit `xmlns:p="u"` iff `bindings[p] != Some(u)`; for an unprefixed element with `namespace_uri == Some(u)` emit `xmlns="u"` iff `default != Some(u)`; for an unprefixed element with `namespace_uri == None` and `default == Some(_)` emit the reset `xmlns=""`. An element's own stored `default_namespace_uri()` reset (its own `xmlns=""`) does NOT itself force a declaration — only rendered names do (the reset pin below).
   - **Reserved-pair rule** (checked per binding BEFORE emission, fail closed): refuse (`ReservedPair`) iff `prefix == "xml"` XOR `uri == XML_NS`, or `prefix == "xmlns"`, or `uri == XMLNS_NS` (prefix or default), or the XML namespace URI as a default (no prefix). The exact pair `(xml, XML_NS)` is pre-seeded and never emitted.
   - **URI comparison**: pooled URI vs active binding by `(as_ptr, len)` identity (probe fact 1); the `XML_NS` constant compares bytewise (fixed length).
   - **Char validity**: `check_chars` on every text/attribute/comment/PI payload and every emitted namespace URI → `InvalidChar`.
   - **CR refusal**: comment data (`Comment::text()`) or PI value containing `\r` → `CarriageReturn`; **no `&#xD;` special-casing** (sxd stores it literally and it must pass through verbatim).
   - **PI target refusal**: `ProcessingInstruction::target()` containing `:` → `ColonPiTarget`.
   - **PI rendering (absent vs empty data — r3 finding 2)**: PI value `None` renders `<?target?>` with NO separator; value `Some(data)` — including the empty string — renders `<?target data?>` (separator + data). sxd stores `<?p?>` as `None` and `<?p ?>` as `Some("")`; collapsing the two changes the DOM on reparse. The separator+data bytes are part of the checked charge.
   - **Charging**: checked arithmetic, BEFORE formatting or appending the chunk, each chunk's FULL byte length including delimiters. Chunk granularity (both exact append assertions depend on this): a tag is ONE chunk only when it has NEITHER declarations NOR attributes; otherwise it charges separately — the tag-name fragment (`<p:x`), each declaration (` xmlns:p="urn:t"`), each attribute (` a="v"`), and the closing delimiter (`>` or `/>`) — so an over-budget declaration or attribute is refused with the name fragment already written. Declaration lengths and writes use ATTRIBUTE escaping (`escaped_len_attr`). Text nodes: one chunk of `escaped_len_text`; comments/PIs: one chunk of raw length incl. delimiters; end tags: one chunk. Overflow in any length computation maps to `BudgetExceeded`. All writes go through `append`.
   - **Shape**: no children → `<tag/>` self-closing with **no space** before `/>`; otherwise explicit end tag. Declaration order: `xmlns` (default/reset) first, then `xmlns:p` sorted by prefix, then regular attributes in `attributes()` DOM order. Each REQUIRED prefix is emitted exactly ONCE per element — when the tag and one of its attributes share a prefix, one declaration covers both (dedupe the declaration set before emission).
2. Keep every helper private to `serialize.rs` except `serialize_element`, `project_root_string` (Task 1.5), `Budget`, `SerializeRefusal`, and the `#[cfg(test)] hooks` API — the hooks are EXEMPT from the private-helper rule because `lib.rs` tests call them: under `#[cfg(test)]` the hook module and its accessors/methods are `pub(crate)`.

**Tests:** (in `serialize.rs` tests; each parses via `sxd_document::parser::parse`, takes the matched element as `doc.root().children()[0]`/first child, `Budget::new(usize::MAX)` unless testing the budget)
- `subtree_serializes_tags_attrs_in_dom_order_not_source_order`: `<a v='1' u='2'>t<x/></a>` → `<a u="2" v="1">t<x/></a>` (sxd sorts attributes by name at parse — DOM order ≠ source order, the design-mandated pin).
- `empty_element_self_closes_without_space`: `<r><x/></r>` → `<r><x/></r>`.
- `namespace_declare_at_use_emits_needed_only`: serialize `r` of `<r xmlns:p='urn:t'><p:x/></r>` → `<r><p:x xmlns:p="urn:t"/></r>`.
- `xml_prefix_builtin_never_redeclared`: `<r xml:lang='en'/>` → `<r xml:lang="en"/>` (no `xmlns:xml`).
- `reset_with_own_declaration_pin`: `<r xmlns="urn:a"><x xmlns=""/></r>` → `<r xmlns="urn:a"><x xmlns=""/></r>` (x's DOM QName URI is None via the parser's own-declaration branch).
- `descendant_beneath_reset_mirrors_dom`: `<r xmlns="urn:a"><x xmlns=""><y/></x></r>` → `<r xmlns="urn:a"><x xmlns=""><y xmlns="urn:a"/></x></r>` (y's DOM QName retains `urn:a` — documented sxd deviation, DOM is authority).
- `redeclaration_shadow_emits_inner_declaration`: serialize `r` of `<p:r xmlns:p='urn:a'><p:x xmlns:p='urn:b'><p:y/></p:x></p:r>` → `<p:r xmlns:p="urn:a"><p:x xmlns:p="urn:b"><p:y/></p:x></p:r>` (root declares `urn:a`; inner `p:x` re-declares `urn:b`; `p:y` inherits within `x`).
- `undo_journal_restores_bindings_for_sibling`: serialize `r` of `<p:r xmlns:p='urn:a'><p:x xmlns:p='urn:b'><p:y/></p:x><p:z/></p:r>` → `<p:r xmlns:p="urn:a"><p:x xmlns:p="urn:b"><p:y/></p:x><p:z/></p:r>` — the sibling `p:z` (URI `urn:a`, already declared by the root) must carry NO extra declaration; a leaked child binding (`bindings[p] == urn:b` after `x` closes) would force `xmlns:p="urn:a"` onto `p:z` and fail this exact-output pin. This is the real observable for the frozen undo-journal item.
- `default_reset_rolled_back_for_sibling` (r3 pin): serialize `r` of `<r xmlns='urn:a'><x xmlns=''/><y/></r>` → `<r xmlns="urn:a"><x xmlns=""/><y/></r>` — the child's default reset is journaled and rolled back on frame exit, so `y` (DOM QName URI `urn:a`) must NOT redeclare the default (a leaked reset would emit `xmlns="urn:a"` on `y` and fail the exact-output assertion); the reset `xmlns=""` on `x` itself is emitted because `x`'s DOM QName URI is `None` (own-declaration branch).
- `pi_absent_vs_empty_data_preserved` (r3 pin): serialize `r` of `<r><?p?><?p ?></r>` → `<r><?p?><?p ?></r>` byte-identical (value `None` renders without separator, `Some("")` renders with separator + empty data), with charge hook `log() == vec![3, 5, 6, 4]` (`<r>` = 3, `<?p?>` = 5, `<?p ?>` = 6, `</r>` = 4).
- `extracted_root_declares_only_when_needed`: serialize `p:x` (the matched root) of the redeclaration fixture → `<p:x xmlns:p="urn:b"><p:y/></p:x>` (declarations land on the serialized root only when a rendered name needs them).
- `non_uri_namespace_name_emitted_verbatim`: `subtree_preserves_non_uri_namespace_name` behavior at the unit level: `<p:x xmlns:p='urn:bad uri'/>` → `<p:x xmlns:p="urn:bad uri"/>`.
- six reserved-pair refusal pins (fixture URIs substituted from the Task 1.2 constants `XML_NS` / `XMLNS_NS`), each asserting the MAPPED error — `to_language_error()` yields class `Runtime` and the exact table detail `"namespace binding uses a reserved prefix or namespace URI"`: element alias `<p:x xmlns:p='XML_NS'/>`; attribute alias `<e p:a='1' xmlns:p='XML_NS'/>`; `xml`→foreign `<xml:x xmlns:xml='urn:bad'/>`; `xmlns` prefix `<xmlns:x xmlns:xmlns='urn:x'/>`; XMLNS URI `<p:x xmlns:p='XMLNS_NS'/>`; XML-URI default `<x xmlns='XML_NS'/>`.
- `cr_in_comment_refused` / `cr_in_pi_refused`: fixtures with a LITERAL CR — `"<r><!--a\rb--></r>"` and `"<r><?p a\rb?></r>"` → `Err(CarriageReturn)`.
- `literal_cr_text_entity_preserved_verbatim`: `"<r><!--a&#xD;b--><?p c&#xD;d?></r>"` → `<r><!--a&#xD;b--><?p c&#xD;d?></r>` (no refusal, byte-identical).
- `colon_pi_target_refused`: `<r><?p:x d?></r>` → `Err(ColonPiTarget)`.
- `invalid_char_in_namespace_uri_refused`: `<p:x xmlns:p='urn:&#0;'/>` → `Err(InvalidChar)` with the exact table detail (sxd decodes char references in attribute values, so the emitted namespace URI carries U+0000 — the design's char-validity rule covers emitted namespace URIs, not just payloads).
- `declaration_order_default_first_then_prefixed_sorted_then_attrs`: serialize `r` of `<r xmlns='urn:d' xmlns:b='urn:b' xmlns:a='urn:a' b:x='1' a:y='2'/>` → `<r xmlns="urn:d" xmlns:a="urn:a" xmlns:b="urn:b" a:y="2" b:x="1"/>` (default declaration first, then `xmlns:a`/`xmlns:b` sorted by prefix, then attributes in DOM order — sxd sorts parsed attribute names by prefix/local part, so `a:y` precedes `b:x` even though the source lists `b:x` first).
- `attribute_only_declaration_emitted_on_owning_element`: serialize `e` (the matched root) of `<r xmlns:p='urn:t'><e p:a='2'/></r>` → `<e xmlns:p="urn:t" p:a="2"/>` — declarations precede regular attributes, and the declaration is needed only by the attribute's prefix (design's prefixed-attribute emission rule, exercised off the refusal path).
- `shared_prefix_declaration_emitted_once_and_uri_attr_escaped`: serialize `e` of `<p:e xmlns:p='urn:a&amp;b' p:a='1'/>` → `<p:e xmlns:p="urn:a&amp;b" p:a="1"/>` — the tag and its attribute share prefix `p`, so exactly ONE declaration is emitted (dedupe), and the raw URI `urn:a&b` (sxd decodes the entity in the attribute value) is emitted attribute-escaped as `urn:a&amp;b`.
- `invalid_xml_char_refused_payload_free`: `<r>QQ&#0;ZZ</r>` → `Err(InvalidChar)`; the mapped `to_language_error()` equals class `Runtime` with the exact table detail `serialized content contains a character not valid in XML 1.0` — and the detail contains neither `QQ` nor `ZZ` (payload-free; the detail happens to contain the letter `a` from normal words, which is fine).
- `attribute_value_ctrl_chars_escape`: `<e a='x&quot;y&#10;z'/>` → `<e a="x&quot;y&#xA;z"/>`.
- `budget_refuses_before_writing_chunk`: fixture `<r><ab/></r>` with `Budget::new(7)` (`<r>` is a declaration-free start tag = ONE chunk of 3 bytes, leaving 4; `<ab/>` is ONE chunk of 5 bytes) → `Err(BudgetExceeded)` AND the append observer `snapshot() == "<r>"` — no bytes from the refused `<ab/>` chunk were written.
- command: `cargo test -p camel-language-xpath --lib serialize::`
- expected: fail before step 1 (fn absent); green after.

**Acceptance:**
- `cargo test -p camel-language-xpath --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-unwrap` clean.
- Clippy `-D warnings` deferred to Task 1.5 (see Task 1.2).

- [x] 1.4

### Task 1.5: Mapping wiring — `run_query` SubtreeXml arm, borrowed charge, root projection

**Files:**
- `crates/languages/camel-language-xpath/src/serialize.rs` (modified)
- `crates/languages/camel-language-xpath/src/lib.rs` (modified)

**Steps:**
1. Add `pub(crate) fn project_root_string(package: &sxd_document::Package, budget: &mut Budget, out: &mut String) -> Result<(), SerializeRefusal>` in `serialize.rs`: iterative (explicit stack) §5.1 concatenation of the document's descendant text nodes — per TEXT chunk, charge `chunk.len()` (UTF-8 bytes) via `budget.charge`, then append. NO `check_chars` here — string-values are preserved verbatim (design preserves non-element string-values; XML char validity is a serialization rule, and this is not serialization). Never recursive; never uses `Node::string_value()`.
2. Change `run_query` to `fn run_query(xpath: &sxd_xpath::XPath, xml: &str, config: &XPathConfig, nodeset_mode: NodesetSerialization) -> Result<JsonValue, LanguageError>` (same body otherwise). `XPathExpression::evaluate` passes `self.config.nodeset_serialization`; `XPathPredicate::matches` passes `NodesetSerialization::StringValue` ALWAYS (predicate bypass — serializer failures cannot surface from predicates). Map every `SerializeRefusal` at the call site with `.map_err(SerializeRefusal::to_language_error)?` (there is no `From` impl; a bare `?` does not compile).
3. Rewrite the `SxdValue::Nodeset(ns)` arm: `document_order()`; 0 → `JsonValue::Null` (unchanged); in `SubtreeXml` mode per node — `Node::Element(e)` → fresh `String`, `serialize_element(e, &mut budget, &mut item).map_err(SerializeRefusal::to_language_error)?`, push `JsonValue::String(item)` (element items are NOT recorded in the materialization hook); every non-element node projects its §5.1 string-value from the BORROWED `&str` on the dom handle — attribute `a.value()`, text `t.text()`, comment `c.text()`, PI `pi.value().unwrap_or("")`, namespace node field `ns.uri` on `sxd_xpath::nodeset::Namespace` — then `budget.charge(s.len()).map_err(SerializeRefusal::to_language_error)?` BEFORE copying into an owned `String`, and ONLY THEN `hooks::materialization_hook().record()`; never call `Node::string_value()` on this path (it allocates before the caller can charge — `nodeset.rs:214-218`); `Node::Root` → `project_root_string` into a fresh `String` charged per text chunk, mapped the same way. In `StringValue` mode keep the existing `n.string_value()` body byte-identical (the serializer is not invoked, no cap).
4. The `Budget` for one `run_query` call is `Budget::new(config.max_input_bytes.unwrap_or(usize::MAX))` — the SAME bound as the input guard (None = uncapped, consistently). The input guard itself stays unchanged and runs first.

**Tests:** (in `lib.rs` `mod tests`; public-path tests use the existing helpers `exchange_with_xml` + `#[tokio::test]`; unit-level root tests call `project_root_string` directly)
- `default_mode_element_nodeset_returns_concatenated_text` (legacy pin): XML `<root><item>a&amp;b</item><item>x&lt;y</item></root>`, default config, expression `/root/item` → `JsonValue::Array(["a&b", "x<y"])` (string-value, no tags).
- `default_mode_single_element_node_returns_string_value`: XML `<root><item>only</item></root>`, expression `/root/item` → `JsonValue::String("only")`.
- `subtree_single_element_returns_escaped_xml`: XML `<root><item>a &lt;b&gt; &amp; c</item></root>` (item text is `a <b> & c`), SubtreeXml config, expression `/root/item[1]` → `JsonValue::String("<item>a &lt;b&gt; &amp; c</item>")` (escaping flows through the public path).
- `subtree_multiple_elements_return_array_in_doc_order`: XML `<root><item>1</item><item>2</item></root>`, expression `/root/item` → `JsonValue::Array(["<item>1</item>", "<item>2</item>"])`.
- `subtree_mixed_nodeset_element_xml_non_element_string_value`: XML `<root><item id='7'>t</item></root>`, expression `//item | //@id` → `JsonValue::Array(["<item id=\"7\">t</item>", "7"])` (element → XML; attribute → borrowed string-value; document order).
- `subtree_zero_nodes_still_null`: SubtreeXml config, expression `/root/missing` → `JsonValue::Null`.
- `subtree_prefixed_element_declares_binding`: XML `<r xmlns:ns='urn:t'><ns:item>x</ns:item></r>`, expression `//*[local-name()='item']` → `JsonValue::String("<ns:item xmlns:ns=\"urn:t\">x</ns:item>")`.
- `subtree_default_ns_element_declares_default`: XML `<item xmlns='urn:d'>t</item>`, expression `//*[local-name()='item']` → `JsonValue::String("<item xmlns=\"urn:d\">t</item>")`.
- `subtree_no_copy_proof_with_positive_control` (design r2/r3 pin): XML `<r><a v='0123456789'>>>>>>></a></r>`, SubtreeXml, expression `//a | //@v` (element 46 bytes, attribute 10 bytes, total 56); reset hooks → budget 56 → `Ok` with the EXACT two-item result `JsonValue::Array(["<a v=\"0123456789\">&gt;&gt;&gt;&gt;&gt;&gt;</a>", "0123456789"])`, charge hook `sum() == 56`, materialization `read() == 1` (positive control — catches a silent counter); reset hooks → budget 55 → `Err` class `Limit` with the exact table detail, charge hook `sum() == 46`, materialization `read() == 0` (the offending attribute was neither charged nor copied).
- `early_refusal_append_observer_frozen_at_prefix` (r3/r4 pin): XML `<r xmlns:p='urn:t'><p:x/><p:x/></r>`, SubtreeXml, expression `/*`, `max_input_bytes = Some(35)` → `Err` class `Limit` exact detail; append observer `snapshot() == "<r><p:x xmlns:p=\"urn:t\"/><p:x"` (the exact 29-byte prefix, asserted as a string) and nothing from the refused 16-byte declaration chunk or later was appended.
- `root_projection_charges_each_text_chunk` (r4 pin): 512 nested `<r>` elements around `ab<x/>é` (build the XML string in the test); a fresh `Budget` does NOT reset the thread-local observations, so before EACH trial: reset the charge and append hooks and use a fresh output buffer. Trial 1: `project_root_string` with `Budget::new(4)` → `Ok`, `out == "abé"`, `charged() == 4`, charge hook `log() == vec![2, 2]`, append observer `snapshot() == "abé"` (order visible). Reset hooks + fresh buffer. Trial 2: `Budget::new(3)` → `Err(BudgetExceeded)` with mapped `to_language_error()` equal to class `Limit` + exact table detail `serialized subtree output exceeds maximum allowed size`, `charged() == 2`, charge hook `log() == vec![2]`, append observer `snapshot() == "ab"` (no later append).
- `public_mixed_root_and_element_charges_accumulate` (r4 pin): XML `<r><a v='0123456789'>>>>>>></a></r>`, SubtreeXml with `max_input_bytes = Some(52)`, expression `/ | //a` → `Ok`, `JsonValue::Array([">>>>>>", "<a v=\"0123456789\">&gt;&gt;&gt;&gt;&gt;&gt;</a>"])`; same with `Some(51)` → `Err` class `Limit` exact detail (no result).
- `predicate_subtreexml_mode_keeps_type_mismatch` (bypass pin, discriminating): SubtreeXml language, predicate `//item` over XML `<r><item>&#0;</item></r>` (a SERIALIZED item would refuse InvalidChar; the string-value path does not char-check) → `Err(LanguageError::TypeMismatch { expected: "bool", actual: "string", .. })` — proving the predicate bypass, not just any error.
- `input_guard_unchanged_in_subtreexml`: SubtreeXml config with `max_input_bytes = Some(10)`, 20-byte body → `Err` class `Limit` with the input-guard detail `"input exceeds maximum allowed size"` (guard runs before any serialization).
- `pi_string_value_unchanged_when_directly_selected` (design CR/PI pin, discriminating): XML `<r><?p:x data?></r>` (colon target — serialization of this subtree would refuse `ColonPiTarget`), SubtreeXml, expression `//processing-instruction('p:x')` → `JsonValue::String("data")` — the directly selected PI keeps its §5.1 string-value; the colon-target refusal applies only when the serializer renders a PI inside a subtree.
- `subtree_preserves_non_uri_namespace_name` (public path, design r1 pin): XML `<p:x xmlns:p='urn:bad uri'/>`, SubtreeXml, expression `/*` → `JsonValue::String("<p:x xmlns:p=\"urn:bad uri\"/>")` — the named design assertion lives on the public path (the unit-level twin is in Task 1.4).
- command: `cargo test -p camel-language-xpath --lib`
- expected: fail before steps 1-4; green after.

**Acceptance:**
- `cargo test -p camel-language-xpath --lib` exits 0.
- `cargo test -p camel-language-xpath --test subtree_probe_facts` exits 0 (still green).
- `cargo clippy -p camel-language-xpath --all-targets -- -D warnings` exits 0 — the deferred gate lands HERE (all serializer code is now production-reachable).
- `cargo fmt --check --all` exits 0.
- Default-mode outputs in existing tests are byte-identical (full lib suite green with unchanged assertions).

- [x] 1.5

### Task 1.6: Lane row, docs, full crate verification

**Files:**
- `AGENTS.md` (modified — `## COMPONENT LANES` table only)
- `crates/languages/camel-language-xpath/CONTEXT.md` (modified)

**Steps:**
1. Add the lane row `camel-language-xpath | local | cargo test -p camel-language-xpath` to the `## COMPONENT LANES` lanes table in `AGENTS.md` (crate gains a `tests/` surface via `tests/subtree_probe_facts.rs`; required before any lane sweep — ruling + design.md Affected crates). Add it in the "own tests/ suites (default features)" group area, with a one-line comment: `# --- subtree serializer probe facts + lib tests (xpath-nodeset-subtree)`. Do NOT touch any other AGENTS.md content.
2. In `crates/languages/camel-language-xpath/CONTEXT.md`: delete the trailing sentence "Nodeset subtree shape remains tracked in rc-oz4f7." from the "Non-finite XPath numbers" bullet, and add the nodeset-projection note as its OWN new bullet immediately after that bullet (reviewer r1 finding 8 — do not bury it inside the number-projection bullet): "- Nodeset results project per `XPathConfig::nodeset_serialization`: the default `StringValue` keeps XPath 1.0 §5.1 string-value byte-identical; the opt-in `SubtreeXml` serializes matched element subtrees as XML of the sxd DOM with the documented namespace limitations (declare-at-use reconstruction, reserved-pair refusals, no URI-reference validation), charged against `max_input_bytes` as an output budget; predicates bypass serialization entirely."
3. Run the full crate verification (both commands below) and fix anything they surface in this crate's files only.

**Tests:**
- command: `cargo test -p camel-language-xpath` (lib + integration `subtree_probe_facts` + doc tests)
- expected: all green.
- command: `bash -c 'grep -q "camel-language-xpath | local | cargo test -p camel-language-xpath" AGENTS.md'`
- expected: exit 0 (row present).

**Acceptance:**
- `cargo test -p camel-language-xpath` exits 0.
- `cargo clippy -p camel-language-xpath --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `bash scripts/gates-local.sh` exits 0 (the full local sweep runs with the new lane row — required by ruling 787; `lint-gates-parity` alone does not replace it; run the sweep from the worktree).
- CONTEXT.md contains no "tracked in rc-oz4f7" sentence anymore.
- No file outside `AGENTS.md` (lanes table only) + `CONTEXT.md` + the crate changed in this task.

- [x] 1.6
