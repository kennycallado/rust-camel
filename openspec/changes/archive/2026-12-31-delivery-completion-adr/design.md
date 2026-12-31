# Design: delivery-completion-adr

## Approach

Author `docs/adr/0110-delivery-completion-semantics.md` on the feature branch. Match the metadata and section layout of ADR-0108 and ADR-0109: title, `Date`, `Status`, `Source`, `Amends: none`, `Cross-refs`, optional `Governance mapping`, `Context`, `Decision`, `Consequences`. Add `Alternatives considered` and `What this ADR does not claim` as ADR-0108 does. Record `Status: Proposed (2026-12-31). Flips to Accepted on owner or master merge to main.`

The ADR number 0110 is free. ADR-0109 is the highest existing record. Verify this against `docs/adr/` before writing. The repository has no static ADR index. `scripts/mdbook-adrs.py` injects every `docs/adr/NNNN-*.md` file at build time, so the new file needs no index edit. Do not edit `CONTEXT-MAP.md` or any other ADR.

The ADR is a decision record. `openspec/specs/delivery-completion-semantics/spec.md` is the normative source for every rule, option name, default, and bound. The ADR links that spec and does not copy its text. The ADR carries these sections under `## Decision`:

1. **Five-stage completion vocabulary.** Define S0 accepted or queued, S1 broker-acknowledged or confirmed, S2 delivered or consumed, S3 route-succeeded, and S4 acked or committed. Split S4 into S4-requested and S4-completed. State that evidence and outcome are separate and that a component claims only the stage its protocol observed. Define S3 as a route `Ok` under ADR-0024 (`Completed`, `Stopped`, or a handled error), independent of producer confirmation and consumer settlement. State that a JMS provider send return is not S1 and Kafka `acks=0` is S0. State that a Kafka `commit_async()` return of `Ok(())` proves S4-requested only, not broker settlement, and that a closed channel returns `Err`. A successful `commit()` proves S4-completed.
2. **Per-protocol completion rules (summary).** One short subsection per protocol (MQTT, RabbitMQ, JMS, Kafka) naming the producer success point and the consumer settlement point. Cite the spec requirement names. Do not restate option values that the spec owns.
3. **Uncertainty and duplicates.** Reference the canonical `Failure uncertainty and duplicate contract` requirement. State the three classifications (not delivered, confirmed, unknown). State that no component retries a publish at route level, that redelivery is conditional per protocol, and that deduplication is the route's responsibility.
4. **Observable signals.** Distinguish the gated `camel_component_operations_total` family from `camel_errors_total`, which stays observable when the component switch is off. MQTT, RabbitMQ, and Kafka emit the operations family today: MQTT and RabbitMQ at `publish` and `consume`, Kafka at `produce` and `consume`. JMS emits no operations family yet. The ADR records that gap as implementation evidence, not an exemption and not an absence of error signals. Name the duplicate signals per protocol: MQTT `CamelMqttDuplicate`, RabbitMQ `rabbitmq.redelivered`, JMS `JMSMessageID` visible only with `mapJmsHeaders=true`, and Kafka topic, partition, and offset with no duplicate flag. Name pending and confirmed metrics as absent in all four components. Cite ADR-0066 for the metrics binding.
5. **Timeouts, cancellation, and shutdown.** Reference the canonical `Timeouts cancellation and shutdown contract` requirement. Add a short note per protocol on what each bound proves. MQTT uses one confirmed QoS 1 and QoS 2 deadline: a permit acquisition failure means not sent, a failure at or after the request-channel admission attempt means delivery unknown, and a matching PUBACK or PUBCOMP before the deadline confirms delivery. RabbitMQ pre-publish admission timeout means not delivered, post-publish confirm timeout means delivery unknown, and `Nack` or `basic.return` is an explicit negative verdict. If `replyTimeout` expires after request confirmation, the request remains S1-confirmed and only the reply is unknown. Kafka queue rejection before enqueue means not sent, delivery-report timeout after enqueue means unknown, and the producer permit wait has no bound. JMS caller rejection means not sent, a post-attempt transport error means unknown, and there is no settlement deadline. A cancelled in-flight publish after admission leaves delivery unknown.
6. **Capability matrix summary.** Include all twelve capability rows and the four protocol columns from the spec matrix. Use the literal cell text from the spec, keeping `none`, `not applicable`, `absent`, and the JMS delivery-mode gap wording distinct. Use the literal `absent` for the pending and confirmed metrics row. State that the Kafka typed defaults are overridable through a named-broker `rdkafka_config` entry, except for reserved keys. State that the completion contract covers `acks`, `message.timeout.ms`, `enable.auto.commit`, and `enable.idempotence`, and that re-enabling broker auto-commit invalidates the route-gated commit and replay rules. Mark the spec as the authority if a cell and the spec differ.
7. **No generic guarantee.** The decision forbids collapsing protocol differences into one generic publish or consume completion guarantee.
8. **Rule for new components.** A new component must state its stage mapping, its absent signals, and its completion and uncertainty rules in this vocabulary.

`## Consequences` uses `### Easier` and `### Harder` as ADR-0108 does. `## Alternatives considered` rejects a single generic completion guarantee, silent default changes for parity (ADR-0090), and promising pending or confirmed metrics that no component emits.

## Affected crates

- None. The change adds `docs/adr/0110-delivery-completion-semantics.md` and the change directory files only.

## Architecture boundaries

No Runtime, DSL, Components, Services, Languages, or Functions code changes. The ADR records the contract that ADR-0024 (route outcome), ADR-0027 (MQTT transport), ADR-0066 (metrics binding), and ADR-0090 (compatibility policy) already bound. `skip_specs: true` applies because the canonical spec already holds the normative requirements and this change adds none.

## Alternatives considered

- **Restate the spec inside the ADR:** rejected. Two normative copies drift. The ADR cites the spec.
- **Add a static ADR index or edit `CONTEXT-MAP.md`:** rejected. No index file exists, and the mdbook preprocessor builds one. `CONTEXT-MAP.md` is outside the allowed scope.
- **Add a pointer line in the canonical spec:** rejected. The spec is normative and the ADR cites the spec, so no back-link is needed.
- **Fold the ADR into the component follow-ups:** rejected. The ruling approved one cross-cutting topic that binds all four components.
