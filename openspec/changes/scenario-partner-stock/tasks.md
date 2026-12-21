# Tasks: scenario-partner-stock

## camel-integration-test

### Task 1.1: Core `Times` type — grammar, wire, mapping, call sites

**Files:**
- `crates/camel-integration-test/src/partner_script.rs` (modified)
- `crates/camel-integration-test/src/document.rs` (modified)
- `crates/camel-integration-test/src/adapters/http.rs` (modified)
- `crates/camel-integration-test/src/http_partner_test.rs` (modified — existing call sites only)
- `crates/camel-integration-test/tests/http_client_lane_test.rs` (modified — existing call site only)

**Steps:**
1. In `partner_script.rs`, add below `PartnerFault` (public grammar section):
   `#[derive(Debug, Clone, Copy, PartialEq, Eq)] #[non_exhaustive] pub enum Times { Finite(u32), Unbounded }`
   (the attribute matches the sibling public grammar enum `PartnerFault`)
   with doc comments (Finite = serve N matching requests then be spent;
   Unbounded = serve every matching request, never spent). Add
   `impl Times { pub fn is_open(self) -> bool { match self { Times::Unbounded => true, Times::Finite(n) => n > 0 } } }`
   documented as "can this entry still serve a matching request" — a
   `Finite(n)` entry is open exactly when `n > 0`, mirroring the old
   `times > 0` scan predicate. Put `#[must_use]` on `is_open` (ADR-0091:
   pure function where ignoring the result is a bug).
