# eip-idempotency Specification

## Purpose
Persistent idempotent repositories. A redb-backed repository persists keys
across restart and stays opt-in under the name `"redb"`, memory remains the
default, and a Redis backend is available in the repository service crate.
## Requirements
### Requirement: Persistent redb idempotent repository backend

The system SHALL provide a `RedbIdempotentRepository` that implements `camel_api::IdempotentRepository`, persists keys to a redb file on disk, and survives process restart. Every trait operation SHALL wrap blocking redb I/O in `tokio::task::spawn_blocking` and SHALL map redb errors to `CamelError::Io`, satisfying Contract C1 (ADR-0023): a transient backend failure SHALL surface as `Err` and SHALL never be reported as "key absent". The `RedbIdempotentRepository` SHALL NOT impose a `max_entries` cap; unlike `MemoryIdempotentRepository` it trades bounded memory for unbounded disk growth. TTL/eviction is out of scope for this change.

#### Scenario: add returns true for a new key and false for a duplicate

- **GIVEN** a `RedbIdempotentRepository` opened on an empty redb file
- **WHEN** `add("msg-1")` is called, then `add("msg-1")` is called again
- **THEN** the first call returns `Ok(true)` and the second returns `Ok(false)`

#### Scenario: contains reflects added and removed keys

- **GIVEN** a `RedbIdempotentRepository` with `"msg-1"` already added
- **WHEN** `contains("msg-1")` is called, then `remove("msg-1")`, then `contains("msg-1")` again
- **THEN** the first `contains` returns `Ok(true)`, `remove` returns `Ok(())`, and the second `contains` returns `Ok(false)`

#### Scenario: clear removes all keys

- **GIVEN** a `RedbIdempotentRepository` with keys `"a"`, `"b"`, `"c"` already added
- **WHEN** `clear()` is called, then `contains("a")`, `contains("b")`, `contains("c")` are called
- **THEN** `clear()` returns `Ok(())` and every `contains` returns `Ok(false)`

#### Scenario: keys persist across a reopened handle

- **GIVEN** a `RedbIdempotentRepository` opened on file `X` that has added `"msg-1"`
- **WHEN** that handle is dropped and a new `RedbIdempotentRepository` is opened on the same file `X`
- **THEN** `contains("msg-1")` on the new handle returns `Ok(true)`

#### Scenario: concurrent add of the same key yields exactly one success

- **GIVEN** a `RedbIdempotentRepository` opened on file `X` with no key `"k"`
- **WHEN** two `add("k")` calls race concurrently against the same repository
- **THEN** exactly one call returns `Ok(true)` and the other returns `Ok(false)`

#### Scenario: construction failure surfaces as Contract C1 Err, not a silent-absent repo

- **GIVEN** a `RedbIdempotentRepository` construction is attempted on a path whose parent exists as a regular file (so directory creation or `Database::open` must fail)
- **WHEN** construction is attempted
- **THEN** it returns `Err(CamelError::Io(..))` and never yields a repository that would silently report keys as absent

### Requirement: redb idempotent repository is opt-in and configurable

The system SHALL register a redb-backed idempotent repository under the name `"redb"` only when configuration requests it, and SHALL keep `MemoryIdempotentRepository` as the default `"memory"` repository otherwise. The redb repository SHALL be configurable through `CamelConfig` via an `idempotent_repo: Option<IdempotentRepoConfig>` field that mirrors the existing `runtime_journal: Option<JournalConfig>` field. `IdempotentRepoConfig` SHALL be a `#[serde(deny_unknown_fields)]` struct (not a serde-tagged enum) carrying `backend: String` with `#[serde(default = "default_idempotent_backend")]` defaulting to `"redb"`, so existing TOML that sets only `path` and `durability` keeps parsing unchanged. Fields: `backend`; redb: `path` (file path) and `durability` (mode); redis: `url`, `sentinel_nodes`, `master_name`, `sentinel_username`, `sentinel_password`, and `key_prefix` (default `camel:idem`, charset `[A-Za-z0-9:_-]`). Redis fields are validated with the same fail-closed matrix as `cache_repo` (exactly one topology, non-empty values, no orphan sentinel fields, `redis://`/`rediss://` schemes only, cluster fields rejected), with errors naming `idempotent_repo.<field>`. The struct's `Debug` output SHALL redact URL userinfo and sentinel credentials.

