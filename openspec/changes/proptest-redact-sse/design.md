# Design: proptest-redact-sse

## Approach

Implement the ADR-0107 `proptest` tier for `camel-api::redact` (ADR-0051) and `camel-component-http::sse::SseFrameParser` (ADR-0102), fixing three defects found in `redact.rs`.

### 1. Workspace dev-dependency and hygiene (ADR-0055)

- Add `proptest = "1"` in root `Cargo.toml` `[workspace.dependencies]` and `proptest = { workspace = true }` in `[dev-dependencies]` of `camel-api` and `camel-component-http` only.
- Pass `ProptestConfig { failure_persistence: Some(Box::new(FileFailurePersistence::Off)), ..ProptestConfig::default() }` via a helper to every `proptest!` block so runs never write `proptest-regressions/` files.
- Use explicit `proptest` imports (no glob imports) so `lint-glob-imports` stays clean.

### 2. `camel-api` `redact.rs` fixes and verified properties

#### Fixes (`crates/camel-api/src/redact.rs`)

1. **`cap < 11` underflow (`:391`):** Replace `cap - 11` with `cap.saturating_sub(11)`. When `cap >= 11`, `#[redacted]` stays intact (`out.len() <= cap`); when `cap < 11`, `out` clears before pushing `#[redacted]` and trailing `truncate_utf8_safe(&mut out, cap)` trims to `<= cap` UTF-8 bytes with zero input leakage.
2. **Nested authority-window overlap (`:84-93`):** Because `authority_windows` ends at `['/', '?', '#']` (not `'\\'`), a scheme-prefixed backslash run inside an open window (e.g. `"//ab:\\1234@"`, `"http://ab:\\user:password@host"`) emits `(s0, e0)` and `(s1, e0)` (`s0 < s1 < e0`), panicking in `mask_authority_windows` when `(s1, e0)` shrinks `out` or corrupting offsets when it grows (`"http://ab:\\@"` leaked `"http://ab:\\***@"` instead of `"http://***@"`). Guard pushes with `if windows.last().is_none_or(|&(_, prev_end)| start >= prev_end)`. Any `start < e0` ends at `e0` and is subsumed by `(s0, e0)` for `mask_authority_windows` and `window_has_at_sign`, yielding strictly disjoint ascending windows and preserving non-nested valid behavior.
3. **Fragment-before-query ordering (`:352-399`):** After `mask_authority_windows(raw)`, split `after_userinfo.split_once('#')` into `(before_fragment, has_fragment)` before `split_once('?')` on `before_fragment`. If `has_fragment`, reserve `cap.saturating_sub(11)` and push `"#[redacted]"`, then `truncate_utf8_safe(&mut out, cap)`. Closes `&`-delimited fragment leaks (`"tcp://host?password=p#a=1&b=SECRET"` -> `"tcp://host?password=<redacted>#[redacted]"`; `"tcp://host?keep=1#u:p@h&b=SECRET"` -> `"tcp://host?keep=1#[redacted]"`) and guarantees intact `#[redacted]` whenever `raw.contains('#')` and `cap >= 11`.

#### Verified properties (`crates/camel-api/src/redact.rs`)