2. In `partner_script.rs`, change `PartnerScript.times` from `Option<u32>` to
   `Option<Times>` (update the field doc: mention `times: unbounded`).
   Change `RawPartnerScript.times` from `Option<u64>` to
   `Option<serde_yaml::Value>` (keep the existing "validation names the
   entry key" doc comment). In `partners_from_raw`, replace the current
   `times` match (:124-134) with classification of the YAML value, fully
   qualified — `serde_yaml::Value`, NOT `camel_api::Value` which
   `partner_script.rs:17` already imports: `None` /
   `serde_yaml::Value::Null` → `None`; a number arm through
   `v.as_u64()` (`serde_yaml::Value` number): `Some(u64)` →
   `u32::try_from` + `>= 1` → `Some(Times::Finite(n))` keeping the exact
   existing error text "`times` {times} is out of range; expected
   1-4294967295", `None` (floats, negatives) → falls to the else branch;
   `serde_yaml::Value::String(s)` equal to `unbounded` (exact,
   case-sensitive) → `Some(Times::Unbounded)`; anything else →
   `entry_error(format!("`times` must be an integer >= 1 or `unbounded`; got `{v}`")))`
   where `v` renders the offending scalar. The conversion stage's
   `entry_error` owns all `times` naming, matching the `delay`/`fault`
   pattern.
3. In `adapters/http.rs`, change `ScriptedResponse.times` from `u32` to
   `Times` (import from `crate::document`; follow the existing
   `PartnerFault` import pattern). Update the manual `Default` to
   `times: Times::Finite(1)`. Update the field doc and module docs
   (:7, :24, :118-126, :135-138) to describe finite vs unbounded.
4. In `adapters/http.rs::serve` (:1020-1035), change the scan predicate to
   `s.matches(&wire) && s.times.is_open()` and the consumption to: for
   `Times::Finite(n)` decrement (`Finite(1)` removes the entry, exactly as
   today); for `Times::Unbounded` no decrement and no removal. Keep the
   lock-never-spans-an-await block structure; extend the block comment
   (:1022-1024) with a half-sentence noting unbounded entries stay in the
   script.
5. In `document.rs::partner_scripts_for`, change
   `times: script.times.unwrap_or(1)` to
   `times: script.times.unwrap_or(Times::Finite(1))`; update the function
   doc comment (absent `times` defaults to `Finite(1)` — serve once) and
   the `///` list mention (:424). Re-export `Times` alongside the existing
   grammar re-exports (`PartnerScript`, `PartnerFault`) in `document.rs`.
6. Update existing call sites so the crate compiles (all are test-code —
   use `cargo check -p camel-integration-test --features http
   --all-targets` to find every remaining `u32`-era site; plain `check`
   without `--all-targets` cannot see them):
   `src/http_partner_test.rs` `times:` field initializers (:234
   `(ARRIVAL_LANE_CAPACITY + 6) as u32` →
   `Times::Finite((ARRIVAL_LANE_CAPACITY + 6) as u32)`, :560 `times: 2` →
   `Times::Finite(2)`, :707 `times: 2` → `Times::Finite(2)`) and the
   `scripted_response_default_is_ok_once` assertion (:1172
   `assert_eq!(scripted.times, 1)` →
   `assert_eq!(scripted.times, Times::Finite(1))`, rewording the
   :1165-1167 doc comment so it no longer says a derived `Default` would
   zero `times` — an enum has no zero; it would still zero `status`),
   `tests/http_client_lane_test.rs` :214 `times: 65` →
   `Times::Finite(65)`, and `partner_script.rs` test
   `times_delay_fault_parse` (`assert_eq!(fault_script.times, Some(2))` →
   `Some(Times::Finite(2))`, `assert_eq!(response_script.times, None)`
   unchanged). Constructions with `..Default::default()` need no change.
   Imports are explicit, never glob (new-code style norms): add
   `use crate::document::Times;` to `http_partner_test.rs` and
   `use camel_integration_test::document::Times;` to
   `tests/http_client_lane_test.rs`.

**Tests:** (executable spec — existing suite is the regression contract)
- `times_zero_is_load_error` (exists): unchanged YAML → still fails load
  naming entry key + `times`.
- `times_over_u32_max_is_load_error` (exists): `times: 4294967296` → still
  fails load naming entry key + `times` + range `1-4294967295`.
- `times_delay_fault_parse` (exists): `times: 2` → `Some(Times::Finite(2))`.
- `times_two_serves_two_then_falls_through` (exists,
  `src/http_partner_test.rs`): unchanged behavior — two 201s then the
  fallback 200.
- command: `cargo test -p camel-integration-test --features http`
- expected before this task: existing suite green (this task changes types,
  not behavior).

**Acceptance:**
- `cargo check -p camel-integration-test --features http` exits 0
- `cargo test -p camel-integration-test --features http` passes (no new
  failures vs baseline)
- `cargo fmt --check --all` passes

- [x] 1.1

### Task 1.2: Grammar + mapping tests for `times: unbounded`

**Files:**
- `crates/camel-integration-test/src/partner_script.rs` (modified — tests module)

**Steps:**
1. Add test `times_unbounded_parses`: YAML document with one
   `partners:` entry `- times: unbounded` plus `response: {status: 204}` →
   `parse_case` succeeds → `script.times == Some(Times::Unbounded)` and
   `response.status == Some(204)`.
2. Add test `times_bad_scalar_is_load_error`: YAML with
   `- times: unboundedx` + response → `parse_case` errors → rendered error
   contains the entry key `http://127.0.0.1:0/orders`, the literal `times`,
   and `unboundedx`.
3. Add test `times_string_integer_is_load_error`: YAML with
   `- times: "2"` (quoted string) → `parse_case` errors → rendered error
   contains entry key + `times` (back-compat: a string never parsed as a
   count before).
4. Add mapping test `partner_scripts_maps_times` (put beside the existing
   `#[cfg(feature = "http")] partner_client_body_parity` test, same
   feature gate, using `crate::document::partner_scripts_for`): a
   document that declares a harness send endpoint to
   `http://127.0.0.1:0/orders` (as the `parse_case` fixtures do) with
   one `- times: unbounded` entry carrying `response: {status: 204}` and
   a second entry with no `times` still carrying `response: {status:
   200}` (an entry needs `response` or `fault` to load) → call
   `partner_scripts_for(&doc, "http://127.0.0.1:0/orders")` →
   mapped `ScriptedResponse[0].times == Times::Unbounded`,
   `ScriptedResponse[1].times == Times::Finite(1)` (absent still maps to
   serve-once).

**Tests:** (executable spec)
- `times_unbounded_parses`: setup = temp YAML document with unbounded
  entry → act = `parse_case` → assert `Some(Times::Unbounded)` + status
  intact.
- `times_bad_scalar_is_load_error`: setup = temp YAML with `times:
  unboundedx` → act = `parse_case` → assert error names key + `times` +
  `unboundedx`.
- `times_string_integer_is_load_error`: setup = temp YAML with
  `times: "2"` → act = `parse_case` → assert error names key + `times`.
- `partner_scripts_maps_times`: setup = temp YAML with harness endpoint
  declared, unbounded + default entries → act =
  `partner_scripts_for(doc, key)` → assert `Unbounded` and `Finite(1)`
  respectively.
- command: `cargo test -p camel-integration-test --features http`
- expected before this task: the four tests do not exist; after: all pass.

**Acceptance:**
- The four new tests pass under
  `cargo test -p camel-integration-test --features http`
- `cargo fmt --check --all` passes
- Imports in the tests module are explicit: add `use super::Times;`
  beside the existing `use super::PartnerFault;` (:200)

- [x] 1.2

### Task 1.3: Runtime serve tests for unbounded entries

**Files:**
- `crates/camel-integration-test/src/http_partner_test.rs` (modified — new tests)

**Steps:**
1. Add test `unbounded_entry_serves_every_matching_request`: partner with
   one `ScriptedResponse { times: Times::Unbounded, status: 204, ..
   Default::default() }` → issue five `raw_request` calls → all five
   responses start `HTTP/1.1 204` (204 carries no body on the wire —
   hyper strips it — so no body assertion here), recorder holds five
   requests (proves the entry is never consumed: a consumed entry would
   serve the unmatched 500).
2. Add test `unbounded_after_spent_finite_keeps_serving`: partner with
   `[{ times: Times::Finite(1), status: 201, body: b"first" }, { times:
   Times::Unbounded, status: 200, body: b"rest" }]` → three `raw_request`
   calls → first observes 201/`first`, second and third observe
   200/`rest` (distinct status AND body prove which entry served; the
   unbounded entry keeps serving after the finite entry is spent —
   positional non-consuming service).
3. Add test `unbounded_fault_faults_every_matching_request`: partner with
   `[{ times: Times::Unbounded, fault: Some(PartnerFault::Close) }, {
   Default::default() status-200 fallback }]` → three `raw_request`
   calls → per round use the existing
   `fault_with_times_faults_twice_then_spends` pattern:
   `if let Ok(bytes) = raw_request(..).await {
   assert!(!bytes.starts_with(b"HTTP/")) }` — a server close yields
   `Ok` with zero/partial bytes, never an HTTP status line — then assert
   `recorder.recorded_requests().len() == 3` and that no round ever
   observed the fallback's 200 (this pins the delta's normative sentence
   that the unbounded rule applies to `fault: close` entries too).