#### Scenario: redb registered when configured, memory still default

- **GIVEN** a `CamelConfig` whose `idempotent_repo` field is set to a path and durability
- **WHEN** the context is built from that config
- **THEN** a repository is resolvable by name `"redb"` and a repository is still resolvable by name `"memory"`

#### Scenario: redb absent when not configured, memory remains default

- **GIVEN** a `CamelConfig` with no `idempotent_repo` field
- **WHEN** the context is built from that config
- **THEN** no repository is resolvable by name `"redb"` and a repository is resolvable by name `"memory"`

#### Scenario: durability defaults to immediate

- **GIVEN** an `IdempotentRepoConfig` with `backend = "redb"` parsed from configuration that omits the durability field
- **WHEN** the resulting `RedbIdempotentRepository` adds a key
- **THEN** the write is fsynced (immediate durability) before `add` returns `Ok`

#### Scenario: eventual durability skips fsync

- **GIVEN** an `IdempotentRepoConfig` with `backend = "redb"` and durability set to `eventual`
- **WHEN** the resulting `RedbIdempotentRepository` adds a key
- **THEN** the write commits without forcing fsync (eventual durability)

#### Scenario: parent directory is created before opening the database

- **GIVEN** a configured path whose parent directory does not yet exist
- **WHEN** the `RedbIdempotentRepository` is constructed
- **THEN** the parent directory is created and the repository opens successfully

#### Scenario: empty idempotent repo path is rejected at config validation

- **GIVEN** a `CamelConfig` whose `idempotent_repo.backend = "redb"` and `idempotent_repo.path` is empty
- **WHEN** the config is validated
- **THEN** validation returns an error naming the offending field

#### Scenario: existing redb TOML parses unchanged

- **GIVEN** a `[default.idempotent_repo]` section that sets only `path` and `durability`,
  written before the `backend` discriminator existed
- **WHEN** the section is parsed into `IdempotentRepoConfig`
- **THEN** parsing succeeds with `backend = "redb"`

### Requirement: Redis idempotent repository backend

The system SHALL provide a `RedisIdempotentRepository` in the `camel-redis-repo` repository service crate that implements `camel_api::IdempotentRepository` over a multiplexed Redis connection owned by the repository. `add` SHALL issue `SET key 1 NX` atomically and SHALL return `Ok(true)` when the key was set, `Ok(false)` when it already existed. The repository SHALL NOT re-issue `SET NX` after a transport error; the unknown outcome SHALL surface as `Err(CamelError::Io(..))` and the connection MAY be refreshed for subsequent calls. `contains` SHALL issue `GET` and SHALL report `true` only for the committed value `1`; a `claimed:` value or a missing key SHALL report `false` (the fenced reservation contract is specified in the `idempotent` capability). `remove` SHALL issue `UNLINK`. `clear` SHALL delete only keys under the repository prefix via `SCAN` + `UNLINK` batching and SHALL never issue `FLUSHDB` or `FLUSHALL`. Keys SHALL be namespaced under `{key_prefix}:{repo-name}:` with default prefix `camel:idem`. The repository name SHALL be validated at construction with the same rule as `key_prefix`: non-empty, charset `[A-Za-z0-9:_-]`, no glob metacharacters — the name is part of every SCAN pattern and an unsafe name would break `clear` scoping. Any backend or transport failure SHALL surface as `Err(CamelError::Io(..))`, never as `Ok(false)` and never as a silent absence (Contract C1). During a sentinel failover, a `SET NX` whose outcome is unknown SHALL return `Err`. No TTL SHALL be applied to committed keys; claim records SHALL carry a `PX` expiry (see the `idempotent` capability). The repository SHALL register under the name `"redis"` only when `[default.idempotent_repo] backend = "redis"` is configured, reusing the same connection lifecycle and validation rules as the cache backend (`url` XOR `sentinel_nodes` + `master_name`; cluster fields rejected), not the same connection — each repository owns its own connection. The idempotent redis configuration SHALL carry the same data-node fields as the cache backend: optional `password` and `username` (authenticate the master/replicas in sentinel mode; rejected in `url` mode — where password and db ride the URI and username-in-URI is out of scope — and on the `redb` backend) and optional `db` of type `Option<u16>` (validated 0..=16383, default 0, rejected in `url` mode and on the `redb` backend), validated with the same fail-closed matrix as `cache_repo` under the `idempotent_repo.<field>` names, with the `Debug` output redacting the data-node `password` and `username`, and with the sentinel-mode `db` participating in the effective-endpoint identity of the cross-repo prefix-collision rule.

