# Tasks: mqtt-completion-reconciliation

## Documentation

### Task T1: Verify and own the MQTT guide reconciliation in `docs/src/components/mqtt.md`

**Files:**
- `docs/src/components/mqtt.md` (modified)

**Steps:**
1. Read `docs/src/components/mqtt.md`, `openspec/changes/mqtt-completion-reconciliation/design.md` section `Probe (verified at main 25f215210)`, and the blessed delta `openspec/changes/mqtt-completion-reconciliation/specs/delivery-completion-semantics/spec.md`.
2. Check every sentence in `docs/src/components/mqtt.md` against the design `Verified code facts` list. Confirm each of these claims is exact:
   - URI parameter rows for `confirmPublish` (default `false`, strict `true`/`false`, QoS 1 PUBACK, QoS 2 PUBCOMP, QoS 0 never waits) and `publishAckTimeoutMs` (default `30000`, must be greater than 0, one deadline over permit acquisition, channel admission, and confirmation).
   - `Invalid qos, ackMode, confirmPublish, or publishAckTimeoutMs values fail endpoint creation with CamelError::Config` matches `crates/components/camel-mqtt/src/uri.rs`.
   - Startup readiness waits for the first CONNACK; a fresh session enqueues SUBSCRIBE first and does not wait for SUBACK; a retained session (`session_present=true`) skips SUBSCRIBE; retryable connection errors leave startup pending; broker URL, TLS configuration setup failure (unreadable CA file or missing `tls` feature), or subscribe failure marks startup failed immediately; TLS handshake errors go through the reconnect policy; exhaustion fails pending startup without revoking readiness already signalled.
   - Consumer reconnect loop is bounded by the effective `NetworkRetryPolicy`; `max_attempts=0` is unlimited only while retries are enabled and `max_attempts_absolute` is unset; `enabled=false` exhausts on the first connection error; exhaustion records `e:mqtt:reconnect-exhaustion`, marks pending startup failed, and returns a `ProcessorError`; a successful CONNACK resets the attempt counter.
   - Producer driver loop retries connection errors without exhaustion; public `MqttProducer::new` takes a final `rt: Arc<dyn RuntimeObservability>` parameter supplied by `MqttEndpoint::create_producer`.
   - Metrics: `camel_component_operations_total{component="mqtt",operation,outcome}` with `publish` and `consume`, `outcome` `success` or `failure`, gated by the effective component switch; an operation outcome is not a broker confirmation; dropped pending Producer future and cancellation-winning Consumer dispatch record no outcome; the `confirmPublish=true` synchronous-validation failure records `publish/failure` before the future is returned; error family `camel_errors_total` with `e:mqtt:publish`/`e:mqtt:consume` is never gated; `e:mqtt:reconnect-exhaustion`; existing `b-prime:mqtt:*` labels remain.
   - The 10-second timeout bounds each connection attempt (transport connect plus MQTT CONNECT/CONNACK handshake) and does not bound startup readiness or the reconnect budget.
3. Fix any sentence that drifts from those verified facts or from the blessed delta. Use `ste-writing` prose rules for any changed sentence. Do not edit any file outside the allowed scope (`openspec/changes/mqtt-completion-reconciliation/**`, `crates/components/camel-mqtt/CONTEXT.md`, `docs/src/components/mqtt.md`).
4. Run the checks in `Tests` and record their exit codes.

