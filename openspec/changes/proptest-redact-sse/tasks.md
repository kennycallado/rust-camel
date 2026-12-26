# Tasks: proptest-redact-sse

## Workspace and camel-api

### Task 1.1: Wire workspace `proptest` dev-dependency, fix three `redact.rs` defects, and add `redact.rs` property suite

**Covers spec requirements:**
- `Workspace proptest dev-dependency hygiene` (Scenarios: Dev-dependency scoping and publishability gates stay clean; Proptest execution leaves no untracked persistence files)
- `Redactor panic-freedom and fragment-before-query safety` (Scenarios: Allowlist redactor handles cap values below 11 without underflow; Allowlist redactor strips ampersand-bearing fragments before query splitting; Nested scheme-prefixed backslash window masks without panicking or corrupting offsets)
- `URL redactor property invariants in camel-api` (Scenarios: Arbitrary and adversarial URLs satisfy panic-freedom and byte-cap invariants; Proven-idempotent redactors are fixed points on their own outputs; Authority windows, fail-closed gating, and bare hosts obey exact masking invariants; Structured credential-bearing URLs never echo secret tokens)

**Files:**
- `Cargo.toml` (modified)
- `Cargo.lock` (modified)
- `crates/camel-api/Cargo.toml` (modified)
- `crates/camel-api/src/redact.rs` (modified)

**Steps:**
1. In root `Cargo.toml` under `[workspace.dependencies]`, add `proptest = "1"` (external crates.io dev-dependency only; do not add `proptest` to any `[dependencies]` table).
2. In `crates/camel-api/Cargo.toml` under `[dev-dependencies]`, add `proptest = { workspace = true }`.
3. In `crates/camel-api/src/redact.rs` inside `mod tests`, write the three concrete TDD regression tests first (before editing production code):
   - `allowlist_impl_handles_cap_below_eleven_without_underflow`
   - `allowlist_strips_ampersand_fragment_before_query_splitting`
   - `nested_backslash_authority_window_masks_without_panic_or_corruption`
   Run `cargo test -p camel-api --lib -- redact::tests::allowlist_impl_handles_cap_below_eleven_without_underflow redact::tests::allowlist_strips_ampersand_fragment_before_query_splitting redact::tests::nested_backslash_authority_window_masks_without_panic_or_corruption` inside `nix develop` to confirm all three fail on the unpatched implementation (red phase) and refresh `Cargo.lock` with `proptest`.
4. Fix the three defects in `crates/camel-api/src/redact.rs` (updating doc comments on `redact_url_with_query_allowlist_impl` where step ordering changed):
   - In `authority_windows` (around line 92): guard `windows.push((start, end))` with `if windows.last().is_none_or(|&(_, prev_end)| start >= prev_end) { windows.push((start, end)); }` so nested overlapping windows (`start < prev_end`) are skipped and emitted intervals remain strictly disjoint and ascending.
   - In `redact_url_with_query_allowlist_impl` (lines 352 to 399): after `let after_userinfo = mask_authority_windows(raw);`, split the fragment *before* query splitting via `let (before_fragment, has_fragment) = match after_userinfo.split_once('#') { Some((before, _)) => (before, true), None => (after_userinfo.as_str(), false) };`, run `before_fragment.split_once('?')` query redaction on `before_fragment` (with `None => before_fragment.to_string()`), then if `has_fragment` reserve `cap.saturating_sub(11)` (replacing `cap - 11`) via `if let Some(cap) = cap { truncate_utf8_safe(&mut out, cap.saturating_sub(11)); }` and call `out.push_str("#[redacted]")`, followed by the final `if let Some(cap) = cap { truncate_utf8_safe(&mut out, cap); }`.