#### Scenario: add is atomic insert-if-absent

- **GIVEN** an empty `RedisIdempotentRepository`
- **WHEN** `add("msg-1")` is awaited twice
- **THEN** the first call returns `Ok(true)` and the second returns `Ok(false)`

#### Scenario: transient failure during failover surfaces as Err

- **GIVEN** a `RedisIdempotentRepository` whose underlying executor returns a transient
  connection error for `SET NX` (simulated mid-failover)
- **WHEN** `add("k")` is awaited
- **THEN** the result is `Err(CamelError::Io(..))` and not `Ok(true)` or `Ok(false)`

#### Scenario: add does not retry SET NX after a lost response

- **GIVEN** a `RedisIdempotentRepository` whose executor returns a transient connection
  error on the first `SET NX` (response lost)
- **WHEN** `add("k")` is awaited
- **THEN** the executor issues `SET NX` exactly once (no re-issue), the result is
  `Err(CamelError::Io(..))`, and a subsequent `add` uses a refreshed connection

#### Scenario: contains and remove round-trip

- **GIVEN** a `RedisIdempotentRepository` with `"msg-1"` already added
- **WHEN** `contains("msg-1")`, then `remove("msg-1")`, then `contains("msg-1")` are awaited
- **THEN** the results are `Ok(true)`, `Ok(())`, and `Ok(false)`

#### Scenario: clear deletes only the idempotent repository prefix

- **GIVEN** a Redis server holding keys `camel:idem:default:a` (this repository) and
  `camel:cache:default:b` (a cache repository on the same server)
- **WHEN** the idempotent repository's `clear()` is awaited
- **THEN** `camel:idem:default:a` no longer exists and `camel:cache:default:b` still
  exists

#### Scenario: idempotent repository name with glob metacharacters rejected at construction

- **GIVEN** a `RedisIdempotentRepository` construction attempt with repository name
  `"my*idem"` (glob metacharacter in the name, which becomes part of every SCAN
  pattern)
- **WHEN** the constructor runs
- **THEN** it returns `Err(CamelError::Config)` naming the repository name and the
  allowed charset

#### Scenario: redis registered when configured

- **GIVEN** a `CamelConfig` whose `idempotent_repo` has `backend = "redis"` and a
  reachable `url`
- **WHEN** the context is built from that config
- **THEN** a repository is resolvable by name `"redis"` and a repository is still
  resolvable by name `"memory"`

#### Scenario: idempotent redis validation mirrors the cache matrix

- **GIVEN** a `CamelConfig` whose `idempotent_repo` has `backend = "redis"` with
  `sentinel_nodes = ["s-a:26379"]` and no `master_name`
- **WHEN** the config is validated
- **THEN** validation returns an error naming `idempotent_repo.master_name`

#### Scenario: idempotent credentials redacted from Debug output

- **GIVEN** an `IdempotentRepoConfig` with
  `url = "redis://user:secret@host:6379"` and `sentinel_password = "hunter2"`
- **WHEN** the struct is formatted with `{:?}`
- **THEN** the output contains neither `secret` nor `hunter2`

#### Scenario: idempotent data credentials reach the endpoint in sentinel mode

- **GIVEN** a `CamelConfig` whose `idempotent_repo` has `backend = "redis"`,
  `sentinel_nodes`, `master_name`, `password = "idem-secret"`, and `db = 3`
- **WHEN** the redis endpoint is constructed from that config
- **THEN** the endpoint carries the data-node password and database 3 for the
  master/replica connection

#### Scenario: idempotent data credentials rejected on redb backend

- **GIVEN** a `CamelConfig` whose `idempotent_repo` has `backend = "redb"`,
  a `path`, and `password = "x"`
- **WHEN** the config is validated
- **THEN** validation returns an error naming `idempotent_repo.password`

#### Scenario: idempotent data credentials rejected in url mode