**Tests:**
- `openspec_validate_strict`: run `openspec validate mqtt-completion-reconciliation --type change --strict --json` in the worktree → command exits 0 and output has `"valid": true` with `"issues": []`.
- `lint_doc_links`: run `cargo xtask lint-doc-links` in the worktree → exits 0 with `lint-doc-links: OK`.
- `lint_context_citations`: run `cargo xtask lint-context-citations` in the worktree → exits 0 with `lint-context-citations: OK (0 violations)`.
- `lint_metric_labels`: run `cargo xtask lint-metric-labels` in the worktree → exits 0 with `lint-metric-labels: OK (0 violations)`.
- `mdbook_test`: run `cd docs && mdbook test` in the worktree → exits 0 with no failure.
- `guide_fact_check`: scan every factual sentence of `docs/src/components/mqtt.md` against design.md `Verified code facts` → zero unverified or contradicted claims remain.
- `blessed_scenario_evidence`: run read-only evidence checks in the worktree and record outputs for the park report:
  - `for t in producer_records_publish_success_fire_and_forget producer_records_publish_success_confirmed producer_records_publish_failure_on_validation_error producer_records_publish_failure_on_confirmation_timeout producer_switch_off_suppresses_ops_but_keeps_error consumer_records_consume_success_and_failure consumer_records_consume_success_on_noack_dispatch consumer_switch_off_suppresses_ops_but_keeps_error reconnect_exhaustion_fails_loop_and_marks_startup_failed reconnect_exhaustion_after_ready_returns_err readiness_not_signalled_before_connack readiness_signalled_after_connack_and_subscribe; do grep -rq "fn $t" crates/components/camel-mqtt/src && echo "OK $t" || echo "MISSING $t"; done` → 12 `OK` lines, zero `MISSING`. Test RESULTS are captured in T3 from the MQTT lane run as the Rust test harness success line for each named test (a line that starts with `test `, contains the test name, and ends with ` ok`); existence alone is not the blessed scenario proof.
  - `diff -u <(git show 25f215210:crates/components/camel-mqtt/src/config.rs | sed -n '170,171p') <(sed -n '170,171p' crates/components/camel-mqtt/src/config.rs) && diff -u <(git show 25f215210:crates/components/camel-mqtt/src/uri.rs | sed -n '82,97p') <(sed -n '82,97p' crates/components/camel-mqtt/src/uri.rs) && echo DEFAULTS_UNCHANGED_25f215210` → prints `DEFAULTS_UNCHANGED_25f215210` (proves `confirm_publish: false`, `publish_ack_timeout_ms: 30_000`, and the `confirmPublish`/`publishAckTimeoutMs` default parsing match base `25f215210`).
  - `grep -rn "component_metrics" crates/components/camel-jms/src/` → no match (JMS operations-family absence evidence).
  - `grep -n "b-prime:jms:consumer-send" crates/components/camel-jms/src/consumer.rs` → records the error label at line 787.
  - `grep -rniE "pending|confirmed" crates/components/camel-mqtt/src crates/components/camel-rabbitmq/src crates/components/camel-jms/src crates/components/camel-kafka/src | grep -iE "gauge|metric|prom"` → no match (pending/confirmed gauge absence evidence).
  - `grep -n "b-prime:mqtt:pipeline-failed" crates/components/camel-mqtt/src/consumer.rs crates/components/camel-mqtt/src/consumer_completion_tests.rs` → records the literal at `consumer.rs:331` and its assertions in `consumer_completion_tests.rs`.
  - `sed -n '375,384p' crates/components/camel-rabbitmq/tests/publish_roundtrip.rs` → records the existing RabbitMQ one-publish assertion (`recorded_successes(&rt) == 1`, lines 380-384); `sed -n '945,952p' crates/camel-test/tests/component_emission_test.rs` → records the existing Kafka success-presence assertion (`kafka:produce:success`, line 952). Record in the park report that neither proves the exact joint RabbitMQ+Kafka scrape; exact joint-scrape proof is out of scope for this docs-only plan and requires e_opus escalation if needed.
  - `grep -n 'component_metrics.observe("produce"' crates/components/camel-kafka/src/producer.rs; grep -n 'component_metrics.observe("consume"' crates/components/camel-kafka/src/consumer.rs` → records the Kafka produce and consume observation sites.

