# Tasks: feedback-docs-truth

Five docs tasks, one per bd item (rc-1cxuw, rc-6et85, rc-zuiv0, rc-6o4ad,
rc-s60x6) plus a verification task. All edits are in `docs/src/**`; verified
code evidence for each claim lives in `design.md` §Approach. Nonblocking
blessed notes folded in: loss-window phrasing is "not recoverable through
MQTT redelivery"; seda.md's reply-channel rule is aligned so `InOut` +
`Never` does not read as waiting.

Sequencing and anchors: Task 1.2 MUST run after Task 1.1 lands (they share
`error-handling.md` and `simple.md`; the Simple paragraphs are two lines
apart). Line-number anchors in steps are approximate where Markdown wraps —
the quoted sentence/heading content is the authoritative anchor.

## Docs

### Task 1.1: Business errors note (rc-1cxuw)

**Files:**
- `docs/src/concepts/error-handling.md` (modified)
- `docs/src/languages/simple.md` (modified)

**Steps:**
1. In `docs/src/concepts/error-handling.md`, add one row to the "Error model"
   variant table after the `CircuitOpen` row: `| `Business { .. }` | A route
   raised a business fault (the `throw` step; see [ADR-0097](../adr/0097-business-error-envelope.md)). |`
   — the variant exists at `crates/camel-api/src/error.rs:452-459` with
   `code`, `kind`, `message`, `data` fields.
