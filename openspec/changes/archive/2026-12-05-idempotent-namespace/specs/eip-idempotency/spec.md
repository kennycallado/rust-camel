## ADDED Requirements

### Requirement: Namespace partitions a shared idempotent repository

When `namespace` is set, the step SHALL use `{namespace}:{key}` for every
repository operation and for its pending-rollback state, so two steps with
different namespaces never treat each other's keys as duplicates on a shared
repository. When `namespace` is absent, the key SHALL be unchanged, and an
invalid namespace SHALL fail at route compile time.

#### Scenario: namespaces separate two routes on a shared repository

- **GIVEN** one shared `IdempotentRepository` and two `idempotent_consumer` steps, one with `namespace: "a"` and one with `namespace: "b"`, both extracting the same message key `k`
- **WHEN** a message with key `k` is processed by each step
- **THEN** both steps run their child sub-pipelines, and the repository ends with the keys `a:k` and `b:k`

#### Scenario: pending-rollback recovery uses the composed key

- **GIVEN** an eager `idempotent_consumer` step with `namespace: "a"` whose child fails and whose repository `remove` fails once, queuing the key for pending-rollback recovery
- **WHEN** the same key is delivered again through a clone of the step
- **WHEN** the recovery `remove` succeeds
- **THEN** the recovery `remove` receives the composed key `a:k`, not the plain key `k`, as shown by the repository operation log

#### Scenario: absent namespace keeps the key unchanged

- **GIVEN** an `idempotent_consumer` step without a `namespace` field
- **WHEN** a message with key `k` is processed successfully
- **THEN** the repository stores the key `k` unchanged

#### Scenario: invalid namespace fails at route compile time

- **GIVEN** routes whose `idempotent_consumer` steps set `namespace` to `""`, `" "`, `"a:b"`, a 65-character string, and `"a/b"`
- **WHEN** each route is compiled
- **THEN** compilation fails with an error naming the `namespace` field and the accepted shape

#### Scenario: empty key is resolved before prefixing

- **GIVEN** an `idempotent_consumer` step with `namespace: "a"` whose key extractor returns an empty string
- **WHEN** the message is processed under the default `on_missing_key: fail`
- **THEN** the outcome is `Failed` per the missing-key policy and no key — composed or plain — is registered in the repository

#### Scenario: exported schema and TypeScript types expose namespace

- **GIVEN** the DSL `idempotent_consumer` step definition with the `namespace` field
- **WHEN** the JSON Schema and TypeScript definitions are regenerated
- **THEN** `cargo xtask schema --check` exits 0, the generated `IdempotentConsumerBody` TypeScript type declares `namespace`, and the JSON Schema `$defs.IdempotentConsumerBody` properties declare `namespace`
