//! Redis-backed `IdempotentRepository` for the Idempotent Consumer EIP.
//!
//! [`RedisIdempotentRepository`] owns the namespaced key layout
//! (`{key_prefix}:{name}:{key}`) and the [`RepoCommandExecutor`] transport
//! seam. `add` is a single non-retried `SET NX` (Contract C1 — see
//! [`RedisIdempotentRepository::add`]); `contains`/`remove` go through
//! [`execute_retry_safe`] because they are safe to re-issue; `clear` is a
//! scoped `SCAN` + `UNLINK` walk that never touches other repositories'
//! keys or issues FLUSH commands.
//!
//! # Fenced state encoding
//!
//! `Committed` is the unchanged legacy encoding: the value `1` with no TTL,
//! readable by the previous version. A claim is `claimed:{token}` written
//! with a `PX <millis>` expiry. `claim`/`take_over`/`commit`/`release` are
//! one-shot server-side compare-and-set `EVAL` scripts: each is issued
//! exactly once per call (never re-issued on a transient failure), so a
//! detached write carries its token check with it. `contains` reads the
//! value with `GET`: `1` is committed, a `claimed:` value or a missing key
//! is not, and any other value is an error.

use crate::connection;
use crate::executor::RepoCommandExecutor;
use crate::executor::execute_retry_safe;
use crate::executor::scan_unlink_pattern;
use crate::is_transient_redis_error;
use crate::namespaced;
use crate::validate_namespace_token;
use async_trait::async_trait;
use camel_api::CamelError;
use camel_api::ClaimOutcome;
use camel_api::CommitOutcome;
use camel_api::ComponentMetrics;
use camel_api::IdempotentRepository;
use camel_api::ReleaseOutcome;
use camel_api::ReservationToken;
use camel_api::TakeOverOutcome;
use camel_api::validate_reservation_ttl;
use camel_component_redis::RedisEndpointConfig;
use std::sync::Arc;
use std::time::Duration;

/// Prefix of a claimed value: `claimed:{token}`.
const CLAIMED_PREFIX: &str = "claimed:";

/// Claim-if-absent CAS. `ARGV[1]` is the claimed value, `ARGV[2]` the PX
/// millis. Replies `claimed`, `committed`, or `held:{value}`.
const CLAIM_SCRIPT: &str = "local v = redis.call('GET', KEYS[1]) if v == false then redis.call('SET', KEYS[1], ARGV[1], 'PX', ARGV[2]) return 'claimed' end if v == '1' then return 'committed' end return 'held:' .. v";

/// Take over a held claim. `ARGV[1]` is the old claimed value, `ARGV[2]`
/// the new one, `ARGV[3]` the PX millis. Replies `taken`, `absent`,
/// `committed`, or `held:{value}`.
const TAKE_OVER_SCRIPT: &str = "local v = redis.call('GET', KEYS[1]) if v == false then return 'absent' end if v == '1' then return 'committed' end if v == ARGV[1] then redis.call('SET', KEYS[1], ARGV[2], 'PX', ARGV[3]) return 'taken' end return 'held:' .. v";

/// Claim-to-committed CAS. `ARGV[1]` is the caller's claimed value.
/// Replies `1` on success, `0` otherwise.
const COMMIT_SCRIPT: &str = "if redis.call('GET', KEYS[1]) == ARGV[1] then redis.call('SET', KEYS[1], '1') return 1 end return 0";

/// Delete-the-callers-claim CAS. `ARGV[1]` is the caller's claimed value.
/// Replies `1` on success, `0` otherwise.
const RELEASE_SCRIPT: &str =
    "if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('DEL', KEYS[1]) end return 0";

/// Redis-backed idempotent repository (see module docs).
pub struct RedisIdempotentRepository {
    name: String,
    key_prefix: String,
    executor: Arc<dyn RepoCommandExecutor>,
    metrics: ComponentMetrics,
    /// Outcome-bearing commands lost to a transient failure (rc-2or1): each
    /// increment is one `add` (unknown SET NX answer) or one fenced `EVAL`
    /// (claim/take_over/commit/release, unknown script outcome), and each
    /// refreshed the connection for the NEXT call. An operator watching this
    /// climb is in (or recovering from) a failover loop.
    transient_refreshes: std::sync::atomic::AtomicU64,
}

