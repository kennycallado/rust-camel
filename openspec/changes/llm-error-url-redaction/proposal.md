# Proposal: llm-error-url-redaction

## Why

`map_reqwest_error` (`crates/components/camel-component-llm/src/provider/http_errors.rs:64`)
builds `LlmError::Network(err.to_string())` from a `reqwest::Error`. Verified
against the pinned reqwest 0.13.5 source: `Display for Error` appends
` for url ({url})` whenever the error carries an attached URL, so the URL
window of the configured `base_url` — query string, fragment, and userinfo
wherever one is attached outside the live-send path — is echoed verbatim into
`LlmError::Network` text on the chat path (`provider/genai_adapter.rs:265,300`)
and the decision path (`decision/http.rs:99,179`). (Live sends themselves
strip userinfo into a basic-auth header — `async_impl/request.rs:174-185` —
so the realistic live leak vector is query/fragment content; the redaction
contract covers the whole attached-URL window as defense in depth, including
userinfo.) That error text flows to logs, exchange properties, and callers.
bd: rc-p4ge2 (p3 bug). Canonical spec gap: `llm-provider-adapter` mandates
ADR-0051 redaction for component-generated *configuration* URL diagnostics,
but no requirement constrains *transport error* display text.

## What Changes

- In `camel-component-llm` only: the `Network` arm of `map_reqwest_error`
  emits redacted text — the reqwest kind message plus the URL rendered through
  `camel_api::redact::redact_url` (userinfo masked to `***`, query and
  fragment contents replaced by `[redacted]` sentinels, output capped at 256
  bytes). The redaction is a private pure formatter over (display text,
  attached URL) so the fail-closed suffix-mismatch branch is unit-testable;
  classification arms (variant selection) are unchanged.
- Unit tests in `provider/http_errors.rs`: fixture attaches a userinfo URL to
  an owned transport error via `reqwest::Error::with_url` (a live send cannot
  carry userinfo — reqwest strips it), the raw error text is asserted to
  contain the credentials before mapping, and the mapped `LlmError::Network`
  display contains neither `secret`/`user:secret` nor query/fragment values,
  showing `***@host:port` and `?[redacted]#[redacted]` instead. Timeout
  classification with a userinfo URL is asserted unchanged.
- Delta spec under `specs/llm-provider-adapter/` (ADDED requirement).
- Explicitly out of scope: rc-0zk70 (control chars in HTTP error bodies),
  rc-3lnv3 surface changes, any other crate, `docs/**`, new public API.

## Acceptance criteria

- Display text produced from a reqwest transport error carrying an attached
  URL contains no userinfo and no query/fragment content of that URL; the
  redacted authority (`***@host:port`, subject to the 256-byte cap) and
  `[redacted]` sentinels are preserved for diagnosability.
- Variant selection for every existing classification row is unchanged
  (existing tests stay green: 388 passed baseline).
- `cargo test -p camel-component-llm --features decisions` exit 0 with
  recorded counts; `openspec validate llm-error-url-redaction --type change`
  passes.

## Risk budget

Low: single crate, one private helper, no public API change. Acceptable
risk: the redacted-URL text format is not byte-identical to today's
(full URL instead of redacted) — that is the point of the change. Not
acceptable: changing variant selection, touching the genai SDK boundary, or
speculating about opaque boxed-error text beyond the reqwest path.
