//! Idempotent Consumer EIP — outcome-aware Segment implementation.
//!
//! Implements the Idempotent Consumer pattern at the `OutcomePipeline` layer
//! (one layer above Tower), so that `PipelineOutcome::Stopped` from the child
//! sub-pipeline propagates with the Exchange intact (ADR-0024, ADR-0025).
//!
//! # Why Segment-mode (NOT Process-mode)
//!
//! `compose_pipeline()` translates `PipelineOutcome::Stopped → Ok(ex)` for
//! Tower `Service<Exchange>` consumers. If this EIP were a Tower Service,
//! a duplicate-detected `Stopped` would become `Ok(ex)` and downstream steps
//! would re-process the duplicate. By implementing `OutcomePipeline` directly,
//! the segment returns `PipelineOutcome::Completed(ex)` for duplicates and
//! skips the child sub-pipeline entirely.
//!
//! # Contract C1
//!
//! `IdempotentRepository::contains` returns `Result<bool, CamelError>` because
//! backends (Redis, JDBC) can have transient read failures. The segment
//! propagates `Err` as `PipelineOutcome::Failed` — it NEVER treats a failed
//! read as "not a duplicate."

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use camel_api::clock;
use camel_api::{
    BoxValueFuture, CamelError, ClaimOutcome, CommitOutcome, Exchange, IdempotentRepository,
    OutcomePipeline, OutcomeSegment, PipelineOutcome, ReservationToken, TakeOverOutcome, Value,
};
use camel_component_api::RuntimeObservability;

/// Exchange property set to `true` when the child sub-pipeline was skipped as
/// a duplicate (contains-hit path or eager race path).
///
/// Implements the spec requirement "Duplicate skips and bookkeeping failures
/// are observable" (`openspec/changes/idemon/specs/eip-idempotency/spec.md`).
pub const CAMEL_IDEMPOTENT_DUPLICATE: &str = "camel.idempotent.duplicate";

/// Fallible message-id source for the idempotent consumer.
///
/// An absent key — `None` from the sync arm, or null/empty from the async arm —
/// is resolved by the segment's [`OnMissingKey`] policy: it is never silently
/// forwarded. This deliberately drops Apache Camel parity, where a keyless
/// exchange bypasses idempotency silently (ADR-0099). The async arm may fail
/// with a [`camel_api::CamelError`]; the failure fails the step before the
/// child runs. Non-scalar values (array/object) are rejected.
// The closure shapes are part of the published contract (mirroring
// camel-api's source enums); keep the signatures literal.
#[allow(clippy::type_complexity)]
#[derive(Clone)]
pub enum MessageIdSource {
    /// Programmatic synchronous extractor.
    Sync(Arc<dyn Fn(&Exchange) -> Option<String> + Send + Sync>),
    /// Language-backed asynchronous expression.
    Async(Arc<dyn Fn(&Exchange) -> BoxValueFuture + Send + Sync>),
}

impl MessageIdSource {
    /// Extract the optional message id, propagating async failures.
    pub async fn message_id(
        &self,
        exchange: &Exchange,
    ) -> Result<Option<String>, camel_api::CamelError> {
        match self {
            // An empty string is not a usable key: treat it exactly like an
            // absent key so it can never collide as a real key.
            Self::Sync(f) => Ok(f(exchange).filter(|s| !s.is_empty())),
            Self::Async(f) => {
                let value = f(exchange).await?;
                Ok(match value {
                    Value::Null => None,
                    Value::String(s) if s.is_empty() => None,
                    Value::String(s) => Some(s),
                    Value::Array(_) | Value::Object(_) => {
                        return Err(camel_api::CamelError::ProcessorError(
                            "message id expression returned a non-scalar value (array/object); expected a string"
                                .into(),
                        ));
                    }
                    other => Some(other.to_string()),
                })
            }
        }
    }
}