impl RedisIdempotentRepository {
    /// Connect to `endpoint` and build the repository.
    ///
    /// Validates `name` and `key_prefix` before any network I/O, then
    /// eagerly connects (one topology resolution — see `connection`).
    /// `metrics` — component-operations facade used to observe transient
    /// classifications on this repository's paths.
    pub async fn connect(
        name: &str,
        endpoint: &RedisEndpointConfig,
        key_prefix: &str,
        metrics: ComponentMetrics,
    ) -> Result<Self, CamelError> {
        validate_namespace_token("repository name", name)?;
        validate_namespace_token("key_prefix", key_prefix)?;
        let executor = connection::connect_executor(endpoint).await?;
        let repository = Self::with_executor(name, key_prefix, Arc::new(executor), metrics)?;
        // Fenced operations require server-side scripts: a server whose ACL
        // denies EVAL cannot provide the atomic CAS they rely on, and there
        // is no unfenced fallback. Fail startup loudly.
        repository.verify_script_capability().await?;
        Ok(repository)
    }

    /// Per-instance count of outcome-bearing commands lost to transient
    /// failures (rc-2or1): `add`'s SET NX and the four fenced EVAL scripts
    /// (claim/take_over/commit/release). Each count refreshed the connection
    /// for the next call. The fleet-wide view is the component-operations
    /// family counter emitted through the [`ComponentMetrics`] facade
    /// threaded at construction; this accessor remains for direct inspection
    /// and tests.
    pub fn transient_refresh_count(&self) -> u64 {
        self.transient_refreshes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Test seam: build the repository around an injected executor.
    ///
    /// Sync and network-free; validates both namespace tokens first — the
    /// name is part of every SCAN pattern, so glob metacharacters in it
    /// would break `clear` scoping. `metrics` — component-operations facade
    /// used to observe transient classifications on this repository's paths.
    ///
    /// The script-capability check runs in [`Self::connect`]; this seam
    /// skips it so unit tests can drive the scripts through
    /// [`RepoCommandExecutor`] doubles.
    pub(crate) fn with_executor(
        name: &str,
        key_prefix: &str,
        executor: Arc<dyn RepoCommandExecutor>,
        metrics: ComponentMetrics,
    ) -> Result<Self, CamelError> {
        validate_namespace_token("repository name", name)?;
        validate_namespace_token("key_prefix", key_prefix)?;
        Ok(Self {
            name: name.to_string(),
            key_prefix: key_prefix.to_string(),
            executor,
            metrics,
            transient_refreshes: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Issue one fenced `EVAL` (`numkeys=1`) and return its raw reply.
    ///
    /// Fenced operations are outcome-bearing: a lost reply leaves the write
    /// unknown, so the script is NEVER re-issued (Contract C1, same rule as
    /// [`Self::add`]). A transient failure bumps the per-instance counter,
    /// records one failure observation under `op`, refreshes the connection
    /// best-effort for the NEXT call, and returns the error unchanged.
    async fn eval_once(
        &self,
        op: &'static str,
        script: &str,
        key: &str,
        args: &[String],
    ) -> Result<redis::Value, CamelError> {
        let mut cmd = redis::Cmd::new();
        cmd.arg("EVAL").arg(script).arg(1).arg(key);
        for arg in args {
            cmd.arg(arg.as_str());
        }
        match self.executor.execute(cmd).await {
            Ok(value) => Ok(value),
            Err(err) if is_transient_redis_error(&err) => {
                self.transient_refreshes
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.metrics.observe(op, true);
                tracing::debug!(
                    repository = %self.name,
                    operation = op,
                    error = %err,
                    "idempotent fenced operation lost to transient failure; connection refreshed for next call"
                );
                let _ = self.executor.refresh().await;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    /// Probe server-side script capability with `EVAL "return 1" 0`.
    ///
    /// Called from [`Self::connect`] after the eager transport connect, so a
    /// server or ACL that denies scripts fails repository startup loudly —
    /// there is no unfenced fallback. The probe travels the retry-safe path
    /// (re-issuing a pure `return 1` is harmless) under the
    /// `"script_check"` operation label.
    pub(crate) async fn verify_script_capability(&self) -> Result<(), CamelError> {
        let mut cmd = redis::Cmd::new();
        cmd.arg("EVAL").arg("return 1").arg(0);
        match execute_retry_safe(&self.executor, cmd, &self.metrics, "script_check").await {
            Ok(_) => Ok(()),
            Err(e) => Err(CamelError::Io(format!(
                "redis script capability check failed at connect (EVAL denied by server or ACL?): {e}"
            ))),
        }
    }
}

/// Decode a script's string reply (`BulkString`, `SimpleString`, or
/// `Okay`) into owned text; any other RESP shape is an unexpected reply.
fn value_to_string(value: redis::Value) -> Result<String, CamelError> {
    match value {
        redis::Value::BulkString(bytes) => String::from_utf8(bytes)
            .map_err(|e| CamelError::Io(format!("non-UTF-8 script reply: {e}"))),
        redis::Value::SimpleString(text) => Ok(text),
        redis::Value::Okay => Ok("OK".to_string()),
        other => Err(CamelError::Io(format!(
            "unexpected script reply: {other:?}"
        ))),
    }
}

#[async_trait]
impl IdempotentRepository for RedisIdempotentRepository {
    fn name(&self) -> &str {
        &self.name
    }

    /// Insert `key` if absent — ONE `SET <key> 1 NX`, never retried.
    ///
    /// # Contract C1 — an unknown outcome surfaces as `Err`
    ///
    /// A transient transport failure (for example a response lost during a
    /// sentinel failover) leaves the outcome of the `SET NX` unknown: the
    /// write may already have been applied when the connection dropped.
    /// Re-issuing the `SET NX` is forbidden — the retry would hit the key
    /// inserted by the first attempt and reply Nil, so the caller would
    /// receive `Ok(false)` ("already processed") for a message whose first
    /// insert actually succeeded, and the Idempotent Consumer would
    /// silently skip a message it never processed.
    ///
    /// Therefore the command is issued exactly once per call: on a
    /// transient failure `add` returns `Err(CamelError::Io)` immediately
    /// and refreshes the connection (best-effort, ignoring refresh
    /// errors) so the NEXT call starts healthy. `Ok(true)`/`Ok(false)`
    /// are returned only when the server's answer is actually known.
    async fn add(&self, key: &str) -> Result<bool, CamelError> {
        let mut cmd = redis::Cmd::new();
        cmd.arg("SET")
            .arg(namespaced(&self.key_prefix, &self.name, key))
            .arg(1)
            .arg("NX");
        match self.executor.execute(cmd).await {
            // RESP2 +OK arrives as the dedicated `Value::Okay` status
            // variant (redis 1.x never maps +OK to SimpleString); RESP3
            // may return it as a bulk string.
            Ok(redis::Value::Okay) => Ok(true),
            Ok(redis::Value::SimpleString(s)) if s == "OK" => Ok(true),
            Ok(redis::Value::BulkString(ref bytes)) if bytes.as_slice() == b"OK" => Ok(true),
            // NX not applied: the key already existed.
            Ok(redis::Value::Nil) => Ok(false),
            Ok(other) => Err(CamelError::Io(format!(
                "unexpected SET NX reply: {other:?}"
            ))),
            Err(err) if is_transient_redis_error(&err) => {
                // Refresh for the NEXT call only — the outcome-bearing
                // SET NX is never re-issued (see the doc comment above).
                self.transient_refreshes
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.metrics.observe("add", true);
                tracing::debug!(
                    repository = %self.name,
                    error = %err,
                    "idempotent add lost to transient failure; connection refreshed for next call"
                );
                let _ = self.executor.refresh().await;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    async fn contains(&self, key: &str) -> Result<bool, CamelError> {
        let mut cmd = redis::Cmd::new();
        cmd.arg("GET")
            .arg(namespaced(&self.key_prefix, &self.name, key));
        // GET is a safe-to-re-issue read, so the retry-safe path is
        // correct here — unlike add (see add's doc comment).
        match execute_retry_safe(&self.executor, cmd, &self.metrics, "contains").await? {
            redis::Value::BulkString(bytes) if bytes.as_slice() == b"1" => Ok(true),
            redis::Value::Nil => Ok(false),
            redis::Value::BulkString(bytes) if bytes.starts_with(CLAIMED_PREFIX.as_bytes()) => {
                Ok(false)
            }
            other => Err(CamelError::Io(format!(
                "unexpected GET reply for contains: {other:?}"
            ))),
        }
    }

    async fn remove(&self, key: &str) -> Result<(), CamelError> {
        let mut cmd = redis::Cmd::new();
        cmd.arg("UNLINK")
            .arg(namespaced(&self.key_prefix, &self.name, key));
        // UNLINK is idempotent, so the retry-safe path is correct here.
        match execute_retry_safe(&self.executor, cmd, &self.metrics, "remove").await? {
            redis::Value::Nil | redis::Value::Int(_) => Ok(()),
            other => Err(CamelError::Io(format!(
                "unexpected UNLINK reply: {other:?}"
            ))),
        }
    }

    async fn clear(&self) -> Result<(), CamelError> {
        scan_unlink_pattern(
            &self.executor,
            &format!("{}:{}:*", self.key_prefix, self.name),
            &self.metrics,
            "clear",
        )
        .await?;
        Ok(())
    }

    /// Claim `key` for `token` with one server-side CAS script.
    ///
    /// Absent (or expired) key: writes `claimed:{token}` with `PX <millis>`
    /// and reports `Claimed`. Value `1`: `Committed`. Any other live claim:
    /// `HeldBy` its holder and changes nothing.
    async fn claim(
        &self,
        key: &str,
        token: &ReservationToken,
        ttl: Duration,
    ) -> Result<ClaimOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let claimed = CLAIMED_PREFIX.to_owned() + token.as_str();
        let millis = ttl.as_millis().to_string();
        let reply = self
            .eval_once(
                "claim",
                CLAIM_SCRIPT,
                &namespaced(&self.key_prefix, &self.name, key),
                &[claimed, millis],
            )
            .await?;
        match value_to_string(reply)?.as_str() {
            "claimed" => Ok(ClaimOutcome::Claimed),
            "committed" => Ok(ClaimOutcome::Committed),
            other => match held_token(other) {
                Some(holder) => Ok(ClaimOutcome::HeldBy(ReservationToken::new(holder)?)),
                None => Err(CamelError::Io(format!(
                    "unexpected claim script reply: {other:?}"
                ))),
            },
        }
    }

    /// Replace `Claimed(old_token)` with `Claimed(new_token)` in one CAS.
    ///
    /// Reports `TakenOver` only when the record carries `old_token`;
    /// otherwise reports the current state (`Absent`, `Committed`, or
    /// `HeldBy` another token) and changes nothing.
    async fn take_over(
        &self,
        key: &str,
        old_token: &ReservationToken,
        new_token: &ReservationToken,
        ttl: Duration,
    ) -> Result<TakeOverOutcome, CamelError> {
        validate_reservation_ttl(ttl)?;
        let old = CLAIMED_PREFIX.to_owned() + old_token.as_str();
        let new = CLAIMED_PREFIX.to_owned() + new_token.as_str();
        let millis = ttl.as_millis().to_string();
        let reply = self
            .eval_once(
                "take_over",
                TAKE_OVER_SCRIPT,
                &namespaced(&self.key_prefix, &self.name, key),
                &[old, new, millis],
            )
            .await?;
        match value_to_string(reply)?.as_str() {
            "taken" => Ok(TakeOverOutcome::TakenOver),
            "absent" => Ok(TakeOverOutcome::Absent),
            "committed" => Ok(TakeOverOutcome::Committed),
            other => match held_token(other) {
                Some(holder) => Ok(TakeOverOutcome::HeldBy(ReservationToken::new(holder)?)),
                None => Err(CamelError::Io(format!(
                    "unexpected take_over script reply: {other:?}"
                ))),
            },
        }
    }

    /// Replace `Claimed(token)` with `Committed` in one CAS.
    ///
    /// Any state that does not carry `token` reports `LostLease` and
    /// changes nothing.
    async fn commit(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError> {
        let claimed = CLAIMED_PREFIX.to_owned() + token.as_str();
        let reply = self
            .eval_once(
                "commit",
                COMMIT_SCRIPT,
                &namespaced(&self.key_prefix, &self.name, key),
                &[claimed],
            )
            .await?;
        match reply {
            redis::Value::Int(1) => Ok(CommitOutcome::Committed),
            redis::Value::Int(0) => Ok(CommitOutcome::LostLease),
            other => Err(CamelError::Io(format!(
                "unexpected commit script reply: {other:?}"
            ))),
        }
    }

    /// Delete `Claimed(token)` in one CAS.
    ///
    /// Any state that does not carry `token` reports `NotHeld`, succeeds,
    /// and changes nothing.
    async fn release(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError> {
        let claimed = CLAIMED_PREFIX.to_owned() + token.as_str();
        let reply = self
            .eval_once(
                "release",
                RELEASE_SCRIPT,
                &namespaced(&self.key_prefix, &self.name, key),
                &[claimed],
            )
            .await?;
        match reply {
            redis::Value::Int(1) => Ok(ReleaseOutcome::Released),
            redis::Value::Int(0) => Ok(ReleaseOutcome::NotHeld),
            other => Err(CamelError::Io(format!(
                "unexpected release script reply: {other:?}"
            ))),
        }
    }
}

/// Extract the holder token from a `held:claimed:{token}` script reply.
fn held_token(reply: &str) -> Option<&str> {
    reply
        .strip_prefix("held:")
        .and_then(|held| held.strip_prefix(CLAIMED_PREFIX))
}

// The IdempotentRepository trait requires Debug, but the executor is not
// Debug (and must never leak transport details into logs).
impl std::fmt::Debug for RedisIdempotentRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisIdempotentRepository")
            .field("name", &self.name)
            .field("key_prefix", &self.key_prefix)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::CLAIM_SCRIPT;
    use super::RedisIdempotentRepository;
    use super::TAKE_OVER_SCRIPT;
    use crate::executor::FakeRepoExecutor;
    use crate::executor::test_support::any_arg_contains;
    use crate::executor::test_support::arg_after;
    use crate::executor::test_support::cmd_args;
    use crate::executor::test_support::scan_reply;
    use crate::test_metrics::RecordingMetrics;
    use camel_api::CamelError;
    use camel_api::ClaimOutcome;
    use camel_api::CommitOutcome;
    use camel_api::ComponentMetrics;
    use camel_api::IdempotentRepository;
    use camel_api::ReleaseOutcome;
    use camel_api::ReservationToken;
    use camel_api::TakeOverOutcome;
    use camel_api::metrics::MetricsCollector;
    use std::sync::Arc;
    use std::time::Duration;

    /// Lever-off no-op facade so existing tests exercise the unchanged
    /// retry semantics with metrics emission disabled.
    fn test_facade() -> ComponentMetrics {
        ComponentMetrics::new(
            std::sync::Arc::new(camel_api::metrics::MetricsHandle::new()),
            "redis",
            false,
        )
    }

    fn repo(executor: Arc<FakeRepoExecutor>) -> RedisIdempotentRepository {
        RedisIdempotentRepository::with_executor("default", "camel:idem", executor, test_facade())
            .expect("valid constructor arguments")
    }

    fn token(text: &str) -> ReservationToken {
        ReservationToken::new(text).expect("non-empty test token")
    }

    #[tokio::test]
    async fn add_is_atomic_insert_if_absent() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Ok(redis::Value::SimpleString("OK".into())));
        fake.push_result(Ok(redis::Value::Nil));

        assert!(
            repo.add("msg-1").await.expect("first add inserts the key"),
            "applied SET NX means newly added"
        );
        assert!(
            !repo
                .add("msg-1")
                .await
                .expect("second add observes the key"),
            "Nil means already present"
        );

        let commands = fake.commands();
        assert_eq!(commands.len(), 2, "one SET NX per add call");
        assert_eq!(
            cmd_args(&commands[0]),
            vec![
                b"SET".to_vec(),
                b"camel:idem:default:msg-1".to_vec(),
                b"1".to_vec(),
                b"NX".to_vec(),
            ],
            "add must issue SET <namespaced key> 1 NX"
        );
    }

    /// redis 1.x maps the RESP2 `+OK` status reply to the dedicated
    /// `Value::Okay` variant — the shape a live connection produces.
    /// Found by the camel-test live suite.
    #[tokio::test]
    async fn add_accepts_resp2_okay_variant() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Ok(redis::Value::Okay));

        assert!(
            repo.add("msg-1").await.expect("Okay variant means applied"),
            "RESP2 +OK (Value::Okay) must report newly added"
        );
    }

    #[tokio::test]
    async fn contains_remove_roundtrip() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Ok(redis::Value::BulkString(b"1".to_vec())));
        fake.push_result(Ok(redis::Value::Int(1)));
        fake.push_result(Ok(redis::Value::Nil));

        assert!(
            repo.contains("msg-1").await.expect("contains must succeed"),
            "GET 1 means present"
        );
        repo.remove("msg-1")
            .await
            .expect("remove must succeed even via UNLINK");
        assert!(
            !repo
                .contains("msg-1")
                .await
                .expect("re-contains must succeed"),
            "GET Nil means absent after remove"
        );
    }

    #[tokio::test]
    async fn clear_scoped_to_idempotent_prefix() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        // SCAN reply shaped like a real server response (see
        // `test_support::scan_reply` for why it is hand-built).
        fake.push_result(Ok(scan_reply(0, &["camel:idem:default:a"])));
        fake.push_result(Ok(redis::Value::Int(1)));

        repo.clear().await.expect("clear must succeed");

        let commands = fake.commands();
        assert_eq!(commands.len(), 2, "one SCAN then one UNLINK");
        let scan_args = cmd_args(&commands[0]);
        assert_eq!(scan_args[0], b"SCAN".to_vec());
        assert_eq!(
            arg_after(&scan_args, b"MATCH"),
            b"camel:idem:default:*".to_vec(),
            "clear must SCAN only this repository's keyspace"
        );
        let unlink_args = cmd_args(&commands[1]);
        assert_eq!(unlink_args[0], b"UNLINK".to_vec());
        assert_eq!(
            unlink_args,
            vec![b"UNLINK".to_vec(), b"camel:idem:default:a".to_vec()],
            "UNLINK contains only the scanned key"
        );
        assert!(
            !any_arg_contains(&commands, "camel:cache:default:b"),
            "clear must not touch other repositories' keys"
        );
        assert!(
            !any_arg_contains(&commands, "FLUSHDB") && !any_arg_contains(&commands, "FLUSHALL"),
            "clear must never issue FLUSHDB/FLUSHALL"
        );
    }

    #[test]
    fn idempotent_constructor_rejects_glob_name() {
        let err = RedisIdempotentRepository::with_executor(
            "my*idem",
            "camel:idem",
            Arc::new(FakeRepoExecutor::new()),
            test_facade(),
        )
        .expect_err("glob metacharacters in the repository name must fail construction");
        match &err {
            CamelError::Config(message) => assert!(
                message.contains("repository name"),
                "error must name the invalid token kind, got: {message}"
            ),
            other => panic!("expected CamelError::Config, got: {other}"),
        }
    }

    // rc-2or1: the C1 transient-Err branch must be observable — an operator
    // diagnosing a failover loop needs a count of outcome-bearing commands
    // lost to transient failures (each one refreshed the connection).
    #[tokio::test]
    async fn transient_add_increments_observability_counter() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        assert_eq!(repo.transient_refresh_count(), 0, "counter starts at zero");

        fake.push_result(Err(CamelError::Io("connection reset by peer".into())));
        assert!(
            repo.add("k").await.is_err(),
            "transient failure surfaces as Err"
        );
        assert_eq!(
            repo.transient_refresh_count(),
            1,
            "C1 transient-Err branch must count the refresh"
        );

        // Happy path does not count.
        fake.push_result(Ok(redis::Value::SimpleString("OK".into())));
        assert!(
            repo.add("k2")
                .await
                .expect("refreshed executor serves the add")
        );
        assert_eq!(
            repo.transient_refresh_count(),
            1,
            "successful add does not count"
        );
    }

    #[tokio::test]
    async fn transient_failure_returns_err_not_ok() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Err(CamelError::Io(
            "connection timed out during failover".into(),
        )));

        match repo.add("k").await {
            Err(CamelError::Io(_)) => {}
            other => panic!("unknown SET NX outcome must surface as Io, never Ok, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn add_never_reissues_set_nx_after_lost_response() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Err(CamelError::Io("connection reset by peer".into())));

        match repo.add("k").await {
            Err(CamelError::Io(_)) => {}
            other => panic!("lost response must surface as Io, got: {other:?}"),
        }
        assert_eq!(
            fake.execute_count(),
            1,
            "exactly one SET NX issued — never re-issued"
        );
        assert_eq!(
            fake.refresh_count(),
            1,
            "connection refreshed once so the NEXT call starts healthy"
        );

        // The refreshed executor serves the next call: a fresh scripted
        // success comes back through the same repository.
        fake.push_result(Ok(redis::Value::SimpleString("OK".into())));
        assert!(
            repo.add("k2")
                .await
                .expect("next add must use the refreshed executor"),
            "the subsequent add reports newly added"
        );
    }

    #[tokio::test]
    async fn contains_retries_once_retry_safe() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        // GET is safe to re-issue, so unlike add it retries once after a
        // transient failure — the asymmetry vs add is intentional (C1).
        fake.push_result(Err(CamelError::Io("connection reset by peer".into())));
        fake.push_result(Ok(redis::Value::BulkString(b"1".to_vec())));

        assert!(
            repo.contains("k")
                .await
                .expect("contains must succeed after one retry"),
            "the retried GET reports the key"
        );
        assert_eq!(fake.execute_count(), 2, "command executed twice");
        assert_eq!(fake.refresh_count(), 1, "connection refreshed once");
    }

    // C1 emission evidence: a transient add records exactly one failure
    // observation, forwards to the error family, and keeps the atomic
    // lost-outcome counter — the SET NX is never re-issued.
    #[tokio::test]
    async fn transient_add_records_failure_and_keeps_atomic_counter() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let recorder = Arc::new(RecordingMetrics::new());
        let repo = RedisIdempotentRepository::with_executor(
            "default",
            "camel:idem",
            fake.clone(),
            ComponentMetrics::new(
                Arc::clone(&recorder) as Arc<dyn MetricsCollector>,
                "redis",
                true,
            ),
        )
        .expect("valid constructor arguments");
        fake.push_result(Err(CamelError::Io("connection reset by peer".into())));

        assert!(
            repo.add("k").await.is_err(),
            "transient add surfaces as Err (unknown SET NX outcome)"
        );
        assert_eq!(
            recorder.ops(),
            vec!["redis:add:failure".to_string()],
            "exactly one failure observation, no success entry"
        );
        assert_eq!(
            recorder.errors(),
            vec![("redis".to_string(), "e:redis:add".to_string())],
            "the transient classification must forward to the error family"
        );
        assert_eq!(
            repo.transient_refresh_count(),
            1,
            "the C1 lost-outcome branch must count the refresh"
        );
    }