- **Panic-freedom, UTF-8, caps:** Over arbitrary Unicode and structured adversarial URLs (schemes, `/` and `\` runs, `@`, `:`, `?`, `#`, `%40`/`%3A`/`%2F`, multibyte UTF-8), all redactors never panic, return valid UTF-8, obey `<= 256` bytes (`redact_url`, `redact_url_fail_closed`, `redact_url_with_query_allowlist`), and obey `<= cap` for `redact_url_with_query_allowlist_impl(..., Some(cap))` (`cap in 0..=300`, intact `#[redacted]` when `raw.contains('#') && cap >= 11`).
- **Idempotence (proven universal scope):**
  - `mask_authority_windows`, `redact_url`, `redact_url_fail_closed`, and `redact_host` are universally idempotent.
  - Allowlist variants (`redact_url_with_query_allowlist` and `redact_url_with_query_allowlist_untruncated`, for `&[]` and `JMS_KEYS`) are **not** universally idempotent: redacting a query pair containing `/` erases the `authority_windows` delimiter so an earlier query `//` window extends across `&` into a later lone-`@` pair on pass 2 (`"http://h?a=//x&b=/u:p@h&c=w@e"` -> pass 1 `"http://h?a=//x&<redacted>&c=w@e"` -> pass 2 `"http://h?<redacted>"`; sensitive-key twin `"http://h?a=//x&password=1/2&c=w@e"` -> `"http://h?<redacted>"`). Capped `JMS_KEYS` also fails on UTF-8 straddle truncation (`format!("http://h?{}&user日=1", "a".repeat(240))`: 254-byte `...&user` -> 256-byte `...&user=<`).
- **Authority/host invariants:** Every window in `authority_windows(&mask_authority_windows(s))` with `@` has `"***"` before its last `@`; `window_has_at_sign(s)` implies `redact_url_fail_closed(s) == "[redacted]"` and `!window_has_at_sign(s)` implies `redact_url_fail_closed(s) == redact_url(s)` (converse fails on `"[redacted]"`); `redact_host(s)` equals `format!("***@{after}")` on `rsplit_once('@')` and `s` otherwise.
- **Credential non-leakage:** Distinct secrets in qualifying authority userinfo (`//`, `>= 2`-char scheme or `>= 2`-run `\`, or 1-char scheme `\` with `:` per `single_backslash_credential_gate`), strict-redactor queries, fragments (incl. `&`-bearing fragments after sensitive/credential pairs), sensitive query values, or literal/percent-encoded credential-shaped pairs never echo.

### 3. `camel-component-http` `SseFrameParser` properties

`sse.rs:1277-1279` delegates unit tests to `#[path = "sse_tests.rs"] mod sse_tests;`. Add `proptest!` tests in `crates/components/camel-http/src/sse_tests.rs`:

- **Chunk-split invariance:** Over arbitrary `Vec<u8>` and structured SSE streams (optional BOM, mixed `\n`/`\r`/`\r\n`, comments, `event:`/`id:`/`retry:`/multi-line `data:`, blank lines, trailing unterminated lines) across arbitrary splits (incl. empty and 1-byte chunks), incremental `push` + `finish` matches single-shot `push` + `finish` on `Result<Vec<SseFrame>, String>`.
- **Leading BOM equivalence:** For any `!bytes.starts_with(&[0xEF, 0xBB, 0xBF])`, prefixing `[0xEF, 0xBB, 0xBF]` across arbitrary splits (incl. 1-byte BOM splits and empty chunks) matches the unprefixed stream.
- **Line-ending equivalence:** For CR/LF-free SSE lines (with optional unterminated tail), uniform `\n`, `\r\n`, and `\r` renderings yield identical `Result<Vec<SseFrame>, String>`.
- **Fail-closed `max_event_bytes`:** Single-line, multi-line, or unterminated `data:` blocks of non-empty `data:` lines (or whose effective accumulated length after skipping leading empty `data:` lines, matching `sse.rs:196,273` `separator = if self.data.is_empty() { 0 } else { 1 }`, exceeds `max_event_bytes`) always return `Err(CamelError::Io(OVERSIZE_EVENT_MESSAGE))` across arbitrary splits with `parser.data.len() <= max_event_bytes`; every emitted `SseFrame::Event` obeys `event.data.len() <= max_event_bytes`.

## Affected crates

- Root `Cargo.toml`: `proptest = "1"` in `[workspace.dependencies]`.
- `camel-api`: `proptest` dev-dep; three fixes and `proptest!` suite in `src/redact.rs`.
- `camel-component-http`: `proptest` dev-dep; `proptest!` suite in `src/sse_tests.rs`.

## Architecture boundaries

- **Data/control plane (ADR-0001):** Pure synchronous contract/adapter helpers only; no Runtime, DSL, or Tower changes.
- **Verification tiers (ADR-0064, ADR-0069, ADR-0107):** Runs in local component lanes (`camel-api`, `camel-component-http`); no Docker or solver toolchain.
- **Publishability (ADR-0055):** External dev-dependency only; zero production leakage or publish cycles.

## Alternatives considered

- **Gitignore `proptest-regressions/`:** Rejected; `FileFailurePersistence::Off` avoids creating files (`lint-ignore`).
- **Defer fragment-before-query leak:** Rejected; `split_once('#')` before `split_once('?')` closes an ADR-0051 secret leak matching `redact.rs:309-310`.
- **Inline `sse.rs` proptests:** Rejected; `sse.rs` already places unit tests in `sse_tests.rs`.
