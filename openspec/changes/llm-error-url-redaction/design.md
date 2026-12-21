# Design: llm-error-url-redaction

## Approach

Probe (verified from pinned source, not assumed):

1. **reqwest 0.13.5 `Display for Error`** (`error.rs:257-306`) writes the kind
   message — for status kinds, including a server-supplied reason phrase —
   then, when `inner.url` is `Some`, appends ` for url ({url})`. The leak is
   real for every reqwest error that carries an attached URL (request/send/
   body errors do; some builder-kind errors attach one too — see the audit
   note on `url_bad_scheme`/`url_invalid_uri`). Status-kind reason text sits
   BEFORE the URL suffix; the surgery below strips only the URL window.
2. **`Error::without_url(mut self) -> Self`** consumes the error and clears the
   URL. Post-`without_url` Display is the bare kind message ("error sending
   request"); the hyper connect detail ("tcp connect error: Connection
   refused (os error 111)") lives in `StdError::source()` and was **never**
   part of `Display`, so nothing diagnosable is lost by removing the URL.
3. **`reqwest::Error` is not `Clone`** (derives `Debug` only). The genai chat
   path reaches `map_reqwest_error` through `downcast_ref::<reqwest::Error>()`
   (`genai_adapter.rs:263-265, 299-300`) — a borrowed error on a boxed trait
   object we do not own. Taking ownership (to call `without_url`) is
   impossible there without leaking/unwrapping the box.
4. **Live sends strip userinfo** (`async_impl/request.rs:174-185, 586-611`):
   `RequestBuilder::new` runs `extract_authority`, which removes
   username/password from the outgoing URL into a basic-auth header. A live
   request error therefore carries an authority-stripped URL; the remaining
   live leak vectors are query/fragment content of the configured URL and any
   URL attached outside the live-send path. Consequently the test fixture
   MUST attach a userinfo-bearing parsed URL with `Error::with_url` (takes
   `mut self` — usable on an owned test error) instead of a live userinfo
   send; the production guarantee is defense in depth for the URL window,
   not a live-userinfo observation.

**Decision: borrowed-error suffix surgery + `redact_url`.** Keep
`map_reqwest_error(err: &reqwest::Error, ..)` unchanged in signature. In the
`Network` arm, when `err.url()` is `Some(url)`, take `full = err.to_string()`,
strip the exact pinned suffix ` for url ({url.as_str()})`, and emit
`{kind} for url ({redact_url(url)})`. If the suffix does not match (future
reqwest format drift), emit `request to {redact_url(url)} failed` — a
conservative fallback that can never echo the raw display text. The fallback
is exercised through the private formatter, not through a constructed
reqwest error: pinned reqwest always appends the suffix when a URL is
attached (`error.rs:298-302`), so the formatter is a pure function over
(display text, attached URL) and the mismatch branch is tested by feeding a
non-suffixed display text. When `url()` is `None`, pass `err.to_string()`
through unchanged (no suffix exists). `redact_url`
(camel-api, ADR-0051) masks every authority-window userinfo to `***`,
replaces query and fragment contents with `?[redacted]` / `#[redacted]`
sentinels in first-occurrence order, and caps output at 256 bytes UTF-8-
safely (a long authority may be truncated before its port) — the same
function this crate already uses for `base_url` Debug redaction
(`config.rs:160-161`), satisfying "never userinfo, never query/fragment
secrets". The redacted authority `***@host:port` (subject to the cap) and
path remain for diagnosability. Classification arms
(`is_timeout`/`is_connect` on `&self`) are untouched: variant selection stays
byte-exact. Current callers of the helper map send/body errors only:
`decision/http.rs` routes `.send()`/`.chunk()` failures through the helper
BEFORE a successful response's status is inspected separately (a non-2xx
status never reaches this helper), and genai status handling goes through
`ResponseFailedStatus` → `map_status`. Kind::Status errors (only produced by
`error_for_status()`, unused on these paths) do not reach this mapping
today. Note some builder-kind errors CAN carry URLs (`url_bad_scheme`,
`url_invalid_uri` attach one), which is why the URL-less passthrough fixture
is an owned error stripped via the public `Error::without_url`, not a
generalized "builder errors have no URL" claim.

