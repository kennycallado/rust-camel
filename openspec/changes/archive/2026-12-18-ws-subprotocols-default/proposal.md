# Proposal: ws-subprotocols-default

## Why

The `subprotocols` URI option on `ws://`/`wss://` endpoints is optional at
runtime (`WsEndpointConfig::default()` sets an empty `Vec`; `from_uri` parses
it only when present), but its `#[uri_param]` metadata carries no `default`.
The endpoint macro infers `required = true` from the missing default, and
`camel-lint` then reports `RUriKnown MissingRequiredOption` on a plain
`ws://localhost:8080/path` URI. Metadata disagrees with runtime, so valid URIs
fail the lint. The docs-site URI parameter table (`docs/src/components/ws-soap.md`)
omits the option (the crate README's URI table is intentionally
non-exhaustive and stays untouched). This is bd **rc-zjdqk**
(user feedback item 8).

## What Changes

- Add `default = ""` to the `subprotocols` `#[uri_param]` in
  `camel-component-ws` so metadata marks the option optional (macro emits
  `.with_default("")` instead of `.required()`).
- No runtime parsing change: absent → empty `Vec`, present → comma-split,
  trimmed, empty segments filtered (byte-identical).
- New tests: metadata marks `subprotocols` optional with empty default
  (camel-ws); plain `ws://` URI without `subprotocols` produces no
  `MissingRequiredOption` while a genuinely required option on the same
  component still reports (camel-lint).
- Docs: add the `subprotocols` row to the WebSocket URI parameter table in
  `docs/src/components/ws-soap.md`.
- Spec: ADD-only delta requirement on `ws-component` (see design.md for the
  disposition decision).

Excluded: no new lint rule, no classifier machinery, no runtime behavior
change, no `Option<String>` refactor of the config field.

## Acceptance criteria

- `WsEndpointConfig::metadata()` lists `subprotocols` with
  `required == false` and `default_value == Some("")`.
- A route endpoint `ws://localhost:8080/path` lints with no
  `MissingRequiredOption` for `subprotocols`; a required option absent from
  the same component's URI still reports exactly one such diagnostic.
- Existing WS-007 parsing tests still pass unchanged (empty default, `a,b`
  split, whitespace trim); the new split-list scenario covers
  `subprotocols=json,,protobuf,` → `["json", "protobuf"]` (empty-segment
  filtering).
- The docs URI parameter table lists `subprotocols` with its empty default.
- `openspec validate ws-subprotocols-default --type change` passes.

## Risk budget

Low. The fix is one attribute line plus tests and a docs row. Risk is
limited to metadata consumers (lint catalog, hover/completion, schema) —
all read the same generated `metadata()`, so they converge on the new
optional-with-default declaration. Descriptor snapshots: none exist for
camel-ws URI options (verified: no `subprotocols` occurrence in any
`.json`/`.snap`/schema fixture outside archived change docs).

Affected crates: `camel-component-ws`, `camel-lint` (tests only),
`docs`. bd: rc-zjdqk.