/// Policy for an exchange whose idempotency key is absent or empty.
///
/// Implements the spec requirement "Idempotent consumer step reservation
/// semantics" (`openspec/changes/idemon/specs/eip-idempotency/spec.md`): a
/// missing key is never silently forwarded, and an empty string counts as a
/// missing key on both the synchronous and asynchronous arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnMissingKey {
    /// Fail the exchange with an error naming the step and the repository;
    /// the child sub-pipeline does not run. This is the default.
    #[default]
    Fail,
    /// Log a warning and forward the exchange to the child sub-pipeline
    /// without repository interaction.
    Process,
}

impl OnMissingKey {
    /// Parses the canonical/DSL `idempotent_consumer.on_missing_key` knob:
    /// absent or `"fail"` → [`Fail`](Self::Fail), `"process"` →
    /// [`Process`](Self::Process). Any other value fails closed naming the
    /// field and the accepted values.
    pub fn parse(raw: Option<&str>) -> Result<Self, CamelError> {
        match raw {
            None | Some("fail") => Ok(Self::Fail),
            Some("process") => Ok(Self::Process),
            Some(other) => Err(CamelError::Config(format!(
                "idempotent_consumer: invalid on_missing_key '{other}'; must be \"fail\" or \"process\""
            ))),
        }
    }
}

/// Default reservation TTL for the idempotent consumer: five minutes.
///
/// Applied by [`parse_reservation_ttl`] when the `reservation_ttl` knob is
/// absent. The default must exceed the worst-case child run time (ADR-0105
/// Decision 4): five minutes covers slow children without stretching crash
/// recovery past five minutes.
pub const DEFAULT_RESERVATION_TTL: Duration = Duration::from_secs(300);

/// Lower bound accepted by [`parse_reservation_ttl`].
const MIN_RESERVATION_TTL: Duration = Duration::from_secs(1);

/// Upper bound accepted by [`parse_reservation_ttl`]: 24 hours.
const MAX_RESERVATION_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Parse the canonical/DSL `idempotent_consumer.reservation_ttl` knob.
///
/// Absent → [`DEFAULT_RESERVATION_TTL`] (300 s). Otherwise a humantime
/// duration string (`"30s"`, `"5m"`) within 1 s..=24 h. This function is the
/// single source of the rule: camel-core and camel-dsl both call it instead of
/// re-implementing the bounds (ADR-0105).
///
/// # Errors
///
/// Returns [`CamelError::Config`] naming the field when `raw` is not a
/// humantime duration or falls outside the accepted bounds.
pub fn parse_reservation_ttl(raw: Option<&str>) -> Result<Duration, CamelError> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_RESERVATION_TTL);
    };
    let invalid = || {
        CamelError::Config(format!(
            "idempotent_consumer: invalid reservation_ttl '{raw}'; must be a duration like \"30s\" or \"5m\" within 1s..=24h"
        ))
    };
    let ttl = humantime::parse_duration(raw).map_err(|_| invalid())?;
    if !(MIN_RESERVATION_TTL..=MAX_RESERVATION_TTL).contains(&ttl) {
        return Err(invalid());
    }
    Ok(ttl)
}

/// Validate an idempotent-consumer namespace.
///
/// A namespace is composed as `{namespace}:{key}` before every repository
/// operation. It must match `^[A-Za-z0-9._-]{1,64}$`:
/// one to 64 characters from `A-Z`, `a-z`, `0-9`, `.`, `_`, and `-`. Values are
/// never trimmed or rewritten. This function is the single source of the rule:
/// the DSL validates at route compile, and
/// [`IdempotentConsumerSegment::new`] re-checks as a fail-closed constructor
/// backstop.
pub fn validate_idempotent_namespace(namespace: &str) -> Result<(), CamelError> {
    if namespace.is_empty()
        || namespace.len() > 64
        || !namespace
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(CamelError::Config(format!(
            "idempotent_consumer: invalid namespace '{namespace}'; must match ^[A-Za-z0-9._-]{{1,64}}$"
        )));
    }
    Ok(())
}

/// Maximum number of abandoned-token marks kept in one registry.
const ABANDONED_TOKEN_CAPACITY: usize = 1024;

