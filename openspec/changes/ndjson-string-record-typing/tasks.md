# Tasks: ndjson-string-record-typing

Single-phase change (no phase grouping): one coherent slice in `camel-processor` — record-driven body typing in the NDJSON stream codec plus executable guards. Tests are written FIRST (RED for the two string-record guards), then the typing change makes them GREEN; the non-string guard passes both before and after (regression pin).

#### Task 1.1: Record-driven body typing in ndjson flush_batch + guard tests

**Files:**
- `crates/camel-processor/src/stream_codec/ndjson.rs` (modified)

**Steps:**
1. In the `#[cfg(test)] mod tests` of `crates/camel-processor/src/stream_codec/ndjson.rs`, add the three test functions specified in the Tests block below, reusing the existing `make_stream_input` helper (`futures::stream` of `Bytes` chunks, one per line, parent `Exchange::new(Message::new(Body::Empty))`) and the existing config struct patterns (`StreamSplitConfig { batch_size: 2, ..Default::default() }`).
2. Run `cargo test -p camel-processor ndjson --lib` and confirm the RED state: `ndjson_string_record_is_text` and `ndjson_batch_preserves_array_and_types_singleton_tail` FAIL (current code yields `Body::Json(Value::String)`); `ndjson_non_string_records_stay_json` PASSES (non-string records are untouched by the current code too). Do not proceed until this exact RED/GREEN split is observed.
3. In `flush_batch!` (lines ~36–42), replace the single-record branch so the actual flushed singleton is consumed by value and typed record-driven, matching the `if values.len() == 1` guard shape already present:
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
   Leave the multi-record branch (`Body::Json(serde_json::Value::Array(values))`), the `fragment_stream_exchange` call, and every property set (`CAMEL_STREAM_OFFSET`, `CAMEL_STREAM_SOURCE_CONTENT_TYPE`, `CAMEL_STREAM_ORIGIN`, `CAMEL_STREAM_BATCH_SIZE`) untouched. Keep the existing `// allow-unwrap` comment style on the `expect` line.
4. Run `cargo test -p camel-processor ndjson --lib` and confirm GREEN: all three new tests pass and every pre-existing ndjson test (`test_ndjson_splits_three_rows`, `test_ndjson_empty_stream`, `test_ndjson_exceeds_max_record_bytes`, `test_ndjson_sets_stream_properties`, `test_ndjson_invalid_json_returns_error`, `test_ndjson_empty_lines_skipped`, `test_ndjson_headers_excluded`, `test_ndjson_sets_offset_property`, `test_ndjson_batch_size_two`, `test_ndjson_include_origin_false`) still passes.
5. Run `cargo test -p camel-processor` (full crate) and confirm zero failures outside the new expectations.
6. Run `cargo fmt --check --all` and `cargo clippy -p camel-processor --all-targets -- -D warnings`; fix any issue they report in `ndjson.rs` only.

**Tests:**
- name: `ndjson_string_record_is_text`
  - setup: `make_stream_input(vec![r#""hello""#])`, `StreamSplitConfig::default()`, `NdjsonCodec`.
  - action: split and take the single fragment exchange.
  - assert: `ex.input.body` matches `Body::Text(s)` with `s == "hello"`; `Body::into_bytes(128)` on a clone of the body returns `Ok(bytes)` equal to `b"hello"` (raw, no JSON quote bytes).
  - command: `cargo test -p camel-processor ndjson_string_record_is_text --lib`
  - expected: FAIL before step 3 (body is `Body::Json(Value::String("hello"))`), PASS after.
- name: `ndjson_non_string_records_stay_json`
  - setup: five separate splits, one record each with `StreamSplitConfig::default()`: `r#"42"#`, `r#"{}"#`, `r#"true"#`, `r#"["nested"]"#`, `r#"null"#`.
  - action: split each and take the single fragment exchange.
  - assert: bodies are exactly `Body::Json(serde_json::json!(42))`, `Body::Json(serde_json::json!({}))`, `Body::Json(serde_json::json!(true))`, `Body::Json(serde_json::json!(["nested"]))` (the record parses to an array containing one string — must pass both before and after the change), `Body::Json(Value::Null)`.
  - command: `cargo test -p camel-processor ndjson_non_string_records_stay_json --lib`
  - expected: PASS before and after (regression pin).
- name: `ndjson_batch_preserves_array_and_types_singleton_tail`
  - setup: `make_stream_input(vec![r#""hello""#, r#"{"id":1}"#, r#""tail""#])`, `StreamSplitConfig { batch_size: 2, ..Default::default() }`, `NdjsonCodec`.
  - action: split and collect all fragment exchanges (exactly two).
  - assert: fragment 0 body is `Body::Json(serde_json::json!(["hello", {"id": 1}]))` (raw element values preserved in the array); fragment 1 body is `Body::Text("tail")`; `ex.property(CAMEL_STREAM_OFFSET)` is `Value::from(0i64)` then `Value::from(2i64)`; `ex.property(CAMEL_STREAM_BATCH_SIZE)` is `Value::from(2i64)` then `Value::from(1i64)`.
  - command: `cargo test -p camel-processor ndjson_batch_preserves_array_and_types_singleton_tail --lib`
  - expected: FAIL before step 3 (fragment 1 is `Body::Json(Value::String("tail"))`), PASS after.

**Acceptance:**
- `cargo test -p camel-processor` exits 0 with the three new tests present and passing.
- RED state observed before step 3 (string-record guards fail, non-string guard passes), documented in the worker report.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `git -C <worktree> diff --stat` shows only `crates/camel-processor/src/stream_codec/ndjson.rs` modified (single-crate containment).
- No new `unwrap()` outside the guarded `expect` with the `allow-unwrap` comment (lint-unwrap clean for the touched file).
- `bash scripts/gates-local.sh` runs green at park time (conductor-owned full sweep before parking; the per-crate lane `cargo test -p camel-processor` is covered by step 5).

- [x] 1.1