4. Keep `times_two_serves_two_then_falls_through` untouched and green.
   The delta's shadowing sentence ("an entry covered by an earlier
   unbounded entry is never served") is pinned directly by
   `unbounded_fault_faults_every_matching_request` (its matcher-less 200
   fallback sits behind an always-open unbounded entry and never serves);
   `unbounded_after_spent_finite_keeps_serving` pins first-match
   fallthrough. No dedicated shadowing test beyond test 3.

**Tests:** (executable spec)
- `unbounded_entry_serves_every_matching_request`: setup = partner bound
  with one unbounded scripted 204 → act = five raw HTTP requests → assert
  five 204 responses and five recorded requests.
- `unbounded_after_spent_finite_keeps_serving`: setup = partner bound
  with finite-1 201 then unbounded 200/`rest` entries → act = three raw
  HTTP requests → assert 201, 200, 200 sequence with bodies `first`,
  `rest`, `rest`.
- `unbounded_fault_faults_every_matching_request`: setup = partner bound
  with unbounded close-fault then a 200 fallback → act = three raw HTTP
  requests → assert each round yields `Ok` bytes not starting `HTTP/`
  (close, not a status), three recorded requests, fallback never serves.
- command: `cargo test -p camel-integration-test --features http`
- expected before this task: the three tests do not exist; after: all pass.