5. Re-run the three regression tests to confirm all three pass (green phase).
6. In `crates/camel-api/src/redact.rs`, add a nested `mod proptests` inside `#[cfg(test)] mod tests` using explicit imports only (`use proptest::collection::vec; use proptest::prelude::{ProptestConfig, Strategy, any, prop_assert, prop_assert_eq, prop_oneof, proptest}; use proptest::test_runner::FileFailurePersistence;` — zero glob imports):
   - Define `fn no_persist_config() -> ProptestConfig` returning `ProptestConfig { failure_persistence: Some(Box::new(FileFailurePersistence::Off)), ..ProptestConfig::default() }`.
   - Define structured adversarial URL strategies:
     - `fn adversarial_url_strategy() -> impl Strategy<Value = String>`: composes vectors of adversarial tokens (`"http://"`, `"https://"`, `"tcp://"`, `"foo:\\"`, `"a:\\"`, `"//"`, `"////"`, `"\\"`, `"\\\\"`, `"/\\"`, `"\\/"`, `"@"`, `":"`, `"?"`, `"#"`, `"&"`, `"="`, `"/"`, `"%40"`, `"%3A"`, `"%3a"`, `"%2F"`, `"%2f"`, `"%77"`, `"password"`, `"user"`, `"secret"`, `"日"`, `"é"`, `"[redacted]"`, `"<redacted>"`, plus arbitrary small Unicode segments).
     - `fn secret_token_strategy() -> impl Strategy<Value = String>`: generates distinct fixed-prefix high-entropy secret markers (`"CAMELSECRET_"` followed by 12 lowercase ASCII alphanumeric characters) guaranteed absent from benign hosts, paths, and keys.
   - Add `#![proptest_config(no_persist_config())]` inside every `proptest!` block and implement the four property tests listed under **Tests** below.
7. Run the full `camel-api` test suite and all Task 1.1 acceptance gates inside `nix develop`, and verify zero `proptest-regressions` directories exist in the worktree.

**Tests:**
- `allowlist_impl_handles_cap_below_eleven_without_underflow` (`crates/camel-api/src/redact.rs`):
  - **setup:** Input `"tcp://host:61616?keepAlive=true#secret"` and every `cap` in `0usize..11`.
  - **action:** Call `redact_url_with_query_allowlist_impl(input, JMS_KEYS, Some(cap))` for each `cap`.
  - **assert:** No panic; `out.len() <= cap`; `std::str::from_utf8(out.as_bytes()).is_ok()`; `!out.contains("secret")`; and for `cap == 0`, `out.is_empty()`.
  - **command:** `cargo test -p camel-api --lib redact::tests::allowlist_impl_handles_cap_below_eleven_without_underflow`
  - **expected:** Fails (panics on subtraction underflow `cap - 11`) before Step 4; passes after Step 4.
- `allowlist_strips_ampersand_fragment_before_query_splitting` (`crates/camel-api/src/redact.rs`):
  - **setup:** Inputs `"tcp://host?password=p#a=1&b=SECRET"` with `JMS_KEYS` and `"tcp://host?keep=1#u:p@h&b=SECRET"` with `&[]`.
  - **action:** Call both `redact_url_with_query_allowlist` and `redact_url_with_query_allowlist_untruncated` on each input.
  - **assert:** First input returns `"tcp://host?password=<redacted>#[redacted]"` for both functions; second input returns `"tcp://host?keep=1#[redacted]"` for both functions; neither output contains `"SECRET"`.
  - **command:** `cargo test -p camel-api --lib redact::tests::allowlist_strips_ampersand_fragment_before_query_splitting`
  - **expected:** Fails (leaks `"&b=SECRET"` in both cases) before Step 4; passes after Step 4.
- `nested_backslash_authority_window_masks_without_panic_or_corruption` (`crates/camel-api/src/redact.rs`):
  - **setup:** Inputs `"//ab:\\1234@"`, `"http://ab:\\user:password@host"`, `"http://ab:\\@"`, and disjoint control `"//ab:\\/user:pass@host"`.
  - **action:** Call `redact_url`, `redact_url_fail_closed`, `redact_url_with_query_allowlist(input, JMS_KEYS)`, and `redact_url_with_query_allowlist_untruncated(input, JMS_KEYS)` on all four inputs.
  - **assert:** Zero panics; `redact_url("//ab:\\1234@") == "//***@"`; `redact_url("http://ab:\\user:password@host") == "http://***@host"`; `redact_url("http://ab:\\@") == "http://***@"`; `redact_url_fail_closed("http://ab:\\user:password@host") == "[redacted]"`; disjoint control `redact_url("//ab:\\/user:pass@host") == "//ab:\\/***@host"`.
  - **command:** `cargo test -p camel-api --lib redact::tests::nested_backslash_authority_window_masks_without_panic_or_corruption`
  - **expected:** Fails (panics out of bounds on `"//ab:\\1234@"` and `"http://ab:\\user:password@host"`, corrupts `"http://ab:\\@"` to `"http://ab:\\***@"`) before Step 4; passes after Step 4.