/// Process-local marks of reservation tokens whose owner is gone (ADR-0105).
///
/// A token is marked when a delivery's drop guard fires or a `release` fails;
/// the mark records `mark time + ttl`. After the deadline the claim is provably
/// dead (claims are never renewed), so the entry can no longer influence a
/// decision and is purged.
///
/// The map is bounded to [`ABANDONED_TOKEN_CAPACITY`] entries. Losing a mark
/// on overflow can only turn a would-be takeover into a loud failure until
/// expiry — availability only, never a silent skip (ADR-0105 Decision 6).
///
/// The registry is shared by every clone of a segment behind
/// `Arc<std::sync::Mutex<..>>`. Every operation is one critical section, and
/// the lock is never held across an `.await`.
struct AbandonedTokenRegistry {
    /// Abandoned token → deadline after which the claim is provably dead.
    entries: HashMap<ReservationToken, clock::Instant>,
    /// Clock source; production passes [`clock::now`], tests inject a
    /// settable clock so expiry is driven without sleeping.
    now: Box<dyn Fn() -> clock::Instant + Send + Sync>,
}

impl AbandonedTokenRegistry {
    /// Build a registry that reads the current time from `now`.
    fn new(now: impl Fn() -> clock::Instant + Send + Sync + 'static) -> Self {
        Self {
            entries: HashMap::new(),
            now: Box::new(now),
        }
    }

    /// Number of live marks, after purging expired entries.
    #[cfg(test)]
    fn len(&mut self) -> usize {
        self.purge_expired();
        self.entries.len()
    }

    /// Mark `token` abandoned until `mark time + ttl`.
    ///
    /// Expired marks are purged first; if the registry is still over
    /// [`ABANDONED_TOKEN_CAPACITY`], the earliest-deadline entries are evicted
    /// until it fits.
    fn mark_abandoned(&mut self, token: ReservationToken, ttl: Duration) {
        self.purge_expired();
        let now = (self.now)();
        let deadline = now.checked_add(ttl).unwrap_or(now);
        self.entries.insert(token, deadline);
        while self.entries.len() > ABANDONED_TOKEN_CAPACITY {
            let earliest = self
                .entries
                .iter()
                .min_by_key(|(_, deadline)| **deadline)
                .map(|(token, _)| token.clone());
            match earliest {
                Some(token) => {
                    self.entries.remove(&token);
                }
                None => break,
            }
        }
    }

    /// Whether `token` is marked and its deadline has not elapsed.
    fn is_abandoned(&mut self, token: &ReservationToken) -> bool {
        self.purge_expired();
        self.entries.contains_key(token)
    }

    /// Drop every mark whose deadline has elapsed.
    fn purge_expired(&mut self) {
        let now = (self.now)();
        self.entries.retain(|_, deadline| *deadline > now);
    }
}

/// RAII guard marking a reservation token abandoned when the delivery future
/// is dropped (ADR-0105).
///
/// The guard is a local of the delivery's async block, so dropping the future
/// runs its destructor and marks the guard's CURRENT token. Every terminal
/// path disarms it explicitly via [`Self::disarm`]. The guard NEVER issues a
/// repository operation: healing happens only through the successor's fenced
/// `take_over`, so a detached write from a dead owner loses the token check.
struct AbandonGuard {
    registry: Arc<Mutex<AbandonedTokenRegistry>>,
    /// The token whose write may still land detached.
    token: ReservationToken,
    /// TTL of the claim the current token names.
    ttl: Duration,
    /// `false` once disarmed: dropping then marks nothing.
    armed: bool,
}

impl AbandonGuard {
    /// Arm a guard for `token`, marking it abandoned on drop unless disarmed.
    fn arm(
        registry: Arc<Mutex<AbandonedTokenRegistry>>,
        token: ReservationToken,
        ttl: Duration,
    ) -> Self {
        Self {
            registry,
            token,
            ttl,
            armed: true,
        }
    }