**Acceptance:**
- `docs/src/components/mqtt.md` states every fact in design.md `Verified code facts` that concerns the MQTT guide, with no drift.
- `openspec validate mqtt-completion-reconciliation --type change --strict --json` exits 0.
- `cargo xtask lint-doc-links` exits 0.
- `cargo xtask lint-context-citations` exits 0.
- `cargo xtask lint-metric-labels` exits 0.
- `cd docs && mdbook test` exits 0.
- `blessed_scenario_evidence` outputs 12 `OK` lines, `DEFAULTS_UNCHANGED_25f215210`, the JMS absence checks, the absent-gauge check, the MQTT `b-prime:mqtt:pipeline-failed` site, the RabbitMQ one-publish and Kafka success-presence excerpts with the joint-scrape gap recorded, and the Kafka produce/consume sites.
- No path outside the allowed scope is modified.

- [x] T1

### Task T2: Verify and own the MQTT crate CONTEXT reconciliation in `crates/components/camel-mqtt/CONTEXT.md`

**Files:**
- `crates/components/camel-mqtt/CONTEXT.md` (modified)

**Steps:**
1. Read `crates/components/camel-mqtt/CONTEXT.md`, `openspec/changes/mqtt-completion-reconciliation/design.md` section `Probe (verified at main 25f215210)`, and the blessed delta `openspec/changes/mqtt-completion-reconciliation/specs/delivery-completion-semantics/spec.md`.
2. Check every sentence in `crates/components/camel-mqtt/CONTEXT.md` against the design `Verified code facts` list. Confirm each of these claims is exact:
   - Connection attempt timeout section: 10-second timeout via `NetworkOptions::set_connection_timeout(10)` in consumer and producer; bounds transport connect plus MQTT CONNECT/CONNACK handshake; does not bound startup readiness or reconnect budget; not configurable per endpoint.
   - Startup readiness and reconnect: explicit startup; `start()` does not mark ready; `mark_ready()` on first CONNACK; fresh session enqueues SUBSCRIBE first without SUBACK wait; retained session (`session_present=true`) skips SUBSCRIBE; retryable connection errors leave startup pending; TLS handshake errors go through the reconnect policy; broker URL, TLS configuration setup failure, or subscribe failure calls `mark_failed()` immediately; exhaustion calls `mark_failed()` and fails pending startup; exhaustion after readiness returns an error without revoking readiness already sent.
   - Reconnect defaults: `enabled=true`, `max_attempts=10`, `initial_delay_ms=100`, `multiplier=2.0`, `max_delay_ms=30000`, `jitter_factor=0.2`; `max_attempts=0` unlimited only while retries are enabled and `max_attempts_absolute` is unset; `enabled=false` exhausts on first error; cancellation-aware retry delay; CONNACK resets attempt counter; producer driver loop uses the policy delay and retries without exhaustion.
   - Metrics: producer `publish` once per returned publish result and consumer `consume` once per completed dispatch; `success`/`failure`; operation outcome is not a broker confirmation; effective switch from `[observability.metrics]` gates only the operations family; dropped pending future and cancellation-winning dispatch record no outcome; `confirmPublish=true` synchronous validation failure records before the future is returned; `camel_errors_total` labels `e:mqtt:publish`, `e:mqtt:consume`, `e:mqtt:reconnect-exhaustion`; error family is never gated; existing `b-prime:mqtt:*` labels remain.
   - Public API: `MqttProducer::new` public and takes final `rt: Arc<dyn RuntimeObservability>`; `MqttEndpoint::create_producer` supplies the runtime.
   - Example dialogue answers match the same readiness, reconnect, and metrics statements.
3. Fix any sentence that drifts from those verified facts or from the blessed delta. Use `ste-writing` prose rules for any changed sentence. Do not edit any file outside the allowed scope.
4. Run the checks in `Tests` and record their exit codes.