- **GIVEN** a `CamelConfig` whose `idempotent_repo` has `backend = "redis"`,
  `url = "redis://h:6379"`, and `db = 1`
- **WHEN** the config is validated
- **THEN** validation returns an error naming `idempotent_repo.db`

#### Scenario: idempotent data credentials redacted from Debug output

- **GIVEN** an `IdempotentRepoConfig` in sentinel mode with
  `password = "idem-secret"` and `username = "idem-user"`
- **WHEN** the struct is formatted with `{:?}`
- **THEN** the output contains neither `idem-secret` nor `idem-user`

### Requirement: Idempotent consumer step reservation semantics

The `idempotent_consumer` step SHALL treat an absent or empty message-id as a missing key and SHALL resolve it according to an `on_missing_key` setting with values `fail` and `process`, defaulting to `fail`, on both the synchronous and asynchronous arms of the step. Under `fail`, the step SHALL fail the exchange with an error naming the step and the repository, and SHALL NOT run the child sub-pipeline. Under `process`, the step SHALL log a warning and forward the exchange to the child sub-pipeline without repository interaction. An empty string key SHALL be treated identically to an absent key, and the synchronous arm SHALL NOT register an empty key in the repository.

#### Scenario: sync arm, absent key, fail is the default

- **GIVEN** a route with an `idempotent_consumer` step that omits `on_missing_key` and whose synchronous key extractor returns nothing
- **WHEN** such an exchange is processed
- **THEN** the outcome is `Failed` with an error naming `idempotent_consumer` and the repository, and the child sub-pipeline does not run

#### Scenario: async arm, absent key, fail is the default

- **GIVEN** a route with an `idempotent_consumer` step that omits `on_missing_key` and whose asynchronous key expression evaluates to null
- **WHEN** such an exchange is processed
- **THEN** the outcome is `Failed` with an error naming `idempotent_consumer` and the repository, and the child sub-pipeline does not run

#### Scenario: missing-key process forwards with a warning on both arms

- **GIVEN** an `idempotent_consumer` step configured with `on_missing_key: process`, tested once with a synchronous extractor returning nothing and once with an asynchronous expression evaluating to null
- **WHEN** each exchange is processed
- **THEN** a warning is logged in both cases, the child sub-pipeline runs in both cases, and the repository is never consulted for those exchanges

#### Scenario: empty key is treated as absent on the sync arm

- **GIVEN** an `idempotent_consumer` step whose synchronous key extractor returns `Some("")` for a message
- **WHEN** that message is processed under the default `on_missing_key: fail`
- **THEN** the step behaves exactly as if the key were absent (the exchange fails under `fail`), and no empty-string key is ever registered in or read from the repository

#### Scenario: empty key is treated as absent on the async arm

- **GIVEN** an `idempotent_consumer` step whose asynchronous key expression evaluates to an empty string
- **WHEN** that message is processed under `on_missing_key: process`
- **THEN** the child sub-pipeline runs and the repository is not consulted, identically to an absent key

### Requirement: DSL surface for on_missing_key

The `idempotent_consumer` DSL step SHALL accept an optional `on_missing_key` field with the string values `fail` and `process`; an absent field SHALL default to `fail`; an invalid value SHALL be rejected at parse time with an error naming the field; an unknown sibling field SHALL be rejected by `deny_unknown_fields`.

#### Scenario: valid values parse

- **GIVEN** two routes whose `idempotent_consumer` steps set `on_missing_key: "fail"` and `on_missing_key: "process"`
- **WHEN** each route is parsed
- **THEN** parsing succeeds and the compiled step carries the corresponding `OnMissingKey` value

#### Scenario: invalid value is rejected at parse time

- **GIVEN** a route whose `idempotent_consumer` step sets `on_missing_key: "skip"`
- **WHEN** the route is parsed
- **THEN** parsing fails with an error naming `on_missing_key` and the accepted values

#### Scenario: default is fail

- **GIVEN** a route whose `idempotent_consumer` step omits `on_missing_key`
- **WHEN** the route is compiled
- **THEN** the compiled step carries `on_missing_key = fail`

#### Scenario: unknown field is rejected

- **GIVEN** a route whose `idempotent_consumer` step sets an unknown field `on_duplicate: true`
- **WHEN** the route is parsed
- **THEN** parsing fails with an unknown-field error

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