    /// Replace the guard's token and TTL without marking anything.
    ///
    /// Called BEFORE awaiting `take_over` (and the post-`Absent` fresh claim),
    /// so a future dropped mid-call marks the token whose write may land
    /// detached, never a token whose fate is already settled.
    fn retarget(&mut self, token: ReservationToken, ttl: Duration) {
        self.token = token;
        self.ttl = ttl;
    }

    /// Consume the guard without marking the current token abandoned.
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for AbandonGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        registry.mark_abandoned(self.token.clone(), self.ttl);
    }
}

/// Outcome-aware Idempotent Consumer segment.
///
/// Wraps a child sub-pipeline (`OutcomeSegment`) and a named
/// `IdempotentRepository`. On each exchange:
///
/// 1. Extract message-id via `message_id(&exchange)`. `None` → resolve the
///    exchange through `on_missing_key` ([`OnMissingKey::Fail`] fails the step,
///    [`OnMissingKey::Process`] warns and forwards to the child).
/// 2. Compose `{namespace}:{key}` after the missing-key decision: every
///    repository operation below uses this composed key.
/// 3. Lazy mode (`eager: false`): check `repo.contains(&key)` — `Ok(true)` is a
///    duplicate (`Completed`, child skipped), `Ok(false)` runs the child,
///    `Err` fails the step (contract C1). A `Completed` child is followed by a
///    best-effort `add`.
/// 4. Eager mode (`eager: true`): mint a [`ReservationToken`], arm an
///    `AbandonGuard` for it, and `claim` the key for `reservation_ttl`:
///    - `Claimed` → run the child under the claim;
///    - `Committed` → duplicate skip (property + counter, child skipped);
///    - `HeldBy(t)` → takeover matrix: a `t` marked abandoned in this process
///      is fenced over with `take_over`; anything else (own live or foreign
///      live) is a loud failure naming the reservation-held reason;
///    - `Err` → `Failed` without marking the token abandoned: the retry fails
///      loudly until the claim heals (ADR-0105 Decision 3).
/// 5. Terminal child outcome under a claim: `Completed`/`Stopped` → `commit`
///    (a lost lease keeps the child outcome and increments
///    `camel.idempotent.commit_lost_leases`); `Failed` + `remove_on_failure` →
///    `release` (a failed release marks the token abandoned and keeps the
///    child error as the primary failure); `Failed` without
///    `remove_on_failure` → `commit`.
///
/// The `AbandonGuard` is a local of the delivery's async block: dropping the
/// delivery future marks its CURRENT token abandoned in the process-local
/// registry, so a successor can fence over the dead claim with `take_over`.
/// Retargeting happens BEFORE awaiting `take_over` (and the post-`Absent`
/// fresh claim), so a future dropped mid-call marks the token whose write may
/// land detached. The guard never issues a repository operation — healing goes
/// through the successor's fenced takeover (ADR-0105). Every terminal path
/// disarms the guard before returning.
///
/// # Eager mode + Stopped
///
/// In eager mode the key is claimed BEFORE the child pipeline runs. If the
/// child returns `Stopped`, the claim is committed — subsequent deliveries of
/// the same message ID are treated as duplicates and return `Completed`
/// immediately. This is intentional: a Stop indicates the route chose to
/// terminate, and re-processing the same message would be incorrect.
pub struct IdempotentConsumerSegment {
    repository: Arc<dyn IdempotentRepository>,
    message_id: MessageIdSource,
    child_pipeline: OutcomeSegment,
    eager: bool,
    remove_on_failure: bool,
    on_missing_key: OnMissingKey,
    /// Optional namespace prefix composed as `{namespace}:{key}` before every
    /// repository operation. Validated at construction. A fixed string from
    /// configuration, never an expression.
    namespace: Option<String>,
    rt: Arc<dyn RuntimeObservability>,
    /// Reservations claimed on the eager path expire after this TTL, and an
    /// abandoned-token mark lives for the same span (ADR-0105).
    reservation_ttl: Duration,
    /// Process-local marks of reservation tokens whose owner is gone, shared
    /// by every clone of the segment (ADR-0105).
    abandoned_tokens: Arc<Mutex<AbandonedTokenRegistry>>,
}