**Tests:**
- `lint_context_citations`: run `cargo xtask lint-context-citations` in the worktree → exits 0 with `lint-context-citations: OK (0 violations)`.
- `lint_doc_links`: run `cargo xtask lint-doc-links` in the worktree → exits 0 with `lint-doc-links: OK`.
- `lint_metric_labels`: run `cargo xtask lint-metric-labels` in the worktree → exits 0 with `lint-metric-labels: OK (0 violations)`.
- `context_fact_check`: scan every factual sentence of `crates/components/camel-mqtt/CONTEXT.md` against design.md `Verified code facts` → zero unverified or contradicted claims remain.
- `openspec_validate_strict`: run `openspec validate mqtt-completion-reconciliation --type change --strict --json` in the worktree → exits 0 with `"valid": true`.
- `mdbook_test`: run `cd docs && mdbook test` in the worktree → exits 0 with no failure.

**Acceptance:**
- `crates/components/camel-mqtt/CONTEXT.md` states every fact in design.md `Verified code facts` that concerns the crate context, with no drift.
- `cargo xtask lint-context-citations` exits 0.
- `cargo xtask lint-doc-links` exits 0.
- `cargo xtask lint-metric-labels` exits 0.
- `openspec validate mqtt-completion-reconciliation --type change --strict --json` exits 0.
- `cd docs && mdbook test` exits 0.
- No path outside the allowed scope is modified.

- [x] T2

### Task T3: Record release-note and rc-3noc9 handoff text in the park report and prove scope

**Files:**
- `/home/kenny/dev/rust-camel/.opencode/fleet/inbox/mqtt-completion-reconciliation-parked.json` (modified; park report, not committed)
- `openspec/changes/mqtt-completion-reconciliation/tasks.md` (modified; checkbox only)

**Steps:**
1. Confirm the branch contains no committed release-note file: run `git diff --name-only 25f215210..HEAD` and check that no path is a release-note or changelog file.
2. Put the handoff text in the park report JSON using the exact field strings defined in the `handoff_fields_present` code block below:
   - `release_note_rc3_or_later` MUST contain ONLY what ships in `25f215210` (the breaking `MqttProducer::new` parameter and shipped runtime metrics/readiness/reconnect behavior; no docs/spec reconciliation claim). Its exact string is `expected_rc3` in the `handoff_fields_present` code block.
   - `reconciliation_release_note` MUST be the separate rc.4/final docs/spec reconciliation handoff. Its exact string is `expected_recon` in the `handoff_fields_present` code block.
   - `rc_3noc9_append_note` MUST state that acceptance tests MUST NOT assert MQTT metric absence, with emitted labels. Its exact string is `expected_note` in the `handoff_fields_present` code block.
   - `reconciliation_target` MUST be exactly `rc.4 or final; does not block rc.3`.
