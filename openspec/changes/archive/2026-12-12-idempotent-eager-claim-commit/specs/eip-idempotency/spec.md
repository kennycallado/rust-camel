## ADDED Requirements

### Requirement: Eager step claims before the child and commits after it

The `idempotent_consumer` step with `eager: true` SHALL reserve the key by
calling `claim(key, token, ttl)` with a freshly generated owner token before
the child sub-pipeline runs, instead of the eager `add` reservation window,
and SHALL NOT consult `contains` on the eager path. A claim that reports
`Committed` SHALL be a duplicate skip (ADR-0099 decision 6 unchanged). A
claim that reports `HeldBy` a live token that is not abandoned in this
process SHALL fail the delivery loudly with an error naming the step, the
repository, and the reservation-held reason, without setting the duplicate
property and without running the child — a raced delivery against a live
claim still fails loudly (ADR-0105 Decision 4 as amended). A claim that
returns `Err` SHALL fail the delivery; a claim that landed despite the error
is `Claimed`, not `Committed`, so the retry fails loudly until the claim
heals and is never skipped. After a `Claimed` claim, a child outcome of
`Completed` or `Stopped` SHALL call `commit(key, token)`; a lost lease at
commit SHALL keep the exchange outcome unchanged (the child ran), SHALL log
at error level, and SHALL increment the counter
`camel.idempotent.commit_lost_leases` with the label `repository`. A child
`Failed` with `remove_on_failure: true` SHALL call `release(key, token)`; a
child `Failed` with `remove_on_failure: false` SHALL call `commit`. The lazy
path SHALL remain `contains`, child, `add`.

#### Scenario: claim and commit wrap the child on the eager path

- **GIVEN** an `idempotent_consumer` step with `eager: true`, a fresh key, and a recording repository
- **WHEN** an exchange is processed and the child sub-pipeline completes
- **THEN** the repository operation log shows `claim` before the child ran and `commit` after it, with no `contains` and no unconditional `add` on the eager path, and the outcome equals the child's outcome

#### Scenario: lost lease at commit keeps the exchange outcome

- **GIVEN** an eager step whose child completes and whose repository reports a lost lease for the `commit`
- **WHEN** the delivery resolves
- **THEN** the exchange stays `Completed` because the child ran, an error-level log records the lost lease, and the counter `camel.idempotent.commit_lost_leases` with the repository label is incremented

#### Scenario: raced delivery against a live claim fails loudly

- **GIVEN** a first delivery that has claimed the key and is parked inside the child sub-pipeline, and a second clone of the segment sharing the registry
- **WHEN** the second clone processes a delivery with the same key while the first claim is live
- **THEN** the second clone's outcome is `Failed` naming the reservation-held reason, it sets no duplicate property and runs no child, and the first delivery proceeds to commit normally

#### Scenario: claim lost response never heals into a silent skip

- **GIVEN** a repository whose `claim` reports `Err` while the claim lands (lost response)
- **WHEN** the first delivery is processed and then the same key is delivered again before expiry
- **THEN** the first delivery fails, the retry fails loudly naming the reservation-held reason and is never reported as a duplicate, and after the claim expires the next delivery runs the child sub-pipeline exactly once

### Requirement: Abandoned-token recovery heals dropped and failed-release claims

The step SHALL keep a bounded, process-local registry of the reservation
tokens it issued, shared across clones of the segment. A delivery future
dropped between token generation and the step's terminal resolution SHALL
leave the repository claim in place and SHALL mark its token abandoned in
the registry; the drop guard SHALL perform no repository operation — it
never commits, never releases, and never deletes a successor's claim. A
failed `release` SHALL also mark the token abandoned. A delivery whose
`claim` reports `HeldBy(t)` with `t` abandoned in this process SHALL call
`take_over(key, t, new_token, ttl)` and run the child exactly once under the
new token; if `take_over` reports `Committed` the delivery SHALL skip as a
duplicate; if it reports `Absent` the step SHALL claim once with a fresh
token; if it reports `HeldBy` another token the delivery SHALL fail loudly.
A claim abandoned by a crashed process or held by another process SHALL
heal when its expiry elapses. The registry SHALL be bounded: entries past
their deadline (mark time plus ttl) SHALL be purged, and at capacity the
earliest-deadline entries SHALL be evicted; a lost abandoned mark can only
delay healing as a loud failure until expiry, never a silent skip.

#### Scenario: eager delivery dropped during the child recovers on the next delivery

