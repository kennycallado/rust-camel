# Design: ndjson-string-record-typing

## Context

bd rc-rit6f (mission 263 scan finding, r_glm important): `crates/camel-processor/src/stream_codec/ndjson.rs` `flush_batch!` (lines 36–42) types each NDJSON record batch as `Body::Json(record)` for a single record, `Body::Json(Array)` for a batch of records. A bare JSON string line (`"hello"`) becomes `Body::Json(Value::String)`. The declarative split (rc-etf0q, 938bea3d) and the programmatic `split_body_json_array` (rc-fflhv) fixed the same symptom for array-element fragments by mapping `Value::String` elements to `Body::Text`.

Consequence today (verified): the two variants are NOT byte-equivalent at rendering. `Body::into_bytes` (`camel-api/src/body.rs:224–236`) JSON-serializes `Body::Json(Value::String)` → `"hello"` (quoted JSON text) but emits `Body::Text` → raw UTF-8 `hello`. Simple's `${body}` itself does not add quotes — `body_value` (`camel-language-simple/src/evaluator.rs`) maps both variants to the same `Value::String` and interpolates strings unchanged — so the defect surfaces in byte-rendering paths and in the fragment body type itself, not in Simple interpolation.

## Probe findings (evidence)

1. **`ndjson.rs` (full read, 383 lines).** Typing happens once, in `flush_batch!`: `values.len() == 1 → Body::Json(single record)`, else `Body::Json(Value::Array(values))`. All flush sites (batch-full, error flushes, end-of-stream final flush) route through the macro — the actual flush length always controls typing, including EOF and parser-error flushes. Existing tests: successful record fixtures use object records (`{"id":…}`); the empty-stream, blank-line, and invalid-JSON fixtures exercise error/empty paths and pin no body typing; none pin string-record typing; none break under either decision. Offset (`CAMEL_STREAM_OFFSET`), `CAMEL_STREAM_BATCH_SIZE`, `CAMEL_STREAM_ORIGIN`, `CAMEL_STREAM_SOURCE_CONTENT_TYPE` and header-stripping are set on the exchange independent of body typing.
2. **Sibling codecs.** `lines.rs` types single lines `Body::Text(line)` and batches `Body::Text(lines.join("\n"))`; `chunks.rs` types single chunks `Body::Bytes(chunk)` and batches `Body::Bytes(combined)`. Both are payload-driven, never "document"-driven.
3. **Fragment helper.** `fragment_stream_exchange` (`stream_codec.rs:126`) wraps `fragment_exchange(parent, body)` and strips `Content-Length`/`Content-Type` plus the HTTP content-type-inherited marker. It is body-typing agnostic — no change needed there.
4. **Canon requirement** (`openspec/specs/eip-splitter/spec.md:86–111`, "Requirement: Fragment body typing is element-driven"): *"A split that derives fragments from JSON array elements SHALL type each fragment body from the array element it derives from: string elements produce `Body::Text`; number, boolean, object, nested-array, and null elements produce `Body::Json`. Fragment typing SHALL NOT depend on how many nodes the split expression matched. The rule holds for the declarative split and for the programmatic `split_body_json_array` expression alike."*
5. **Aggregation reality.** `AggregationStrategy` (`camel-api/src/splitter.rs:118–132`): `LastWins` (the default) returns the last fragment's exchange; `CollectAll` collects fragment bodies into a JSON array; `Custom` receives every fragment exchange, so it can observe **any** affected fragment, not just the last. Streaming split aggregation routes through the same helper (`streaming_split_segment.rs:115–144`; `split_segment.rs:31–38`). Qualification for `CollectAll` byte-identity: the aggregator normalizes *unchanged* fragment bodies identically (`Body::Text("hello")` and `Body::Json(Value::String("hello"))` → same collected value — the rc-etf0q guard), but it runs **after** the fragment pipeline; a pipeline step that freezes the rendering (e.g. stores `into_bytes` output as `Body::Bytes`) before the split scope closes makes `CollectAll` retain the old quotes and omit the new ones. So byte-identity holds only when fragment bodies reach aggregation unchanged.
6. **Typing conventions.** `camel-api/src/body_converter.rs:53–72` implements a one-way coercion `(Body::Json(Value::String(s)), BodyType::Text) → Body::Text` — JSON-string → text is an established direction in this codebase (not a bidirectional equivalence).
7. **Spec corpus.** `grep -ri ndjson openspec/specs/` → no requirement covers stream-codec record typing (the only hit is an unrelated sql-pool fixture name). The Processor glossary (`camel-processor/CONTEXT.md:146–151`) describes NDJSON as parsing records — no body-typing claim. `docs/src/eip/streaming-splitter.md` describes the stream split flow and fragment properties but makes NO claim about per-record body typing; `docs/src/yaml-dsl/step-verbs/messaging.md` only lists format names.

