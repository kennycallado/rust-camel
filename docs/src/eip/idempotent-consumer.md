# Idempotent Consumer

The Idempotent Consumer is a System Management pattern from Hohpe and Woolf. It detects duplicate exchanges by a message key and skips them. The route processes only the first delivery of each key.

```yaml
{{#include ../../../examples/idempotent-consumer/routes.yaml:idempotent-consumer-route}}
```

The `idempotent_consumer` step computes a key from each exchange with a message-id expression. In the included route, the expression reads `${header.messageId}`. The step then asks its repository whether it has seen the key before. A new key runs the child steps, and the step records that key in the repository. A repeated key skips the child steps entirely. The route pins `messageId` to a fixed value across five timer ticks. Only the first tick runs the `log` and `to` steps. The other four are duplicates.

A duplicate does not raise an error. The segment returns `Completed` and the parent pipeline continues. This matters when a source retries delivery on failure. Without deduplication, each retry re-runs the child steps and produces duplicate side effects. With the Idempotent Consumer, the second and later deliveries of the same key return `Completed` and leave the recorded result intact.

The step fails an exchange whose key is absent or empty, and the error names the step and the repository. An empty key counts as absent, and the step never registers it. Set `on_missing_key: process` to forward such an exchange to the child steps with a warning and no repository access. The default policy is `fail`, because a key comes from untrusted exchange data ([ADR-0099](../adr/0099-idempotent-reservation-semantics.md)).

An eager step holds a repository claim across the child run ([ADR-0105](../adr/0105-idempotent-reservation-ownership.md)). Before the child starts, the step claims the key with a fresh owner token; after a `Completed` or `Stopped` child, or an explicit at-most-once failure under `remove_on_failure: false`, it commits the claim. With the default `remove_on_failure: true`, a failed child releases the claim instead, so a route-level retry runs the child again. A failed release fails the exchange and returns the child error unchanged. A committed key is a duplicate; a key held by another live claim fails the delivery loudly ([ADR-0099](../adr/0099-idempotent-reservation-semantics.md)). A delivery that is dropped mid-child, and a failed release, mark the claim's token abandoned in this process; the next delivery in the same process takes the claim over, and a claim abandoned by another process heals at expiry. A failed claim call fails the delivery loudly, never skips, and does not mark the claim abandoned; it heals when the lease expires. The claim lasts `reservation_ttl`, 300 s by default and bounded to 1 s..=24 h, and the value must exceed the worst-case child run time: a child that runs longer than the claim can be processed twice, and lease renewal is not implemented.

## Namespace

When `namespace` is set, the step uses `{namespace}:{key}` for every repository operation, so two steps with different namespaces never treat each other's keys as duplicates on a shared repository. When `namespace` is absent, the key is unchanged, and an invalid namespace fails at route compile time. The value must match `^[A-Za-z0-9._-]{1,64}$`, enforced at route compile.

Two limitations are documented, not detected:

- An un-namespaced key `a:x` equals key `x` under namespace `a`. Composition is plain concatenation, so a key that already spells another step's composed key collides with it.
- `namespace` is unrelated to `idempotent_repo.key_prefix` (the Redis repository prefix, [ADR-0063](../adr/0063-redis-repository-service.md)). Adding `namespace` to an existing step changes every composed key, so its old un-prefixed keys become invisible to the step. They are not deleted; the backend still holds them until eviction or manual cleanup.

## Duplicates and failures

Duplicate skips are observable. A skipped exchange carries the `camel.idempotent.duplicate` property set to `true`, and the step increments the `camel.idempotent.duplicates` counter. The step reports both duplicate paths: a repository contains hit and an eager claim that reports the key committed. A failed non-eager repository add keeps the exchange successful and increments `camel.idempotent.add_failures` ([ADR-0099](../adr/0099-idempotent-reservation-semantics.md)).

## Choosing a backend

Use the Idempotent Consumer when a route must tolerate redelivery without repeating work. Payment processing, order creation, and any at-least-once message source benefit from a deduplication gate. The example registers a memory-backed repository. A memory-backed repository loses its keys when the process exits. Two durable backends survive a restart. `"redb"` stores keys in an on-disk file. `"redis"` stores keys in a shared Redis keyspace ([ADR-0063](../adr/0063-redis-repository-service.md)). Configure the redis backend with `[default.idempotent_repo]`:

```toml
{{#include ../../../examples/redis-repositories/Camel.toml:idempotent-repo}}
```

The redis repository registers under the name `"redis"`, so a route selects it with `repository = "redis"`. A redis repository also shares deduplication keys across processes.

## Difference from Claim Check

The Idempotent Consumer differs from the [Claim Check](claim-check.md). Both use a repository trait. The Idempotent Consumer stores only the key. The Claim Check stores the full payload. Per [ADR-0025](../adr/0025-outcome-aware-structural-eips.md), the consumer is an outcome-aware segment: it compiles into an `OutcomePipeline` segment (`CompiledStep::Segment`) executed inside the route's Tower service. The processor contract is documented in [camel-processor/CONTEXT.md](https://github.com/kennycallado/rust-camel/blob/main/crates/camel-processor/CONTEXT.md).

The example source is at [`examples/idempotent-consumer`](https://github.com/kennycallado/rust-camel/tree/main/examples/idempotent-consumer).
