# Proposal: ndjson-string-record-typing

## Why

The NDJSON stream codec (`crates/camel-processor/src/stream_codec/ndjson.rs`, `flush_batch!`) types every record batch `Body::Json(record)` (single-record batches) or `Body::Json(Array)` (multi-record batches). A line that is a bare JSON string — `"hello"` — therefore surfaces as `Body::Json(Value::String)`. Simple's `${body}` interpolates it unquoted today (the evaluator maps `Body::Text` and `Body::Json(Value::String)` to the same `Value::String`), but the body-type mismatch against the family's element-driven rule has a verified byte-level consequence: `Body::into_bytes` JSON-serializes `Body::Json(Value::String)` to `"hello"` (quoted JSON text, `camel-api/src/body.rs:224–236`) while a `Body::Text` twin emits raw UTF-8 (`hello`). Every consumer that renders through `into_bytes` sees quotes the twin does not produce.

This is the same defect class already fixed twice in the split family:

- Declarative split (rc-etf0q, 938bea3d): `Value::String` array elements → `Body::Text`.
- Programmatic `split_body_json_array` (rc-fflhv, mission 263): same element-driven rule.

The stream codec is the third member of the family and was out-of-crate for mission 263 (bd rc-rit6f). Today the identical payload `hello` is delivered as `Body::Text` when split from a `["hello"]` array but as `Body::Json(Value::String)` when streamed as an NDJSON `"hello"` line: the fragment body type depends on transport framing, not on the payload.

## What Changes

- **Decision (probe-gated):** NDJSON record typing becomes record-driven for family parity — a local consistency choice (canon scope excludes stream records; see `design.md`): in a single-record batch, a `Value::String` record produces `Body::Text`; non-string records (number, boolean, object, array, null) keep `Body::Json`. Multi-record batches keep `Body::Json(Array)` — the batch itself is the element. Full rationale and canon-scope analysis in `design.md`.
- **Source change:** `flush_batch!` in `ndjson.rs` only — single-crate (`camel-processor`), ~5 lines.
- **Tests** (in `ndjson.rs`, executable; exact fixtures in `design.md`):
  - `ndjson_string_record_is_text` — default config, input line `"hello"`: assert fragment body is `Body::Text("hello")` and `into_bytes(128)` yields `b"hello"` (raw, unquoted).
  - `ndjson_non_string_records_stay_json` — default config, inputs `42`, `{}`, `true`, `["nested"]`, `null`: each fragment body is the exact `Body::Json` value.
  - `ndjson_batch_preserves_array_and_types_singleton_tail` — `batch_size: 2`, inputs `"hello"`, `{"id":1}`, `"tail"`: first fragment `Body::Json(["hello",{"id":1}])` (raw values preserved in the array), singleton tail `Body::Text("tail")`; offsets `0, 2`; batch sizes `2, 1`.
  - Existing ndjson tests stay green (their successful fixtures use object records; the blank-line and invalid-JSON fixtures are unaffected).
- **Specs:** skipped (`skip_specs: true`) — the canon requirement names JSON-array-element splits; no spec in `openspec/specs/` covers stream-codec record typing. Canon is not widened. Reason recorded in `design.md`.
- **Docs:** none — `docs/src/eip/streaming-splitter.md` describes the stream split but does not state per-record body typing.

Explicitly excluded: batch flattening, `lines.rs`/`chunks.rs` behavior, canon (`openspec/specs/**`) edits, aggregation-code changes. Observable aggregation change acknowledged, not modified: default `LastWins` can now observe the last fragment's body as `Body::Text` where it was `Body::Json(String)`; `Custom` can observe **any** affected fragment; `CollectAll` is byte-identical only when fragment bodies reach aggregation unchanged — a pipeline step that freezes rendering (e.g. stores `into_bytes` output as `Body::Bytes`) before the split scope closes keeps the old quotes and omits the new ones. No aggregation code touched.

## Acceptance criteria

- A bare JSON string record (`"hello"`) in a single-record batch yields `Body::Text("hello")`, and `into_bytes(128)` renders raw `hello` with no JSON quotes (pinned by `ndjson_string_record_is_text`).
- Number/object/bool/array/null single records still yield exact `Body::Json` values (pinned by `ndjson_non_string_records_stay_json`).
- Multi-record batches still yield `Body::Json(Array)` with raw element values regardless of record types; a singleton tail batch after a full batch is typed record-driven (pinned by `ndjson_batch_preserves_array_and_types_singleton_tail` with offsets `0, 2` and batch sizes `2, 1`).
- `cargo test -p camel-processor`, `cargo clippy -p camel-processor --all-targets -- -D warnings`, `cargo fmt --check --all`, and `scripts/gates-local.sh` pass.
- The decision (record-driven parity) is recorded in `design.md` and the park `decision_for_bd`; bd is NOT closed by this mission.

## Risk budget

- Acceptable: behavioral change visible only to consumers of NDJSON streams whose lines are bare JSON strings — exactly the population the two sibling fixes already changed for array splits. `CollectAll` aggregation output is byte-identical only when fragment bodies reach aggregation unchanged; `LastWins` (the default) can observe the variant change on the last fragment and `Custom` on any affected fragment — acknowledged here, no aggregation code touched.
- Out of bounds: changes outside `camel-processor`; edits to `openspec/specs/**`, `.github/`, `flake.nix`, ADRs; merging, pushing, archiving, closing bd.

Bd: rc-rit6f