impl IdempotentConsumerSegment {
    /// Build a new segment from a resolved repository, message-id extractor,
    /// child sub-pipeline, and behaviour flags.
    ///
    /// DSL route compile validates `namespace` and `reservation_ttl` first;
    /// this constructor re-checks both as fail-closed backstops, so an invalid
    /// value can never reach the repository.
    // The constructor signature is fixed by the step compiler's call site;
    // grouping the flags would change the public contract.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repository: Arc<dyn IdempotentRepository>,
        message_id: MessageIdSource,
        child_pipeline: OutcomeSegment,
        eager: bool,
        remove_on_failure: bool,
        on_missing_key: OnMissingKey,
        namespace: Option<String>,
        rt: Arc<dyn RuntimeObservability>,
        reservation_ttl: Duration,
    ) -> Result<Self, CamelError> {
        if let Some(namespace) = namespace.as_deref() {
            validate_idempotent_namespace(namespace)?;
        }
        camel_api::validate_reservation_ttl(reservation_ttl)?;
        Ok(Self {
            repository,
            message_id,
            child_pipeline,
            eager,
            remove_on_failure,
            on_missing_key,
            namespace,
            rt,
            reservation_ttl,
            abandoned_tokens: Arc::new(Mutex::new(AbandonedTokenRegistry::new(clock::now))),
        })
    }

    /// Return the duplicate-skip outcome for `exchange`.
    ///
    /// Sets the observable duplicate property and increments the duplicate
    /// counter. Shared by the lazy `contains` hit, the eager claim reporting
    /// `Committed`, and the eager `take_over` reporting `Committed`.
    fn duplicate_skip(&self, mut exchange: Exchange) -> PipelineOutcome {
        exchange.set_property(CAMEL_IDEMPOTENT_DUPLICATE, Value::Bool(true));
        // allow-open-label rc-36ujy (repository: user-declared idempotent repository name)
        self.rt.metrics().record_counter(
            "camel.idempotent.duplicates",
            1.0_f64,
            &[("repository", self.repository.name())],
        );
        PipelineOutcome::Completed(exchange)
    }

    /// The loud failure for a key held by a live reservation claim.
    fn reservation_held_error(&self) -> CamelError {
        CamelError::ProcessorError(format!(
            "idempotent_consumer: key is held by a live reservation claim (repository '{}')",
            self.repository.name()
        ))
    }

    /// Commit the claim held by `token`, keeping the caller's outcome.
    ///
    /// A lost lease means a successor fenced over this claim before the
    /// commit; the child already ran, so the outcome is kept and the event is
    /// observable through an error-level log and the
    /// `camel.idempotent.commit_lost_leases` counter (label `repository`).
    async fn commit_claim(&self, key: &str, token: &ReservationToken) {
        match self.repository.commit(key, token).await {
            Ok(CommitOutcome::Committed) => {}
            Ok(CommitOutcome::LostLease) => {
                // log-policy: system-broken
                tracing::error!(
                    repository = %self.repository.name(),
                    key = %key,
                    "idempotent repository commit lost the lease; the claim was taken over and the child outcome is kept"
                );
                // allow-open-label rc-36ujy (repository: user-declared idempotent repository name)
                self.rt.metrics().record_counter(
                    "camel.idempotent.commit_lost_leases",
                    1.0_f64,
                    &[("repository", self.repository.name())],
                );
            }
            Ok(other) => {
                // log-policy: system-broken
                tracing::error!(
                    repository = %self.repository.name(),
                    key = %key,
                    ?other,
                    "idempotent repository commit returned an unsupported outcome; the child outcome is kept"
                );
            }
            Err(error) => {
                // log-policy: system-broken
                tracing::error!(
                    error = %error,
                    repository = %self.repository.name(),
                    key = %key,
                    "idempotent repository commit failed; the child outcome is kept and the claim heals at expiry"
                );
            }
        }
    }
}