## Redaction contract for emitted text

- Display text produced from a reqwest error carrying an attached URL SHALL
  NOT contain userinfo, query, or fragment content of that URL.
- The kind message ("error sending request", "request or response body
  error", ...) and the redacted endpoint (`***@host:port/path`, query/
  fragment as sentinels, 256-byte cap that may truncate a long authority
  before its port) SHALL be kept for diagnosability, subject to the cap.
- The guarantee covers the shared transport mapping and its current callers
  (send/body errors only — status errors never reach this helper today;
  they continue through the separate `map_status` path with truncated body
  text and no URL). Opaque non-reqwest boxed errors carry no redaction
  guarantee — no URL-free claim is made about them.
- Timeout variants carry durations, not URLs — no redaction applies; the
  obligation is only that classification stays unchanged. Note the decision
  policy has no read-idle guard (canonical spec `Transport client policy
  separates chat from decision`), so its only timeout rows are the connect
  timeout and the per-request deadline (`Timeout(total)`).

## Audit of other URL-bearing sites (all read, crate-wide)

- `decision/http.rs:99,179` — closures own their `reqwest::Error`; borrow OK,
  no change needed.
- `genai_adapter.rs:268` — `Network(boxed.to_string())` after both downcasts
  fail: opaque `BoxError` of unknown shape. No URL-free claim is made; it is
  not reliably redactable (no known URL window) and is out of scope. The
  reqwest-shaped error — the one carrying the attached URL — is caught by the
  downcast one line earlier and is fully covered. Residual risk recorded.
- `genai_adapter.rs:302` — `webc::Error` fallback: verified genai 0.6.5
  variants (`ResponseFailedNotJson`, `ResponseFailedInvalidJson`,
  `JsonValueExt`) carry no URL; the `Reqwest` variant is caught at :300.
- `genai_adapter.rs:319,326` — `StreamParse` and static genai variants
  (`RequiresApiKey`, `NoAuthResolver`, ...) carry no request URL.
- `WebStream.cause` string is never propagated into `LlmError` by this crate.
- Config/URL validation diagnostics already use `redact_url`/fail-closed
  variants (spec `llm-provider-adapter` ADR-0051 mandate) — unchanged.

## Spec decision

Delta, not `skip_specs`: canonical `llm-provider-adapter` already mandates
ADR-0051 redaction for component-generated URL *configuration* diagnostics;
transport-error display text is an uncovered normative gap. ADDED requirement
"Transport error text redacts the request URL" in `specs/llm-provider-adapter/`
(mapping requirement at spec line 130 is left untouched — variant selection
rows are not modified).

## Affected crates

- `camel-component-llm`: private redaction helper + Network arm in
  `provider/http_errors.rs`; unit tests in the same module. No other crate,
  no public API change, no `docs/**`.

## Architecture boundaries

Component-exec layer only. The redaction contract stays inside the component;
camel-api's `redact` module remains the single redaction authority
(`lint-single-source` respected). The genai SDK boundary (ADR-0020) is not
crossed — we only format the borrowed error.

## Alternatives considered

- **`err.without_url()` with an owned signature** — rejected: genai paths
  borrow the error from a boxed `genai::Error`; `reqwest::Error` is not
  `Clone`; changing to ownership would force unsafe box surgery or a wrapper
  redesign far beyond a p3 redaction fix. Also drops the endpoint entirely
  (weaker diagnostics than redacted URL).
- **Blind `redact_url(full_text)` pass over the whole message** — rejected:
  `redact_url` is a URL *parser* applied to prose; masking behavior on
  non-URL windows is unpinned and could mangle connect-detail text. Suffix
  surgery targets exactly the URL window reqwest appended.
- **String-replace of the URL inside the full text** — rejected: same effect
  as suffix strip but matches anywhere; suffix strip is anchored and fails
  closed (fallback omits the raw text entirely).