- `prop_redact_panic_free_utf8_and_caps` (`crates/camel-api/src/redact.rs`):
  - **setup:** `s` drawn from `prop_oneof![any::<String>(), adversarial_url_strategy()]` and `cap` drawn from `0usize..=300`.
  - **action:** Invoke `redact_url(&s)`, `redact_url_fail_closed(&s)`, `redact_url_with_query_allowlist(&s, JMS_KEYS)`, `redact_url_with_query_allowlist_untruncated(&s, JMS_KEYS)`, `redact_url_with_query_allowlist_impl(&s, JMS_KEYS, Some(cap))`, and `redact_host(&s)`.
  - **assert:** Zero panics; `redact_url`, `redact_url_fail_closed`, and `redact_url_with_query_allowlist` outputs have `.len() <= 256`; `redact_url_with_query_allowlist_impl(&s, JMS_KEYS, Some(cap))` output has `.len() <= cap` and ends with `"#[redacted]"` whenever `s.contains('#') && cap >= 11`.
  - **command:** `cargo test -p camel-api --lib redact::tests::proptests::prop_redact_panic_free_utf8_and_caps`
  - **expected:** Fails to compile before Step 6 (and would fail on `cap < 11` and nested backslash windows before Step 4); passes after Step 6.
- `prop_proven_redactors_are_idempotent` (`crates/camel-api/src/redact.rs`):
  - **setup:** `s` drawn from `prop_oneof![any::<String>(), adversarial_url_strategy()]`.
  - **action:** Apply each of `mask_authority_windows`, `redact_url`, `redact_url_fail_closed`, and `redact_host` once and then a second time to its own output.
  - **assert:** For all four functions, `f(&f(&s)) == f(&s)`.
  - **command:** `cargo test -p camel-api --lib redact::tests::proptests::prop_proven_redactors_are_idempotent`
  - **expected:** Fails to compile before Step 6; passes after Step 6.
- `prop_authority_window_fail_closed_and_host_invariants` (`crates/camel-api/src/redact.rs`):
  - **setup:** `s` drawn from `prop_oneof![any::<String>(), adversarial_url_strategy()]`.
  - **action:** Compute `masked = mask_authority_windows(&s)`, `windows = authority_windows(&masked)`, `has_at = window_has_at_sign(&s)`, `fc = redact_url_fail_closed(&s)`, `strict = redact_url(&s)`, and `host = redact_host(&s)`.
  - **assert:** For every `(start, end)` in `windows`, if `let Some(at) = masked[start..end].rfind('@')` then `&masked[start..start + at] == "***"`; if `has_at` then `fc == "[redacted]"` else `fc == strict`; if `let Some((_, after)) = s.rsplit_once('@')` then `host == format!("***@{after}")` else `host == s`.
  - **command:** `cargo test -p camel-api --lib redact::tests::proptests::prop_authority_window_fail_closed_and_host_invariants`
  - **expected:** Fails to compile before Step 6; passes after Step 6.
- `prop_structured_credentials_never_leak` (`crates/camel-api/src/redact.rs`):
  - **setup:** Distinct `secret` from `secret_token_strategy()`, benign `host` (`"broker.example"`), and selector choosing across credential placements: (a) `//` authority userinfo (`https://user:{secret}@broker.example/p`, `https://ok/a//user:{secret}@evil/`), (b) `>= 2`-char scheme backslash (`foo:\{secret}@evil/`), (c) `>= 2`-run backslash (`a:\\{secret}@evil/`), (d) 1-char-scheme single-`\` with `:` (`x:\user:{secret}@evil/`), (e) strict-redactor benign query (`https://broker.example/p?note={secret}`), (f) sensitive query values with literal or percent-encoded key (`tcp://broker.example?password={secret}`, `tcp://broker.example?pass%77ord={secret}`), (g) credential-shaped query keys and values in literal and `%40`/`%3A`/`%2F`-encoded forms (`tcp://broker.example?next=user:{secret}@evil`, `tcp://broker.example?next=http%3A%2F%2Fuser%3A{secret}%40evil`, `tcp://broker.example?user%3A{secret}%40evil=1`), (h) fragments including `&`-bearing fragments after sensitive and credential-shaped query pairs (`tcp://broker.example?password=p#a=1&b={secret}`, `tcp://broker.example?keep=1#u:p@h&b={secret}`).
  - **action:** Run `redact_url` and `redact_url_fail_closed` on all placements (a) through (h); run `redact_url_with_query_allowlist(url, JMS_KEYS)` and `redact_url_with_query_allowlist_untruncated(url, JMS_KEYS)` on all placements except (e) (benign query param).
  - **assert:** None of the resulting redacted strings contains `&secret`.
  - **command:** `cargo test -p camel-api --lib redact::tests::proptests::prop_structured_credentials_never_leak`
  - **expected:** Fails to compile before Step 6 (and placement (h) would fail before Step 4); passes after Step 6.