- **GIVEN** an eager step whose child sub-pipeline is parked in a gate
- **WHEN** the delivery future is dropped inside the child and the parked child is then released, and the same key is delivered again
- **THEN** the repository record was never read as processed while the claim was abandoned mid-flight, the next delivery takes the claim over and runs the child sub-pipeline exactly once, and no delivery of the key is reported as a duplicate

#### Scenario: drop during the claim call recovers without a wedge

- **GIVEN** an eager step parked inside the gated `claim` repository call
- **WHEN** the delivery future is dropped mid-call, the gate is released so the detached claim lands, and the same key is delivered again
- **THEN** the next delivery takes the claim over and runs the child sub-pipeline exactly once, without a recovery-in-progress error and without a duplicate skip

#### Scenario: failed release heals by takeover on the next local delivery

- **GIVEN** an eager step whose child failed and whose `release` failed, leaving the claim in place and the token marked abandoned
- **WHEN** the same key is delivered again through a clone of the segment
- **THEN** the claim reports `HeldBy` the abandoned token, the delivery calls `take_over`, and the child sub-pipeline runs exactly once

#### Scenario: restart before expiry fails loudly and never skips

- **GIVEN** a persistent-backed claim left in place by a failed release, and a newly constructed segment with an empty registry sharing the repository
- **WHEN** a delivery arrives before the claim expires
- **THEN** the delivery fails loudly naming the reservation-held reason and is never reported as a duplicate; and after the claim is expired through the injected expiry hook, the next delivery runs the child sub-pipeline exactly once

#### Scenario: the abandoned-token registry never grows without limit

- **GIVEN** more abandoned tokens than the registry capacity and abandoned tokens past their deadlines
- **WHEN** further deliveries mark tokens or look up `HeldBy` answers
- **THEN** the registry purges expired entries, evicts the earliest-deadline entries at capacity, and never exceeds its bound, while a purged mark can only produce a loud failure until expiry

### Requirement: Reservation TTL bounds the claim lease

The `idempotent_consumer` step SHALL accept an optional `reservation_ttl`
duration string; an absent value SHALL default to 300 seconds. The value
SHALL be validated at route compile like the sibling knobs: a value that
fails duration parsing, is below 1 second, or is above 24 hours SHALL be
rejected with an error naming the field, and an unknown sibling field SHALL
remain rejected. The configured TTL SHALL be passed to every `claim` and
`take_over` the step performs. The value must exceed the worst-case child
run time; a child that runs longer than the TTL can be processed twice
(lease renewal is out of scope).

#### Scenario: default TTL reaches the claim

- **GIVEN** an `idempotent_consumer` step with `eager: true` that omits `reservation_ttl`
- **WHEN** an exchange is processed against a recording repository
- **THEN** the `claim` call receives a TTL of 300 seconds

#### Scenario: configured TTL reaches the claim

- **GIVEN** an `idempotent_consumer` step with `eager: true` and `reservation_ttl: "30s"`
- **WHEN** an exchange is processed against a recording repository
- **THEN** the `claim` call receives a TTL of 30 seconds

#### Scenario: invalid TTL values are rejected at route compile

- **GIVEN** routes whose `idempotent_consumer` steps set `reservation_ttl` to `"abc"`, `"0s"`, and `"25h"`
- **WHEN** each route is compiled
- **THEN** compilation fails with an error naming the `reservation_ttl` field

#### Scenario: exported schema and TypeScript types expose reservation_ttl

- **GIVEN** the DSL `idempotent_consumer` step definition with the `reservation_ttl` field
- **WHEN** the JSON Schema and TypeScript definitions are regenerated
- **THEN** `cargo xtask schema --check` exits 0, the generated `IdempotentConsumerBody` TypeScript type declares `reservation_ttl`, and the JSON Schema `$defs.IdempotentConsumerBody` properties declare `reservation_ttl`

### Requirement: Failed release fails the exchange and the claim heals

When an eager `release` fails, the exchange SHALL fail. The step SHALL
return the child's error unchanged as the primary error so that structural
`on_exceptions` retry predicates continue to match the child's error
variant, and SHALL attach the release failure as structured context: an
error-level log carries the child error and the release error as separate
fields. The claim SHALL stay in place in the repository and SHALL be marked
abandoned in this process (ADR-0105 Decision 7, amending ADR-0099 Decision
3).

#### Scenario: failed release preserves the child error and logs both errors

- **GIVEN** an `idempotent_consumer` step with `eager: true` and `remove_on_failure: true` whose repository `release` fails when the child fails
- **WHEN** the child sub-pipeline fails with an `Io` error and the release also fails
- **THEN** the outcome is `Failed` with a `CamelError::Io` matching the child's error variant, an error-level log carries both the child error and the release error, and the claim remains in place in the repository