3. Run the fail-closed `changed-paths-allowlist` check and paste its full output into the park report. The check sets `set -e` so any Git failure aborts before the proof: `set -e; base=$(git merge-base HEAD main); d1=$(git diff --name-only --no-renames "$base"); d2=$(git diff --name-only --no-renames); u=$(git ls-files --others --exclude-standard); paths=$(printf '%s\n%s\n%s\n' "$d1" "$d2" "$u" | sed '/^$/d' | sort -u); printf '%s\n' "$paths"; bad=0; while IFS= read -r p; do case "$p" in openspec/changes/mqtt-completion-reconciliation/*|crates/components/camel-mqtt/CONTEXT.md|docs/src/components/mqtt.md) ;; *) echo "FORBIDDEN: $p"; bad=1 ;; esac; done <<< "$paths"; test "$bad" -eq 0` → prints every path and exits 0 with no `FORBIDDEN` line; a Git failure exits nonzero before the test.
4. Run the fail-closed no-Rust check (`set -e` makes a Git failure abort): `set -e; out=$(git diff --name-only 25f215210..HEAD); set +e; matches=$(printf '%s\n' "$out" | grep -E '\.rs$|Cargo\.|^scripts/'); rc=$?; set -e; if [ "$rc" -gt 1 ]; then exit "$rc"; fi; count=$(printf '%s\n' "$matches" | sed '/^$/d' | wc -l); echo "$count"; test "$count" -eq 0` → prints `0` and exits 0; grep exit 1 (no match) is accepted, grep exit greater than 1 fails. Record that Rust/cargo gates are N/A for the STAGE 4 gate table because committed paths match none of `*.rs`, `Cargo.*`, or `scripts/**`.
5. Run `openspec validate mqtt-completion-reconciliation --type change --strict --json`, `cargo xtask lint-metric-labels`, and `bash scripts/gates-local.sh` in the worktree with default skips. Let the `camel-component-mqtt` lane run; do not pass `GATES_SKIP`. Run `cargo test -p camel-component-mqtt` in the worktree and capture the Rust test harness success line (starts with `test `, contains the test name, ends with ` ok`) for each of the 12 named MQTT tests (`producer_records_publish_success_fire_and_forget`, `producer_records_publish_success_confirmed`, `producer_records_publish_failure_on_validation_error`, `producer_records_publish_failure_on_confirmation_timeout`, `producer_switch_off_suppresses_ops_but_keeps_error`, `consumer_records_consume_success_and_failure`, `consumer_records_consume_success_on_noack_dispatch`, `consumer_switch_off_suppresses_ops_but_keeps_error`, `reconnect_exhaustion_fails_loop_and_marks_startup_failed`, `reconnect_exhaustion_after_ready_returns_err`, `readiness_not_signalled_before_connack`, `readiness_signalled_after_connack_and_subscribe`). Record every gate row and exit code in the park report, the 12 named test results under `mqtt_lane_named_test_results`, and the actual sweep result and lane result separately from the STAGE 4 N/A Rust-gate enumeration.