2. In the same file, insert a new `## Business errors` section between
   "## Error disposition" (ends line 68) and "## Divergence from Apache
   Camel" (starts line 70). Content, matching the page's declarative voice:
   the `throw` step raises `CamelError::Business`; the error handler
   classifies it with `is_business` and never redelivers it — clause-level
   and route-level `retry` blocks produce zero redeliveries, the step runs
   once, and no `CamelRedelivered` header is set. The matched disposition
   still applies: a clause-level `handled_by` still delegates; the clause's
   inline `steps` run for `Handled`/`Continued` dispositions and are skipped
   by `Propagate`; `steps` and `handled_by` are mutually exclusive on one
   clause. Cite `openspec/specs/error-handler/spec.md` ("business error
   observability and failure policy" requirement) and
   [ADR-0097](../adr/0097-business-error-envelope.md) as the intent sources;
   state this is intentional, not a defect. Cross-reference Simple lookups
   (`exception.kind` renders `business`; `exception.code` and
   `exception.business_kind` carry the payload) to
   [Simple](../languages/simple.md).
3. In `docs/src/languages/simple.md`, append one sentence to the paragraph at
   line 99 (the one describing `exception.kind`, `exception.code`,
   `exception.business_kind`, `exception.data.<path>`): the `throw` step
   raises `CamelError::Business`, so after it fires `exception.kind` renders
   `business` and the code/kind lookups carry the thrown values; a business
   error gets zero redeliveries from declarative retry and stays visible to
   `on_exceptions` clauses and `handled_by` delegates, which still run.

**Tests:**
- `error-handling-business-note`: setup — blessed evidence
  `crates/camel-processor/src/error_handler.rs:389-396` (immediate `RetryOutcome::Exhausted`
  for `is_business`), `:569-577` (`Propagate` skips `on_steps`),
  `crates/camel-dsl/src/compile.rs:2945-2950` (`OnExceptionStepsHandledByConflict`);
  action — read the new "Business errors" section and the new table row;
  assert — every behavioral claim in the section matches those sources, the
  section sits between the two named headings, and the words "zero
  redeliveries" appear (not "zero attempts").
- `simple-throw-note`: setup — `docs/src/languages/simple.md:95-99`;
  action — read the appended sentence; assert — it names
  `CamelError::Business`, zero redeliveries, and `on_exceptions`/`handled_by`
  visibility, and does not claim `Propagate` runs the clause's `steps`.

**Acceptance:**
- `grep -c 'Business { .. }' docs/src/concepts/error-handling.md` returns ≥ 1.
- `grep -n '## Business errors' docs/src/concepts/error-handling.md` finds the
  new section between the "## Error disposition" heading and the
  "## Divergence from Apache Camel" heading (heading anchors, not line
  numbers).
- `rg 'zero attempts|TODO|TBD|fill in' docs/src/concepts/error-handling.md docs/src/languages/simple.md` — zero hits.
- `cd docs && mdbook test` still passes (Task 1.6 runs the full suite; the
  local check here is on the touched pages).

- [x] 1.1

### Task 1.2: Typed HTTP failures (rc-6et85)

**Files:**
- `docs/src/concepts/error-handling.md` (modified)
- `docs/src/languages/simple.md` (modified)

Run AFTER Task 1.1 lands (shared files).

**Steps:**
1. In `docs/src/concepts/error-handling.md`, add a short paragraph directly
   under the "Error model" variant table (after the `#[non_exhaustive]`
   paragraph): HTTP producer failures are typed — with
   `throwExceptionOnFailure=true` (the default) and a status outside
   `okStatusCodeRange` (default `200-299`), the camel-http producer raises
   `CamelError::HttpOperationFailed` carrying `method`, `url`, `status_code`,
   `status_text`, and `response_body`. Recording the error sets the
   `CamelHttpResponseCode` header (numeric) and the `CamelHttpResponseText`
   header (string status text), so error handling reads the typed value —
   never parse the status from the error message. Cross-reference
   [Exchange and Message](exchange-message.md) for the header contract.
2. In `docs/src/concepts/error-handling.md`, extend the "Catch-all clause (kind: "*")" section (after
   its YAML example, around line 252) with a 4xx-vs-5xx example: a route
   whose clause matches `kind: "HttpOperationFailed"` with `handled_by:
   "direct:classify"`, plus the `classify` route whose `steps` hold a
   `choice` branching on the numeric header —
   `- simple: "${header.CamelHttpResponseCode} >= 400 && ${header.CamelHttpResponseCode} < 500"`
   sets a `fault-class: client-fault` header, `- simple: "${header.CamelHttpResponseCode} >= 500 && ${header.CamelHttpResponseCode} < 600"`
   sets `fault-class: server-fault` (the upper bound keeps 600+ out of the
   5xx branch). The `choice` lives inside the delegated
   route's `steps`, never beside `handled_by` in the same clause. Model the
   YAML on the existing `catch-all` example in that section (same
   `error_handler` / `routes` shape).
3. In `docs/src/languages/simple.md`, append two sentences to the paragraph
   at line 97 (the one whose example renders the full
   `HttpOperationFailed: HTTP GET http://svc/api failed: 500 Internal Server Error`
   display string): the
   status is typed — the error carries `status_code` and `status_text`, and
   the exchange headers `CamelHttpResponseCode` (numeric) and
   `CamelHttpResponseText` (string) expose them to expressions such as
   `${header.CamelHttpResponseCode} == 404`; branch on those instead of
   parsing the rendered message.

**Tests:**
- `error-handling-typed-http`: setup — blessed evidence
  `crates/camel-api/src/error.rs:343-352` (variant fields),
  `crates/components/camel-http/src/lib.rs:3677-3702` (raise condition),
  `crates/camel-api/src/exchange.rs:256-268` (numeric code header, string
  text header); action — read the new paragraph and example; assert — every
  claim matches, the example's `choice` is inside the `classify` route's
  `steps`, and no sentence suggests a `kind`+status matcher on
  `on_exceptions`.
- `simple-typed-status`: setup — `docs/src/languages/simple.md:97`; action —
  read the appended sentences; assert — `CamelHttpResponseCode` is called
  numeric, `CamelHttpResponseText` string, and the reader is told not to
  parse the message.

**Acceptance:**
- `grep -c 'CamelHttpResponseText' docs/src/concepts/error-handling.md docs/src/languages/simple.md` returns ≥ 1 each (zero pre-existence, unlike `CamelHttpResponseCode` which the catch-all section already names).
- No-parsing guidance present on both pages: the new typed-HTTP prose in
  `error-handling.md` and the appended `simple.md` sentences each contain
  "never parse the status from the error message" or "instead of parsing".
  (`rg 'parse'` over the whole files is NOT the check — the pages carry
  legitimate grammar-parsing prose at `simple.md:51,57,61,69,79` and
  `error-handling.md:415`.)
- Extracted-YAML truth table: pull the added `choice` YAML from
  `error-handling.md` into a scratch file and assert, per predicate string,
  the classification — 404 matches only the 4xx branch → `client-fault`;
  500 matches only the bounded 5xx branch → `server-fault`; 600 matches
  neither branch (no classification). Executable as a grep+case script over
  the extracted block (mdbook test does not validate YAML; the two
  `simple:` predicate strings must appear verbatim with the `< 600` bound).
- `rg 'TODO|TBD|fill in' docs/src/concepts/error-handling.md docs/src/languages/simple.md` — zero hits.

- [x] 1.2

### Task 1.3: Retry inheritance contradiction (rc-zuiv0)

**Files:**
- `docs/src/yaml-dsl/route-level-config.md` (modified)

**Steps:**
1. Replace the second sentence of the paragraph at lines 43-45 — "With no
   `retry` block, the step runs once and then delegates; no
   `CamelRedelivered` header is set." — with: "A clause without its own
   `retry` block inherits the route-level `retry` block entirely (no
   field-wise merge). With no `retry` block in the clause and no
   route-level `retry` block, the step runs once and then delegates; no
   `CamelRedelivered` header is set." This matches
   `crates/camel-dsl/src/compile.rs:1086-1090` (`clause.retry.as_ref().or(def.retry.as_ref())`,
   override-in-full, no merge) and the already-correct wording in
   `docs/src/concepts/error-handling.md:192-195` (that file's sentence stays
   unchanged).
2. In the same file's Redelivery policy table, change the `max_attempts` row
   description from "Max retry attempts" to "Max retry attempts (must be
   greater than 0; a value of 0 fails validation)" — matching
   `crates/camel-dsl/src/compile.rs:2964-2968` ("redelivery max_attempts must be
   > 0").

**Tests:**
- `retry-inheritance-alignment`: setup — `compile.rs:1086-1090` and
  `error-handling.md:192-195` are the ground truth; action — diff the new
  route-level-config.md sentence against both; assert — no contradiction
  remains: an omitting clause inherits the route-level `retry` entirely, and
  "runs once" now requires BOTH the clause and the route to omit `retry`.
- `max-attempts-constraint`: setup — `compile.rs:2964-2968` rejects
  `max_attempts == 0`; action — read the `max_attempts` table row; assert —
  the row states the `> 0` requirement and that 0 fails validation.

**Acceptance:**
- `grep -n 'no field-wise merge' docs/src/yaml-dsl/route-level-config.md` — 1 hit.
- `grep -n 'must be greater than 0' docs/src/yaml-dsl/route-level-config.md` — 1 hit.
- `rg 'With no `retry` block, the step runs once' docs/src/yaml-dsl/route-level-config.md` — zero hits (the contradicting sentence is gone).
- `grep -n 'With no `retry` block in the clause and no route-level `retry` block' docs/src/yaml-dsl/route-level-config.md` — 1 hit (the corrected sentence is verbatim).
- The task's diff touches `docs/src/yaml-dsl/route-level-config.md` only (its
  Files list; no error-handling.md hunk — the 192-195 sentence stays as
  blessed; its line numbers may have drifted from Tasks 1.1/1.2 appends, the
  content anchor "When the route declares a `retry` block, a clause without
  its own inherits it" is the ground truth).

- [x] 1.3

### Task 1.4: seda/mqtt handoff + queue depth (rc-6o4ad)

**Files:**
- `docs/src/components/mqtt.md` (modified)
- `docs/src/components/seda.md` (modified)

**Steps:**
1. In `docs/src/components/mqtt.md`, extend the manual-ack paragraph at line
   74 (the one starting "Manual ack with QoS 1 or 2 requires
   `cleanSession=false`."): after its last sentence, add the handoff warning
   in the page's existing voice — with `ackMode=manual`, the consumer
   completes the route pipeline first and then queues the acknowledgement:
   `PUBACK` for received QoS 1, `PUBREC` for received QoS 2. The
   acknowledgement follows MQTT-route success, not downstream completion.
   If the route hands the exchange to `seda:` with the default
   `waitForTaskToComplete=IfReplyExpected` and an InOnly pattern, the
   producer returns at enqueue, so the broker can accept the
   acknowledgement before the downstream route has processed the exchange;
   a downstream failure or loss of queued work after acceptance is not
   recoverable through MQTT redelivery. To acknowledge only after the
   downstream work completes, send InOut (`waitForTaskToComplete=IfReplyExpected`
   with `exchangePattern=InOut`) or use `waitForTaskToComplete=Always` on
   the seda endpoint (Single mode — fanout rejects reply-waiting
   configurations). Per the blessed proposal wording, the
   warning lands in this manual-ack paragraph; the `ackMode` table row at
   line 58 keeps its short description.
2. In `docs/src/components/seda.md`, replace the sentence in the Modes
   section (line 106) — "Fanout rejects reply-waiting modes because one
   request has no single valid reply. The combination `multipleConsumers=true`
   with `waitForTaskToComplete=Never` is the only legal configuration." —
   with: "Fanout rejects configurations that actually wait for a reply,
   because one request has no single valid reply: `Always`, or
   `IfReplyExpected` with `exchangePattern=InOut`, is rejected on the
   producer call. `IfReplyExpected` with `InOnly` does not wait and is
   allowed." This matches `crates/components/camel-component-seda/src/lib.rs:1364,1396-1409`
   (the conflict triggers on `should_wait` inside the producer's `call()`,
   not at endpoint creation).
3. In the same file's Producer section, extend the bullet list at lines
   94-96 (`Never`/`IfReplyExpected`/`Always`) so the reply-channel rule is
   explicit: the producer waits only when a reply channel is attached —
   `Always` attaches one and waits even for an InOnly producer;
   `IfReplyExpected` attaches one for `InOut` and none for `InOnly`;
   `Never` attaches none, so `InOut` with `Never` returns at enqueue without
   waiting. Align with the Consumer section
   sentence at line 84 ("Each forwarder awaits `send_and_wait` for `InOut`
   and `waitForTaskToComplete=Always` exchanges") by rewording it to "Each
   forwarder awaits `send_and_wait` only when the exchange carries a reply
   channel — `waitForTaskToComplete=Always`, or `IfReplyExpected` with
   `exchangePattern=InOut`" so `InOut` + `Never` cannot read as waiting.
4. In the same file, add a new `## Queue depth and manual-ack handoff`
   section after "## Modes" (before "## SEDA vs Direct"), with three short
   paragraphs in the page's voice:
   a. Async handoff: an InOnly producer returns at enqueue; with
      `waitForTaskToComplete=IfReplyExpected` (the default) only `InOut`
      waits, while `Always` waits even for InOnly. When a
      manual-acknowledgement consumer (for example
      camel-mqtt `ackMode=manual`) hands off to seda, the broker
      acknowledgement can be accepted before the downstream route processes
      the exchange — downstream failure or loss of queued work after
      acceptance is not recoverable through MQTT redelivery. Use
      `waitForTaskToComplete=Always`, or `IfReplyExpected` with
      `exchangePattern=InOut` (Single mode), to hold the acknowledgement
      until the downstream result.
   b. `size` bounds the channel: the bounded queue is the mpsc channel —
      each subscriber's channel in Fanout. Once a forwarder dequeues an
      envelope it is no longer inside the channel, so queued plus
      already-dequeued work can exceed `size`.
   c. Gauge semantics: `camel_queue_depth{queue="seda:<name>"}` counts one
      envelope in Single mode, or one copy per fanout subscriber, from
      producer send until forwarding ends. In reply-waiting Single mode the
      envelope stays counted while the forwarder awaits the downstream
      result, so the gauge is not a measure of downstream queue depth.
      Sampled every 250 ms.
5. Cross-link: in the new seda section, link back to
   [MQTT](mqtt.md) for the manual-ack rule; in mqtt.md's warning, link to
   [SEDA](seda.md) for the full semantics. Use the pages' existing
   relative-link style.

**Tests:**
- `mqtt-handoff-warning`: setup — blessed evidence
  `crates/components/camel-mqtt/src/consumer.rs:280-294` (`client.ack` after
  route `send_and_wait`), the vendored dependency at
  `~/.cargo/registry/src/index.crates.io-*/rumqttc-v4-next-0.34.0/src/client.rs:1108-1112,1636-1643`
  (`prepare_ack` maps QoS 1 → `PubAck`, QoS 2 → `PubRec`; registry checkout,
  not repo-relative),
  `crates/components/camel-component-seda/src/lib.rs:178,299,1397-1402`
  (default `IfReplyExpected`; InOnly does not wait); action — read the
  extended paragraph; assert — the warning states ack-after-MQTT-route-success,
  the PUBACK/PUBREC split, the timing window ("can be accepted before
  downstream completion"), "not recoverable through MQTT redelivery", and
  the Single-mode-only remedies.
- `seda-fanout-correction`: setup — `crates/components/camel-component-seda/src/lib.rs:1364,1396-1409`
  (`should_wait` triggers the rejection inside the producer's `call()`);
  action — read the Modes paragraph; assert —
  "only `Never`" is gone, `Always` and `IfReplyExpected`+`InOut` are named
  as rejected on the producer call, `IfReplyExpected`+`InOnly` is named as
  allowed.
- `seda-gauge-semantics`: setup —
  `crates/components/camel-component-seda/src/lib.rs:440-448,560-577,1079-1112`
  (counter spans send-until-forwarded, per subscriber in fanout; dequeued
  work held by DepthGuard while forwarding),
  `lib.rs:1109-1112,1303-1308`
  (DepthGuard held through the reply wait), `lib.rs:58` (250 ms sampler);
  action — read the new section; assert — all three paragraphs match those
  sources and no sentence claims the gauge measures downstream queue depth.

**Acceptance:**
- `grep -n 'PUBACK' docs/src/components/mqtt.md` — ≥ 1 hit mentioning QoS 1;
  `grep -n 'PUBREC' docs/src/components/mqtt.md` — ≥ 1 hit mentioning QoS 2.
- `grep -n 'only legal configuration' docs/src/components/seda.md` — zero hits.
- `grep -n 'not a measure of downstream queue depth' docs/src/components/seda.md` — 1 hit.
- `grep -n 'not recoverable through MQTT redelivery' docs/src/components/mqtt.md docs/src/components/seda.md` — ≥ 1 hit.
- `rg 'TODO|TBD|fill in' docs/src/components/mqtt.md docs/src/components/seda.md` — zero hits.

- [x] 1.4

### Task 1.5: sequential semantics (rc-s60x6)

**Files:**
- `docs/src/components/direct.md` (modified)
- `docs/src/yaml-dsl/route-structure.md` (modified)

**Steps:**
1. In `docs/src/yaml-dsl/route-structure.md`, change the `sequential` row of
   the Route fields table (line 33) description from "Process exchanges one
   at a time" to "Explicitly serialize exchanges. `false` means not
   explicitly serialized — the consumer keeps its own default, which for
   Direct is sequential unless `concurrent` is set". Keep the row's other
   cells unchanged.
2. In the same file, extend the paragraph at lines 41-45 (the one starting
   "`auto_startup: false` registers the route but does not start its
   consumer." — it also explains `concurrent`) with one sentence:
   "`sequential: true` cannot combine with `concurrent` (a load error);
   `sequential: false` with `concurrent: <n>` selects concurrency, and
   leaving both unset keeps the consumer default." (Verified at
   `crates/camel-dsl/src/yaml.rs:513-528`: only `sequential: true` +
   `concurrent.is_some()` is rejected.)
3. In `docs/src/components/direct.md`, extend the paragraph at line 101 (the
   one starting "Sequential is the default consumer model.") with one
   clarifying sentence scoped to Direct: "`sequential: false` (the field
   default) does not mean concurrent — it leaves the consumer default
   unchanged, and Direct's default is sequential; parallel processing
   requires `concurrent: <max>`." Keep the claim scoped to Direct (SEDA
   reports `ConcurrencyModel::Concurrent`, so the sentence must not imply
   every component defaults sequential).

**Tests:**
- `route-structure-row`: setup — `crates/camel-dsl/src/yaml.rs:513-528`
  (only `sequential: true` + `concurrent` is rejected; `false` + `concurrent`
  selects concurrency; both unset lowers to `None`),
  `direct.md:97-101`,
  `crates/components/camel-component-seda/src/lib.rs:1266-1269` (SEDA
  reports Concurrent); action — read the changed row and the new sentence;
  assert — the row distinguishes "not explicitly serialized" from
  concurrent, names Direct's sequential default, and the added sentence
  states the `sequential: true`-only conflict and the consumer-default
  rule.
- `direct-scoping`: setup — same sources; action — read the extended
  direct.md paragraph; assert — the sentence is scoped to Direct and never
  claims all consumers default sequential.

**Acceptance:**
- `grep -c 'not explicitly serialized' docs/src/yaml-dsl/route-structure.md` — ≥ 1 hit.
- `grep -c 'does not mean concurrent' docs/src/components/direct.md` — ≥ 1 hit.
- `grep -n 'Process exchanges one at a time' docs/src/yaml-dsl/route-structure.md` — zero hits on the `sequential` row (the phrase may survive nowhere else in the file).
- `rg 'TODO|TBD|fill in' docs/src/yaml-dsl/route-structure.md docs/src/components/direct.md` — zero hits.

- [x] 1.5

### Task 1.6: mdbook verification sweep (all tasks)

**Files:**
- none (verification only; fixes loop back into Tasks 1.1-1.5)

**Steps:**
1. Run `cd docs && mdbook test` from the worktree root; fix any failing doc
   test or link that Tasks 1.1-1.5 introduced (edits stay inside the seven
   files above).
2. Run `cargo xtask lint-doc-links`; fix any broken link the tasks
   introduced (relative-link style per each page).
3. Re-run `openspec validate feedback-docs-truth --type change --json` and
   confirm it still passes with `skip_specs: true`.

**Tests:**
- `mdbook-test-suite`: setup — Tasks 1.1-1.5 edits present in `docs/src/**`;
  action — `cd docs && mdbook test`; assert — exit 0, no new failures vs the
  pre-change baseline.
- `lint-doc-links`: setup — same; action — `cargo xtask lint-doc-links`;
  assert — exit 0.

**Acceptance:**
- `cd docs && mdbook test` exits 0.
- `cargo xtask lint-doc-links` exits 0.
- `openspec validate feedback-docs-truth --type change --json` reports
  `passed: 1`.

- [x] 1.6
