## MODIFIED Requirements

### Requirement: Observable signals contract

The contract SHALL name only signals the components emit today. RabbitMQ,
Kafka, and MQTT SHALL emit
`camel_component_operations_total{component,operation,outcome}` gated by the
effective per-component switch
(`enabled && component_overrides.get(component).unwrap_or(components)` resolved
from `[observability.metrics]`): RabbitMQ at `operation="publish"` and
`operation="consume"`, Kafka at `operation="produce"` and `operation="consume"`,
and MQTT at `operation="publish"` and `operation="consume"`. MQTT SHALL record
one `publish` outcome per returned producer publish result and one `consume`
outcome per completed consumer dispatch, with `outcome="success"` or
`outcome="failure"`. A dropped producer future and a cancelled dispatch SHALL
record no outcome, except that a confirmed publish (`confirmPublish=true`)
whose synchronous validation fails records `publish/failure` and
`e:mqtt:publish` before the future is returned; dropping that future does not
undo the observation. A failed MQTT observation SHALL also increment the error
family with `e:mqtt:publish` or `e:mqtt:consume`. MQTT SHALL record
`e:mqtt:reconnect-exhaustion` when the consumer reconnect policy is exhausted.
Kafka auto mode SHALL observe one
`consume` outcome per dispatched message on the combined route and
commit-request result (a route `Ok` with a failed commit request records
`consume/failure`), while manual mode SHALL observe the `consume` outcome on the
`ctx.send` dispatch result. The uniform family canon
(`component-metrics-emission`) still requires JMS to emit the family; JMS's
current absence SHALL be recorded as implementation evidence, not as an
exemption. Error-family labels SHALL remain observable when the component
switch is off. Pending and confirmed gauges SHALL be recorded as absent in all
four components and SHALL NOT be promised by this contract.

#### Scenario: RabbitMQ and Kafka operation outcomes

- **GIVEN** the effective component switch enabled for `rabbitmq` and `kafka`, a RabbitMQ publish completes successfully, and a Kafka produce completes successfully
- **WHEN** metrics are scraped
- **THEN** the scrape contains exactly one `("rabbitmq","publish","success")` and one `("kafka","produce","success")` observation

#### Scenario: MQTT emits operation metrics and JMS absence is evidence not exemption

- **GIVEN** the observable-signals requirement, the named MQTT tests `producer_records_publish_success_fire_and_forget`, `producer_records_publish_success_confirmed`, `producer_records_publish_failure_on_validation_error`, `producer_records_publish_failure_on_confirmation_timeout`, `producer_switch_off_suppresses_ops_but_keeps_error`, `consumer_records_consume_success_and_failure`, `consumer_records_consume_success_on_noack_dispatch`, `consumer_switch_off_suppresses_ops_but_keeps_error`, `reconnect_exhaustion_fails_loop_and_marks_startup_failed`, and `reconnect_exhaustion_after_ready_returns_err`, a source scan of `camel-component-jms` for `component_metrics`, and the JMS consumer error-label site in `crates/components/camel-jms/src/consumer.rs` that records `b-prime:jms:consumer-send`
- **WHEN** the MQTT test results, the JMS source scan results, and the JMS error-label site are checked
- **THEN** the named MQTT tests prove one `("mqtt","publish",outcome)` observation per returned publish result and one `("mqtt","consume",outcome)` observation per completed dispatch, with the component switch gating only the operations family (both switch-off tests keep their error-family entry) and the error-family labels `e:mqtt:publish` on a publish failure, `e:mqtt:consume` on a dispatch failure, and `e:mqtt:reconnect-exhaustion` on reconnect exhaustion (existing `b-prime:mqtt:*` labels remain), while the JMS `component_metrics` scan finds no `camel_component_operations_total` emission and the JMS consumer error-label site records `b-prime:jms:consumer-send`, so JMS absence remains implementation evidence and not an exemption, and the `component-metrics-emission` uniform family canon still applies to JMS

#### Scenario: Error family is not gated

- **GIVEN** an MQTT pipeline failure or a JMS consumer send failure with the component metrics switch off
- **WHEN** the failure is recorded
- **THEN** `b-prime:mqtt:pipeline-failed` or `b-prime:jms:consumer-send` is still recorded and the uniform component operations family is suppressed

#### Scenario: Pending and confirmed metrics are absent

- **GIVEN** the observable-signals requirement and a source scan for pending or confirmed gauges in all four components
- **WHEN** the metrics names are checked
- **THEN** the requirement states that no pending or confirmed metric exists today, names no metric for future use, and no gauge is found

### Requirement: Compatibility notes and no silent default changes

The change SHALL record compatibility differences as explicit notes. It SHALL
NOT change defaults, code, or canonical specs directly. It SHALL record the
Kafka documentation mismatch about auto-commit, the JMS delivery-mode metadata
gap, the unused Kafka DLQ options, and the absent JMS component operation
metrics as follow-up work. The MQTT component operation metrics, readiness, and
reconnect gaps are resolved and are no longer follow-up work.

#### Scenario: MQTT default is unchanged

- **GIVEN** the contract and the change
- **WHEN** the MQTT producer defaults are compared with `crates/components/camel-mqtt/src/config.rs` and `uri.rs` on main
- **THEN** `confirmPublish` remains `false` and `publishAckTimeoutMs` remains `30000`

#### Scenario: Kafka documentation mismatch is recorded not fixed

- **GIVEN** `docs/src/components/kafka.md` on main stating that auto-commit uses an interval
- **WHEN** the named check `changed-paths-allowlist` runs `{ git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only --no-renames; git ls-files --others --exclude-standard; }` in the worktree
- **THEN** every listed path starts with `openspec/changes/mqtt-completion-reconciliation/`, or is `crates/components/camel-mqtt/CONTEXT.md` or `docs/src/components/mqtt.md`, so no path under `docs/src/components/kafka.md` is modified or created, and `design.md` records the follow-up to correct the wording

#### Scenario: Proposed ADR stays outside the change

- **GIVEN** the proposed ADR topic in `design.md`
- **WHEN** the named check `changed-paths-allowlist` runs `{ git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only --no-renames; git ls-files --others --exclude-standard; }` in the worktree
- **THEN** every listed path starts with `openspec/changes/mqtt-completion-reconciliation/`, or is `crates/components/camel-mqtt/CONTEXT.md` or `docs/src/components/mqtt.md`, so no path under `docs/adr/` is created or modified by this change
