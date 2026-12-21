# Design: xpath-nodeset-subtree

## Probe audit — where nodeset results are mapped (read, verified in source)

- Single mapping site: `run_query` match arm `SxdValue::Nodeset(ns)`
  (`src/lib.rs:221-233`): `document_order()` → 0 nodes `Null`, 1 node
  `String(node.string_value())`, N nodes `Array[string_value...]`. Both
  `XPathExpression::evaluate` and `XPathPredicate::matches` route through
  `run_query`; predicates then require a strict `Bool`, so nodesets stay
  `TypeMismatch` in **both** modes (see "Knob scope" — predicates bypass the
  serializer entirely). `extract_xml` (body → XML string) and `number_to_json`
  (scalar projection) never touch nodesets. No other nodeset mapping sites
  exist in the crate (grep over `src/`; all four test modules exercise
  `run_query` indirectly).
- `XPathConfig` (`lib.rs:28-39`) has one field `max_input_bytes`; constructed
  in-crate only (no external crate constructs it — grep over `crates/**`).
  Four in-crate struct literals without `..Default::default()`
  (`lib.rs:619,661,755,794`) need the mechanical `..Default::default()` update;
  assertions unchanged. `XPathLanguage::with_config` (`lib.rs:293`) is the only
  config seam; `camel-core`'s registry uses `XPathLanguage::new()`.
- No Camel.toml/DSL/camel-config wiring for `XPathConfig` exists (no serde
  derives on the struct, no deserialization site). The knob stays on the
  programmatic seam; a follow-up bd (discovered-from rc-oz4f7) records future
  config-file exposure as out of scope.

## Probe audit — sxd 0.3.2 / sxd-xpath 0.4.2 facts (verified in registry source)

- `sxd-xpath::Value::Nodeset(Nodeset<'d>)` wraps
  `HashSet<sxd_xpath::nodeset::Node<'d>>`; `document_order()` dedups + sorts
  by the upstream `DocOrder` key (this change promises no new tie-break —
  upstream order is retained). `nodeset::Node` variants: `Root(dom::Root)`,
  `Element(dom::Element)`, `Attribute(dom::Attribute)`, `Text(dom::Text)`,
  `Comment(dom::Comment)`, **`Namespace(nodeset::Namespace{parent, prefix,
  uri})`**, `ProcessingInstruction(dom::PI)`. `Namespace` nodes arise from the
  `namespace:: axis` (sxd-xpath keeps them as nodeset-only items; the DOM does
  not). §5.1 string-value of a namespace node is its URI — the existing
  default mapping already handles this via `string_value()`, and `SubtreeXml`
  keeps it as a non-element string-value item.
- Element: `name()` → `QName { namespace_uri: Option<&str>, local_part }` —
  QName carries **no prefix**; the parse-time prefix is stored separately as
  `preferred_prefix()` (Element and Attribute both expose it). The parser
  resolves each prefixed name to its URI at parse time
  (`parser.rs:886-919`: unknown prefix → `UnknownNamespacePrefix` error), so a
  parsed document's `QName.namespace_uri()` is already the authoritative
  expanded-name URI. In-scope helpers exist (`namespace_uri_for_prefix`,
  `namespaces_in_scope`, `recursive_default_namespace_uri`) but the serializer
  relies on the DOM QNames, not re-resolution.
- **Attribute order is deterministic DOM order, not source order.** The parser
  sorts each element's attributes by name before insertion
  (`parser.rs:1217-1223`, `sort_by_name` over the `DeferredAttribute` list);
  raw storage is `attributes: Vec<*mut Attribute>`, so `attributes()` returns
  that sorted order for parsed documents (programmatic insertion order for
  built documents). The serializer renders `attributes()` order verbatim and
  promises nothing about source order; a test pins an input whose source
  attribute order differs from the rendered order.