**Acceptance:**
- The three new tests pass; the pre-existing `times` tests stay green
- `cargo fmt --check --all` passes

- [x] 1.3

### Task 1.4: Docs — README partners section + XPath no-regex note

**Files:**
- `crates/camel-integration-test/README.md` (modified)
- `crates/languages/camel-language-xpath/CONTEXT.md` (modified — one sentence)

**Steps:**
1. `crates/camel-integration-test/README.md`, `## partners:` section
   (~:83-91): after the existing `times` sentences, add: "An entry may
   also declare `times: unbounded`. An unbounded entry serves every
   matching request and is never spent; it keeps serving after other
   entries are spent. An entry placed last can serve as a fallback with
   full response semantics. Any other `times` value that is not a
   positive integer is a load error." Keep the existing sentences about
   default 1 and spent entries unchanged.
2. Same file, example block (~:99-103): extend the YAML example with one
   `- times: unbounded` entry (keep the existing `times: 2` entry
   demonstrating the finite form).
3. `crates/languages/camel-language-xpath/CONTEXT.md`, the
   `sxd_xpath::Context` bullet (:27): append exactly the sentence blessed
   in design.md: "XPath 1.0 has no regular-expression functions:
   `matches` and `replace` arrive with XPath 2.0 and 3.0, and `sxd-xpath`
   implements 1.0 by design; route logic that needs regex must apply it
   outside the XPath expression, for example in a script-language step on
   the extracted value; scenario validation can use the `regex`
   expectation (`camel_matchers::Expectation::Regex`)."
4. Do NOT touch `docs/**` (write-guarded). The mirroring items for
   `docs/src/languages/xpath.md` and `docs/src/testing/scenario-documents.md`
   are already recorded in design.md for the master.

**Tests:** (docs-only task — verification is textual)
- command: `grep -c 'times: unbounded' crates/camel-integration-test/README.md`
- expected: >= 1
- command: `grep -c 'sxd-xpath' crates/languages/camel-language-xpath/CONTEXT.md`
- expected: >= 1 (the new sentence names it)

**Acceptance:**
- Both greps hit; no `docs/**` file modified
  (`git diff --name-only | grep -c '^docs/'` = 0)

- [x] 1.4

### Task 1.5: Lane verification + gate sweep

**Files:** none (verification only)

**Steps:**
1. Record before/after test counts: run
   `cargo test -p camel-integration-test` and
   `cargo test -p camel-integration-test --features http` (the lane row is
   the default-feature run; record both result lines).
2. Run `cargo test -p camel-language-xpath` (its lane triggers because its
   CONTEXT.md changed).
3. Run clippy three ways: `cargo clippy -p camel-integration-test
   --all-targets -- -D warnings`, `cargo clippy -p camel-integration-test
   --features http --all-targets -- -D warnings`, and
   `cargo clippy -p camel-integration-test --all-features --all-targets
   -- -D warnings` (the workspace gate runs `--all-features`).
4. Run `cargo fmt --check --all`.
5. Run the xtask lints the change can plausibly move:
   `cargo xtask lint-missing-docs-ratchet` (new public enum + docs edits),
   `cargo xtask lint-non-exhaustive`, `cargo xtask lint-context-citations`
   (CONTEXT.md sentence cites `camel_matchers::Expectation::Regex`).

**Tests:** (executable spec — the commands above ARE the tests)
- command: `cargo test -p camel-integration-test --features http`
- expected: all pass, counts recorded in the park report

**Acceptance:**
- All five command groups exit 0; counts recorded for the park report

- [x] 1.5
