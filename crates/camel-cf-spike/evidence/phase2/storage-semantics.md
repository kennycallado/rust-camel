# Cloudflare primitives vs rust-camel stateful contracts

Date: 2026-12-04. Read-only study. Repo: `cf-workers-spike` worktree (HEAD `7bc0afe5c`). No cargo run.
Cloudflare facts come from `developers.cloudflare.com` only (fetched 2026-12-04, Markdown variants of the pages).
Tags: **[STABLE-DOC]** stated in official docs as a GA behaviour. **[EXPERIMENTAL-BETA]** doc marks beta/private beta.
**[UNVERIFIED]** not stated in the docs I read; inference or not checked. Paths below are relative to the repo root.

## 0. Framing: two different questions

1. **Storage / coordination provider** = where state lives and which atomic operations it offers (KV, R2, D1, DO, Queues).
2. **Execution environment** = where the rust-camel process runs (native process/K8s pod vs. a Workers isolate compiled to wasm32).

The same provider is reachable from both environments, with different failure profiles:

- From a Worker/DO: native bindings (`env.KV`, `env.BUCKET`, `env.DB`, DO stubs). The JS futures are `!Send`. The repo's own spike flags the `worker::send::SendFuture`/`SendWrapper` (`unsafe impl Send`) policy as an open maintainer decision before any JS-backed component is written (`crates/camel-cf-spike/REPORT.md:27`). The traits below are `#[async_trait]` (Send futures), so a binding-backed provider must resolve that first.
- From a native process: only network APIs. R2 has an S3-compatible API with conditional writes. D1 has a REST API (no `Idempotency-Key` header, https://developers.cloudflare.com/d1/best-practices/retry-queries/). KV has a REST API. A DO is reachable only through a Worker you write.

The repo spike already concluded that in-memory repositories and aggregate/resequence state are per-isolate and evictable (`crates/camel-cf-spike/REPORT.md:156-159,217`). This study checks what the storage providers can actually carry.

---

## Part A. rust-camel contracts (required guarantees)

### A1. `IdempotentRepository` (ADR-0023, ADR-0063, ADR-0099)

Trait: `crates/camel-api/src/idempotent.rs:20-40` (`#[async_trait]`, `Send + Sync + Debug + 'static`, object-safe, stored as `Arc<dyn …>`).

| Method | Required guarantee | Cite |
|---|---|---|
| `contains(key) -> Result<bool>` | **Contract C1**: transient backend failure MUST be `Err`, never `Ok(false)` | `idempotent.rs:12-15,25-28`; ADR-0023 "Contract C1" |
| `add(key) -> Result<bool>` | `Ok(true)` if newly inserted, `Ok(false)` if already present. The in-memory impl is one `DashMap::insert`, redb is one write txn, Redis is one `SET NX`. The trait text says only "insert if absent" and implies an **atomic check-and-insert**. Two concurrent first-seen `add`s must yield exactly one `true`. | `idempotent.rs:30-33`; ADR-0023 (`memory_repository.rs:43`); `redb_repository.rs:118-130` |
| `remove(key)` | succeeds if key is absent (idempotent delete) | `idempotent.rs:18,35-36` |
| `clear()` | removes all keys of this repository | `idempotent.rs:19,38-39` |
| TTL | **None.** Idempotent keys carry no TTL; a TTL needs its own spec'd change. | ADR-0063 Decision 11 |
| Concurrency model | `&self` everywhere, shared across steps/routes. The only cross-process guarantee comes from the backend. No lifecycle, no background task. | ADR-0023 "Supertrait bounds"; ADR-0063 Decision 12 |

ADR-0063 Decision 7 (**SET NX is never re-issued**): `add` issues exactly one `SET key 1 NX`. A transport error returns `Err(CamelError::Io)` immediately, because the first write may have applied and a retry would return `Ok(false)` for a first-seen message. The impl may `refresh()` the connection for the *next* call only. Retry-safe ops (`GET`, `EXISTS`, `UNLINK`, `SCAN`, plain `SET`) may refresh and re-issue once. Code: `crates/services/camel-redis-repo/src/idempotent_repo.rs:88-140`. A per-command 30 s response timeout maps to `Io` (Decision 13).

ADR-0099 reservation semantics (consumer: `crates/camel-processor/src/idempotent_consumer.rs`):

- Eager mode: `repo.add(key)` BEFORE the child. `Ok(false)` is a race duplicate (`idempotent_consumer.rs:341`, doc 153-160).
- `remove_on_failure` defaults to `true` for eager. A failed child calls `repo.remove(key)` (`:389`).
- A failed rollback queues the key in a **pending set**. Pending/in-flight single-owner recovery (ADR-0099 §4) lives in **process memory**, not in the repository: `PendingRollbacks { pending, in_flight: HashSet<String> }` behind `Arc<Mutex<…>>` (`idempotent_consumer.rs:136-138,185,208`). Consequence: after a process/isolate restart the pending set is lost and the key stays reserved. That is the exact "failed child reports success with zero work" hazard of ADR-0099 §Context. Any provider where the host can be evicted (Workers) re-opens it, unless a NEW contract persists pending-rollback state or rollback is made transactional with the add.
- Non-eager: `contains` first, then `add` after the child succeeded. A failed add logs and counts `camel.idempotent.add_failures` but keeps the exchange successful (`:372`, ADR-0099 §6). The `contains`→`add` race is inherent and accepted there.
- Duplicate skip emits property `camel.idempotent.duplicate` and a counter (`idempotent_consumer.rs:40,324-353`).
- ADR-0101 §(e): an unavoidable at-least-once window exists between DB COMMIT and key confirmation. Exactly-once is not claimed.

### A2. `CacheRepository` / `CacheEntry` (ADR-0056, ADR-0065)

Trait: `crates/camel-api/src/cache.rs:67-136`. Struct: `cache.rs:16-28`.

- C1 again: backend failure is `Err`; `get -> Ok(None)` means "definitively absent or expired — not 'I couldn't check'" (`cache.rs:5-10,76-80`).
- **In-band expiry** (ADR-0056 D2): `CacheEntry.expires_at: Option<SystemTime>`. The repository computes it from `ttl` in `set` and checks it in `get`. Native backend TTL is not used for correctness. The server-side deadline is GC only, set to `expires_at + stale_retention` (Redis `SET … EXAT`, ADR-0063 D8, `cache_repo.rs:111-123`). `peek_stale` must still return an expired-not-evicted entry (ADR-0056 D5; default retention 168h). Clock-skew caveat accepted: "not a security boundary" (D2).
- `set` is last-writer-wins plain write (ADR-0063 D8). A re-issued identical `set` is safe to retry.
- `invalidate`, `clear`, and `invalidate_prefix(prefix) -> u64`. The default impl returns `Err` naming the backend. It must NOT return `Ok(0)` (`cache.rs:117-128`). Redis does a namespaced `SCAN`+`UNLINK` and never `FLUSHDB` (ADR-0063 D9).
- `stats()` async default (`cache.rs:130-135`). `peek_row_silent` maintenance peek (`:98-109`).
- `CacheEntry.bytes` is `Vec<u8>` serialized with serde (`cache.rs:17-28`). Entry size is capped by the step `max_entry_bytes` (`cache_eip.rs:~180`).
- Payload offload (ADR-0065): a decorator `OffloadRepository` keeps the index row in the backend and the blob elsewhere (`payload = "inline"|"disk"|"redis"`; Decisions 1-7). Blob tier is a separate seam, so R2 would be a third blob tier rather than a new cache contract.
- **Singleflight** `coalesce_misses`: `InFlightMap = Mutex<HashMap<String, Arc<InFlight>>>`, in-process only (`crates/camel-processor/src/cache_eip.rs:97-109,163-180`). Coalescing is per process. It is not a storage concern and does not become cross-isolate on Workers.

### A3. `ClaimCheckRepository` (ADR-0028)

Trait: `crates/camel-api/src/claim_check.rs:26-54`. Payload is `camel_api::Message` (body + headers), not bytes. Only `MemoryClaimCheckRepository` exists (`camel-core/src/claim_check/memory_repository.rs`; no redis/redb/other impl found).

- `set` overwrites. `get` returns a clone, `Err` if key is absent. `remove` is a no-op if absent.
- **`get_and_remove` is atomic**: "Implementations MUST ensure no concurrent reader can observe the payload after `get_and_remove` returns" (`claim_check.rs:39-42`; ADR-0028 "Contract: get_and_remove is atomic").
- `push` / `pop`: key-scoped LIFO stack, separate key space from single values. `pop` on an empty stack is `Err` (`claim_check.rs:47-53`).
- No expiry (CONTEXT: "payload-owning, no expiry"). No `StepLifecycle`; a persistent backend needing connection lifecycle should implement it on the client (ADR-0028 §"Does NOT implement StepLifecycle"; ADR-0063 D12 says the Redis one needs none).
- Payload is a Claim Check, so it is by definition the LARGE-payload path. Provider row/value limits matter.

### A4. Aggregator and resequencer: **no repository port; in-process state**

- Aggregator: `AggregatorService { buckets: Arc<Mutex<HashMap<String, Bucket>>>, timeout_tasks: …<CancellationToken>, timeout_handles: …<JoinHandle<()>>, sweep_handle, … }` (`crates/camel-processor/src/aggregator.rs:132-176`). `Bucket { exchanges: Vec<Exchange>, claims: Vec<Option<InFlightClaim>>, last_updated: Instant }` (`aggregator.rs:99-104`). `grep` finds no `AggregationRepository` trait anywhere in `crates/`. State holds live `Exchange` values, in-memory `InFlightClaim` handles, tokio timers/`JoinHandle`s and `Instant`s. None of that is serializable by any existing port.
- Lifecycle: the aggregator is a side-channel with `impl StepLifecycle for AggregatorService` (`aggregator.rs:463`). Drain is described in ADR-0022 §"Aggregator: side-channel + unified drain". A route with timeouts/force-completion is split into two pipelines (ADR-0029 N2/§"Why NOT the aggregator split-route").
- Resequencer: `ResequencerService` is a bounded actor channel (default 1024) plus a post-driver (ADR-0029). The policy trait `ResequencePolicy { accept(Exchange)->Vec<Exchange>; flush(); set_timeout_tx(Sender) }` is a *behaviour* seam, not a storage port. Batch state is `Mutex<HashMap<String, Bucket>>` plus timeout tasks (`crates/camel-processor/src/resequencer/batch.rs:65-89`). Stream state is a priority queue (`resequencer/stream.rs`). Shutdown does `policy.flush()` through the post-driver (ADR-0029 "Hot-swap drain semantics").
- Both rely on timers that emit exchanges later (`set_timeout_tx`, the aggregator timeout/sweep). That needs a **wake-up source** in the host, not just storage.
- Neither state survives a restart today. There is no durable-aggregator contract in the repo.

### A5. Leadership / `master:` (ADR-0035)

- `LeadershipService::start(lock_name) -> LeadershipHandle` (`crates/camel-api/src/platform.rs:129-132`). `PlatformService` bundles `identity()`, `readiness_gate()`, `leadership()` (`platform.rs:134-139`). Selection: `PlatformCamelConfig::{Noop, Kubernetes}` (`crates/camel-config/src/context_ext.rs:906-933`).
- `LeadershipHandle` (`platform.rs:54-120`): a `watch` of `StartedLeading|StoppedLeading`, `is_leader: AtomicBool`, `leader_epoch: AtomicU64` ("monotonic fencing token — incremented on each new leader acquisition; 0 = none"), a cancel token, and `step_down()` with a 10 s teardown timeout. It assumes **an in-process task that keeps running**.
- Noop: constant epoch 1, correct only for single node (`platform.rs:155-206`; ADR-0035 §Noop backend). `start()` can be called many times per lock name, each returning an independent handle.
- Kubernetes (`crates/platforms/camel-platform-kubernetes/src/platform_service.rs`): the Lease object's `camel.io/leader-term` annotation is the epoch (`:796-799`). A takeover reads, increments, and `replace`s with `resourceVersion` optimistic concurrency, so only one pod wins and the term is server-authoritative and global (`:681-795`; ADR-0035 §Epoch Source). Renew keeps the term (`:707-740`). Create races lose on a 409 (`:693-705`). A graceful release sets `renewTime` to epoch 0 and does not delete, so the term survives (`:824-860`).
- Timing: `KubernetesPlatformConfig { lease_duration 15 s, renew_deadline 10 s, retry_period 2 s, jitter 0.2 }`, with invariants validated in `validate()` (`:36-105`). **Expiry is judged by contenders from the client-written `renewTime` against the contender's own clock** (`lease_is_expired`, `:813-822`).
- **Self-fencing by the holder**: a `tokio::spawn`'d loop (`:255-...`) keeps `last_success: Instant`. When the renewal budget (`renew_deadline`) is spent it steps down locally, even if it is partitioned and cannot reach the API server (`:323-345`; `leadership_fsm.rs:46-60`). It does not call `release_lease` on that path (`:408-412`).
- Sink-side fencing: the master component stamps `x-camel-leader-epoch` on every delegate envelope from a spawn-time snapshot (`crates/components/camel-master/src/leadership.rs:17-66`). **Sink enforcement is opt-in and deferred** (ADR-0035 invariant 3). The trust boundary is in-process (invariant 4).

### A6. TransactionManager / transacted blocks (ADR-0101): relevance only

`TransactionManager` (`crates/camel-api/src/transaction.rs:466-490`) opens a `TransactionSession` on a named SQL datasource (sqlx pool). `BEGIN` is lazy. Several route steps share one session across `await`s, with an explicit state machine (`Fresh→Active→Finalizing→Done|Detached`, `transaction.rs:~500-520`). No Cloudflare storage fits that shape (see §C4). Short answer: **none relevant**.

### A7. How named repositories are registered (model: `camel-redis-repo`)

- Registry: `NamedRegistry<T: ?Sized>` = `Mutex<HashMap<String, Arc<T>>>`, fallible `register` that rejects duplicates (`crates/camel-core/src/registry.rs:10-54`). Aliases: `IdempotentRegistry` (`registry.rs:~79`), `ClaimCheckRegistry` (`:125`). Context methods `register_idempotent_repository` / `idempotent_repository` (ADR-0023 citation table, `context.rs:329-342`). Default `"memory"` registered in the builder (`context_builder.rs:305-311`). There is no autowiring; the DSL step names the repository (ADR-0023 "No autowiring").
- Provider crate model (ADR-0063 D1): `crates/services/camel-redis-repo` implements `IdempotentRepository` + `CacheRepository` from `camel-api`. It is not a `Component`, owns no URI scheme, and has no `Lifecycle`. Registration happens at context build in `camel-config` (`crates/camel-config/src/context_ext.rs:258-300`) with `[default.cache_repo] backend = "redis"` / `[default.idempotent_repo] backend = "redis"`. Deps run `camel-api <- component <- repo-crate <- camel-config` (ADR-0063 §Forces). Test seam: a narrow `trait RepoCommandExecutor` + fake (`executor.rs:46`).
- The leadership family is separate: `crates/platforms/camel-platform-kubernetes` (a PlatformService), chosen through `PlatformCamelConfig` (`context_ext.rs:906-933`), not through repository registries.

---

## Part B. Cloudflare primitives (official docs)

### B1. Workers KV [STABLE-DOC]

Sources: https://developers.cloudflare.com/kv/concepts/how-kv-works/ , /kv/api/write-key-value-pairs/ , /kv/api/read-key-value-pairs/ , /kv/platform/limits/

- Consistency: "eventually-consistent". Changes are "usually immediately visible" where written, "not guaranteed"; elsewhere up to **60 seconds or more**. **Negative lookups are cached too**, so the delay for noticing a *created* key equals the delay for a changed one. `get()` "may return stale values". Docs say KV is "not ideal for applications where you need support for atomic operations or where values must be read and written in a single transaction", and point to Durable Objects.
- Atomic conditional write: **none**. `put(key, value, {expiration, expirationTtl, metadata})` only. The docs state "concurrent writes to the same key can end up overwriting one another" and recommend a single writer (CLI, Wrangler, **Durable Objects**, API). No compare-and-set, no put-if-absent option.
- TTL: `expirationTtl` min **60 s**. Expiration targets under 60 s are not supported. Expiry deletes the key and wins over `cacheTtl`. `cacheTtl` min 30 s.
- Per-key write rate: **1 write/s/key**; faster writes get `429`. Free: 1,000 writes/day to different keys; Paid unlimited. Reads unlimited on Paid.
- Limits: key 512 B, value **25 MiB**, metadata 1024 B, 1000 operations per Worker invocation.
- Durability: central stores, durable across isolates. Visibility is the issue, not durability.
- Failure: a write returns success or throws. Docs do not describe outcome-unknown handling for a lost response [UNVERIFIED].
- Write-after-write consistency pattern the docs suggest: route all writes for a key through a DO, read from KV elsewhere (still stale-read up to 60 s).
- **Workers KV Instant** (1 write/s per namespace, 1 MB namespace, 10,000 keys) is **private beta** [EXPERIMENTAL-BETA] (/kv/platform/limits/). Its consistency semantics are not stated on that page, so no conclusion is drawn from it.

### B2. R2 [STABLE-DOC]

Sources: https://developers.cloudflare.com/r2/reference/consistency/ , /r2/api/s3/conditional-operations/ , /r2/api/workers/workers-api-reference/ , /r2/platform/limits/ , /r2/buckets/object-lifecycles/

- Consistency: strongly consistent, global read-after-write, metadata, delete, and **list**. Concurrent unconditional `PUT`/`DELETE` to the same key: "last writer to complete wins".
- **Conditional writes are atomic** (S3 API): "R2 evaluates conditional write headers (`If-Match`, `If-None-Match` on `PutObject`) atomically, as part of the same write that commits the object … Competing conditional writes to the same key are serialized. When two or more clients concurrently issue `PutObject` with `If-None-Match: *` for a previously absent key, at most one succeeds … It is therefore safe to rely on `If-None-Match: *` for 'create-once' semantics." Losers get `412 PreconditionFailed`. Same for `CompleteMultipartUpload`. `If-Match: "<etag>"` gives compare-and-set on the current object. Caveat from the docs: if the object is deleted before a pending conditional write commits, that write can also succeed.
- Workers binding: `put(key, value, { onlyIf })` where `onlyIf` is `R2Conditional` (`etagMatches`, `etagDoesNotMatch`, `uploadedBefore`, `uploadedAfter`) **or `Headers`** ("all conditional headers aside from `If-Range` are supported"). A failed precondition returns `null` from `put()`. The explicit "atomic / serialized" wording is on the S3-API and consistency pages. That the binding path has the same atomicity is not stated in the Workers API page [UNVERIFIED]. Whether `etagDoesNotMatch: "*"` is accepted in the object form is not documented [UNVERIFIED]. The `Headers` form with `If-None-Match: *` is the documented route.
- **Unknown-outcome caveat is documented**: a negative read does not prove an earlier in-flight `PutObject` failed. The docs recommend retrying with `If-None-Match: *`, which "fails with 412 if the ambiguous write did in fact commit". That is exactly the SET-NX ambiguity of ADR-0063 D7. A retry cannot tell "I committed" from "someone else committed" unless the object carries a per-attempt token you can compare [inference].
- TTL: no per-object TTL. Bucket lifecycle rules in days; "typically removed within 24 hours of the expiration value". So expiry would have to be in-band (as ADR-0056 already requires).
- Limits: key 1,024 B, metadata 8,192 B, object 5 TiB, single PutObject up to 5 GiB, **max concurrent writes to the same key: 1/s**, bucket-management ops 50/s.
- Durability across isolate restarts: yes, object store.
- No transactions across keys.

### B3. D1 [STABLE-DOC]; read replication: Sessions API is described as sequential consistency and the page links a "…read-replication-beta" blog post, but I did not find an explicit beta/GA label on the doc page [UNVERIFIED]

Sources: https://developers.cloudflare.com/d1/worker-api/d1-database/ , /d1/sql-api/sql-statements/ , /d1/best-practices/query-d1/ , /d1/best-practices/read-replication/ , /d1/best-practices/retry-queries/ , /d1/platform/limits/

- Model: SQLite. **Each database is "inherently single-threaded, and processes queries one at a time"**, backed by one Durable Object. A full queue returns an "overloaded" error. Writes go to one primary.
- Transactions: **no interactive transactions.** `BEGIN/COMMIT/ROLLBACK/SAVEPOINT` are rejected via Worker binding and REST. `env.DB.batch([...])` runs the statements in order "in one SQLite transaction"; if a statement fails or D1 cannot commit, none take effect. You cannot branch on a read result inside one batch. The docs note a `SELECT`-then-`UPDATE` pair is a race and tell you to use a single conditional statement (`UPDATE … WHERE … RETURNING`, "D1 applies the check and the write together"; `first()` is `null` when no row matched). For read-branch-write they point to a SQLite-backed DO with `transactionSync()`.
- Atomic create-if-absent: a unique key plus `INSERT … ON CONFLICT DO NOTHING` (documented pattern in /d1/best-practices/retry-queries/, which also runs a following `SELECT` inside one `batch()`). Whether the insert happened is derivable from the result metadata [inference, `meta.changes`; not re-verified on that page].
- Consistency/visibility: with no Sessions API all queries hit the primary. With read replication, replicas are async and "may be arbitrarily out of date". `withSession(bookmark | "first-unconstrained" | "first-primary")` gives sequential consistency by bookmarks; `first-primary` forces the primary.
- **Unknown outcome is documented**: "D1 may commit a write even if your application times out waiting for it … A dropped connection or a 5xx response can also leave you unsure". D1 auto-retries read-only queries up to 2 more times; writes are not auto-retried. Recommended fix: a stable idempotency key stored in the DB.
- TTL: none native (use an in-band expiry column).
- Limits: DB 10 GB (Paid); **row/string/BLOB 2 MB**; statement 100 KB; 100 bound params; query duration 30 s; 1000 queries per Worker invocation (a `batch()` counts as one).
- Durability: yes. Point-in-time restore 30 days (Time Travel).

### B4. Durable Objects [STABLE-DOC]

Sources: https://developers.cloudflare.com/durable-objects/concepts/what-are-durable-objects/ , /durable-objects/concepts/durable-object-lifecycle/ , /durable-objects/platform/known-issues/ , /durable-objects/api/alarms/ , /durable-objects/api/sqlite-storage-api/ , /durable-objects/best-practices/rules-of-durable-objects/ , /durable-objects/platform/limits/ , /durable-objects/reference/in-memory-state/

- Actor: globally-unique name/ID → one instance with attached storage. "Durable Objects are single-threaded and cooperatively multi-tasked." Storage is "durable, transactional, and strongly consistent" and private to the instance. SQLite-backed storage is recommended for new namespaces (up to 10 GB per object). The legacy KV-backed backend is not available for new accounts.
- Storage API: "Each method is implicitly wrapped inside a transaction, such that its results are atomic and isolated from all other storage operations." `transactionSync()` gives a synchronous multi-statement transaction that cannot contain async calls (cited by the D1 page).
- **Input gates / output gates**: while a storage operation executes, "no other requests can interleave". Output gates hold outgoing messages (responses, fetches) until pending storage writes complete, so clients "never see confirmation of data that has not been persisted". Interleaving is possible across other `await`s (e.g. `fetch`). A cursor held across an `await` has no snapshot guarantee.
- **Compare-and-set / lease with TTL**: yes, by program logic in the object. Read the lease row, test holder/expiry, write the new row, all in one gated critical section. A single `setAlarm()` (one alarm per object; "setAlarm" overrides) can be used to wake the object when the lease expires. Alarms: "guaranteed at-least-once execution", retried with exponential backoff from 2 s, **up to 6 retries** (so catch errors and re-arm), only one `alarm()` runs at a time per object, handler wall time up to 15 min. There is no native key TTL; expiry is DIY (in-band timestamp and/or alarm).
- **Global uniqueness: official wording** (/durable-objects/platform/known-issues/): "Global uniqueness guarantees there is only a single instance of a Durable Object class with a given ID running at once, across the world. **Uniqueness is enforced upon starting a new event … and upon accessing storage.** After an event is received, if the event takes some time to execute and **does not ever access its durable storage, then it is possible that the Durable Object may no longer be current**, and some other instance … will have been created elsewhere. If the event accesses storage at this point, it will receive an exception. If the event completes without ever accessing storage, **it may not ever realize** that the Durable Object was no longer current. A Durable Object may be replaced in the event of a **network partition or a software update**." Lifecycle page: on shutdown, in-flight requests that touch storage "will be stopped immediately and return an error to maintain Durable Objects global uniqueness".
  - Caveat in plain words: at most one instance can *commit to its storage* at a time, but a replaced instance can still run non-storage side effects (e.g. outbound `fetch`) until it next touches storage or is torn down. The guarantee fences storage, not arbitrary external effects.
- Eviction / hibernation: idle ~10 s → hibernation (in-memory state discarded; constructor re-runs on the next event). Non-hibernateable idle objects are evicted after 70-140 s. Pending I/O or `setTimeout` can keep an object in memory, but each operation holds it for at most 15 min. Objects "migrate among healthy servers"; shutdown can be caused by code updates, runtime updates, or placement decisions. **In-memory state is not durable.**
- Locality: created near the first requester; `locationHint` and `jurisdiction` can influence it; first access of a *named* object can cost "up to a few hundred milliseconds" for the uniqueness check (namespace `newUniqueId` page).
- Limits: soft **1,000 req/s per object** ("not guaranteed throughput"), 10 GB per object, key+value combined ≤ 8 MB on the KV API, CPU 30 s per invocation (configurable to 5 min), WebSocket Hibernation API available (the object can push to connected clients while hibernated).
- Clocks: in Workers (incl. DOs) `Date.now()`/`performance.now()` "only advance … after I/O occurs" (/workers/runtime-apis/performance/). Whether a storage access counts as the I/O that advances the clock was not stated [UNVERIFIED]. Do not assume sub-second lease precision.
- Retry ambiguity: an RPC to a DO whose response is lost is the same unknown-outcome problem. The docs state alarm and storage semantics, not a client idempotency key [UNVERIFIED].

### B5. Queues [STABLE-DOC]

Sources: https://developers.cloudflare.com/queues/reference/delivery-guarantees/ , /queues/reference/how-queues-works/ , /queues/configuration/batching-retries/ , /queues/configuration/dead-letter-queues/ , /queues/configuration/consumer-concurrency/ , /queues/platform/limits/

- **At-least-once** by default; "in rare occasions, may be delivered more than once". Docs recommend a unique message ID and idempotent downstream writes.
- **No ordering guarantee**: "Queues does not guarantee that messages will be delivered to a consumer in the same order in which they are published."
- Batching: `max_batch_size` default 10 (max 100), `max_batch_timeout` default 5 s (max 60 s). `ack()` / `retry()` per message; the whole batch retries on a thrown error. Retries up to 100 (default 3); DLQ after `max_retries` (otherwise the message is deleted); `delaySeconds` up to 24 h. One active consumer per queue; push consumers autoscale (max concurrency 250).
- Limits: message 128 KB, retention up to 14 days, 5,000 msg/s per queue, consumer wall time 15 min.
- No keyed state, no conditional operations. It is a transport/buffer.

### B6. Workflows (relevance only) [STABLE-DOC page presence; GA/beta label not read → treat status as UNVERIFIED]

Sources: https://developers.cloudflare.com/workflows/build/rules-of-workflows/ , /workflows/reference/limits/ , /workflows/build/workers-api/

- Durable multi-step execution. Steps are "individually retryable", and the docs ask for idempotent steps because a step may be retried and still have committed externally. Instance IDs are unique (`instance.already_exists`). Step result ≤ 1 MiB, state per instance 100 MB (Free) / 1 GB (Paid), `step.sleep` up to 365 days, up to 10,000 steps (default).
- It is an **execution/orchestration** primitive for one linear instance, not a keyed atomic store and not a lease. It does not map to the `IdempotentRepository`, `CacheRepository` or `ClaimCheckRepository` contracts. It could host a long-running route-ish flow (an execution-environment question), which is outside this note.

---

## Part C. Mapping

### C1. Table

Legend: **E** = can express exactly; **R** = can express with restrictions (stated); **X** = cannot.

| rust-camel contract | KV | R2 | D1 | Durable Object | Queues |
|---|---|---|---|---|---|
| **Idempotent reservation** (ADR-0099: atomic `add` -> bool, `contains` Err-on-failure, `remove`, no TTL, no re-issue after unknown outcome) | **X** — no CAS/put-if-absent; reads stale up to 60 s and negative lookups are cached, so `add` cannot return a truthful bool and `contains` can return `false` for a key another location already added | **R** — `If-None-Match: *` is documented atomic create-once (S3 API; binding path via `onlyIf` Headers [UNVERIFIED atomic wording]); strong `head`/`list`/`delete`. Restrictions: 1 write/s/key, object-store latency/op cost, unknown outcome on lost response → must return `Err` (docs warn a retry gets 412), `clear()` = list+delete (non-atomic, bounded) | **R** — unique key + `INSERT … ON CONFLICT DO NOTHING` is one atomic statement on a single-writer primary; `contains` must read the primary (`withSession("first-primary")` if replicas on). Restrictions: unknown outcome on timeout (docs), single-threaded DB throughput, 10 GB cap | **E** (as a coordinator) — single-threaded object with gated storage gives a linearizable `add` per instance; shard by key hash to scale. Restrictions: ~1k req/s soft cap per object; `clear()` over shards is not atomic; RPC lost response is still unknown-outcome (can be hardened with a stored attempt token [inference]); the in-process pending/in_flight rollback state (ADR-0099 §4) is still host memory | **X** — no keyed state, no conditional ops, at-least-once + unordered |
| **Idempotent plain add** (lazy mode: `contains` then post-success `add`, best-effort per ADR-0099 §6) | **X as written** (`add`'s bool is part of the trait). A *new* explicit "best-effort, up to 60 s+ duplicate window" contract could use KV; not today's contract | **R** — same as above; lazy mode tolerates the contains/add race by design | **R** — as above | **E / R** — as above, but heavy for a best-effort path | **X** |
| **Cache get/set/TTL** (in-band `expires_at`, `peek_stale`, `invalidate_prefix`, stats) | **R** — the natural fit for a cache: `expirationTtl` ≥ 60 s (ok because retention is 168 h GC-only). Restrictions: stale `get` up to 60 s and cached negatives, so `invalidate`/`invalidate_prefix` visibility lags (a stale hit after invalidate); 1 write/s/key; `list(prefix)` is the only prefix op and is not strongly consistent [UNVERIFIED for list]; no stats/bytes; `bytes` serde as a number array would inflate (store binary + metadata) | **R** — strong; prefix `list`+delete is exact; value in-band `expires_at`; lifecycle rules too coarse for TTL (days, ~24 h lag) so GC only; 1 write/s/key; per-op latency and cost; also a plausible **blob tier for ADR-0065 offload** | **R** — row ≤ 2 MB; prefix invalidate by range delete; single-threaded DB; fine for small entries | **R** — works but needless; per-object caps; only if the cache must be strongly consistent/shared | **X** |
| **Claim check** (`set/get`, atomic `get_and_remove`, LIFO `push/pop`, `Message` payload, no TTL, large payloads) | **X** — `get_and_remove` and `pop` cannot be atomic; eventual reads | **R** — `set/get/remove` exact, 5 TiB objects. `get_and_remove`: no documented atomic get+delete; a claim-once marker via `If-None-Match: *` on `{key}.claimed` is a two-phase workaround (crash between claim and delete leaves a tombstone). `push/pop`: single stack object with `If-Match` CAS loop; throttled by 1 write/s/key | **R** — `DELETE … RETURNING` / `UPDATE … RETURNING` single-statement atomicity matches `get_and_remove`/`pop` [inference: the docs show `UPDATE … RETURNING`; `DELETE … RETURNING` not verified]. Restriction: **2 MB per row**, which is a real limit for claim-check payloads | **R/E** — exact atomic `get_and_remove`/stack inside one object; limits: 8 MB key+value (KV API), 10 GB per object | **X** |
| **Aggregate state** (buckets of `Exchange` + claims + timers + completion predicate; no port) | **X** | **R** — bucket object with `If-Match` CAS is possible but 1 write/s/key makes a hot correlation key unusable; no timer; needs `Exchange` serialization | **R** — append + completion check in one batch/conditional statement is possible; no timer/wake-up; needs `Exchange` serialization; row ≤ 2 MB | **R (best fit)** — single-threaded per correlation key, storage + `setAlarm()` for completion timeout. Restrictions: one alarm per object (multiplex), alarm retries capped at 6, `Exchange` serialization (e.g. `Body::Stream` is not serializable), cold start/locality latency, and completion must **push** into the route (DO→Worker call or Queue) | **X** (a batch of up to 100 / 60 s is not a correlation-key bucket and is unordered) |
| **Resequencer buffer** (batch buckets or stream priority queue, gap timers, `flush`) | **X** | **X/R** — CAS on a single object; unusable under contention | **R** — can hold ordered rows; no timers | **R** — strict ordering via one actor per correlation key + alarm for gap timeout; needs a push channel back to the route (`set_timeout_tx` analogue) | **X** — no ordering guarantee |
| **Leadership lease with epoch fencing** (ADR-0035) | **X** — no CAS, 60 s staleness, 60 s min TTL | **R** — `If-Match` CAS on a lease object with an epoch counter in the body gives a K8s-Lease-like acquire/renew/takeover. Restrictions: contenders judge expiry from client-written time and their own clock (as K8s does), 1 write/s/key, **needs a holder-side renewal loop** | **R** — one conditional `UPDATE … WHERE expired` plus `term = term + 1` is atomic; the DB can supply a single clock source [inference]. Needs a holder-side loop; read via `first-primary` | **R (best coordinator)** — see §C5. Restrictions: holder-side loop still required; clock; fencing only covers storage | **X** |

### C2. Do the EXISTING ports express what is needed?

- **Idempotent reservation / plain add: yes, the port is sufficient** for R2, D1, and a DO-fronted store. Required behaviour is "atomic bool `add`, `Err` on unknown outcome". The provider need not re-issue (ADR-0063 D7 applies unchanged: R2 explicitly confirms an ambiguous write can later commit). KV is excluded by contract, not by API shape.
  - Gap that no provider can close on its own: the **pending/in_flight rollback set is process memory** (`idempotent_consumer.rs:136-138`). On an evictable host a failed-rollback key is forgotten, which re-opens ADR-0099 hazard 1. That is a **NEW contract** question (persist pending rollbacks, or make eager reserve/rollback a provider-level operation), and it applies to any host that can restart, including K8s pods with a non-persistent repo today.
- **Cache: yes, the existing port is sufficient.** It is backend-agnostic by design (in-band expiry, GC-only server TTL, default-Err `invalidate_prefix`). KV can satisfy the signatures, and the violation is semantic only (stale hit after invalidate; "`Ok(None)` is definitive absent"), so a KV cache repo should document a relaxed consistency mode or pair with a DO for writes (/kv/concepts/how-kv-works/ suggests exactly that).
- **Claim check: yes** for R2/D1/DO in signature terms. `get_and_remove` and `pop` atomicity are the hard parts. Payload size decides the provider (D1 2 MB is too small; R2 or a DO).
- **Aggregate state: NO existing port.** A NEW contract is required (an aggregation-repository analogue with serializable bucket/exchange and completion-wake-up semantics), plus a serialization contract for `Exchange`. The `StepLifecycle` drain (ADR-0022) already covers shutdown, but not durability.
- **Resequencer: NO storage port.** `ResequencePolicy` is a behaviour seam (accept/flush/timeout channel). A DO-hosted policy is conceivable but is a design of its own (push channel, serialization). Treat as NEW.
- **Leadership: the existing `LeadershipService` / `LeadershipHandle` contract can express a DO-based lease** (the handle is just events + `is_leader` + epoch + `step_down`), **provided the holder is a long-lived process** (§C5). No new trait is required for that holder. A Worker-isolate holder needs a different contract (§C5).

### C3. Where does a Cloudflare provider belong?

- **Repository-shaped providers (idempotent, cache, claim check) → a repository service crate in `crates/services/`**, exactly the ADR-0063 shape: contract in `camel-api`, impl outside `camel-core`, registered by name at context build via `camel-config` (`idempotent_repo.backend`, `cache_repo.backend`), no `Component`, no `Lifecycle`. The provider/environment split decides the transport seam (an executor trait like `RepoCommandExecutor`): R2 via S3-compatible HTTP from native, or via `env` bindings from a Worker (needs the `Send` policy, REPORT.md:27). That seam is where "provider vs. execution environment" is resolved, not in the repository trait.
- **Leadership → a platform-level provider**, not a repository crate. `LeadershipService` lives with `PlatformService` (`platform.rs:129-139`) and is selected by `PlatformCamelConfig` (`context_ext.rs:906-933`), a family modelled by `crates/platforms/camel-platform-kubernetes`. A DO lease would be a new `crates/platforms/…` provider implementing `LeadershipService` (`PlatformService` bundles identity + readiness + leadership, so composition with the Noop readiness gate and an identity would be needed).
- **Aggregate/resequencer** state would be a new port plus a provider family of its own, and it requires execution-environment support (wake-ups), so it is not a drop-in extension of the repository crate.
- **Transacted blocks (ADR-0101):** `TransactionSession` needs a lazy interactive `BEGIN` shared across many `await`s with commit/rollback by the block owner. D1 rejects `BEGIN/COMMIT` and only offers closed `batch()`. A DO's `transactionSync()` cannot contain async work. **No Cloudflare storage option implements it.** The only possibly relevant route is Postgres via Hyperdrive, which was not researched here and is an execution-environment/connectivity topic [UNVERIFIED].

### C4. Provider vs. environment summary

| | Native process (K8s/VM) | Workers isolate (wasm32) |
|---|---|---|
| Idempotent/cache/claim-check on R2 | S3-compatible API, conditional headers documented | `env` binding; `!Send` futures |
| On D1 | REST API; no idempotency key; ambiguous writes on timeout | binding; `batch()` |
| On DO | through a Worker/HTTPS front door you write | direct stub RPC |
| Aggregate/resequencer state | in-process today; durable only with a NEW port | per-isolate, evicted at will (REPORT.md:156); needs DO + alarms |
| Leadership | tokio loop works (K8s Lease today; a DO lease would work) | **no background loop** (see §C5) |

### C5. Could a Durable-Object-based lease be a legitimate `master:` coordination provider?

**Yes, with a precise scope: DO as the lock/lease *authority* for a holder that is a long-lived process. No, if the holder is a plain Worker isolate. And a DO is not a drop-in K8s Lease.**

What a DO provides: a single linearizable authority per lease name (single-threaded, gated storage), a durable record `{holder, term, expires_at}`, a strictly increasing `term` (increment on takeover, in the same gated section), alarms for proactive expiry, and (via the WebSocket Hibernation API) a way to push loss notifications. That is enough for ADR-0035's epoch semantics: the term is server-authoritative and monotonic, like the K8s `camel.io/leader-term` annotation.

Differences from the Kubernetes Lease (`platform_service.rs`):

| Aspect | K8s Lease (today) | DO lease |
|---|---|---|
| Atomicity | `replace` with `resourceVersion` → 409 on lost race (`:725-795`) | single-threaded object; no 409 loop needed |
| Clock | `renewTime` written by the holder; **contenders compare it with their own clock** (`lease_is_expired`, `:813-822`) → clock-skew sensitive, slack via `lease_duration − renew_deadline ≥ retry_period` (`:56-93`) | the DO can judge expiry with ONE clock (its own), removing cross-node skew. Workers' `Date.now()` advances only after I/O, so precision is coarse [UNVERIFIED how storage I/O affects it] |
| Epoch | annotation counter, server-authoritative | counter in DO storage; also each new incarnation could bump a generation in the constructor [inference] |
| Fencing scope | `x-camel-leader-epoch` stamped by the master bridge; sink enforcement opt-in/deferred (ADR-0035) | same sink contract. Plus: DO global uniqueness fences *its own storage* only. A replaced instance "may not ever realize" it is stale if it never touches storage (known-issues). Side effects outside the DO are not fenced by the DO |
| Ownership transfer | holder writes release (`renewTime`=epoch 0) preserving the term (`:824-860`); otherwise takeover on expiry | release RPC, or alarm-driven expiry; transfer is cleaner (the authority can notify), but the DO itself can be *replaced* during a partition/update, so the lease must live in durable storage, never in memory |
| Who detects loss | **the holder**, locally, by a monotonic `Instant` budget. It self-fences even when fully partitioned (`:323-345`, `leadership_fsm.rs:46-60`) | the holder must **still** self-fence by its own timer. The DO can only expire the lease server-side and notify if reachable. A partitioned holder cannot hear the DO, so the safety margin must be enforced by the holder's own local deadline, as in K8s |
| Transport | in-cluster API server client | extra network hop: pod → Worker → DO (auth, TLS, region latency; first-access up to hundreds of ms for a named object) |
| Cost / quota | API server | per request + duration; soft 1k req/s per object (not a concern for a lease) |
| Extra identity/readiness | Provided by `PlatformService` (K8s) | Not provided; needs composition |

**Can a Worker isolate run the renewal loop?** Not as a persistent in-process loop:
- HTTP-triggered invocations run while the client is connected; `waitUntil()` extends only up to 30 s after the response/disconnect (/workers/runtime-apis/context/). Cron Triggers have a 15 min wall limit per invocation and minute-granularity schedules (/workers/configuration/cron-triggers/; also /queues/platform/limits/ wall-time table). Queue consumers 15 min.
- Isolates are evictable and may be many at once. There is no single stable process to hold `is_leader` or step down locally. The repo's own spike notes `StepLifecycle::start`, spawn and clock are gaps on Workers (`REPORT.md:156`).
- So `LeadershipHandle`'s model (in-process task + `AtomicBool` + `AtomicU64`) does not fit a Worker holder. If the *route itself* runs inside a DO (execution environment = DO), then "being the only live DO instance" replaces the lease and alarms drive timers; but then the guarantee is DO uniqueness (storage-fenced, partition/update caveat), and the sinks still need the epoch check. That is a different design (DO as execution environment), not a `master:` lease provider.

Verdict: a DO-backed `LeadershipService` is **legitimate** when rust-camel nodes are long-lived processes (K8s pods, VMs, containers) and the DO is a remote lease authority. It is **not** equivalent to a K8s Lease (single remote authority vs. cluster API object; different clock model; the DO is replaceable during partitions; no in-cluster identity/readiness). It is **not** a way to give a Worker isolate leadership, because renewal and self-fencing need a persistent local timer. In any case the safety claim stays "epoch + sink-side check" (ADR-0035), not "only one active node".

---

## Open items / not verified

- R2 Workers-binding atomicity for `onlyIf` with `If-None-Match: *` (docs state atomicity for S3 API `PutObject`/`CompleteMultipartUpload`).
- Whether `R2Conditional.etagDoesNotMatch: "*"` is accepted.
- D1 `meta.changes` as the "inserted?" signal and `DELETE … RETURNING` support (docs show `UPDATE … RETURNING`).
- D1 read replication GA/beta label; KV `list` consistency; whether DO storage access advances `Date.now()`.
- DO client-side idempotency key for lost RPC responses (not documented). Attempt-token hardening is an inference.
- Workflows GA/beta label; Hyperdrive.
- Everything in §C5 "inference" rows is design reasoning, not documented guarantees.