- The parser strips `xmlns`/`xmlns:*` pseudo-attributes into per-element
  namespace registrations; `attributes()` **never contains xmlns
  declarations** — declarations must be reconstructed. An explicit `xmlns=""`
  reset is modeled as the element's own `default_namespace_uri() == None`
  (`parser.rs:886-919` calls `set_default_namespace_uri(None)`), but name
  resolution is **not reset-aware**: the parser assigns each unprefixed
  element's QName from the enclosing scope via
  `recursive_default_namespace_uri`, which skips `None` own-bindings
  (`parser.rs:857-859`, `raw.rs:795-798` `filter_map(...).next()`), so a
  **descendant beneath a reset retains the ancestor URI in its DOM QName**.
  The DOM QNames remain the serializer's authority — the output mirrors the
  parsed DOM, including this sxd deviation from source-XML semantics
  (documented, pinned with the exact expected QName).
- `sxd_document::writer` exists but only `format_document` serializes a whole
  `Document`; a subtree would need a deep copy into a fresh `Package`, and the
  writer **renames** colliding prefixes to generated names (`n0`, …). Both are
  rejected here.

## Design decision — hand-written serializer, new `serialize.rs` submodule

The serializer is non-trivial (escaping + namespace reconstruction), so it
lives in `src/serialize.rs`; `lib.rs` keeps only the mapping logic. No new
dependency (sxd-document is already a workspace dep; quick-xml not added).
Over sxd's `writer`: no deep copy, no prefix renaming — source prefixes are
preserved verbatim, and every rule below is pinned by tests.

**Guarantee scope (contract, e_opus ruling 787 decision 3c — verbatim).**
For any sxd-parsed subtree, the output is well-formed XML 1.0, and a
namespace-aware re-parse yields the same expanded names and content as the
**sxd DOM** (not the source text). Exceptions: the documented refusals
(char validity, CR in comment/PI, colon PI target, reserved-pair rule,
budget). Namespace names are emitted as stored by sxd, attribute-escaped.
**No URI-reference validation**: a namespace name that is not a valid URI
reference in the input is reproduced unchanged, and the output carries the
same defect (documented limitation). Prefixes inside QName-valued content
are not preserved.

**Settled probe facts (executable, kept — `tests/subtree_probe_facts.rs`).**
- `fact1_same_uri_in_separate_declarations_share_pointer_identity` — two
  elements declaring the same URI string in separate `xmlns:*` declarations
  yield QName `namespace_uri` `&str` with equal `as_ptr()` (the Package
  string pool interns by content, `string_pool.rs:149-161`). Pooled URIs
  therefore compare equal by `(ptr, len)` identity in O(1).
- `fact2_reserved_pair_documents_are_accepted` — sxd accepts all four
  namespace-ill-formed reserved shapes and honors them literally:
  `<p:x xmlns:p="XML_NS"/>` (ordinary prefix → XML URI),
  `<xml:x xmlns:xml="urn:bad"/>` (reserved prefix → foreign URI),
  `<xmlns:x xmlns:xmlns="urn:x"/>` (`xmlns` as an element prefix),
  `<p:x xmlns:p="XMLNS_NS"/>` (ordinary prefix → XMLNS URI).
- `fact3_non_uri_namespace_name_is_accepted_verbatim` —
  `<p:x xmlns:p="urn:bad uri"/>` parses and stores the non-URI namespace
  name verbatim.

