# Design: ws-subprotocols-default

## Approach

Metadata-only fix. `crates/components/camel-ws/src/config.rs` declares

```rust
#[uri_param(name = "subprotocols", desc = "Comma-separated WebSocket subprotocols")]
subprotocols_str: String,
```

`camel-endpoint-macros` (`uri_config.rs` ~881) infers
`required = !is_option && attr.default.is_none()`, so the missing default
makes the option `required()` and `camel-lint` (`ruriknown.rs` ~365) demands
it on every `ws://` URI. Adding `default = ""` to the attribute flips
inference to `required = false` and emits `.with_default("")` in the
generated `WsEndpointConfig::metadata()`. The macro's `Option<String>` path
was considered and rejected (see Alternatives). Runtime `from_uri` is
untouched — absent param → empty `Vec`, present → comma-split, trimmed,
empty segments filtered (`config.rs:526-532`) — byte-identical before and
after.

Verification done up front (probe conclusions):

- No descriptor snapshot exists for camel-ws URI options: grep for
  `subprotocols` across `*.json`/`*.snap`/schema fixtures hits only archived
  change docs. No snapshot update needed.
- `camel-endpoint-macros/src/expansion_baselines.rs` has no ws expansion
  baseline; no baseline update needed.
- `camel-lint` does not dev-depend on `camel-component-ws`; the lint rule is
  metadata-driven (`meta.uri_options`). The lint-side test therefore uses
  the existing `StubCatalog` harness with ws-shaped metadata; the
  metadata-side assertions live in `camel-ws`, where `metadata()` is
  exposed. Together they prove the chain: metadata no longer `required` →
  lint stays silent.
- Runtime parsing is already covered by WS-007 tests
  (`test_from_uri_subprotocols_empty_when_not_specified`,
  `test_from_uri_parses_subprotocols`,
  `test_from_uri_subprotocols_trims_whitespace`); they stay and must pass
  unchanged. The delta's split-list scenario adds the empty-segment
  regression (`subprotocols=json,,protobuf,` → `["json", "protobuf"]`,
  `config.rs:526-531` filter), which no existing test covers; STAGE 2 adds
  that executable test to the WS-007 block.

### Spec disposition (deliverable 4 decision)

ADD-only delta on `openspec/specs/ws-component/spec.md` — not
`skip_specs`. Canon already governs ws URI-option metadata behavior
(precendent: `Requirement: Client-consumer option metadata` for
`consumeAsClient`), and "URI option optional / lint silent" is durable
normative behavior, not a one-off. The delta adds one new requirement with
three scenarios; no MODIFIED/REMOVED/RENAMED, so every existing scenario
header is preserved and `openspec archive` has nothing to refuse.

## Affected crates

- `camel-component-ws`: add `default = ""` to the `subprotocols`
  `#[uri_param]`; new metadata test (`required == false`,
  `default_value == Some("")`).
- `camel-lint`: new `ruriknown_tests` case — optional-with-default option
  absent from a `ws://` URI is silent; a genuinely required option on the
  same component still reports exactly one `MissingRequiredOption`.
- `docs`: `docs/src/components/ws-soap.md` WebSocket URI parameter table
  gains the `subprotocols` row (default: empty — none requested).
- `camel-endpoint-macros`, `camel-api`: no change (verified inference and
  `UriOption` builder already support `with_default`).

## Architecture boundaries

Components layer only. `camel-component-ws` declares its own metadata (the
macro generates it from `#[uri_param]`); `camel-lint` stays a metadata
consumer with no new rule and no classifier machinery; `camel-api` types
unchanged. No Runtime, DSL, Services, Languages, or Functions surface is
touched. `wss` shares `WsEndpointConfig::metadata()` (scheme rewritten in
`WssComponent::metadata()`), so both schemes pick up the fix with no extra
edit.

## Alternatives considered

- `Option<String>` for `subprotocols_str`: the macro would also infer
  optional, but it reshapes the config plumbing (`WsConfig` serde field,
  apply path, tests) for zero behavioral gain — rejected as runtime churn.
- Lint-side special-case (skip `MissingRequiredOption` for `ws`/`subprotocols`):
  classifier machinery, banned by the mission, and wrong layer — the
  metadata is the source of truth.
- Docs-only: leaves metadata contradicting runtime; lint still fails valid
  URIs.