**Acceptance:**
- `nix develop -c cargo test -p camel-api` exits 0 with all existing tests, 3 new regression tests, and 4 new `proptest!` tests passing.
- `nix develop -c cargo fmt --check --all` exits 0.
- `nix develop -c cargo clippy -p camel-api --all-features --all-targets -- -D warnings` exits 0.
- `nix develop -c cargo xtask lint-unwrap`, `nix develop -c cargo xtask lint-glob-imports`, and `nix develop -c cargo xtask lint-publish-cycles` all exit 0.
- `nix develop -c env RUSTDOCFLAGS="-D warnings" cargo doc -p camel-api --no-deps` exits 0.
- `proptest` appears only in root `Cargo.toml` `[workspace.dependencies]` and `crates/camel-api/Cargo.toml` `[dev-dependencies]` (zero `[dependencies]` occurrences).
- Zero `proptest-regressions` files or directories exist in the worktree (`find . -name 'proptest-regressions'` outputs nothing).

- [x] 1.1

## camel-component-http

### Task 1.2: Add `proptest` dev-dependency to `camel-component-http` and add `SseFrameParser` property suite in `sse_tests.rs`

**Covers spec requirements:**
- `Workspace proptest dev-dependency hygiene` (Scenarios: Dev-dependency scoping and publishability gates stay clean; Proptest execution leaves no untracked persistence files)
- `SseFrameParser property invariants in camel-component-http` (Scenarios: Arbitrary chunking matches single-shot parsing on raw and structured streams; Chunked leading UTF-8 BOM matches unprefixed non-BOM stream; Uniform LF, CRLF, and CR renderings produce identical frames; Oversize data payloads fail closed with OVERSIZE_EVENT_MESSAGE)

**Files:**
- `Cargo.lock` (modified)
- `crates/components/camel-http/Cargo.toml` (modified)
- `crates/components/camel-http/src/sse_tests.rs` (modified)

**Steps:**
1. In `crates/components/camel-http/Cargo.toml` under `[dev-dependencies]`, add `proptest = { workspace = true }` (dev-dependency only; do not add `proptest` to `[dependencies]`).
2. At the bottom of `crates/components/camel-http/src/sse_tests.rs` (the `#[cfg(test)] #[path = "sse_tests.rs"] mod sse_tests;` unit-test module of `crates/components/camel-http/src/sse.rs`), add a nested `mod proptests` using explicit imports only (`use camel_component_api::CamelError; use proptest::collection::vec; use proptest::prelude::{ProptestConfig, Strategy, any, prop_assert, prop_assert_eq, prop_oneof, proptest}; use proptest::test_runner::FileFailurePersistence; use super::super::{OVERSIZE_EVENT_MESSAGE, SseFrame, SseFrameParser};` — zero glob imports).
3. Inside `mod proptests`, define:
   - `fn no_persist_config() -> ProptestConfig` returning `ProptestConfig { failure_persistence: Some(Box::new(FileFailurePersistence::Off)), ..ProptestConfig::default() }`.
   - `fn run_chunked(max_event_bytes: usize, chunks: &[&[u8]]) -> Result<Vec<SseFrame>, String>`: constructs `SseFrameParser::new(max_event_bytes)`, pushes each chunk appending frames and returning `Err(e.to_string())` on first error, then calls `finish()` appending frames, and returns `Ok(frames)`.
   - `fn partition_bytes<'a>(bytes: &'a [u8], split_sizes: &[usize]) -> Vec<&'a [u8]>`: slices `bytes` according to `split_sizes` (preserving `0`-length empty chunks as `&b""[..]`) and appends any remaining tail slice so the concatenation of returned chunks equals `bytes` byte-for-byte.
   - `fn sse_line_strategy() -> impl Strategy<Value = Vec<u8>>`: generates CR/LF-free SSE lines: comments (`:keep-alive`, `:`), `event:` with arbitrary CR/LF-free UTF-8 value, `id:` with arbitrary CR/LF-free UTF-8 value, `retry:` with numeric `u64` or non-numeric ASCII value, `data: ` and `data:` with arbitrary CR/LF-free UTF-8 value, empty `data:`, unknown `foo: bar`, and blank `b""`.
   - `fn structured_sse_bytes_strategy() -> impl Strategy<Value = Vec<u8>>`: combines optional leading UTF-8 BOM (`[0xEF, 0xBB, 0xBF]`), a vector of `sse_line_strategy()` lines terminated with per-line choices from `b"\n"`, `b"\r\n"`, or `b"\r"`, and an optional trailing unterminated `sse_line_strategy()` line.