    // The claim wire frame is locked: EVAL + script + numkeys 1 + key +
    // token + PX millis. Lua ARGV is 1-indexed, so the token is ARGV[1] and
    // the TTL is ARGV[2] when the server runs this script.
    #[tokio::test]
    async fn claim_script_ok_reports_claimed_and_sends_px() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        let tok = token("tok-a");
        fake.push_result(Ok(redis::Value::BulkString(b"claimed".to_vec())));

        let outcome = repo
            .claim("k", &tok, Duration::from_secs(60))
            .await
            .expect("scripted claim succeeds");
        assert_eq!(outcome, ClaimOutcome::Claimed);

        let commands = fake.commands();
        assert_eq!(commands.len(), 1, "one EVAL per claim call");
        assert_eq!(
            cmd_args(&commands[0]),
            vec![
                b"EVAL".to_vec(),
                CLAIM_SCRIPT.as_bytes().to_vec(),
                b"1".to_vec(),
                b"camel:idem:default:k".to_vec(),
                b"claimed:tok-a".to_vec(),
                b"60000".to_vec(),
            ],
            "claim must EVAL the CAS script over one key with claimed token and PX millis"
        );
    }

    #[tokio::test]
    async fn claim_held_reply_parses_holder_token() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        let tok_a = token("tok-a");
        let tok_b = token("tok-b");
        fake.push_result(Ok(redis::Value::BulkString(
            format!("held:claimed:{}", tok_a.as_str()).into_bytes(),
        )));

        assert_eq!(
            repo.claim("k", &tok_b, Duration::from_secs(60))
                .await
                .expect("held reply parses"),
            ClaimOutcome::HeldBy(tok_a),
            "a live claim reports its holder token"
        );
    }

    // The take_over wire frame is locked too: EVAL + script + numkeys 1 +
    // key + old claimed value + new claimed value + PX millis.
    #[tokio::test]
    async fn take_over_script_frame_and_replies() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        let old_tok = token("old");
        let new_tok = token("new");
        let ttl = Duration::from_secs(60);
        fake.push_result(Ok(redis::Value::BulkString(b"taken".to_vec())));

        assert_eq!(
            repo.take_over("k", &old_tok, &new_tok, ttl)
                .await
                .expect("scripted take_over succeeds"),
            TakeOverOutcome::TakenOver,
            "script 'taken' means the old token matched and the claim moved"
        );

        let commands = fake.commands();
        assert_eq!(commands.len(), 1, "one EVAL per take_over call");
        assert_eq!(
            cmd_args(&commands[0]),
            vec![
                b"EVAL".to_vec(),
                TAKE_OVER_SCRIPT.as_bytes().to_vec(),
                b"1".to_vec(),
                b"camel:idem:default:k".to_vec(),
                b"claimed:old".to_vec(),
                b"claimed:new".to_vec(),
                b"60000".to_vec(),
            ],
            "take_over must EVAL the CAS script over one key with old token, new token, and PX millis"
        );

        fake.push_result(Ok(redis::Value::BulkString(b"absent".to_vec())));
        assert_eq!(
            repo.take_over("k", &old_tok, &new_tok, ttl)
                .await
                .expect("absent reply parses"),
            TakeOverOutcome::Absent,
            "script 'absent' means the key (or its claim) is gone"
        );

        fake.push_result(Ok(redis::Value::BulkString(
            format!("held:claimed:{}", new_tok.as_str()).into_bytes(),
        )));
        assert_eq!(
            repo.take_over("k", &old_tok, &new_tok, ttl)
                .await
                .expect("held reply parses"),
            TakeOverOutcome::HeldBy(new_tok),
            "a different live holder is reported with its token"
        );
    }

    #[tokio::test]
    async fn commit_script_int_replies_map_to_outcomes() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        let tok = token("tok-a");
        fake.push_result(Ok(redis::Value::Int(1)));
        fake.push_result(Ok(redis::Value::Int(0)));

        assert_eq!(
            repo.commit("k", &tok).await.expect("commit must succeed"),
            CommitOutcome::Committed,
            "script 1 means the token matched and committed"
        );
        assert_eq!(
            repo.commit("k", &tok).await.expect("commit must succeed"),
            CommitOutcome::LostLease,
            "script 0 means the caller no longer holds the claim"
        );
    }

    #[tokio::test]
    async fn release_script_int_replies_map_to_outcomes() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        let tok = token("tok-a");
        fake.push_result(Ok(redis::Value::Int(1)));
        fake.push_result(Ok(redis::Value::Int(0)));

        assert_eq!(
            repo.release("k", &tok).await.expect("release must succeed"),
            ReleaseOutcome::Released,
            "script 1 means the token matched and the claim was deleted"
        );
        assert_eq!(
            repo.release("k", &tok).await.expect("release must succeed"),
            ReleaseOutcome::NotHeld,
            "script 0 means the caller did not hold the claim"
        );
    }

    #[tokio::test]
    async fn fenced_op_transient_failure_is_never_reissued() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Err(CamelError::Io("connection reset by peer".into())));

        let result = repo.commit("k", &token("tok-a")).await;
        match result {
            Err(CamelError::Io(_)) => {}
            other => panic!("unknown script outcome must surface as Io, got: {other:?}"),
        }
        assert_eq!(
            fake.execute_count(),
            1,
            "exactly one EVAL issued — fenced operations are never re-issued"
        );
        assert_eq!(
            fake.refresh_count(),
            1,
            "connection refreshed once so the NEXT call starts healthy"
        );
    }

    #[tokio::test]
    async fn contains_uses_get_and_claimed_value_is_false() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Ok(redis::Value::BulkString(b"claimed:abc".to_vec())));
        fake.push_result(Ok(redis::Value::BulkString(b"1".to_vec())));

        assert!(
            !repo.contains("k1").await.expect("contains must succeed"),
            "a claimed value is not committed"
        );
        assert!(
            repo.contains("k2").await.expect("contains must succeed"),
            "value 1 is committed"
        );
        let commands = fake.commands();
        assert_eq!(
            cmd_args(&commands[0])[0],
            b"GET".to_vec(),
            "contains must GET the value"
        );
    }

    #[tokio::test]
    async fn contains_unexpected_value_is_err() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Ok(redis::Value::BulkString(b"bogus".to_vec())));

        match repo.contains("k").await {
            Err(CamelError::Io(_)) => {}
            other => panic!("an unrecognized stored value must surface as Io, got: {other:?}"),
        }
    }

    // Connect-time probe: script denial must fail startup loudly instead of
    // silently degrading to unfenced operations. The retry-safe path runs
    // the probe twice (initial + one retry after the transient Io).
    #[tokio::test]
    async fn script_capability_check_failure_is_loud() {
        let fake = Arc::new(FakeRepoExecutor::new());
        let repo = repo(fake.clone());
        fake.push_result(Err(CamelError::Io("NOPERM no permissions".into())));
        fake.push_result(Err(CamelError::Io("NOPERM no permissions".into())));

        match repo.verify_script_capability().await {
            Err(CamelError::Io(message)) => assert!(
                message.contains("script capability"),
                "error must name the script capability check: {message}"
            ),
            other => panic!("denied EVAL must surface as Io, got: {other:?}"),
        }
    }
}