## MODIFIED Requirements

### Requirement: Eager reservation rolls back by default

The system SHALL default `remove_on_failure` to `true` when `eager` is
enabled, so a failed child sub-pipeline releases the eager claim (the
reservation is removed) and a route-level retry re-executes the child. An
explicit `remove_on_failure: false` SHALL remain an opt-in at-most-once
contract — the step commits the claim after the failed child — and SHALL
raise a load-time warning stating that semantic.

#### Scenario: eager rollback default

- **GIVEN** an `idempotent_consumer` step with `eager: true` and no `remove_on_failure` field, on a route with retries
- **WHEN** the child sub-pipeline fails and the same key is delivered again
- **THEN** the reservation is removed, the retry runs the child sub-pipeline again, and the route does not report success with zero work

#### Scenario: explicit at-most-once opt-in warns at load time

- **GIVEN** an `idempotent_consumer` step with `eager: true` and explicit `remove_on_failure: false`
- **WHEN** the route is compiled
- **THEN** a load-time warning naming the step and the at-most-once contract is emitted, and on a failed child the reservation is kept so the retry skips the child as an observable duplicate

### Requirement: Duplicate skips and bookkeeping failures are observable

The step SHALL set the exchange property `camel.idempotent.duplicate` to
`true` and SHALL increment the counter `camel.idempotent.duplicates` (label
`repository`) whenever the child sub-pipeline is skipped as a duplicate, on
both the contains-hit path and the eager claim path (a claim that reports
`Committed`). A failed non-eager repository add after a successful child
SHALL keep the exchange successful, log at error level, and increment the
counter `camel.idempotent.add_failures` (label `repository`).

#### Scenario: duplicate skip sets property and counter

- **GIVEN** an `idempotent_consumer` step whose repository already contains the key
- **WHEN** an exchange with that key is processed
- **THEN** the child sub-pipeline is skipped, the exchange carries `camel.idempotent.duplicate = true`, and the counter `camel.idempotent.duplicates` with the repository label is incremented

#### Scenario: eager race duplicate is observable

- **GIVEN** an `idempotent_consumer` step with `eager: true` where a concurrent delivery already committed the key
- **WHEN** the step's claim reports the key as `Committed`
- **THEN** the child sub-pipeline is skipped, the exchange carries `camel.idempotent.duplicate = true`, and the counter `camel.idempotent.duplicates` is incremented

#### Scenario: non-eager add failure keeps success with an error log

- **GIVEN** an `idempotent_consumer` step with `eager: false` whose repository add fails after the child completed
- **WHEN** the child sub-pipeline completes successfully and the post-success add fails
- **THEN** the exchange stays successful, an error-level log is emitted, and the counter `camel.idempotent.add_failures` with the repository label is incremented

### Requirement: Namespace partitions a shared idempotent repository

When `namespace` is set, the step SHALL use `{namespace}:{key}` for every
repository operation — including `claim`, `take_over`, `commit`, and
`release` — so two steps with different namespaces never treat each other's
keys as duplicates on a shared repository. When `namespace` is absent, the
key SHALL be unchanged, and an invalid namespace SHALL fail at route compile
time.

#### Scenario: namespaces separate two routes on a shared repository

- **GIVEN** one shared `IdempotentRepository` and two `idempotent_consumer` steps, one with `namespace: "a"` and one with `namespace: "b"`, both extracting the same message key `k`
- **WHEN** a message with key `k` is processed by each step
- **THEN** both steps run their child sub-pipelines, and the repository ends with the keys `a:k` and `b:k`

#### Scenario: pending-rollback recovery uses the composed key

- **GIVEN** an eager `idempotent_consumer` step with `namespace: "a"` whose child fails and whose repository `release` fails once, leaving the claim in place and the token marked abandoned
- **WHEN** the same key is delivered again through a clone of the step and the takeover resolves
- **THEN** the `take_over` receives the composed key `a:k`, not the plain key `k`, as shown by the repository operation log

  (The scenario keeps its historical name: the archive validator compares
  scenario headers and rejects a MODIFIED requirement that drops one. The
  mechanism it pins is now the fenced claim and takeover, not a
  pending-rollback queue, which ADR-0105 removed.)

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

## REMOVED Requirements

### Requirement: Failed rollback fails the exchange and recovery is single-owner

### Requirement: Dropped delivery leaves the in-flight marker wedged until restart