4. Add `#![proptest_config(no_persist_config())]` to every `proptest!` block in `mod proptests` and implement the five property tests listed under **Tests** below.
5. Run the full `camel-component-http` test suite (refreshing `Cargo.lock` for `camel-component-http`'s new `proptest` dev-dependency) and all Task 1.2 acceptance gates inside `nix develop`, and verify zero `proptest-regressions` directories exist in the worktree.

**Tests:**
- `prop_sse_raw_bytes_chunk_split_invariance` (`crates/components/camel-http/src/sse_tests.rs`):
  - **setup:** `bytes` from `vec(any::<u8>(), 0..=256)`, `split_sizes` from `vec(0usize..=16, 0..=64)`, `max_event_bytes` from `1usize..=512`.
  - **action:** Compare `run_chunked(max_event_bytes, &[&bytes])` against `run_chunked(max_event_bytes, &partition_bytes(&bytes, &split_sizes))` and against 1-byte chunks `bytes.chunks(1).collect::<Vec<_>>()`.
  - **assert:** All three return identical `Result<Vec<SseFrame>, String>` without panicking; when `Ok(frames)`, every `SseFrame::Event(ev)` satisfies `ev.data.len() <= max_event_bytes`.
  - **command:** `cargo test -p camel-component-http --lib sse::sse_tests::proptests::prop_sse_raw_bytes_chunk_split_invariance`
  - **expected:** Fails to compile before Step 4; passes after Step 4.
- `prop_sse_structured_stream_chunk_split_invariance` (`crates/components/camel-http/src/sse_tests.rs`):
  - **setup:** `bytes` from `structured_sse_bytes_strategy()`, `split_sizes` from `vec(0usize..=12, 0..=64)`, `max_event_bytes` from `1usize..=512`.
  - **action:** Compare single-shot `run_chunked(max_event_bytes, &[&bytes])`, arbitrary split `run_chunked(max_event_bytes, &partition_bytes(&bytes, &split_sizes))`, and 1-byte split `bytes.chunks(1)`.
  - **assert:** All three return identical `Result<Vec<SseFrame>, String>` without panicking; every emitted `SseFrame::Event(ev)` satisfies `ev.data.len() <= max_event_bytes`.
  - **command:** `cargo test -p camel-component-http --lib sse::sse_tests::proptests::prop_sse_structured_stream_chunk_split_invariance`
  - **expected:** Fails to compile before Step 4; passes after Step 4.
- `prop_sse_leading_bom_chunk_split_equivalence` (`crates/components/camel-http/src/sse_tests.rs`):
  - **setup:** Non-BOM `stream` from `prop_oneof![vec(any::<u8>(), 0..=128), structured_sse_bytes_strategy()]` filtered with `.prop_filter("non-BOM stream", |b| !b.starts_with(&[0xEF, 0xBB, 0xBF]))`, `split_sizes` from `vec(0usize..=8, 0..=64)`, and `max_event_bytes` from `1usize..=512`. Build `prefixed = [&[0xEF, 0xBB, 0xBF][..], &stream[..]].concat()`.
  - **action:** Parse `stream` unprefixed single-shot; parse `prefixed` single-shot, via `partition_bytes(&prefixed, &split_sizes)`, via explicit 1-byte-BOM-with-empty-chunks schedule `[&[][..], &[0xEF], &[], &[0xBB], &[], &[0xBF], &stream[..]]`, and via 1-byte chunks `prefixed.chunks(1)`.
  - **assert:** All five runs return identical `Result<Vec<SseFrame>, String>`.
  - **command:** `cargo test -p camel-component-http --lib sse::sse_tests::proptests::prop_sse_leading_bom_chunk_split_equivalence`
  - **expected:** Fails to compile before Step 4; passes after Step 4.
- `prop_sse_uniform_line_ending_equivalence` (`crates/components/camel-http/src/sse_tests.rs`):
  - **setup:** `lines` from `vec(sse_line_strategy(), 0..=24)`, optional `tail` from `proptest::option::of(sse_line_strategy())`, and `max_event_bytes` from `1usize..=512`. Render three byte buffers terminating every line in `lines` uniformly with `b"\n"`, uniformly with `b"\r\n"`, and uniformly with `b"\r"`, each optionally followed by `tail` without a terminator.
  - **action:** Run `run_chunked(max_event_bytes, &[&lf])`, `run_chunked(max_event_bytes, &[&crlf])`, and `run_chunked(max_event_bytes, &[&cr])`.
  - **assert:** `lf_res == crlf_res` and `lf_res == cr_res`.
  - **command:** `cargo test -p camel-component-http --lib sse::sse_tests::proptests::prop_sse_uniform_line_ending_equivalence`
  - **expected:** Fails to compile before Step 4; passes after Step 4.
- `prop_sse_oversize_data_fails_closed` (`crates/components/camel-http/src/sse_tests.rs`):
  - **setup:** `max_event_bytes` from `1usize..=512`, `non_empty_lines` from `vec(vec(b'a'..=b'z', 1..=64), 1..=16)` whose `\n`-joined length `sum(l.len()) + (non_empty_lines.len() - 1)` is constructed or scaled to strictly exceed `max_event_bytes` (e.g. append `max_event_bytes + 1 - joined_len` bytes to the final line whenever `joined_len <= max_event_bytes`), `terminated` from `any::<bool>()` (covering terminated multi-line blocks and unterminated `data:` floods), optional leading empty `data:\n` lines (`0usize..=3`, verifying effective accumulated length after skipping leading empty `data:` lines still exceeds `max_event_bytes`), and `split_sizes` from `vec(0usize..=16, 0..=64)`.
  - **action:** Feed the rendered stream into `SseFrameParser::new(max_event_bytes)` across `partition_bytes(&bytes, &split_sizes)`, collecting emitted frames and capturing the first error.
  - **assert:** Parsing returns `Err(CamelError::Io(message))` with `message == OVERSIZE_EVENT_MESSAGE`, zero `SseFrame::Event` frames are emitted for the oversize block, and `parser.data.len() <= max_event_bytes`.
  - **command:** `cargo test -p camel-component-http --lib sse::sse_tests::proptests::prop_sse_oversize_data_fails_closed`
  - **expected:** Fails to compile before Step 4; passes after Step 4.

**Acceptance:**
- `nix develop -c cargo test -p camel-component-http` exits 0 with all existing SSE tests and all 5 new `proptest!` tests passing.
- `nix develop -c cargo fmt --check --all` exits 0.
- `nix develop -c cargo clippy -p camel-component-http --all-features --all-targets -- -D warnings` exits 0.
- `nix develop -c cargo xtask lint-unwrap`, `nix develop -c cargo xtask lint-glob-imports`, `nix develop -c cargo xtask lint-component-deps`, and `nix develop -c cargo xtask lint-publish-cycles` all exit 0.
- `nix develop -c bash scripts/gates-local.sh` exits 0 (covering workspace `fmt`, `clippy`, `doc-build`, xtask lints, and local component lanes for `camel-api` and `camel-component-http`).
- `proptest` appears only in `[workspace.dependencies]` of root `Cargo.toml` and `[dev-dependencies]` of `camel-api` and `camel-component-http` (zero `[dependencies]` occurrences workspace-wide).
- Zero `proptest-regressions` files or directories exist in the worktree (`find . -name 'proptest-regressions'` outputs nothing).

- [x] 1.2