**Tests:**
- `allowlist_scope_proof`: run the fail-closed check from Step 3 in the worktree → exits 0; every printed path is under `openspec/changes/mqtt-completion-reconciliation/` or is `crates/components/camel-mqtt/CONTEXT.md` or `docs/src/components/mqtt.md`; no `FORBIDDEN:` line; no `docs/src/components/kafka.md` and no `docs/adr/` path. Exit is nonzero on any Git command failure.
- `no_release_note_file`: run `set -e; out=$(git diff --name-only 25f215210..HEAD); set +e; matched=$(printf '%s\n' "$out" | grep -iE 'release|changelog'); rc=$?; set -e; if [ "$rc" -gt 1 ]; then exit "$rc"; fi; if [ -n "$matched" ]; then echo "UNEXPECTED_RELEASE_FILE"; exit 1; else echo "NO_RELEASE_NOTE_FILE"; fi` → prints `NO_RELEASE_NOTE_FILE` and exits 0; Git failure or grep error >1 fails.
- `no_rust_paths`: run the fail-closed check from Step 4 → prints `0` and exits 0; Git failure or grep error >1 fails.
- `handoff_fields_present`: run the copy-paste command in the `handoff_fields_present` code block below from column 0 in the worktree root → prints `HANDOFF_FIELDS_OK` and exits 0.
- `openspec_validate_strict`: run `openspec validate mqtt-completion-reconciliation --type change --strict --json` → exits 0 with `"valid": true`.
- `lint_metric_labels`: run `cargo xtask lint-metric-labels` in the worktree → exits 0 with `lint-metric-labels: OK (0 violations)`.
- `gates_local`: run `bash scripts/gates-local.sh` in the worktree with default skips → exits 0; zero `FAIL` rows; no unexpected `SKIP` rows (only the registry's configured default-skipped gates may be absent); the `camel-component-mqtt` lane row passes.
- `named_test_results`: run `cargo test -p camel-component-mqtt` in the worktree → exits 0 and the output contains the Rust test harness success line (starts with `test `, contains the test name, ends with ` ok`) for each of the 12 named MQTT tests; the park report field `mqtt_lane_named_test_results` contains all 12 lines verbatim.

`handoff_fields_present` command (copy-paste from column 0):

```bash
python3 - <<'PY'
import json

d = json.load(open('/home/kenny/dev/rust-camel/.opencode/fleet/inbox/mqtt-completion-reconciliation-parked.json'))
expected_rc3 = """MQTT completion slice (already in 25f215210; include in v0.76.0-rc.3 release notes): `MqttProducer::new` is public and takes a final `rt: Arc<dyn RuntimeObservability>` parameter for component metrics emission. The MQTT component emits `camel_component_operations_total{component="mqtt",operation="publish"|"consume",outcome="success"|"failure"}` (gated by the effective per-component switch), forwards failed observations to `camel_errors_total` as `e:mqtt:publish`/`e:mqtt:consume`, and records `e:mqtt:reconnect-exhaustion` when consumer reconnect attempts are exhausted. Route startup readiness waits for the first CONNACK (fresh session enqueues SUBSCRIBE first; retained session skips SUBSCRIBE), and consumer reconnection is bounded by `NetworkRetryPolicy`."""
expected_recon = """MQTT completion reconciliation (docs/spec only; target rc.4 or final): the MQTT guide and crate CONTEXT now separate the 10-second connection-attempt timeout from CONNACK startup readiness and reconnect exhaustion, document the publish/consume operations metrics and `e:mqtt:reconnect-exhaustion`, and name the public `MqttProducer::new` runtime-observability parameter. The canonical `delivery-completion-semantics` observable-signals wording is reconciled accordingly; JMS metric absence remains evidence, not an exemption."""
expected_note = """Note (2026-12-28, rc-amda1): acceptance tests MUST NOT assert MQTT metric absence. After the rc-zklnu MQTT completion slice, camel-component-mqtt emits camel_component_operations_total{component="mqtt",operation="publish"|"consume",outcome="success"|"failure"} gated by the effective per-component switch, forwards failures as e:mqtt:publish/e:mqtt:consume, and records e:mqtt:reconnect-exhaustion on consumer reconnect exhaustion. Assert the emitted MQTT labels and semantics; JMS absence remains evidence, not an exemption."""
assert d['release_note_rc3_or_later'] == expected_rc3
assert d['reconciliation_release_note'] == expected_recon
assert d['rc_3noc9_append_note'] == expected_note
assert d['reconciliation_target'] == 'rc.4 or final; does not block rc.3'
print('HANDOFF_FIELDS_OK')
PY
```

**Acceptance:**
- Park report fields equal the exact strings in the `handoff_fields_present` code block: `release_note_rc3_or_later == expected_rc3` (rc.3 timing in `25f215210`, `MqttProducer::new` final `rt: Arc<dyn RuntimeObservability>`, `camel_component_operations_total` operation/outcome labels, error labels, no docs/spec reconciliation claim), `reconciliation_release_note == expected_recon` (separate rc.4/final docs/spec reconciliation), `rc_3noc9_append_note == expected_note` (acceptance tests MUST NOT assert MQTT metric absence, operation/outcome labels, `e:mqtt:reconnect-exhaustion`), and `reconciliation_target == 'rc.4 or final; does not block rc.3'`.
- No committed release-note file exists.
- The fail-closed allowlist scope proof output is pasted in the park report and exits 0; Git failures cannot pass it.
- `no_rust_paths` prints `0` with exit 0; the STAGE 4 gate table enumerates N/A Rust gates and records the sweep/lane results separately.
- `openspec validate mqtt-completion-reconciliation --type change --strict --json` exits 0.
- `cargo xtask lint-metric-labels` exits 0.
- `bash scripts/gates-local.sh` exits 0 with the `camel-component-mqtt` lane passing and only the registry's configured default skips.
- `cargo test -p camel-component-mqtt` exits 0 and the park report captures all 12 named MQTT test `ok` results under `mqtt_lane_named_test_results`.

- [x] T3
