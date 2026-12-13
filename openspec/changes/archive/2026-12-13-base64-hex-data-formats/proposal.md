# Proposal: base64-hex-data-formats

## Why

`exec` producers return `ExecResult` JSON with `stdout`/`stderr` as base64 strings, so routes that want raw tool output must chain a JSON-path extraction plus a base64 decode with no built-in step for either. Meanwhile `http`, `file`, and `exec` bodies that are already base64- or hex-encoded text (tool output, MIME payloads, digests) have no generic decode path at all. bd `rc-u7bsf` (design of record, e_opus 2026-10-10): do not grow exec decoders; add generic `base64` and `hex` data formats plus one exec-specific `resultBody=stdout` option, so `exec:tool?resultBody=stdout -> unmarshal: base64` composes.

## What Changes

- `camel-processor`: two new built-in data formats `base64` and `hex`, registered in `builtin_data_format_with_config`, mirroring the existing format shape (typed `Config` with `deny_unknown_fields`, `max_input_size` on marshal via the shared `materialize_marshal_input` helper, decoded-output cap on unmarshal, typed errors naming the format).
- `camel-component-exec`: `exec:{profile}?resultBody=stdout` yields `Body::Bytes(stdout)` instead of the `ExecResult` JSON (default stays `json`). Unknown query keys or unknown `resultBody` values now fail closed at endpoint creation with a redacted `InvalidUri` — a declared behaviour change from today's silent ignore.
- Spec deltas (ADD-only): `data-formats` gains the "Base64 and hex data formats" requirement; a new `component-exec` capability holds the `resultBody` and fail-closed query rules.
- Docs: `docs/src/data-formats/index.md`, `docs/src/components/exec.md`, both crates' `CONTEXT.md` census rows.

Not in scope: url-safe/alphabet knobs, a `stderr` resultBody value, changes to existing formats' bounds or error text, exec sandbox/profile/audit/metrics changes.

## Acceptance criteria

- Both formats round trip text and non-UTF-8 bytes in both directions through the registry; invalid input (bad alphabet, bad padding, odd hex length, non-hex chars) fails with a typed `CamelError` naming the format.
- Both caps enforced with the existing constants (64 MiB marshal input, 1 GiB decoded output).
- `exec:p?resultBody=stdout` returns exact stdout bytes (non-UTF-8 byte included); default body stays `ExecResult` JSON; headers unchanged.
- `exec:p?bogus=1` and `exec:p?resultBody=stderr` fail at endpoint creation with `InvalidUri` and a redacted URI.
- Composition proof through a real route: `direct:in -> exec:echo?resultBody=stdout -> unmarshal(base64)` yields the decoded bytes.

## Risk budget

Low: additive factory arms and one endpoint parse path. The only behaviour change (fail-closed unknown query keys) is declared in the spec with rationale. In-bounds risk: an existing endpoint test asserting the old silently-ignored query behaviour gets updated to the fail-closed expectation.

Affected crates: `camel-processor`, `camel-component-exec`, docs, openspec. bd: `rc-u7bsf`.