**Tag rendering.** Element with `preferred_prefix() == Some(p)` renders
`<p:local …>`; otherwise `<local …>`. The prefix is always the parse-time
preferred prefix — never invented. There is **no equivalence between prefix
and namespace**: `preferred_prefix() == Some` iff the source name carried a
prefix, while `name().namespace_uri()` is the parse-resolved binding — from
the prefix when prefixed, otherwise from the enclosing default namespace
(an unprefixed element under `xmlns="urn:d"` has `namespace_uri == Some`
with no preferred prefix; an element carrying its own `xmlns=""` gets
`namespace_uri == None` via the parser's own-declaration branch,
`parser.rs:886-919`). The per-node DOM `QName.namespace_uri()` is the
authoritative expanded-name data the serializer renders; the parser is NOT
reset-aware for descendants (`parser.rs:857-859` resolves through
`recursive_default_namespace_uri`, which skips `None` own-bindings —
`raw.rs:795-798`), so beneath a reset the DOM QName carries the ancestor
URI and the output mirrors that DOM faithfully. Recursive ancestor lookups
are not used by the serializer at all: all decisions come from the
per-node QNames already stored in the DOM. Pin a descendant beneath a reset
against its exact DOM `QName` (stated below), not the source-XML scope.
A programmatic document with a preferred prefix but no URI renders the
prefix as-is and skips the declaration (documented limitation — impossible
for parsed input, which is the only input this language accepts).

**Namespace reconstruction (declare-at-use, per rendered name).** Walk the
subtree carrying the declarations emitted so far in the output: a map
`prefix → Option<uri>` (the `Option` covers an explicit reset) plus the
current default. At each element, compute the declarations its rendered
names need, comparing **DOM QName data** against the current output
bindings. Comparison mechanics (probe fact 1): a pooled URI from the DOM
and an active binding URI compare by `(as_ptr, len)` identity — O(1), valid
because the Package string pool interns by content (`string_pool.rs:149-161`);
the pre-seeded `XML_NS` constant compares bytewise, which is O(1) because
its length is fixed.

- Element with prefix `p` and `name().namespace_uri() == Some(u)`: emit
  `xmlns:p="u"` iff `bindings[p] != Some(u)`. If `u` is `None` (programmatic
  edge), skip (see Tag rendering).
- Element without prefix: if `name().namespace_uri() == Some(u)`, emit
  `xmlns="u"` iff `default != Some(u)`; if `name().namespace_uri() == None`
  and `default == Some(_)`, emit the reset `xmlns=""` — without it, the
  rendered `<x/>` would inherit the output's active default and change the
  element's expanded name.
- Attribute with prefix `p` and `name().namespace_uri() == Some(u)`: emit
  `xmlns:p="u"` on the owning element iff `bindings[p] != Some(u)`. Unprefixed
  attributes are in no namespace; never declare.
- **Reserved-pair rule (closed; replaces refusal classes 1-4 — e_opus
  ruling 787 decision 3b).** A *binding* is a `(prefix, URI)` pair needed by
  a rendered name, or the default URI (no prefix). The serializer refuses —
  fail closed, before emitting — exactly these shapes:
  - `prefix == "xml"` XOR `uri == XML_NS` (i.e. the prefix `xml` with any
    URI other than `http://www.w3.org/XML/1998/namespace`, or any prefix
    other than `xml` bound to the XML namespace URI);
  - `prefix == "xmlns"` (any URI);
  - `uri == XMLNS_NS` (`http://www.w3.org/2000/xmlns/`), for any prefix or
    as the default;
  - the XML namespace URI as a **default** (no prefix).
  The exact pair `(xml, XML_NS)` is the only exception: pre-seeded and never
  emitted (XML 1.0 §5.3). Probe fact 2 shows sxd accepts every one of these
  shapes; faithful serialization would emit namespace-invalid XML or
  silently remap names, so refusal is the only closed rule that converges.
  Class `Runtime`, one fixed payload-free detail (see the error table).
  Pinned refusals, one per shape: element alias (ordinary prefix → XML_NS),
  attribute alias (ordinary prefixed attribute → XML_NS), `xml`→foreign URI,
  `xmlns` prefix, XMLNS_NS URI, XML_NS as default. Emitted namespace URIs
  pass the XML 1.0 character-validity check (below); they are NOT
  URI-reference-validated (contract above).
- Child traversal uses **one binding map with frame-local undo records** (a
  journal of overridden entries per open element, rolled back on close) —
  never a full-map clone per child, which would be quadratic in depth. A
  child's re-declaration or reset is thus visible only within that child;
  siblings and the parent's continuation see the parent's bindings
  structurally.