## Decision — record-driven parity (single-record `Value::String` → `Body::Text`)

### Canon scope analysis (required by mission order)

The canon requirement's scope clause — *"a split that derives fragments from JSON array elements … the declarative split and the programmatic `split_body_json_array` expression alike"* — does **not** cover the NDJSON stream codec: an NDJSON line is a JSON *record* (document), not an array element of an in-memory body, and no canon text (requirement, glossary, or guide) states a body-typing rule for stream-codec records. Consequently this change is **neither canon compliance nor a canon violation**: record-driven parity here is a **local consistency choice**, made so the third member of the split family agrees with the two members the canon does govern. This mission does not widen canon (`skip_specs: true`, see Spec disposition); promoting the rule into canon later is an owner decision.

Why the local choice is record-driven (parity) rather than document-driven:

- **Family consistency.** rc-etf0q and rc-fflhv chose element-driven typing for two framings of the same user operation ("split a payload into fragments"). The identical payload `hello` is delivered as `Body::Text` via a `["hello"]` array split but as `Body::Json(Value::String)` via an NDJSON `"hello"` line — the fragment body type depends on transport framing, which is precisely what the family's fixes removed. The stream codec is the only remaining member that leaks framing into the fragment body type.
- **Byte-rendering consequence is real** (verified above): `Body::into_bytes` serializes the `Body::Json(String)` variant quoted and the `Body::Text` variant raw, so the framing difference is observable by consumers, not just a type-system nuance.
- **Sibling-codec semantics** (probe 2): `lines` → `Body::Text`, `chunks` → `Body::Bytes`. A producer migrating plain-line streams to NDJSON keeps identical behavior except string records, which would differ — record-driven typing removes that cliff.
- **Established direction** (probe 6): `body_converter.rs` already coerces JSON-string → text one-way; typing string records as text follows the grain of the codebase.
- **Aggregation impact is bounded** (probe 5): `CollectAll` output is byte-identical when fragment bodies reach aggregation unchanged; `LastWins` (default) and `Custom` observably see the variant change on affected fragments — acknowledged in the proposal, no aggregation code modified.

The alternative ("keep `Body::Json` per record — each record IS a JSON document") is defensible in the abstract but rejected: it would leave the stream codec as the only split-family member (and the only codec) whose fragment body type depends on framing for string payloads, contradicting the established one-way JSON-string → text direction. Keeping it would also require tests *locking* the mismatch as intended, which institutionalizes the inconsistency rc-rit6f exists to remove.

### Resulting typing rule (single source of truth)

For each flushed batch of parsed records `values` (actual flush length controls typing everywhere — batch-full, error, and EOF flushes alike, since all sites route through `flush_batch!`):

- `values.len() == 1`:
  - `Value::String(s)` → `Body::Text(s)`
  - any other `Value` (number, boolean, object, array, null) → `Body::Json(value)` (unchanged)
- `values.len() > 1` → `Body::Json(Value::Array(values))` (unchanged, raw element values)

### Batch-case justification (required by mission order)

Multi-record batches stay `Body::Json(Array)`:

