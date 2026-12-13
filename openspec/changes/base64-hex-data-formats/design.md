# Design: base64-hex-data-formats

## Approach

Follow the design of record (bd `rc-u7bsf`, e_opus 2026-10-10): generic base64/hex data formats in the shared factory, one exec query option, no exec decoder growth.

### 1. `camel-processor` — `data_format/base64.rs` and `data_format/hex.rs`

Both modules mirror `gzip.rs` exactly:

- `Base64Config` / `HexConfig`: `#[serde(default, deny_unknown_fields)]`, `Default`, two `u64` fields — `max_input_size` (default 64 MiB, same constant as gzip) and `max_decoded_size` (default 1 GiB, same numeric default as gzip's decompression cap). Parsed through the existing `parse_cfg`, so a stray key fails closed with `invalid config for data format '<name>': …`.
- `marshal`: `Body::Empty` → `Body::Text("")` (declared empty-body decision — these are codec formats, not archive formats; an empty payload encodes to empty text, matching `Body::Bytes(empty)`/`Body::Text("")` already being valid gzip inputs). Every other body goes through the shared `materialize_marshal_input("Base64DataFormat", …, max_input_size)`, then `base64::engine::general_purpose::STANDARD` encode → `Body::Text` with padding. Hex emits lowercase.
- `unmarshal`: `Body::Empty` → `Body::Bytes(empty)`; otherwise shared `raw_unmarshal_body` (accepts `Text`/`Bytes`; `Json`/`Xml` fail closed with the existing messages), then strict decode: base64 `STANDARD` rejects `-`/`_` and bad padding; hex accepts either case, rejects odd length and non-hex chars. Decode failure and cap overshoot are `CamelError::TypeConversionFailed` whose message starts with `Base64DataFormat::unmarshal` / `HexDataFormat::unmarshal` and names the cause (the engine's reason — offset/byte class — never the payload text) — never a panic, never silent truncation.
- Decoded-size bound is enforced BEFORE the decode buffer is allocated, so the cap bounds allocation, not only returned bytes: hex decoded length is `input/2` exactly (odd length rejected pre-decode); base64 first rejects non-multiple-of-4 lengths, then computes the canonical decoded length (`L/4*3 − trailing padding chars`, trailing-pad count ≤ 2) and rejects when it exceeds `max_decoded_size` — an oversized valid encoding fails before any decode allocation. Decode still runs with that exact capacity and the post-decode cap check is kept as defense in depth.
- Engine errors are MAPPED, not forwarded: `base64::DecodeError` and `hex::FromHexError` variants convert into the format's own diagnostic strings (offset or byte class / length class) — never `{e}` `Display` forwarding, because both engines' displays can print offending characters. `Body::Stream` is intercepted in the format modules with a codec-named `TypeConversionFailed` (`Base64DataFormat::…` / `HexDataFormat::…`): the shared helpers' stream text is generic and its text must not change, so the codecs emit their own message before delegating everything else to the shared helpers. Streams are never consumed.
- Registry: two arms in `builtin_data_format_with_config`; module re-exports alongside the others.

Dependencies: `base64 = "0.23"` and `hex = "0.4"` are already workspace deps; `camel-processor` gains both rows.

### 2. `camel-component-exec` — `resultBody=stdout`

- New `ExecResultBody` enum in `endpoint.rs` (`Json` default / `Stdout`), parsed in `ExecComponent::create_endpoint` (`lib.rs`). The query string is parsed strictly: split on `&`, each pair on first `=`; `resultBody` accepts only `json`|`stdout`; duplicate `resultBody` options are rejected even when the repeats are identical. Any unknown key, unknown value, malformed pair, or duplicate → `CamelError::InvalidUri` with a FIXED diagnostic string ("unknown endpoint option", "unknown resultBody value (accepted: json, stdout)", "duplicate resultBody option", "malformed query pair") that never echoes the raw query key or value; the URI appears only through `redact_url_fail_closed`, which replaces the entire query with `?[redacted]`. Empty query / no query → default `Json`. This is the one behaviour change: `exec:p?bogus=1` previously silently ignored the query; it now fails at endpoint creation. Rationale: a silently ignored option is a silent route misconfiguration (e.g. a typo'd `resultBody` still yields base64 JSON and the downstream decode step mangles the body); fail-closed matches the component's ADR-0037 posture, and fixed diagnostics keep ADR-0076's whole-query redaction guarantee — no raw query material ever enters an error message.
- `ExecEndpoint::new` KEEPS its public three-argument signature (it is publicly re-exported via `lib.rs`, so changing it would be an undeclared API break) and defaults to `Json`; the parsed option flows to the producer through a crate-private setter/field set at construction in `lib.rs`. `ExecProducer` gains a `result_body: ExecResultBody` field; `ExecProducer::new` (public for tests) keeps its signature and defaults to `Json`, so no existing call site breaks. `process()` branches at body placement only: `Stdout` → `Body::Bytes(raw.stdout)` (the raw bytes; if stdout was truncated this is exactly the truncated bytes — the `CamelExecStdoutTruncated` header is already set and stays authoritative). Headers, metrics, audit events, and the non-error-outcome contract are untouched; `json` (default) is bit-identical to today.

### 3. Composition proof (camel-component-exec integration test)

`crates/components/camel-component-exec/tests/exec_result_body_composition.rs` (new file, exec's own integration suite): a real `RouteDefinition` — `direct:in` → `BuilderStep::To("exec:echo?resultBody=stdout")` → `BuilderStep::Processor(OpaqueProcessor(BoxProcessor::new(UnmarshalService::new(IdentityProcessor, base64_format))))` — compiled through `CamelContext` with the exec bundle and `DirectComponent` registered, stimulus sets `CamelExecArgs = ["-n", "<base64>"]`, assertion: final body bytes equal the decoded payload. This is the design-of-record composition `exec:tool?resultBody=stdout -> unmarshal: base64` running through the route engine.

Placement rationale: exec already dev-depends on `camel-core`, `camel-builder`, and `camel-component-api` (test-support), so the proof needs only two added dev-dependency rows — `camel-processor` (for `UnmarshalService`) and `camel-component-direct` (stimulus entry), both acyclic (neither depends on exec; `camel-processor` has no dependency on any component). No reverse dependency from `camel-core`/`camel-processor` onto exec is added — a `camel-core` dev-dep on exec would close a publish cycle (`camel-component-exec` dev-depends on `camel-core`), which ADR-0055 and `lint-publish-cycles` prohibit. The test lives under `tests/`, outside the `lint-component-deps` scan (which covers component `src/` only); the hexagonal invariant is untouched. Exec also gains its missing integration lane row in `AGENTS.md ## COMPONENT LANES` (`camel-component-exec | local | cargo test -p camel-component-exec`): the crate ships `tests/` targets but had no lane, and the local gate sweep blocks touched crates in that state.

## Affected crates

- `camel-processor`: two format modules + registry arms + Cargo deps (`base64`, `hex`).
- `camel-component-exec`: endpoint query parsing, `ExecResultBody`, producer body branch, composition test (new `tests/` file) + dev-dep rows (`camel-processor`, `camel-component-direct`).
- `AGENTS.md`: the `## COMPONENT LANES` row for `camel-component-exec` was already added to the worktree during the spec bless (committed with the blessed spec at `e1c981a85`) — no further AGENTS.md edit is required; do NOT add a duplicate row.
- `docs` + both crates' `CONTEXT.md` census rows. No new log sites.

## Architecture boundaries

Runtime (`camel-core`): no changes at all — the composition proof lives in exec's integration tests (exec already dev-depends on core), so camel-core's manifest is untouched. Services (`camel-processor`): formats stay inside the existing data-format module, reusing `materialize_marshal_input`/`raw_unmarshal_body`/`parse_cfg` — no second bounds mechanism. Components (`camel-component-exec`): option parsing lives in the component's endpoint-creation path; sandbox, profile validation, audit events, metrics untouched. DSL (`camel-dsl`): untouched — `unmarshal: base64` resolves through the existing `builtin_data_format_with_config` factory arm.

## Risk budget

The single cross-crate behavioural delta is the fail-closed unknown-query rule, declared in the spec with the rationale above; its test suite pins the redacted error. Everything else is additive.