impl Clone for IdempotentConsumerSegment {
    fn clone(&self) -> Self {
        Self {
            repository: Arc::clone(&self.repository),
            message_id: self.message_id.clone(),
            child_pipeline: self.child_pipeline.clone(),
            eager: self.eager,
            remove_on_failure: self.remove_on_failure,
            on_missing_key: self.on_missing_key,
            namespace: self.namespace.clone(),
            rt: Arc::clone(&self.rt),
            reservation_ttl: self.reservation_ttl,
            abandoned_tokens: Arc::clone(&self.abandoned_tokens),
        }
    }
}

impl OutcomePipeline for IdempotentConsumerSegment {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        Box::pin(async move {
            // 1. Extract message-id. A missing key is resolved by the
            //    on_missing_key policy; a failed evaluation fails the step
            //    (contract C1).
            let key = match self.message_id.message_id(&exchange).await {
                Ok(Some(k)) => k,
                Ok(None) => match self.on_missing_key {
                    OnMissingKey::Fail => {
                        return PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                            "idempotent_consumer: no idempotency key on the exchange and on_missing_key is 'fail' (repository '{}')",
                            self.repository.name()
                        )));
                    }
                    OnMissingKey::Process => {
                        tracing::warn!(
                            repository = %self.repository.name(),
                            "idempotent_consumer: no idempotency key on the exchange; processing without idempotency (on_missing_key = 'process')"
                        );
                        return self.child_pipeline.run(exchange).await;
                    }
                },
                Err(e) => return PipelineOutcome::Failed(e),
            };

            // Namespace composition (blessed spec: eip-idempotency, "Namespace
            // partitions a shared idempotent repository"): every repository
            // operation below uses this composed key.
            let key = match &self.namespace {
                Some(ns) => format!("{ns}:{key}"),
                None => key,
            };

            // 2. Lazy mode: contains -> child -> best-effort add. Byte-for-byte
            //    the pre-claim/commit behaviour; only the eager path changed.
            if !self.eager {
                match self.repository.contains(&key).await {
                    Ok(true) => return self.duplicate_skip(exchange),
                    Ok(false) => {}
                    Err(e) => return PipelineOutcome::Failed(e),
                }

                let outcome = self.child_pipeline.run(exchange).await;

                if matches!(&outcome, PipelineOutcome::Completed(_))
                    && let Err(e) = self.repository.add(&key).await
                {
                    // log-policy: system-broken
                    tracing::error!(
                        error = %e,
                        repository = %self.repository.name(),
                        key = %key,
                        "idempotent repository add failed post-success; next delivery may re-process"
                    );
                    // allow-open-label rc-36ujy (repository: user-declared idempotent repository name)
                    self.rt.metrics().record_counter(
                        "camel.idempotent.add_failures",
                        1.0_f64,
                        &[("repository", self.repository.name())],
                    );
                }

                return outcome;
            }

            // 3. Eager mode: fenced claim -> child -> commit/release (ADR-0105).
            //
            // No `contains` on this path: `claim` is the atomic
            // check-and-reserve, and `Committed` answers the duplicate
            // question for this delivery.
            let ttl = self.reservation_ttl;
            let mut guard = AbandonGuard::arm(
                Arc::clone(&self.abandoned_tokens),
                ReservationToken::generate(),
                ttl,
            );

            match self.repository.claim(&key, &guard.token, ttl).await {
                Ok(ClaimOutcome::Claimed) => {}
                Ok(ClaimOutcome::Committed) => {
                    guard.disarm();
                    return self.duplicate_skip(exchange);
                }
                Ok(ClaimOutcome::HeldBy(held)) => {
                    let abandoned = self
                        .abandoned_tokens
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_abandoned(&held);
                    if !abandoned {
                        // Own live or foreign live: fail loudly, never skip.
                        guard.disarm();
                        return PipelineOutcome::Failed(self.reservation_held_error());
                    }

                    // The holder is a dead owner in this process: fence over
                    // it. Retarget BEFORE awaiting the call, so a future
                    // dropped mid-call marks the token whose write may land
                    // detached.
                    let token2 = ReservationToken::generate();
                    guard.retarget(token2.clone(), ttl);
                    match self.repository.take_over(&key, &held, &token2, ttl).await {
                        Ok(TakeOverOutcome::TakenOver) => {}
                        Ok(TakeOverOutcome::Committed) => {
                            guard.disarm();
                            return self.duplicate_skip(exchange);
                        }
                        Ok(TakeOverOutcome::Absent) => {
                            // token2 never entered the repository: mint a
                            // fresh token3 and retarget BEFORE the retry claim
                            // (a token is never reused across attempts).
                            let token3 = ReservationToken::generate();
                            guard.retarget(token3.clone(), ttl);
                            match self.repository.claim(&key, &token3, ttl).await {
                                Ok(ClaimOutcome::Claimed) => {}
                                Ok(ClaimOutcome::Committed) => {
                                    guard.disarm();
                                    return self.duplicate_skip(exchange);
                                }
                                Ok(ClaimOutcome::HeldBy(_)) => {
                                    guard.disarm();
                                    return PipelineOutcome::Failed(self.reservation_held_error());
                                }
                                Ok(other) => {
                                    guard.disarm();
                                    return PipelineOutcome::Failed(CamelError::ProcessorError(
                                        format!(
                                            "idempotent_consumer: repository '{}' returned an unsupported claim outcome {other:?}",
                                            self.repository.name()
                                        ),
                                    ));
                                }
                                Err(e) => {
                                    // ADR-0105 Decision 3: a failed claim is
                                    // never an abandoned mark.
                                    guard.disarm();
                                    return PipelineOutcome::Failed(e);
                                }
                            }
                        }
                        Ok(TakeOverOutcome::HeldBy(_)) => {
                            guard.disarm();
                            return PipelineOutcome::Failed(self.reservation_held_error());
                        }
                        Ok(other) => {
                            guard.disarm();
                            return PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                                "idempotent_consumer: repository '{}' returned an unsupported take_over outcome {other:?}",
                                self.repository.name()
                            )));
                        }
                        Err(e) => {
                            guard.disarm();
                            return PipelineOutcome::Failed(e);
                        }
                    }
                }
                Ok(other) => {
                    guard.disarm();
                    return PipelineOutcome::Failed(CamelError::ProcessorError(format!(
                        "idempotent_consumer: repository '{}' returned an unsupported claim outcome {other:?}",
                        self.repository.name()
                    )));
                }
                Err(e) => {
                    // ADR-0105 Decision 3: the landed claim stays live
                    // (unmarked) and the retry fails loudly until expiry.
                    guard.disarm();
                    return PipelineOutcome::Failed(e);
                }
            }

            // 4. We hold the claim named by `guard.token`. Run the child.
            let outcome = self.child_pipeline.run(exchange).await;

            // 5. Resolve the claim, keeping the child's outcome.
            match &outcome {
                PipelineOutcome::Completed(_) | PipelineOutcome::Stopped(_) => {
                    self.commit_claim(&key, &guard.token).await;
                    guard.disarm();
                }
                PipelineOutcome::Failed(child_err) if self.remove_on_failure => {
                    match self.repository.release(&key, &guard.token).await {
                        Ok(_) => guard.disarm(),
                        Err(release_err) => {
                            // The child error stays primary; the guard is left
                            // armed so dropping it marks the token abandoned.
                            // log-policy: system-broken
                            tracing::error!(
                                child_error = %child_err,
                                release_error = %release_err,
                                repository = %self.repository.name(),
                                key = %key,
                                "idempotent repository release failed on failure rollback; the claim is marked abandoned and heals via takeover"
                            );
                        }
                    }
                }
                PipelineOutcome::Failed(_) => {
                    self.commit_claim(&key, &guard.token).await;
                    guard.disarm();
                }
            }

            outcome
        })
    }
}

#[cfg(test)]
#[path = "idempotent_consumer_tests.rs"]
mod tests;
