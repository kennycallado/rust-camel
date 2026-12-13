# Tasks: base64-hex-data-formats

<!--
Single-phase change (design.md has no `## Phases` section). All commands below
run from the worktree root with the mission environment:
`CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target TMPDIR=/home/shared/tmp SCCACHE_CACHE_SIZE=12G`.
TDD order inside every task: write the Tests first, run the command, SEE RED,
then implement, then SEE GREEN. Never invert.
-->

## camel-processor — base64 data format

### Task 1.1: add the `base64` data format module and registry arm

**Files:**
- `crates/camel-processor/src/data_format/base64.rs` (new)
- `crates/camel-processor/src/data_format/mod.rs` (modified)
- `crates/camel-processor/src/lib.rs` (modified)
- `crates/camel-processor/Cargo.toml` (modified)
- `Cargo.lock` (modified — commit the updated lockfile; CI builds `--locked`)

**Steps:**
1. Add `base64 = { workspace = true }` to `[dependencies]` in `crates/camel-processor/Cargo.toml` (`base64 = "0.23"` is already a workspace root dep — reference it as `base64.workspace = true`). The Cargo.lock workspace package entry changes — commit the updated `Cargo.lock` with this task (CI builds with `--locked`, `.github/workflows/ci.yml:107`).
2. Create `crates/camel-processor/src/data_format/base64.rs` with ONLY the test module from the Tests list below plus a minimal stub (`pub struct Base64Config` + `Default` with `max_input_size: 67_108_864` and `max_decoded_size: 1_073_741_824`, `pub struct Base64DataFormat` + `new(config)` + `Default`, `impl DataFormat` with `name() == "base64"` and stub bodies returning `Err(CamelError::TypeConversionFailed("not implemented".into()))` so tests compile and fail). In `data_format/mod.rs` add `mod base64;` NOW (before the RED run — an undeclared file is never compiled and `cargo test` would false-green with zero matching tests). Run the command and confirm RED.
3. Implement, with `///` doc comments on every new pub type AND pub field (camel-processor has a `missing_docs` ratchet baseline of 279 in `scripts/xtask/missing_docs_baselines.toml` — undocumented new pub items RED the sweep; gzip's undocumented pub types are grandfathered, do NOT mirror their omission): `#[derive(Debug, Clone, Deserialize)] #[serde(default, deny_unknown_fields)] pub struct Base64Config { pub max_input_size: u64, pub max_decoded_size: u64 }` with the `Default` above. `marshal`: `Body::Empty` → `Ok(Body::Text(String::new()))`; `Body::Stream(_)` → `Err(CamelError::TypeConversionFailed("Base64DataFormat::marshal cannot marshal Body::Stream — add 'stream_cache' or 'convert_body_to' before this step".into()))`; everything else → `super::materialize_marshal_input("Base64DataFormat", &body, self.config.max_input_size)` then `base64::engine::general_purpose::STANDARD.encode(&content)` → `Body::Text`. `unmarshal`: `Body::Empty` → `Ok(Body::Bytes(Bytes::new()))`; `Body::Stream(_)` → same codec-named pattern with `unmarshal`; everything else → `super::raw_unmarshal_body("Base64DataFormat", "BASE64 data", &body)`, then the pre-decode bound: reject `raw.len() % 4 != 0` with `Base64DataFormat::unmarshal: invalid base64 length {n} (must be a multiple of 4)`; count trailing `=` (more than 2 → `Base64DataFormat::unmarshal: invalid base64 padding`); compute `decoded_len = raw.len()/4*3 − trailing_pads`; if `(raw.len() as u64)/4*3 − trailing_pads > max_decoded_size` → `Base64DataFormat::unmarshal: decoded size {decoded_len} exceeds max_decoded_size {cap}`; DECODE INTO AN EXACTLY-SIZED BUFFER: `let mut buf = vec![0u8; decoded_len]; let n = STANDARD.decode_slice(&raw, &mut buf).map_err(map)?;` then `buf.truncate(n)` and `Body::Bytes(Bytes::from(buf))` (convert to `bytes::Bytes` before constructing the body) — `decode_vec`/`decode` are FORBIDDEN here (base64 0.23.1's `decode_vec` resizes to the unpadded estimate even when the caller preallocates exact capacity, so the allocation bound would be fiction); MAP `base64::DecodeSliceError` (what `decode_slice` actually returns — NOT `DecodeError` directly): `DecodeSliceError::OutputSliceTooSmall` → `Base64DataFormat::unmarshal: decoded size mismatch (pre-decode bound out of sync)` (should be unreachable — buffer is exactly `decoded_len`), `DecodeSliceError::DecodeError(e)` → inner match on the exhaustive `base64::DecodeError` (no `{e}` Display forwarding, both engines' displays can print offending characters): `InvalidByte(off, _)` → `Base64DataFormat::unmarshal: illegal byte at offset {off} (standard alphabet with padding required)`, `InvalidLength(n)` → `Base64DataFormat::unmarshal: invalid base64 length {n}`, `InvalidLastSymbol { offset: off, .. }` (struct variant) → `Base64DataFormat::unmarshal: invalid final quantum at offset {off}`, `InvalidPadding` → `Base64DataFormat::unmarshal: invalid base64 padding`; NO retry allocation on any decode error; keep the post-decode check `buf.len() as u64 > max_decoded_size` → same cap error (defense in depth).
4. In `crates/camel-processor/src/data_format/mod.rs`: add `pub use base64::{Base64Config, Base64DataFormat};` and the registry arm `"base64" => Arc::new(Base64DataFormat::new(parse_cfg::<Base64Config>(name, config)?)),` inside `builtin_data_format_with_config` (alphabetical position after `"csv"` is fine; do not reorder existing arms). In `crates/camel-processor/src/lib.rs`: extend the explicit `pub use data_format::{...}` re-export list (it is NOT a glob) with `Base64Config, Base64DataFormat` — crate-root parity with every existing format.
5. Run the command again — GREEN.

**Tests:** (module `#[cfg(test)] mod tests` inside `base64.rs`; reuse `super::super::test_util::stream_body_pair` for stream cases)
- `builtin_base64_resolves`: no setup → `builtin_data_format_with_config("base64", &Value::Null).unwrap().unwrap()` → `df.name() == "base64"`.
- `base64_round_trip_text_with_padding`: `Base64DataFormat::default()` → `marshal(Body::Text("café".into()))` → assert result is `Body::Text(s)` where `s == base64::engine::general_purpose::STANDARD.encode("café".as_bytes())` (computed in the test via the crate — never a hand-written constant; "café" is 5 UTF-8 bytes so `s` ends with `=`); then `unmarshal(result)` → bytes equal `b"caf\xc3\xa9"`.
- `base64_round_trip_non_utf8_bytes`: default → `marshal(Body::Bytes(Bytes::from_static(&[0x00, 0x01, 0x02, 0xFF])))` → `unmarshal` → body bytes exactly `[0x00, 0x01, 0x02, 0xFF]`.
- `base64_unmarshal_rejects_url_safe_alphabet`: default → `unmarshal(Body::Text("a-b_".into()))` → `Err(CamelError::TypeConversionFailed(m))` with `m.starts_with("Base64DataFormat::unmarshal")`, `m.contains("offset")`, and `!m.contains("a-b_")` (payload text absent).
- `base64_unmarshal_rejects_bad_padding`: default → `unmarshal(Body::Text("Y2Fmwq==".into()))` (8 chars, 2 trailing pads; the last data symbol `q` carries nonzero discarded bits, so this reaches the `InvalidLastSymbol` mapping arm, not the length pre-check) → typed `TypeConversionFailed` naming the format; assert `m.contains("invalid final quantum")` and no payload text in the message.
- `base64_unmarshal_rejects_non_multiple_of_four_length`: default → `unmarshal(Body::Text("Y2F".into()))` → typed error whose message contains `invalid base64 length` and `multiple of 4`.
- `base64_decoded_cap_enforced_before_decode_allocation`: `Base64Config { max_decoded_size: 5, ..Default::default() }` → `unmarshal(Body::Text(STANDARD.encode(&[0u8; 5])))` (exact cap, padded encoding) → Ok, bytes `[0u8;5]`; same config with `max_decoded_size: 4` → `Err` whose message contains `max_decoded_size` and `4` (the pre-decode bound rejects before any decode allocation).
- `base64_marshal_input_cap_enforced`: `Base64Config { max_input_size: 4, ..Default::default() }` → `marshal(Body::Text("x".repeat(8)))` → `Err` whose message contains `max_input_size`.
- `base64_unknown_config_key_rejected_by_factory`: `builtin_data_format_with_config("base64", &json!({"bogus": 1}))` → `Err(CamelError::RouteError(m))` with `m.contains("invalid config for data format 'base64'")`.
- `base64_empty_bodies`: default → `marshal(Body::Empty)` → `Body::Text("")`; `unmarshal(Body::Text(String::new()))` and `unmarshal(Body::Bytes(Bytes::new()))` → `Body::Bytes` empty.
- `base64_stream_fails_closed_naming_codec`: `stream_body_pair()` → `marshal(body)` and `unmarshal(body)` each `Err(TypeConversionFailed(m))` with `m.contains("Base64DataFormat")`, and `slot.blocking_lock().is_some()` (stream never consumed).
- `base64_json_unmarshal_rejected`: default → `unmarshal(Body::Json(json!({})))` → message contains `only supports Body::Bytes and Body::Text` and `Base64DataFormat`.

**Acceptance:**
- RED observed at step 2 (record the failing test names in the report), GREEN at step 5.
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-processor data_format::base64` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- No `unwrap()` outside tests (`cargo xtask lint-unwrap` clean for the new file), no new log sites.

- [x] 1.1

## camel-processor — hex data format

### Task 1.2: add the `hex` data format module and registry arm

**Files:**
- `crates/camel-processor/src/data_format/hex.rs` (new)
- `crates/camel-processor/src/data_format/mod.rs` (modified)
- `crates/camel-processor/src/lib.rs` (modified)
- `crates/camel-processor/Cargo.toml` (modified)
- `Cargo.lock` (modified — commit the updated lockfile; CI builds `--locked`)

**Steps:**
1. Add `hex = { workspace = true }` to `[dependencies]` in `crates/camel-processor/Cargo.toml` (`hex = "0.4"` is already a workspace root dep). Commit the updated `Cargo.lock` with this task.
2. Create `crates/camel-processor/src/data_format/hex.rs` — full structure spelled out here: `#[derive(Debug, Clone, Deserialize)] #[serde(default, deny_unknown_fields)] pub struct HexConfig { pub max_input_size: u64, pub max_decoded_size: u64 }`, `Default` = `{ max_input_size: 67_108_864, max_decoded_size: 1_073_741_824 }`, `pub struct HexDataFormat` + `new(config)` + `Default`, `impl DataFormat` with `name() == "hex"`, stub bodies returning the not-implemented error. Add `mod hex;` to `data_format/mod.rs` NOW (same false-green hazard as Task 1.1). Tests first — RED.
3. Implement, with `///` doc comments on every new pub type AND pub field (missing_docs ratchet, see Task 1.1 step 3): `marshal`: `Body::Empty` → `Body::Text("")`; `Body::Stream(_)` → `Err(CamelError::TypeConversionFailed("HexDataFormat::marshal cannot marshal Body::Stream — add 'stream_cache' or 'convert_body_to' before this step".into()))`; else `super::materialize_marshal_input("HexDataFormat", &body, self.config.max_input_size)` then `hex::encode(&content)` (lowercase) → `Body::Text`. `unmarshal`: `Body::Empty` → `Body::Bytes(Bytes::new())`; `Body::Stream(_)` → codec-named unmarshal variant; else `super::raw_unmarshal_body("HexDataFormat", "HEX data", &body)`; pre-decode bound: `raw.len() % 2 != 0` → `HexDataFormat::unmarshal: odd hex length {n} (expected an even number of hex digits)`; if `(raw.len() as u64) / 2 > max_decoded_size` → `HexDataFormat::unmarshal: decoded size {decoded_len} exceeds max_decoded_size {cap}` (reject before allocation); MAP `hex::FromHexError` (never `{e}` Display; hex 0.4's `InvalidHexCharacter` is a struct variant): `OddLength` → `HexDataFormat::unmarshal: odd hex length` (unreachable after the pre-check), `InvalidHexCharacter { index: idx, .. }` → `HexDataFormat::unmarshal: illegal hex character at index {idx} (lowercase output; either case accepted on input)`, `InvalidStringLength` → `HexDataFormat::unmarshal: invalid hex string length`; keep the post-decode cap check; return `Body::Bytes`.
4. In `data_format/mod.rs`: add `pub use hex::{HexConfig, HexDataFormat};` and registry arm `"hex" => Arc::new(HexDataFormat::new(parse_cfg::<HexConfig>(name, config)?)),`. In `lib.rs`: extend the explicit re-export list with `HexConfig, HexDataFormat`.
5. GREEN.

**Tests:** (module `#[cfg(test)] mod tests` inside `hex.rs`; `stream_body_pair` for stream cases)
- `builtin_hex_resolves`: no setup → `builtin_data_format_with_config("hex", &Value::Null).unwrap().unwrap()` → `df.name() == "hex"`.
- `hex_round_trip_bytes_lowercase_marshal`: default → `marshal(Body::Bytes(Bytes::from_static(&[0xDE, 0xAD, 0xBE, 0xEF])))` → `Body::Text("deadbeef")` exactly; `unmarshal` of it → bytes `[0xDE, 0xAD, 0xBE, 0xEF]`.
- `hex_round_trip_text_with_non_utf8_target`: default → `marshal(Body::Text("héllo".into()))` → lowercase hex text; `unmarshal` → bytes equal `"héllo".as_bytes()` (`[0x68, 0xC3, 0xA9, 0x6C, 0x6C, 0x6F]`).
- `hex_unmarshal_accepts_uppercase`: default → `unmarshal(Body::Text("DEADBEEF".into()))` → Ok, bytes `[0xDE, 0xAD, 0xBE, 0xEF]`.
- `hex_unmarshal_rejects_odd_length`: default → `unmarshal(Body::Text("abc".into()))` → typed `TypeConversionFailed` whose message contains `odd hex length` and `3`, and does not contain `abc` (payload text absent).
- `hex_unmarshal_rejects_non_hex_chars`: default → `unmarshal(Body::Text("zz".into()))` → typed error whose message contains `illegal hex character at index 0`, and does not contain the payload text beyond that index form (assert `!m.contains("zz")`).
- `hex_decoded_cap_enforced_before_decode_allocation`: `HexConfig { max_decoded_size: 4, ..Default::default() }` → `unmarshal(Body::Text("deadbeef"))` (decodes exactly 4) → Ok; same with `max_decoded_size: 3` → `Err` containing `max_decoded_size` (pre-decode bound).
- `hex_marshal_input_cap_enforced`: `HexConfig { max_input_size: 2, ..Default::default() }` → `marshal(Body::Text("abcd"))` → `Err` containing `max_input_size`.
- `hex_unknown_config_key_rejected_by_factory`: `builtin_data_format_with_config("hex", &json!({"bogus": true}))` → `Err(CamelError::RouteError(m))` with `m.contains("invalid config for data format 'hex'")`.
- `hex_empty_bodies`: default → `marshal(Body::Empty)` → `Body::Text("")`; `unmarshal` of empty `Text`/`Bytes` → `Body::Bytes` empty.
- `hex_stream_fails_closed_naming_codec`: `stream_body_pair()` → marshal and unmarshal each `Err` with message containing `HexDataFormat`; stream slot still holds the stream.
- `hex_json_unmarshal_rejected`: default → `unmarshal(Body::Json(json!({})))` → message contains `only supports Body::Bytes and Body::Text` and `HexDataFormat`.

**Acceptance:**
- RED at step 2, GREEN at step 5 (record both).
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-processor data_format::hex` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

## camel-component-exec — resultBody option

### Task 2.1: strict endpoint query parser with fail-closed diagnostics

**Files:**
- `crates/components/camel-component-exec/src/endpoint.rs` (modified)
- `crates/components/camel-component-exec/src/lib.rs` (modified)

**Steps:**
1. Tests first: write the Tests below into `endpoint.rs`'s existing `#[cfg(test)] mod tests` (it already has `component_with_echo`/`extract_err` helpers) — INCLUDING the rename of `create_endpoint_strips_query_string` (lines ~148-155) to `create_endpoint_rejects_unknown_query_key` expecting `InvalidUri`. Run `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-component-exec` — expect a COMPILE ERROR first (the parser and enum do not exist yet, which blocks the whole lib test target). Record it.
2. In `endpoint.rs` add: `#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)] pub enum ExecResultBody { #[default] Json, Stdout }` with a `///` doc comment (public export), and `pub(crate) fn parse_exec_query(uri: &str, query: &str) -> Result<ExecResultBody, CamelError>` implementing: an EMPTY `query` string (URI ends with `?`, e.g. `exec:echo?`) → `Ok(ExecResultBody::Json)` (default, same as no query); otherwise split `query` on `'&'` and process EVERY segment — an empty segment (trailing `&`, `&&`, leading `&`) → `Err(InvalidUri("exec endpoint query rejected: malformed query pair (uri: '<redacted>'))")` (fail closed — no skipping); for each non-empty pair, `split_once('=')` — missing `=` → same malformed-pair error; key `resultBody` → value must be `"json"` | `"stdout"` else `Err(InvalidUri("exec endpoint query rejected: unknown resultBody value (accepted: json, stdout) (uri: '<redacted>'))")`; a second `resultBody` occurrence → `Err(InvalidUri("exec endpoint query rejected: duplicate resultBody option (uri: '<redacted>'))")` regardless of whether the repeats are identical; any other key → `Err(InvalidUri("exec endpoint query rejected: unknown endpoint option (uri: '<redacted>'))")`. ALL diagnostics are these FIXED strings — they never interpolate the raw key or value; the URI appears only through `redact_url_fail_closed`, which replaces the entire query with `?[redacted]`.
3. Give `ExecEndpoint` a private `result_body: ExecResultBody` field; `ExecEndpoint::new` KEEPS its public three-argument signature `(uri, profile_name, global)` and defaults to `Json`; add `pub(crate) fn with_result_body(mut self, rb: ExecResultBody) -> Self` — and NO getter (a `result_body()` getter would have zero production callers: Task 2.2's `create_producer` reads the endpoint field directly in the struct literal, and dead pub(crate) fns fail clippy `-D warnings`; the unit tests assert the PRIVATE field directly — the test module is a child of `endpoint.rs` and can read `ep.result_body`). RE-RUN the tests NOW — `create_endpoint` still discards the query, so the five error-path tests and the renamed `create_endpoint_rejects_unknown_query_key` fail BEHAVIOURALLY (executed, not compile errors). Record the failing test names — this is the observable behavioural RED.
4. In `lib.rs::create_endpoint`: replace the query-discard block (`split_once('?').map(|(p, _)| p)`) with: `let (profile, query) = match profile_name.split_once('?') { Some((p, q)) => (p, Some(q)), None => (profile_name, None) }` — PARSE THE QUERY BEFORE THE PROFILE LOOKUP so a malformed query on an unknown profile yields `InvalidUri` (the query error), never `EndpointCreationFailed`: `let result_body = match query { None | Some("") => ExecResultBody::Json, Some(q) => parse_exec_query(uri, q)? };` — then use the STRIPPED `profile` everywhere downstream (the empty-name check, `self.config.profile(profile)`, and the endpoint construction), otherwise a query-bearing URI looks up a profile name still carrying `?query` and fails. Build the endpoint as today, then `.with_result_body(result_body)`.
5. GREEN on re-run — all tests in the module pass, including the renamed legacy test (the declared behaviour change).

**Tests:** (`create_endpoint` returns `Box<dyn Endpoint>` with no downcast, so the two Ok-path tests assert value mapping through `parse_exec_query` (same file, `pub(crate)`) and the private `result_body` field of a concrete `ExecEndpoint::new(...)`; the five error-path tests and the URI regression go through `ExecComponent::create_endpoint` — endpoint→producer wiring is covered behaviourally by Task 2.2)
- `parse_exec_query_json_value_maps_to_json`: `parse_exec_query("exec:echo", "resultBody=json")` → `Ok(ExecResultBody::Json)`.
- `parse_exec_query_stdout_value_maps_to_stdout`: `parse_exec_query("exec:echo", "resultBody=stdout")` → `Ok(ExecResultBody::Stdout)`.
- `exec_endpoint_new_defaults_to_json`: `ExecEndpoint::new("exec:echo".into(), "echo".into(), global_arc)` → assert the private field `ep.result_body == ExecResultBody::Json` (test module is a child of `endpoint.rs`; NO getter exists — dead pub(crate) fns fail clippy; public three-arg constructor preserved).
- `create_endpoint_rejects_unknown_query_key_with_redacted_uri`: `create_endpoint("exec:echo?api_key=sk-supersecret")` → `Err(InvalidUri(m))` with `m.contains("unknown endpoint option")`, `m.contains("exec:echo?[redacted]")`, `!m.contains("api_key")`, `!m.contains("sk-supersecret")`.
- `create_endpoint_rejects_unknown_result_body_value`: `create_endpoint("exec:echo?resultBody=stderr")` → `Err(InvalidUri(m))` with `m.contains("unknown resultBody value")`, `m.contains("json")`, `m.contains("stdout")`, `!m.contains("stderr")`.
- `create_endpoint_rejects_duplicate_result_body`: `create_endpoint("exec:echo?resultBody=json&resultBody=stdout")` and `create_endpoint("exec:echo?resultBody=stdout&resultBody=stdout")` → both `Err(InvalidUri(m))` with `m.contains("duplicate resultBody option")` and `!m.contains("stdout")` and `!m.contains("json")` (no raw values echoed).
- `create_endpoint_rejects_malformed_pair`: `create_endpoint("exec:echo?resultBody")` → `Err(InvalidUri(m))` with `m.contains("malformed query pair")`.
- `create_endpoint_rejects_trailing_ampersand`: `parse_exec_query("exec:echo", "resultBody=stdout&")` → `Err(InvalidUri(m))` with `m.contains("malformed query pair")` — empty segments in a nonempty query fail closed, no skipping.
- `create_endpoint_query_error_beats_unknown_profile`: `create_endpoint("exec:absent?bogus=1")` → `Err(InvalidUri(_))` NOT `EndpointCreationFailed` (the query parses before the profile lookup).
- `parse_exec_query_empty_query_defaults_json`: `parse_exec_query("exec:echo", "")` → `Ok(ExecResultBody::Json)` (URI `exec:echo?` behaves like no query).
- `create_endpoint_rejects_unknown_query_key`: (renamed from `create_endpoint_strips_query_string`) `create_endpoint("exec:echo?foo=bar")` → `Err(InvalidUri(_))` — the fail-closed behaviour change over the old silent ignore.
- `create_endpoint_plain_profile_still_works`: `create_endpoint("exec:echo")` → Ok with `uri() == "exec:echo"` (regression guard for the untouched path).

**Acceptance:**
- RED at step 1 (compile error), behavioural RED at step 3 (executed failing tests), GREEN after step 5 (record all three).
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-component-exec` exits 0 (whole crate — the updated legacy test included).
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo clippy -p camel-component-exec --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.
- `ExecEndpoint::new` still has exactly three public parameters (grep-verifiable: `pub fn new(uri: String, profile_name: String, global: Arc<ExecGlobalConfig>)`).

- [x] 2.1

### Task 2.2: producer `resultBody=stdout` body branch

**Files:**
- `crates/components/camel-component-exec/src/producer.rs` (modified)
- `crates/components/camel-component-exec/tests/result_body.rs` (new)

**Steps:**
1. Tests first: write `crates/components/camel-component-exec/tests/result_body.rs` with the harness helpers (`make_cfg`, a `body_bytes_from_exchange` helper matching `Body::Bytes` and panicking otherwise, and an endpoint→producer driver, see step 5 for construction) and the four tests below, plus the THREE-profile TOML from step 5. Run — RED: the tests compile (Task 2.1 landed `ExecResultBody`) but the endpoint still defaults every URI to `Json`, so the stdout-body assertions fail. Record the failing test names.
2. Add `pub(crate) result_body: ExecResultBody` field to `pub struct ExecProducer`. `ExecProducer` does NOT derive Clone — it has a manual `impl Clone` (producer.rs ~37-48) constructing every field explicitly: add `result_body: self.result_body` there too (ExecResultBody is Copy). Also update the in-crate `make_producer` test helper (producer.rs ~457-466, all-fields struct literal) with `result_body: ExecResultBody::Json`. `ExecProducer::new` KEEPS its six-argument signature and sets `result_body: ExecResultBody::Json`.
3. In `producer.rs::run` (the body-placement block around line 152): when `self.result_body == ExecResultBody::Stdout` → `ex.input.body = Body::Bytes(raw.stdout.clone())`; else the existing `ExecResult` JSON serialization, unchanged. Everything after (headers insert block, metrics, audit) is untouched for both branches.
4. In `endpoint.rs::create_producer`: the `ExecProducer` struct literal gains `result_body: self.result_body`.
5. GREEN on re-run. Profile TOML for the tests (reuse `make_cfg` style): `workspace_root = "."`, then THREE profiles — `[[profiles]] name = "p"` with `executable = "printf"`, `args = { allow = "any" }`, `accepted_exit_codes = [0]`, `timeout_secs = 5` (byte-exact test only); `name = "echo"` with `executable = "echo"`, same policies, NO `stdout_max_bytes` (uncapped — used by the default-json and headers tests); `name = "trunc"` with `executable = "echo"`, `stdout_max_bytes = 4` (verify the exact field name in `ExecProfile` — `producer.rs` uses `self.profile.stdout_max_bytes`). Producer construction in tests goes through the ENDPOINT path — the only way `resultBody` reaches a producer after Task 2.1 (`with_result_body` is `pub(crate)` on the endpoint; `ExecProducer::new` defaults Json): `ExecComponent::new(bundle.config().clone())` → `create_endpoint("exec:{profile}?...")` → `endpoint.create_producer(Arc::new(camel_component_api::NoOpComponentContext) as Arc<dyn RuntimeObservability>, &camel_component_api::ProducerContext::new())` (both verified available) → `producer.call(exchange).await`.

**Tests:**
- `result_body_stdout_yields_exact_stdout_bytes_including_non_utf8`: bundle with profile `p` (printf) → endpoint `exec:p?resultBody=stdout` → producer (endpoint construction path) → exchange with `CAMEL_EXEC_ARGS = ["\\xff"]` (printf renders byte 0xFF) → `call().await` → body is `Body::Bytes(b)` with `b == &[0xFF]` — a base64 or lossy-text path cannot produce this byte.
- `result_body_default_stays_json`: endpoint `exec:echo` (no query, UNCAPPED echo profile) → args `["-n", "hello"]` → body is `Body::Json(v)` and `v["stdout"]` decodes via STANDARD to `b"hello"` (identical to the pre-change behaviour).
- `result_body_stdout_headers_unchanged`: endpoint `exec:echo?resultBody=stdout` (UNCAPPED echo profile), args `["-n", "hello"]` → body is `Body::Bytes(b"hello")` AND headers still carry `CAMEL_EXEC_EXIT_CODE = 0`, `CAMEL_EXEC_EXIT_ACCEPTED = true`, `CAMEL_EXEC_TIMED_OUT = false`, `CAMEL_EXEC_STDOUT_TRUNCATED = false`, `CAMEL_EXEC_STDERR_TRUNCATED = false`, `CAMEL_EXEC_STDERR` (lossy string, empty here), `CAMEL_EXEC_PROFILE = "echo"`.
- `result_body_truncated_stdout_yields_truncated_bytes`: bundle profile `trunc` with `stdout_max_bytes = 4` → endpoint `exec:trunc?resultBody=stdout` → echo of a 10-byte arg → body is `Body::Bytes` of exactly the first 4 bytes of the output AND header `CAMEL_EXEC_STDOUT_TRUNCATED == true` (the truncated-bytes rule).

**Acceptance:**
- RED at step 1, GREEN at step 5 (record both).
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-component-exec` exits 0 (all suites).
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo clippy -p camel-component-exec --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.
- `ExecProducer::new` still has exactly six parameters (grep-verifiable).

- [x] 2.2

### Task 2.3: composition proof — `exec?resultBody=stdout` → `unmarshal: base64` through a real route

**Files:**
- `crates/components/camel-component-exec/tests/exec_result_body_composition.rs` (new)
- `crates/components/camel-component-exec/Cargo.toml` (modified)

**Steps:**
1. Add to `[dev-dependencies]`: `camel-processor = { workspace = true }` and `camel-component-direct = { workspace = true }` (both acyclic — neither depends on exec; camel-core/camel-builder/camel-component-api dev-deps already exist; the test lives under `tests/` outside the `lint-component-deps` src/ scan). The Cargo.lock package entry changes — commit the updated `Cargo.lock` (CI builds `--locked`).
2. Write the test file mirroring `crates/camel-core/tests/peek_stale_on_miss_test.rs`'s route-boot pattern: `CamelContext::builder().build().await`, register `ExecBundle::from_toml` (profile `b64`: `executable = "echo"`, `args = { allow = "any" }`, `accepted_exit_codes = [0]`, `timeout_secs = 5`) via `bundle.register_all(&mut ctx)`, register `DirectComponent::new()`.
3. Build the route: `RouteDefinition::new("direct:in", vec![BuilderStep::To("exec:b64?resultBody=stdout".into()), BuilderStep::Processor(camel_api::OpaqueProcessor(camel_api::BoxProcessor::new(UnmarshalService::new(IdentityProcessor, std::sync::Arc::new(Base64DataFormat::default())))))])` — `RouteDefinition`/`BuilderStep` from `camel_core` (peek test: `use camel_core::{CamelContext, RouteDefinition};` `use camel_core::route::BuilderStep;`), `UnmarshalService`/`Base64DataFormat` from `camel_processor`, `IdentityProcessor` from `camel_api`. `.with_route_id("composition")`; `ctx.add_route_definition(route).await`.
4. Send the stimulus through the direct producer (copy the `send_to_direct` helper shape from the peek test): `ctx.start().await.unwrap()` FIRST (the peek test calls start in the test body before sending — the route will not serve without it), then exchange with header `CAMEL_EXEC_ARGS = json!(["-n", "aGVsbG8="])` → the route runs echo printing `aGVsbG8=`, then `unmarshal: base64` decodes → assert the returned exchange body is `Body::Bytes(b"hello")` exactly.
5. Executable RED contract (a pre-change compile error proves NOTHING about the route — the test only compiles once Tasks 1.1/2.1/2.2 have landed, which is guaranteed by task order): after the test compiles and the FULL route works, run the negative-control test FIRST — it is the RED evidence: with ONLY the `?resultBody=stdout` option removed from the `To` step, the compiled positive route FAILS with an error whose message contains `Base64DataFormat::unmarshal`; restore the option and the positive test passes. Record both observations in the report.

**Tests:**
- `composition_exec_stdout_then_unmarshal_base64_route`: as steps 2-4 → final body `Body::Bytes(b"hello")`.
- `composition_default_json_body_does_not_decode`: NEGATIVE CONTROL — the SAME booted route without `?resultBody=stdout` (`To("exec:b64")`): the body arriving at the unmarshal step is the `ExecResult` JSON object, so the base64 unmarshal fails with its body-type conversion error; `UnmarshalService` propagates that error (camel-processor `marshal.rs:145-167`) and `direct:` returns the dispatch result as `Err`. Assert the returned `Err` message (or its error chain) CONTAINS `Base64DataFormat::unmarshal` — an unrelated error or `Ok` with nonmatching bytes does NOT prove the composition; if the error surfaces differently, record the mechanism in a test comment and assert on the conversion-error marker itself. This test documents why the option exists: the composition is only correct WITH `resultBody=stdout`.

**Acceptance:**
- RED = the negative-control run (option removed → `Base64DataFormat::unmarshal` failure), GREEN = option restored → `Body::Bytes(b"hello")` (record both).
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-component-exec --test exec_result_body_composition` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo test -p camel-component-exec` exits 0 (whole crate, no regressions).
- `cargo fmt --check --all` exits 0; clippy `-p camel-component-exec --all-targets -D warnings` exits 0.

- [x] 2.3

## docs and census

### Task 3.1: document the formats, the option, and the census rows

**Files:**
- `docs/src/data-formats/index.md` (modified)
- `docs/src/components/exec.md` (modified)
- `crates/camel-processor/CONTEXT.md` (modified)
- `crates/components/camel-component-exec/CONTEXT.md` (modified)

**Steps:**
1. `docs/src/data-formats/index.md`: add two rows to the "Available formats" table after `tar.gz`: `| `base64` | built-in (`camel-processor`) | Any body → base64 Text |` and `| `hex` | built-in (`camel-processor`) | Any body → lowercase hex Text |`; update the "registered by default" sentence to include `base64` and `hex`; add a short section `## Byte-to-text codecs` after the archive section: `base64` encodes body bytes to standard-alphabet text with padding and `hex` to lowercase hex; `unmarshal` accepts Text/Bytes, decodes to bytes; invalid input (bad base64 alphabet or padding, odd hex length, non-hex characters) fails with a typed error naming the format and the offset — never the payload; empty bodies marshal and unmarshal to empty; caps `max_input_size` (marshal input) and `max_decoded_size` (decoded output) default to 64 MiB / 1 GiB; stream bodies fail closed.
2. `docs/src/components/exec.md`: in the `## URI` section, document the query: `exec:{profile-name}?resultBody=stdout|json` — default `json` (the `ExecResult` JSON body); `stdout` puts the raw stdout bytes in the body (base64-free); unknown query keys, unknown values, duplicates, empty segments, and malformed pairs fail endpoint creation with a redacted URI (`?[redacted]`); the headers table is unchanged under `stdout`; if stdout was truncated, the body is the truncated bytes and `CamelExecStdoutTruncated` stays authoritative. ALSO qualify the existing output prose by body mode — `exec.md` lines ~188 ("The body after a producer call is a JSON `ExecResult`"), ~207 (the `## Non-error outcomes` paragraph), and ~231 (the `choice` example notes) promise JSON unconditionally: state that the JSON form holds for the default `resultBody=json`, and that `resultBody=stdout` yields raw `Body::Bytes` instead (same headers, same non-error-outcome contract).
3. `crates/camel-processor/CONTEXT.md`: add one exports-census row following the existing table shape at lines 92-93: `| `Base64Config`, `Base64DataFormat`, `HexConfig`, `HexDataFormat` | stable | `pub use data_format::{...}` | Byte-to-text codecs resolved by the built-in factory as `base64` (standard alphabet, padding) and `hex` (lowercase; either case accepted on input), with `max_input_size`/`max_decoded_size` caps per ADR-0038. Decode errors are mapped, sanitized diagnostics (offset/length class), never engine Display text or payload. |`.
4. `crates/components/camel-component-exec/CONTEXT.md`: extend the `ExecComponent` glossary entry with one sentence: creates endpoints after parsing the URI query — `resultBody=json|stdout` (default json), unknown/duplicate/malformed options fail closed with the URI redacted through `redact_url_fail_closed`; extend the `ExecProducer` entry with one sentence: `resultBody=stdout` swaps the `ExecResult` JSON body for `Body::Bytes(stdout)` (truncated bytes when truncated); headers unchanged. State explicitly in the report: NO new log sites were added by this change.
5. No code changes; run the doc-adjacent gates.

**Acceptance:**
- `RUSTDOCFLAGS="-D warnings" CARGO_TARGET_DIR=/home/shared/tmp/base64-hex-data-formats/target cargo doc -p camel-processor -p camel-component-exec --no-deps` exits 0.
- `cargo xtask lint-doc-links` exits 0; `cargo xtask lint-context-citations` exits 0.
- `cargo xtask lint-missing-docs-ratchet` exits 0 (camel-processor baseline 279 — Tasks 1.1/1.2 added `///` docs to every new pub item so the count must not increase; camel-component-exec is notice-only but `ExecResultBody` is documented anyway).
- `grep -c "base64" docs/src/data-formats/index.md` ≥ 4 and the exec.md URI section mentions `resultBody` (grep-verifiable).

- [x] 3.1