This preserves the parsed DOM's expanded names under prefix re-declaration
and reset, never invents a prefix, and emits nothing when bindings are
unchanged. Pinned tests — with exact expected output:
- Reset with own declaration: `<r xmlns="urn:a"><x xmlns=""/></r>` renders
  `<r xmlns="urn:a"><x xmlns=""/></r>` — `x`'s own QName URI is `None`
  (parser's own-declaration branch), so it needs the `xmlns=""` reset.
- Descendant beneath a reset: `<r xmlns="urn:a"><x xmlns=""><y/></x></r>`
  renders `<r xmlns="urn:a"><x xmlns=""><y xmlns="urn:a"/></x></r>` — `y`'s
  DOM QName URI is `urn:a` because the parser's default resolution skips
  `None` own-bindings (`parser.rs:857-859`, `raw.rs:795-798`); the output
  mirrors the parsed DOM, not source-XML semantics (documented sxd
  deviation).
- Re-declaration (shadowing): inner re-declaration emitted at the inner
  element; siblings see the parent's bindings.
- Extracted matched-root: declarations land on the serialized root only when
  a rendered name needs them.
- Reserved-pair rule refusals, one pin per shape (six pins listed with the
  rule above; `Runtime` class + exact detail).
- CR in comment and PI data refusals.

**Declaration order on an element (deterministic):** `xmlns` (default/reset)
first, then `xmlns:p` sorted by prefix, then regular attributes in
`attributes()` DOM order.

**Escaping (pinned).**
- Text: `&`→`&amp;`, `<`→`&lt;`, `>`→`&gt;`, and `\r`→`&#xD;` (XML parsers
  normalize literal CR to LF, so raw emission would change content).
- Attribute values (always double-quoted): `&`→`&amp;`, `<`→`&lt;`,
  `"`→`&quot;`, `\n`→`&#xA;`, `\r`→`&#xD;`, `\t`→`&#x9;` — required by
  attribute-value normalization on re-parse. Namespace URIs in `xmlns*`
  declarations pass through the same attribute escaping.
- Comments and PIs: emitted verbatim inside `<!--…-->` / `<?target …?>`;
  sxd parsing already rejects `--` inside comments and `?>` inside PI data,
  so verbatim emission cannot produce malformed XML for parsed input.
  **Exception — CR in comment/PI data is refused**: sxd stores a literal
  raw CR in comment/PI content unchanged (`parser.rs:1019-1033` consume the
  raw body slice), but a conforming XML parser normalizes CR to LF on
  re-parse, so verbatim emission would not preserve the DOM content.
  Comment/PI data containing a **literal CR** is refused with a fixed,
  payload-free typed diagnostic (consistent with the fail-closed
  guarantee); text and attribute values are unaffected (CR escapes as
  `&#xD;`). Refusal fixtures use **literal CR** in both node kinds — sxd
  does NOT decode `&#xD;` inside comments or PIs (content char references
  decode only via `add_text_data`, not in comment/PI bodies), so the
  literal five-character text `&#xD;` is preserved verbatim in both node
  kinds — pin that preservation too (reviewer, window 2 r2).
  **Exception — colon-bearing PI targets are refused**: `parse_pi` accepts
  any XML `Name` as the target (`parser.rs:528-544`, only targets equal to
  `xml` in any ASCII case are rejected), so `<?p:x data?>` parses — but
  namespace-well-formed XML requires an `NCName` target. A PI node whose
  target contains `:` is refused at serialization with a fixed payload-free
  diagnostic. Directly selected PI **string-values** (the non-element
  mapping and the legacy path) are unchanged — the refusal applies only
  when the serializer renders the PI inside a subtree. Pin both the refusal
  and the unchanged string-value behavior.

**Character validity (fail closed).** sxd's reference decoder accepts any
Rust `char` (`char::from_u32` — `parser.rs:1100-1127`), so a parsed document
can hold characters that are invalid in XML 1.0 (e.g. `&#0;`). Before
emitting, the serializer checks every text/attribute/comment/PI payload and
every emitted namespace URI against the XML 1.0 `Char` production
(`#x9 | #xA | #xD |
#x20-#xD7FF | #xE000-#xFFFD | #x10000-#x10FFFF`); on violation it returns a
typed error with a **payload-free** detail — class `Runtime`, fixed detail
`serialized content contains a character not valid in XML 1.0` (see the
error table) — no offending content in the message.

**Element shape.** No children → self-closing `<tag/>` — one spelling
everywhere, **no space** before `/>` (e_opus ruling 787, 3f); otherwise
explicit end tag `</tag>`. Every fixture and every exact-cap length in the
test suite uses the `<tag/>` spelling.

**Traversal and bounds.** Traversal is **iterative** (explicit stack, with
the undo-journal frames), never recursive — document depth is
attacker-controlled, and a full-map clone per child would make namespace
state quadratic in depth. Output is accumulated into one `String`.

**Output cap (exact semantics — bounds bytes rendered and buffered).** The
budget `B` is `config.max_input_bytes` re-used as a byte budget for the
evaluation's serialized result — no new knob; `None` means the operator
opted out of bounds entirely (both the input guard and the cap are off,
consistently). The cap counts **every byte appended to the result in
`SubtreeXml` mode**: serialized element subtrees AND legacy string-value
items alike, so a mixed result is bounded as one total. A **chunk** is a
tag, an escaped text run, an attribute, or a namespace declaration; the
budget is charged **before writing each chunk**, and the charge is
**checked length accounting before materialization** (reviewer, window 2):
the escaped length of a chunk is computed arithmetically (count the
characters that need substitution; `base_len + replacements`) and charged
against the budget BEFORE any output bytes for that chunk are produced —
there is no rendered scratch buffer outside the cap, so an oversized escape
can never be materialized first and charged afterwards. The serializer
checks `current_len + chunk_len <= B` and refuses (class `Limit`, payload-
free detail) before the chunk is written, so the bound covers exactly the
bytes rendered and buffered — **no partial output is returned** (a refusal
mid-document keeps whatever prefix already fit within the budget in the
internal buffer, which the caller never observes; the early-refusal test
must allow that in-budget prefix). **The cap is not a
CPU-work bound**: probe fact 1's `(ptr, len)` identity makes **URI
equality** O(1) — the surrounding binding check still performs a map
prefix lookup, a separate bounded cost — and the fixed-length `XML_NS`
constant compares bytewise in O(1); the remaining per-chunk CPU is bounded
by input size × element count (documented here, not a runtime guarantee). The whole
evaluation is **atomic**: on any refusal the call returns `Err`, no partial
output is returned, and no further rendering happens (an item exactly
reaching the budget is allowed). `StringValue` mode has no cap and no
serializer invocation (byte-identical legacy path). The input byte bound
does **not** bound output (overlapping matches such as `//*` re-serialize
nested subtrees), which is exactly why the cap exists. Pins:
- mixed result exactly at the cap → `Ok`;
- mixed result one byte over → `Err` (class `Limit`);
- a single subtree over the cap → `Err`;
- **early refusal mid-render (window 2 r2 fixture, r3 append observer)** —
  `/*` over `<r xmlns:p='urn:t'><p:x/><p:x/></r>` at budget 35 (the
  35-byte input passes the input guard; the full output is 51 bytes because
  each `p:x` re-emits `xmlns:p="urn:t"` at declare-at-use): returns
  `Err(Limit)` with the exact table diagnostic. The **materialization
  counter counts owned result-item strings and cannot see writes inside a
  rejected element**, so the pin additionally instruments **actual buffer
  appends independently of charging and item copies** (test-only append
  observer). Exact assertions: the internal prefix is exactly the 29 bytes
  `<r><p:x xmlns:p="urn:t"/><p:x`, the next 16-byte declaration chunk
  (`&nbsp;xmlns:p="urn:t"`) is refused before any of its bytes are
  appended, and **no subsequent append occurs** (observer frozen at the
  29-byte prefix).
- **no-copy proof (ruling 3e, reviewer-refined window 2)** — two
  independent instrumentations, because a charge-only counter cannot detect
  a copy made before charging: (a) the test-only charged-bytes charge hook
  (`#[cfg(test)]` thread-local counter incremented on every charged chunk),
  and (b) a test-only **materialization counter** that counts owned-`String`
  copies per result item, independent of charging. Fixture:
  `//a | //a/@v` over `<r><a v='0123456789'>>>>>>></a></r>` (items in
  document order: element `a` first, attribute `v` second; the element
  serializes to exactly 46 bytes, the attribute string-value is 10 bytes,
  total 56). **Positive control** (window 2 r2): at budget 56 the
  evaluation succeeds with the exact two-item result, exactly **56 charged
  bytes**, and exactly **one attribute-item materialization** — this
  catches a silent (never-incrementing) counter. **Refusal case**: at
  budget 55 it returns `Err(Limit)` with the exact table detail, exactly
  **46 charged bytes** rendered, and a **zero attribute-item
  materialization count** — proving the offending item was neither charged
  nor copied.
- **Non-URI namespace name preserved (R4.2 serializer-level pin)** —
  `subtree_preserves_non_uri_namespace_name`: evaluate `/*` in
  `SubtreeXml` mode over `<p:x xmlns:p="urn:bad uri"/>` and assert the
  exact output string `<p:x xmlns:p="urn:bad uri"/>` (probe fact 3 proves
  sxd stores it; this pin proves the serializer emits it).
- **Public mixed root-and-element accumulation (window 2 r4)** — the
  direct root test cannot catch `run_query` losing the root's charge
  before projecting the next item, so add a **public-path** test: build
  `XPathLanguage::with_config(XPathConfig { max_input_bytes: Some(B),
  ..Default::default() })` in `SubtreeXml` mode, evaluate `/ | //a` over
  the existing 35-byte no-copy fixture
  `<r><a v='0123456789'>>>>>>></a></r>` (items in document order: root
  string-value `>>>>>>` = 6 bytes first, then the 46-byte `a` subtree;
  total 52). At budget 52 → `Ok` with the exact two strings `>>>>>>` and
  `<a v="0123456789">&gt;&gt;&gt;&gt;&gt;&gt;</a>`; at budget 51 → the
  exact `Limit` diagnostic and **no result** — proving the root's charge
  survives into the next item's check.

## Error table (every refusal; e_opus ruling 787, 3g)

Every post-parse serialization refusal uses the `Runtime` error class;
budget exhaustion uses `Limit`. Details are fixed and payload-free; tests
assert class **and** exact detail string.

| Refusal | Class | Fixed detail |
| --- | --- | --- |
| Invalid XML 1.0 character in text/attribute/comment/PI payload or emitted namespace URI | `Runtime` | `serialized content contains a character not valid in XML 1.0` |
| CR in comment or PI data | `Runtime` | `comment or processing-instruction data contains a carriage return` |
| Colon-bearing PI target | `Runtime` | `processing-instruction target is not an NCName` |
| Reserved-pair rule violation (any shape) | `Runtime` | `namespace binding uses a reserved prefix or namespace URI` |
| Output budget exhaustion | `Limit` | `serialized subtree output exceeds maximum allowed size` |

## Knob scope — expressions only, never predicates

The knob affects **expression result projection only**. `XPathPredicate::
matches` keeps the current path: nodesets map to string-value (legacy
mapping, no serializer invocation) and the strict `Bool` check rejects them
with the existing `TypeMismatch` diagnostics. Consequence: serializer
failures (invalid character, output cap) can never surface from a predicate;
predicates in `SubtreeXml` mode behave byte-identically to today. The
mixed/mapping rules below therefore govern `XPathExpression::evaluate` only.

## Exact mapping behavior (expression path)

- Default (`StringValue`) mode: byte-identical to today for all node kinds —
  the serializer is not invoked, including the root-node string-value, which
  keeps sxd's recursive descendant walk (`nodeset.rs:192-213`) unchanged.
- `SubtreeXml` mode, per node in `document_order()`:
  `Node::Element(e)` → `String(serialize(e))`; **every** non-element node —
  `Attribute`, `Text`, `Comment`, `ProcessingInstruction`, `Root`,
  `Namespace` — projects its §5.1 string-value from the **borrowed** DOM
  `&str` (attribute `value()`, text `text()`, comment `text()`, PI
  `value()`, namespace `uri`, root via the iterative walk below) and is
  **charged against the budget before any copy into an owned `String`**
  (ruling 3e — sxd's `Node::string_value()` allocates before the caller can
  charge, `nodeset.rs:214-218`, so it is not used on this path). The
  **root-node string-value** is computed **iteratively** (explicit stack
  over descendant text nodes, same §5.1 concatenation) and charged per text
  chunk; the legacy (`StringValue`) path keeps sxd's recursive walk
  (`nodeset.rs:192-213`) unchanged. 0 nodes → `Null`; 1 node → `String`;
  N nodes → `Array` (unchanged cardinality rules). Scalar
  `Boolean`/`Number`/`String` branches and the `max_input_bytes` input
  guard are untouched. **Deep `/` pin (window 2 r3)** —
  `subtree_root_charges_each_text_chunk`: parse 512 nested `<r>` elements
  around `ab<x/>é`, then exercise the root projection **directly** through
  the internal projection seam (the root-projection function takes the
  budget as a parameter; `run_query` passes `config.max_input_bytes` —
  the public input guard is unchanged and would otherwise trip first on a
  tiny budget). Budget 4 → exact `abé` (Ok) with exactly **two charges of
  2 bytes** each (per-text charging visible); budget 3 → exact `Limit`
  diagnostic with only **2 bytes charged** (the trailing `é` refused
  before any copy). The charge counter alone cannot catch an
  append-before-check, so the **independent append observer applies here
  too** (reviewer, window 2 r4): at budget 4 the observer sees the appends
  `ab` then `é`; at budget 3 it sees only `ab` — **no later append** —
  with the exact `Limit` diagnostic.

## Config knob

`pub enum NodesetSerialization { StringValue, SubtreeXml }` —
`Debug, Clone, Copy, PartialEq, Eq`, `impl Default = StringValue`. New
`XPathConfig` field `nodeset_serialization: NodesetSerialization` (default
`StringValue`); docs on the field state default + semantics + the
predicate bypass.

**Compatibility, stated precisely:** the default is *behaviorally*
byte-identical for every existing caller and test. It is *not* Rust
source-compatible for downstream code using exhaustive `XPathConfig` struct
literals — adding a public field breaks those. No crate in this workspace
outside `camel-language-xpath` constructs `XPathConfig` (verified by grep),
and the four in-crate literals are migrated to `..Default::default()` in this
change, so no source-compat break materializes; external consumers of the
published crate would need the same one-line migration, which is why the
field lands with a documented `Default`.

## Spec decision

`skip_specs: true`. Canon pins XPath **number** projection
(`language-value-boundary`: "refuses non-finite values", "preserves integral
fidelity"), the regression kit (property roundtrip "document, nodeset, and
string-value forms unchanged" — satisfied unchanged at default), body-only
evaluation, predicate strictness, and `eip-splitter` scenarios that pin
**string**-nodeset splits (`Body::Text` raw fragments). **No requirement pins
the element-nodeset → JSON result mapping**, so no existing requirement
changes and no `MODIFIED` delta is warranted. Omitting new canon is
deliberate: the knob is programmatic-only (no user-facing config surface); if
the follow-up config-wiring bd ever exposes it, that contract would arrive as
an `ADDED` requirement at that time. Reason recorded here per mission order.

## Affected crates

- `camel-language-xpath` only: `XPathConfig` field + enum, `serialize.rs`
  submodule, `run_query` nodeset arm (expression path only), tests, one
  CONTEXT.md sentence ("Nodeset subtree shape remains tracked in rc-oz4f7" →
  knob landed, default unchanged). README has no result-mapping section
  (verified) — no README edit.
- **`AGENTS.md` COMPONENT LANES row (required before any lane sweep —
  reviewer, window 2 r3; ruling constraint)**: the tracked probe test
  `tests/subtree_probe_facts.rs` already gives the crate a `tests/`
  surface, so the sweep fails without a lane. Add exactly
  `camel-language-xpath | local | cargo test -p camel-language-xpath` to
  the `## COMPONENT LANES` table as part of implementation, before any
  `scripts/gates-local.sh` run. This does not widen the single-crate
  scope (the row is the sweep's own declaration requirement).

## Architecture boundaries

Languages context only (`crates/languages/CONTEXT.md`): expression evaluation
against Exchanges. No Runtime/DSL/Components/Services surface touched; the
knob is behind the existing `with_config` programmatic seam (XPH-001/XPH-002
security posture unchanged: same input byte bound, same error redaction —
serializer refusals are payload-free like every other mapped error).

## Known limitations (advisory; contract-widening findings belong here)

Per e_opus ruling 787: findings that would widen the contract (new
validation of sxd-accepted namespace-ill-formed input beyond the
reserved-pair rule) are ADVISORY, not blocking, and are recorded here.

- **No URI-reference validation** (ruling 3c): a namespace name that is not
  a valid URI reference (probe fact 3, `urn:bad uri`) is emitted as stored,
  and the output carries the same defect. Validating RFC 3986 URI-references
  would need a new dependency (ruled out) and does not converge.
- **The DOM is the authority, not the source text**: sxd's parser is not
  reset-aware for descendants (`parser.rs:857-859`,
  `recursive_default_namespace_uri` skips `None` own-bindings,
  `raw.rs:795-798`), so a descendant beneath `xmlns=""` retains the
  ancestor URI in its DOM QName and the output mirrors the DOM, not
  source-XML namespace semantics (pinned exact fixture in the design).
- **Prefixes inside QName-valued content are not preserved** (contract
  3c): a prefix used only in content (e.g. `xsi:type="ns:Foo"`) may be
  undeclared in the output if no rendered name uses it.
- **Bindings no rendered name uses are not preserved**, including bindings
  inherited from outside the matched subtree.
- **Attribute expanded-name collisions are resolved by sxd, not detected**:
  sxd retains only ONE of two attributes with the same expanded name —
  `<e p:a='1' q:a='2'/>` with both prefixes binding `urn:t` keeps a single
  attribute (`sxd-document/raw.rs:727-731` dedups on set). The serializer
  renders what the DOM holds and does not add input validation for this.
- **Programmatic-document edge**: a preferred prefix with no resolvable URI
  renders the prefix as-is without a declaration (impossible for parsed
  input, the only accepted input).
- **The cap bounds bytes rendered and buffered**, not CPU: comparison work
  is bounded by input size × element count (with O(1) interned identity
  checks per probe fact 1).

## Frozen items (e_opus ruling 787, decision 5)

These design decisions are FROZEN for the fresh spec gate — editable only if
the reviewer finds an in-contract defect: knob shape and default
(`NodesetSerialization`, `StringValue`), predicate bypass, `skip_specs`,
single-crate scope, the escaping table, char validity, the CR and PI-target
refusals, the undo journal, iterative traversal, and
`max_input_bytes`-as-budget.