1. When the flushed batch contains multiple records, the batch itself is the element the fragment derives from; there is no single record to unwrap, so record-driven typing has nothing to drive.
2. `Body::Json(Array)` is the only lossless representation of a heterogeneous batch (records may be objects, arrays, numbers, strings — `lines.rs`'s `join("\n")` analogue would corrupt record structure once records contain newlines-in-strings, and would re-type JSON values as text).
3. Downstream JSON tooling and the aggregation strategy already consume the batch as a JSON array; re-typing batches would change behavior far beyond the defect (out of scope per proposal). `CAMEL_STREAM_BATCH_SIZE` already advertises the record count.

No existing test adapts: the tests asserting body typing all use object records (`test_ndjson_batch_size_two` already pins the Array shape); the empty-stream and invalid-JSON fixtures pin no body typing.

### Test specification (executable; camel-processor, `ndjson.rs` tests module)

Terminology: **record** = parsed JSON value from one line; **batch** = a group of records flushed together; **fragment** = the emitted exchange.

1. `ndjson_string_record_is_text`
   - Arrange: `make_stream_input(vec![r#""hello""#])`, `StreamSplitConfig::default()`, `NdjsonCodec`.
   - Act: take the single fragment exchange.
   - Assert: `ex.input.body` matches `Body::Text(s)` with `s == "hello"`; `Body::into_bytes(128)` on the body returns `Ok` bytes equal to `b"hello"` (raw, no JSON quotes).
2. `ndjson_non_string_records_stay_json`
   - Arrange: five separate splits with default config, one record each: `42`, `{}`, `true`, `["nested"]`, `null`.
   - Act: take each fragment exchange.
   - Assert: bodies are exactly `Body::Json(serde_json::json!(42))`, `Body::Json(serde_json::json!({}))`, `Body::Json(serde_json::json!(true))`, `Body::Json(serde_json::json!(["nested"]))` — the record parses to an array containing one string, and the assertion must hold both before and after the typing change (non-string records are untouched) — and `Body::Json(Value::Null)`.
3. `ndjson_batch_preserves_array_and_types_singleton_tail`
   - Arrange: `make_stream_input(vec![r#""hello""#, r#"{"id":1}"#, r#""tail""#])`, `StreamSplitConfig { batch_size: 2, ..Default::default() }`.
   - Act: collect both fragments.
   - Assert: fragment 0 body is `Body::Json(Value::Array([Value::String("hello"), Value::Object({"id": Number(1)})]))` (raw element values preserved); fragment 1 body is `Body::Text("tail")`; `CAMEL_STREAM_OFFSET` values are `0` then `2`; `CAMEL_STREAM_BATCH_SIZE` values are `2` then `1`.

## Spec disposition

`skip_specs: true`. The canon requirement (`eip-splitter`) explicitly scopes itself to JSON-array-element splits and names the declarative + programmatic paths; `grep -ri ndjson openspec/specs/` finds no stream-codec record-typing requirement anywhere, and the Processor glossary makes no body-typing claim. Adding a stream-codec requirement would widen canon, which the mission order forbids ("Do NOT silently widen canon"). The parity decision above is a local consistency choice, recorded here and in the park (`decision_for_bd`) for the master to record on rc-rit6f; whether to promote it into canon later is an owner decision.

## Docs disposition

None required: `docs/src/eip/streaming-splitter.md` makes no per-record body-typing claim to update; `messaging.md` lists format names only.

## Implementation sketch

`ndjson.rs` `flush_batch!` single-record branch becomes (matching the existing `if values.len() == 1` guard, consuming the singleton by value):

```rust
let body = if values.len() == 1 {
    match values.into_iter().next().expect("len==1 checked by enclosing if") {
        Value::String(s) => Body::Text(s),
        other => Body::Json(other),
    }
} else {
    Body::Json(serde_json::Value::Array(values))
};
```

~5 lines, single crate (`camel-processor`), single coherent slice — no phase decomposition.
