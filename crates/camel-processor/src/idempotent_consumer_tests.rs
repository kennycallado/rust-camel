use super::*;
use async_trait::async_trait;
use camel_api::metrics::MetricsCollector;
use camel_api::{
    CamelError, ClaimOutcome, CommitOutcome, Exchange, Message, ReleaseOutcome, ReservationToken,
    TakeOverOutcome, Value, validate_reservation_ttl,
};
use camel_component_api::health_registry::HealthCheckRegistry;
use camel_component_api::test_support::NoopRuntimeObservability;
use std::collections::HashMap;
use std::collections::HashSet;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::Mutex;

// ── Test helpers ──

/// In-memory mock repository backed by a `Mutex<HashMap>`. Allows tests
/// to pre-populate keys and inspect state after the segment runs.
///
/// The fenced ops implement the token rules and the contract's expiry rules
/// after `validate_reservation_ttl` has accepted the TTL: an expired claim
/// reads exactly like an absent key. Claims get a real `now + ttl` deadline;
/// [`MockRepo::expire_claim`] forces one into the past (the forced-expiry
/// pattern of the M1 redis conformance). The mock is a contract double, not a
/// reference backend.
#[derive(Debug, Default)]
struct MockRepo {
    keys: Arc<Mutex<HashMap<String, MockState>>>,
    fail_contains: bool,
    /// `add` reports the key already exists even for an absent key,
    /// emulating the eager reservation race without pre-adding the key
    /// (pre-adding would take the contains-hit path instead).
    force_add_duplicate: bool,
    /// `add` fails with a synthetic error.
    fail_add: bool,
    /// `remove` fails with a synthetic error.
    fail_remove: bool,
    /// `remove` fails with a synthetic error only for the first call, then
    /// succeeds; the arm exists so the red-on-main restart probe can arm a
    /// failing rollback on the pre-mission tree — the eager path no longer
    /// issues `remove`.
    fail_remove_once: bool,
    /// Counts `remove` invocations, for the `fail_remove_once` arm only.
    remove_seen: std::sync::atomic::AtomicUsize,
    /// The next `claim` lands its record as `Claimed` but returns `Err`,
    /// modeling a backend whose write succeeded and whose response was lost
    /// (redb `spawn_blocking`, a Redis `SET NX` reply that never arrives).
    claim_lost_response_armed: std::sync::atomic::AtomicBool,
    /// The next `release` returns `Err` and leaves the caller's claim in
    /// place.
    release_failure_armed: std::sync::atomic::AtomicBool,
    /// The next `commit` reports `LostLease` without touching state.
    commit_lost_lease_armed: std::sync::atomic::AtomicBool,
    /// Keys whose next `claim` reports `Committed` without touching state.
    forced_committed: std::sync::Mutex<HashSet<String>>,
    /// Ordered record of repository operations, for race-ordering asserts.
    ops: Mutex<Vec<&'static str>>,
    /// Ordered record of `(operation, key)` pairs, for composed-key asserts.
    keyed_ops: Mutex<Vec<(&'static str, String)>>,
    /// Ordered record of `(operation, key, ttl)` triples for the reservation
    /// ops, so the segment's TTL plumbing can be asserted from the op log.
    ttl_ops: Mutex<Vec<(&'static str, String, Duration)>>,
    /// Mechanism-agnostic reservation gate: parks the next `add` OR `claim`
    /// call and lands its state mutation from a detached task.
    reservation_gate: std::sync::Mutex<Option<DetachedGate>>,
    /// Parks the next `take_over` call, with the same detached-write
    /// semantics as [`Self::reservation_gate`].
    take_over_gate: std::sync::Mutex<Option<DetachedGate>>,
}

/// One key's record in [`MockRepo`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum MockState {
    Committed,
    /// A live claim until `expires_at`; afterwards the key is absent.
    Claimed {
        token: String,
        expires_at: std::time::Instant,
    },
}

/// Test-only rendezvous that parks one repository operation mid-flight.
///
/// When armed, the operation records its op-log entry, signals `entered`,
/// then awaits release. The test drives the interleaving with the gate handle
/// returned by the `arm_*_gate` helpers, so it never depends on sleeping.
struct OpGate {
    entered: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

impl std::fmt::Debug for OpGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpGate")
    }
}

/// Rendezvous that parks a reservation operation (the next `add` or `claim`,
/// or the next `take_over`) and then performs its state mutation from a
/// DETACHED task.
///
/// This is deliberately not [`MockRepo::pass_gate`]: that helper parks inside
/// the caller's future, so aborting the caller would drop the pending write
/// and a drop-window probe would pass vacuously. Real backends write detached
/// from the caller (redb `spawn_blocking`, a Redis `SET NX` whose response is
/// lost), so this gate spawns the write: once entered, releasing it lands the
/// mutation even though the aborted caller never observes the answer.
struct DetachedGate {
    entered: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
    settled: tokio::sync::oneshot::Sender<()>,
}

impl std::fmt::Debug for DetachedGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DetachedGate")
    }
}

/// Test-side end of a [`DetachedGate`]: [`Self::entered`] learns the operation
/// reached the gate, [`Self::release`] lets the detached write proceed, and
/// [`Self::settled`] confirms the write landed.
struct DetachedGateHandle {
    entered: Option<tokio::sync::oneshot::Receiver<()>>,
    release: Option<tokio::sync::oneshot::Sender<()>>,
    settled: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl DetachedGateHandle {
    /// Bounded await of the operation's entered handshake.
    async fn entered(&mut self) -> Result<(), tokio::sync::oneshot::error::RecvError> {
        let receiver = self
            .entered
            .take()
            .expect("entered handshake is awaited exactly once");
        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
            .await
            .expect("gated reservation operation must signal entered")
    }

    /// Let the detached write proceed.
    fn release(&mut self) {
        let _ = self
            .release
            .take()
            .expect("release handshake is used exactly once")
            .send(());
    }

    /// Bounded await of the detached write's completion, so a test can know
    /// the mutation landed before its next delivery.
    async fn settled(&mut self) -> Result<(), tokio::sync::oneshot::error::RecvError> {
        let receiver = self
            .settled
            .take()
            .expect("settled handshake is awaited exactly once");
        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
            .await
            .expect("detached gated write must settle once released")
    }
}

impl MockRepo {
    fn new() -> Self {
        Self::default()
    }

    /// Arm the mechanism-agnostic reservation gate: the NEXT reservation
    /// operation (`add` or `claim`) parks after recording its op, and lands
    /// its state mutation from a detached task once released.
    fn arm_reservation_gate(&self) -> DetachedGateHandle {
        Self::arm_detached(&self.reservation_gate)
    }

    /// The `take_over` gate (same detached-write semantics).
    fn arm_take_over_gate(&self) -> DetachedGateHandle {
        Self::arm_detached(&self.take_over_gate)
    }

    fn arm_detached(slot: &std::sync::Mutex<Option<DetachedGate>>) -> DetachedGateHandle {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (settled_tx, settled_rx) = tokio::sync::oneshot::channel();
        let mut guard = slot.lock().expect("op gate lock poisoned");
        *guard = Some(DetachedGate {
            entered: entered_tx,
            release: release_rx,
            settled: settled_tx,
        });
        DetachedGateHandle {
            entered: Some(entered_rx),
            release: Some(release_tx),
            settled: Some(settled_rx),
        }
    }

    /// Take a once-armed gate, signal that the operation entered it, and wait
    /// for the test to release it. A no-op when the slot is not armed.
    async fn pass_gate(slot: &std::sync::Mutex<Option<OpGate>>) {
        let gate = slot.lock().expect("op gate lock poisoned").take();
        if let Some(gate) = gate {
            let _ = gate.entered.send(());
            let _ = gate.release.await;
        }
    }

    /// Run `write` detached from the caller once the armed gate is released.
    ///
    /// Without an armed gate the write runs inline. With one, the caller
    /// awaits the detached task's answer, but the task keeps the write: if the
    /// caller's future is dropped the mutation still lands.
    async fn gated_write<T, F, Fut>(slot: &std::sync::Mutex<Option<DetachedGate>>, write: F) -> T
    where
        T: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = T> + Send + 'static,
    {
        let gate = slot.lock().expect("op gate lock poisoned").take();
        let Some(gate) = gate else {
            return write().await;
        };
        let DetachedGate {
            entered,
            release,
            settled,
        } = gate;
        let _ = entered.send(());
        let task = tokio::spawn(async move {
            let _ = release.await;
            let value = write().await;
            let _ = settled.send(());
            value
        });
        match task.await {
            Ok(value) => value,
            Err(error) => panic!("detached gated write must not fail: {error}"),
        }
    }

    fn take_one_shot(flag: &std::sync::atomic::AtomicBool) -> bool {
        flag.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// The next `claim` lands its record as `Claimed` but returns `Err`, the
    /// lost-response window.
    fn fail_claim_lost_response(&self) {
        self.claim_lost_response_armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The next `release` returns `Err` and leaves the caller's claim in
    /// place.
    fn failing_release_once(&self) {
        self.release_failure_armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The next `commit` reports `LostLease` without touching the stored
    /// state, modeling a successor fencing over the claim before this
    /// commit (ADR-0105 Decision 3).
    fn fail_commit_lost_lease(&self) {
        self.commit_lost_lease_armed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The next `claim` for `key` reports `Committed` without touching the
    /// stored state.
    fn force_claim_committed(&self, key: &str) {
        self.forced_committed
            .lock()
            .expect("forced commit lock poisoned")
            .insert(key.to_string());
    }

    /// Force the claim on `key` into the past, so the next access treats the
    /// key as absent. A no-op when the key is absent or committed.
    async fn expire_claim(&self, key: &str) {
        let mut guard = self.keys.lock().await;
        if let Some(MockState::Claimed { expires_at, .. }) = guard.get_mut(key) {
            *expires_at = std::time::Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(std::time::Instant::now);
        }
    }

    fn failing_contains() -> Self {
        Self {
            fail_contains: true,
            ..Self::default()
        }
    }

    fn failing_add() -> Self {
        Self {
            fail_add: true,
            ..Self::default()
        }
    }

    /// The first `remove` fails with the synthetic error; later calls succeed.
    fn failing_remove_once() -> Self {
        Self {
            fail_remove_once: true,
            ..Self::default()
        }
    }

    async fn pre_add(&self, key: &str) {
        self.keys
            .lock()
            .await
            .insert(key.to_string(), MockState::Committed);
    }

    async fn contains_key(&self, key: &str) -> bool {
        matches!(self.keys.lock().await.get(key), Some(MockState::Committed))
    }

    async fn ops(&self) -> Vec<&'static str> {
        self.ops.lock().await.clone()
    }

    async fn record_op(&self, op: &'static str) {
        self.ops.lock().await.push(op);
    }

    async fn record_keyed_op(&self, op: &'static str, key: &str) {
        self.keyed_ops.lock().await.push((op, key.to_string()));
    }

    async fn keyed_ops(&self) -> Vec<(String, String)> {
        self.keyed_ops
            .lock()
            .await
            .iter()
            .map(|(op, key)| ((*op).to_string(), key.clone()))
            .collect()
    }

    /// Record a reservation operation in both op logs: the keyed log answers
    /// ordering/composition asserts, the TTL log answers the segment's TTL
    /// plumbing asserts.
    async fn record_reservation_op(&self, op: &'static str, key: &str, ttl: Duration) {
        self.record_keyed_op(op, key).await;
        self.ttl_ops.lock().await.push((op, key.to_string(), ttl));
    }

    /// Ordered `(operation, key, ttl)` triples of the reservation ops.
    async fn ttl_ops(&self) -> Vec<(String, String, Duration)> {
        self.ttl_ops
            .lock()
            .await
            .iter()
            .map(|(op, key, ttl)| ((*op).to_string(), key.clone(), *ttl))
            .collect()
    }
}

#[async_trait]
impl IdempotentRepository for MockRepo {
    fn name(&self) -> &str {
        "mock"
    }

    async fn contains(&self, key: &str) -> Result<bool, CamelError> {
        self.record_op("contains").await;
        self.record_keyed_op("contains", key).await;
        if self.fail_contains {
            return Err(CamelError::ProcessorError(
                "synthetic contains failure".into(),
            ));
        }
        Ok(matches!(
            self.keys.lock().await.get(key),
            Some(MockState::Committed)
        ))
    }

    async fn add(&self, key: &str) -> Result<bool, CamelError> {
        self.record_op("add").await;
        self.record_keyed_op("add", key).await;
        if self.fail_add {
            return Err(CamelError::ProcessorError("synthetic add failure".into()));
        }
        if self.force_add_duplicate {
            return Ok(false);
        }
        let keys = Arc::clone(&self.keys);
        let key_owned = key.to_string();
        let inserted = Self::gated_write(&self.reservation_gate, move || async move {
            let mut guard = keys.lock().await;
            let absent = match guard.get(&key_owned) {
                None => true,
                // An expired claim reads exactly like an absent key.
                Some(MockState::Claimed { expires_at, .. }) => {
                    *expires_at <= std::time::Instant::now()
                }
                Some(MockState::Committed) => false,
            };
            if !absent {
                return false;
            }
            guard.insert(key_owned, MockState::Committed);
            true
        })
        .await;
        Ok(inserted)
    }

    async fn remove(&self, key: &str) -> Result<(), CamelError> {
        self.record_op("remove").await;
        self.record_keyed_op("remove", key).await;
        let seen = self
            .remove_seen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.fail_remove {
            return Err(CamelError::ProcessorError(
                "synthetic remove failure".into(),
            ));
        }
        if self.fail_remove_once && seen == 0 {
            return Err(CamelError::ProcessorError(
                "synthetic remove failure".into(),
            ));
        }
        self.keys.lock().await.remove(key);
        Ok(())
    }

    async fn clear(&self) -> Result<(), CamelError> {
        self.keys.lock().await.clear();
        Ok(())
    }

    async fn claim(
        &self,
        key: &str,
        token: &ReservationToken,
        ttl: Duration,
    ) -> Result<ClaimOutcome, CamelError> {
        self.record_op("claim").await;
        self.record_reservation_op("claim", key, ttl).await;
        validate_reservation_ttl(ttl)?;
        if self
            .forced_committed
            .lock()
            .expect("forced commit lock poisoned")
            .remove(key)
        {
            return Ok(ClaimOutcome::Committed);
        }
        let lost_response = Self::take_one_shot(&self.claim_lost_response_armed);
        let keys = Arc::clone(&self.keys);
        let key_owned = key.to_string();
        let token_owned = token.as_str().to_string();
        let expires_at = std::time::Instant::now()
            .checked_add(ttl)
            .unwrap_or_else(std::time::Instant::now);
        let outcome = Self::gated_write(&self.reservation_gate, move || async move {
            let mut guard = keys.lock().await;
            match guard.get(&key_owned).cloned() {
                None => {
                    guard.insert(
                        key_owned,
                        MockState::Claimed {
                            token: token_owned,
                            expires_at,
                        },
                    );
                    ClaimOutcome::Claimed
                }
                Some(MockState::Committed) => ClaimOutcome::Committed,
                Some(MockState::Claimed {
                    token: holder,
                    expires_at: held_until,
                }) => {
                    if held_until <= std::time::Instant::now() {
                        // An expired claim is absent: this claim replaces it.
                        guard.insert(
                            key_owned,
                            MockState::Claimed {
                                token: token_owned,
                                expires_at,
                            },
                        );
                        ClaimOutcome::Claimed
                    } else {
                        ClaimOutcome::HeldBy(
                            ReservationToken::new(holder)
                                .expect("stored holder token is never empty"),
                        )
                    }
                }
            }
        })
        .await;
        if lost_response {
            // The write landed; only the response was lost.
            return Err(CamelError::Io("synthetic claim response loss".into()));
        }
        Ok(outcome)
    }

    async fn take_over(
        &self,
        key: &str,
        old_token: &ReservationToken,
        new_token: &ReservationToken,
        ttl: Duration,
    ) -> Result<TakeOverOutcome, CamelError> {
        self.record_op("take_over").await;
        self.record_reservation_op("take_over", key, ttl).await;
        validate_reservation_ttl(ttl)?;
        let keys = Arc::clone(&self.keys);
        let key_owned = key.to_string();
        let old_owned = old_token.as_str().to_string();
        let new_owned = new_token.as_str().to_string();
        let expires_at = std::time::Instant::now()
            .checked_add(ttl)
            .unwrap_or_else(std::time::Instant::now);
        Ok(Self::gated_write(&self.take_over_gate, move || async move {
            let mut guard = keys.lock().await;
            match guard.get(&key_owned).cloned() {
                None => TakeOverOutcome::Absent,
                Some(MockState::Committed) => TakeOverOutcome::Committed,
                Some(MockState::Claimed {
                    token: holder,
                    expires_at: held_until,
                }) => {
                    if held_until <= std::time::Instant::now() {
                        TakeOverOutcome::Absent
                    } else if holder == old_owned {
                        guard.insert(
                            key_owned,
                            MockState::Claimed {
                                token: new_owned,
                                expires_at,
                            },
                        );
                        TakeOverOutcome::TakenOver
                    } else {
                        TakeOverOutcome::HeldBy(
                            ReservationToken::new(holder)
                                .expect("stored holder token is never empty"),
                        )
                    }
                }
            }
        })
        .await)
    }

    async fn commit(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<CommitOutcome, CamelError> {
        self.record_op("commit").await;
        self.record_keyed_op("commit", key).await;
        if Self::take_one_shot(&self.commit_lost_lease_armed) {
            return Ok(CommitOutcome::LostLease);
        }
        let mut guard = self.keys.lock().await;
        match guard.get(key).cloned() {
            Some(MockState::Claimed {
                token: holder,
                expires_at,
            }) if holder == token.as_str() && expires_at > std::time::Instant::now() => {
                guard.insert(key.to_string(), MockState::Committed);
                Ok(CommitOutcome::Committed)
            }
            _ => Ok(CommitOutcome::LostLease),
        }
    }

    async fn release(
        &self,
        key: &str,
        token: &ReservationToken,
    ) -> Result<ReleaseOutcome, CamelError> {
        self.record_op("release").await;
        self.record_keyed_op("release", key).await;
        if Self::take_one_shot(&self.release_failure_armed) {
            return Err(CamelError::Io("synthetic release failure".into()));
        }
        let mut guard = self.keys.lock().await;
        match guard.get(key).cloned() {
            Some(MockState::Claimed {
                token: holder,
                expires_at,
            }) if holder == token.as_str() && expires_at > std::time::Instant::now() => {
                guard.remove(key);
                Ok(ReleaseOutcome::Released)
            }
            _ => Ok(ReleaseOutcome::NotHeld),
        }
    }
}

/// Invocation counter shared by every clone of a [`ScriptedChild`].
///
/// Clones of a segment clone the child through `clone_box`, so the counter
/// must be shared rather than copied: the raced-delivery tests assert
/// "exactly once" after both runs complete, and a `bool` cannot distinguish
/// one invocation from two. Reads are `SeqCst` so the assertion observes the
/// child's increment as soon as its `run` starts.
#[derive(Debug, Default)]
struct InvocationCounter {
    calls: std::sync::atomic::AtomicUsize,
}

impl InvocationCounter {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn record(&self) {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Exact number of child invocations across every clone.
    fn count(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Boolean view used by the single-delivery tests.
    fn was_invoked(&self) -> bool {
        self.count() > 0
    }
}

/// Test-side rendezvous that parks a delivery inside the child sub-pipeline.
///
/// The parked future IS the delivery under test, so plain pass-gate semantics
/// are correct here (unlike the detached repository reservation gates):
/// aborting the delivery drops the wait, and the child invocation was already
/// recorded, so the drop is observable.
#[derive(Debug, Default)]
struct ChildGate {
    slot: std::sync::Mutex<Option<OpGate>>,
}

impl ChildGate {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Arm the child gate: the next child invocation signals the returned
    /// handle and then blocks until the handle releases it.
    fn arm_child_gate(&self) -> ChildGateHandle {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self.slot.lock().expect("child gate lock poisoned") = Some(OpGate {
            entered: entered_tx,
            release: release_rx,
        });
        ChildGateHandle {
            entered: Some(entered_rx),
            release: release_tx,
        }
    }

    /// Take the once-armed gate and park the caller inside the child.
    async fn pass_child_gate(&self) {
        MockRepo::pass_gate(&self.slot).await;
    }
}

/// Test-side end of a [`ChildGate`].
struct ChildGateHandle {
    entered: Option<tokio::sync::oneshot::Receiver<()>>,
    release: tokio::sync::oneshot::Sender<()>,
}

impl ChildGateHandle {
    /// Bounded await of the child's entered handshake.
    async fn child_entered(&mut self) -> Result<(), tokio::sync::oneshot::error::RecvError> {
        let receiver = self
            .entered
            .take()
            .expect("child entered handshake is awaited exactly once");
        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
            .await
            .expect("the child sub-pipeline must signal entered")
    }

    /// Let the parked child invocation proceed.
    fn release_child(self) {
        // The receiver may be gone if the delivery was dropped; that is the
        // drop the probe is driving, not a release failure.
        let _ = self.release.send(());
    }
}

/// Test segment that returns a configurable outcome and records whether
/// it was invoked. Used to verify the segment's child-dispatch behaviour.
struct ScriptedChild {
    outcome: PipelineOutcome,
    invoked: Arc<InvocationCounter>,
    /// Optional parking gate for the drop-window red probes.
    gate: Option<Arc<ChildGate>>,
}

impl OutcomePipeline for ScriptedChild {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        // Clone-safe on purpose: raced-delivery tests clone the owning
        // segment, and every clone must share the invocation counter (and
        // count separately) while scripting its own outcome.
        Box::new(Self {
            outcome: self.outcome.clone(),
            invoked: Arc::clone(&self.invoked),
            gate: self.gate.clone(),
        })
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        self.invoked.record();
        let outcome = std::mem::replace(
            &mut self.outcome,
            PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        );
        let gate = self.gate.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.pass_child_gate().await;
            }
            outcome_with_exchange(outcome, exchange)
        })
    }
}

/// Replace the placeholder exchange inside a scripted outcome with the
/// actual exchange passed to `run`. Keeps the variant, swaps the payload.
fn outcome_with_exchange(outcome: PipelineOutcome, exchange: Exchange) -> PipelineOutcome {
    match outcome {
        PipelineOutcome::Completed(_) => PipelineOutcome::Completed(exchange),
        PipelineOutcome::Stopped(_) => PipelineOutcome::Stopped(exchange),
        PipelineOutcome::Failed(e) => PipelineOutcome::Failed(e),
    }
}

fn exchange_with_id(id: &str) -> Exchange {
    let mut ex = Exchange::new(Message::new("payload"));
    ex.input.set_header("messageId", Value::String(id.into()));
    ex
}

fn header_message_id() -> MessageIdSource {
    MessageIdSource::Sync(Arc::new(|ex: &Exchange| {
        ex.input
            .header("messageId")
            .and_then(|v| v.as_str().map(|s| s.to_string()))
    }))
}

/// Shared abandoned-token registry, so a test can drive two segments (a
/// dropped delivery and its successor) over the same process-local marks.
type SharedAbandonRegistry = Arc<std::sync::Mutex<AbandonedTokenRegistry>>;

/// A registry reading the real monotonic clock.
fn shared_abandon_registry() -> SharedAbandonRegistry {
    Arc::new(std::sync::Mutex::new(AbandonedTokenRegistry::new(
        Instant::now,
    )))
}

fn build_segment(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    let rt: Arc<dyn RuntimeObservability> = Arc::new(NoopRuntimeObservability);
    build_segment_with_rt(repo, child_outcome, eager, remove_on_failure, rt)
}

fn build_segment_with_rt(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    rt: Arc<dyn RuntimeObservability>,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    build_segment_inner(
        repo,
        child_outcome,
        eager,
        remove_on_failure,
        DEFAULT_RESERVATION_TTL,
        rt,
        None,
        None,
    )
}

/// Build a segment with an explicit reservation TTL.
fn build_segment_with_ttl(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    ttl: Duration,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    build_segment_inner(
        repo,
        child_outcome,
        eager,
        remove_on_failure,
        ttl,
        Arc::new(NoopRuntimeObservability),
        None,
        None,
    )
}

/// Build a segment whose child parks on `child_gate` for the drop-window
/// probes.
fn build_segment_with_child_gate(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    child_gate: Arc<ChildGate>,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    build_segment_inner(
        repo,
        child_outcome,
        eager,
        remove_on_failure,
        DEFAULT_RESERVATION_TTL,
        Arc::new(NoopRuntimeObservability),
        Some(child_gate),
        None,
    )
}

/// Build a segment that shares `registry` with another segment.
fn build_segment_with_registry(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    ttl: Duration,
    registry: SharedAbandonRegistry,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    build_segment_inner(
        repo,
        child_outcome,
        eager,
        remove_on_failure,
        ttl,
        Arc::new(NoopRuntimeObservability),
        None,
        Some(registry),
    )
}

/// Build a gated child segment that shares `registry` with another segment.
fn build_segment_with_child_gate_and_registry(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    child_gate: Arc<ChildGate>,
    registry: SharedAbandonRegistry,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    build_segment_inner(
        repo,
        child_outcome,
        eager,
        remove_on_failure,
        DEFAULT_RESERVATION_TTL,
        Arc::new(NoopRuntimeObservability),
        Some(child_gate),
        Some(registry),
    )
}

#[allow(clippy::too_many_arguments)]
fn build_segment_inner(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    ttl: Duration,
    rt: Arc<dyn RuntimeObservability>,
    child_gate: Option<Arc<ChildGate>>,
    registry: Option<SharedAbandonRegistry>,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: child_outcome,
        invoked: invoked.clone(),
        gate: child_gate,
    };
    let mut segment = IdempotentConsumerSegment::new(
        repo,
        header_message_id(),
        OutcomeSegment::new(Box::new(child)),
        eager,
        remove_on_failure,
        OnMissingKey::Fail,
        None,
        rt,
        ttl,
    )
    .expect("built-in segments use a valid namespace");
    if let Some(registry) = registry {
        segment.abandoned_tokens = registry;
    }
    (segment, invoked)
}

/// Build a namespaced segment that shares `registry` with another segment.
fn build_segment_namespaced_with_registry(
    repo: Arc<MockRepo>,
    child_outcome: PipelineOutcome,
    eager: bool,
    remove_on_failure: bool,
    ttl: Duration,
    namespace: &str,
    registry: SharedAbandonRegistry,
) -> (IdempotentConsumerSegment, Arc<InvocationCounter>) {
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: child_outcome,
        invoked: invoked.clone(),
        gate: None,
    };
    let mut segment = IdempotentConsumerSegment::new(
        repo,
        header_message_id(),
        OutcomeSegment::new(Box::new(child)),
        eager,
        remove_on_failure,
        OnMissingKey::Fail,
        Some(namespace.to_string()),
        Arc::new(NoopRuntimeObservability),
        ttl,
    )
    .expect("test namespaces are valid");
    segment.abandoned_tokens = registry;
    (segment, invoked)
}

// ── Metrics test double ──

/// Records every `record_counter` call for test assertions.
type CounterRecording = Vec<(String, f64, Vec<(String, String)>)>;

#[derive(Clone, Default)]
struct RecordingMetrics {
    counters: Arc<std::sync::Mutex<CounterRecording>>,
}

impl RecordingMetrics {
    fn counters(&self) -> CounterRecording {
        self.counters
            .lock()
            .expect("metrics sink lock poisoned")
            .clone()
    }
}

impl MetricsCollector for RecordingMetrics {
    fn record_exchange_duration(&self, _route_id: &str, _duration: std::time::Duration) {}
    fn increment_errors(&self, _route_id: &str, _error_type: &str) {}
    fn increment_exchanges(&self, _route_id: &str) {}
    fn set_queue_depth(&self, _route_id: &str, _depth: usize) {}
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}
    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        self.counters
            .lock()
            .expect("metrics sink lock poisoned")
            .push((
                name.to_string(),
                value,
                labels
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ));
    }
}

struct RecordingRt {
    collector: Arc<RecordingMetrics>,
}

impl RuntimeObservability for RecordingRt {
    fn metrics(&self) -> Arc<dyn MetricsCollector> {
        self.collector.clone()
    }

    fn health(&self) -> Arc<dyn HealthCheckRegistry> {
        Arc::new(NoopRuntimeObservability)
    }
}

// ── Tracing capture helper for warn-log assertions ──

/// One captured tracing event: its level and the ANSI-stripped fmt line.
struct CapturedEvent {
    level: tracing::Level,
    message: String,
}

impl CapturedEvent {
    fn is_warn(&self) -> bool {
        self.level == tracing::Level::WARN
    }

    fn is_error(&self) -> bool {
        self.level == tracing::Level::ERROR
    }
}

/// `MakeWriter` that appends formatted events to a shared byte sink.
#[derive(Clone)]
struct CapturingWriter {
    sink: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl std::io::Write for CapturingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sink
            .lock()
            .expect("capture sink lock poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturingWriter {
    type Writer = CapturingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Install a bare registry as the process-global tracing default, once per
/// test binary. `tracing` caches a callsite's `Interest` process-wide from
/// its FIRST macro execution; subscriber-less sibling tests in this binary
/// can cache `Interest::never` for the shared `warn!` callsite, silently
/// dropping a later thread-local capture. The global registry heals prior
/// poison and floors future evaluations at `sometimes` (fix pattern:
/// c3853198; bd rc-img5). See `docs/testing/tracing-capture-guards.md`.
fn ensure_global_tracing_default() {
    static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if INIT.set(()).is_ok() {
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    }
}

/// Install a thread-local capture subscriber and return its sink plus the
/// guard that keeps it active.
///
/// Capture is thread-local, so it is safe next to other tests; only the
/// `set_global_default` call above is process-wide and first-wins. The
/// caller reads the sink with [`captured_events`] before dropping the
/// guard.
fn capture_events() -> (
    Arc<std::sync::Mutex<Vec<u8>>>,
    tracing::subscriber::DefaultGuard,
) {
    ensure_global_tracing_default();
    let sink = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        // TRACE keeps a downgraded `debug!` visible as a DEBUG event, so a
        // level regression fails the WARN count instead of vanishing.
        .with_max_level(tracing::Level::TRACE)
        .with_writer(CapturingWriter {
            sink: Arc::clone(&sink),
        })
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    (sink, guard)
}

/// Parse the captured fmt output into `(level, message)` pairs.
fn captured_events(sink: &std::sync::Mutex<Vec<u8>>) -> Vec<CapturedEvent> {
    let raw = sink.lock().expect("capture sink lock poisoned");
    let text = String::from_utf8_lossy(&raw);
    text.lines().filter_map(parse_event).collect()
}

fn parse_event(line: &str) -> Option<CapturedEvent> {
    const LEVELS: [(&str, tracing::Level); 5] = [
        ("TRACE", tracing::Level::TRACE),
        ("DEBUG", tracing::Level::DEBUG),
        ("INFO", tracing::Level::INFO),
        ("WARN", tracing::Level::WARN),
        ("ERROR", tracing::Level::ERROR),
    ];
    let line = line.trim_start();
    let (level, rest) = LEVELS
        .iter()
        .find_map(|(token, level)| line.strip_prefix(token).map(|rest| (*level, rest)))?;
    Some(CapturedEvent {
        level,
        message: rest.trim_start().to_string(),
    })
}

// ── Test 1: duplicate key short-circuits to Completed without touching child ──
#[tokio::test]
async fn duplicate_key_returns_completed_without_running_child() {
    let repo = Arc::new(MockRepo::new());
    repo.pre_add("dup-1").await;
    let (mut segment, child_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        false,
        false,
    );

    let ex = exchange_with_id("dup-1");
    let outcome = segment.run(ex).await;

    assert!(matches!(outcome, PipelineOutcome::Completed(_)));
    assert!(
        !child_invoked.was_invoked(),
        "child must NOT run when key is a duplicate"
    );
    // key still present
    assert!(repo.contains_key("dup-1").await);
}

// ── Test 2: new key runs the child and returns its outcome ──
#[tokio::test]
async fn new_key_runs_child_and_returns_child_outcome() {
    let repo = Arc::new(MockRepo::new());
    let (mut segment, child_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        false,
        false,
    );

    let ex = exchange_with_id("new-1");
    let outcome = segment.run(ex).await;

    assert!(matches!(outcome, PipelineOutcome::Completed(_)));
    assert!(
        child_invoked.was_invoked(),
        "child MUST run when key is new"
    );
    // Non-eager mode: key added after child Completed.
    assert!(
        repo.contains_key("new-1").await,
        "non-eager mode must add key after successful child run"
    );
}

// ── Test 3: failed repo read propagates as Failed (contract C1) ──
#[tokio::test]
async fn failed_repo_read_propagates_error() {
    let repo = Arc::new(MockRepo::failing_contains());
    let (mut segment, child_invoked) = build_segment(
        repo,
        PipelineOutcome::Completed(stub_exchange()),
        false,
        false,
    );

    let ex = exchange_with_id("any");
    let outcome = segment.run(ex).await;

    match outcome {
        PipelineOutcome::Failed(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains("synthetic contains failure"),
                "expected synthetic failure in error, got: {msg}"
            );
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    assert!(
        !child_invoked.was_invoked(),
        "child must NOT run when repo read fails"
    );
}

// ── Test 4: Stopped from child propagates as Stopped (segment-mode contract) ──
#[tokio::test]
async fn stopped_child_propagates_stopped() {
    let repo = Arc::new(MockRepo::new());
    let (mut segment, child_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Stopped(stub_exchange()),
        false,
        false,
    );

    let ex = exchange_with_id("stop-1");
    let outcome = segment.run(ex).await;

    assert!(
        matches!(outcome, PipelineOutcome::Stopped(_)),
        "Stopped from child MUST propagate as Stopped (segment-mode contract)"
    );
    assert!(
        child_invoked.was_invoked(),
        "child must run before its Stopped can propagate"
    );
    // Stopped path must NOT register the key (pipeline terminating).
    assert!(
        !repo.contains_key("stop-1").await,
        "Stopped outcome must not register the key"
    );
}

// ── Test 5: eager mode + remove_on_failure releases the claim on Failed ──
#[tokio::test]
async fn eager_mode_removes_key_on_failure_when_configured() {
    let repo = Arc::new(MockRepo::new());
    let (mut segment, _child_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        true, // eager
        true, // remove_on_failure
    );

    let ex = exchange_with_id("eager-fail");
    let outcome = segment.run(ex).await;

    assert!(matches!(outcome, PipelineOutcome::Failed(_)));
    assert_eq!(
        repo.ops().await,
        vec!["claim", "release"],
        "eager + remove_on_failure must release the claim on failure"
    );
    assert!(
        !repo.contains_key("eager-fail").await,
        "eager + remove_on_failure must roll back the key on failure"
    );
}

fn stub_exchange() -> Exchange {
    Exchange::new(Message::new(""))
}

fn stub_error() -> CamelError {
    CamelError::ProcessorError("child failed".into())
}

// ── Fallible MessageIdSource (task 1.5) ─────────────────────────────

#[tokio::test]
async fn message_id_async_error_propagates() {
    use camel_api::BoxValueFuture;

    let repo = Arc::new(MockRepo::new());
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        invoked: invoked.clone(),
        gate: None,
    };

    let source = MessageIdSource::Async(Arc::new(|_: &Exchange| {
        Box::pin(async { Err(CamelError::ProcessorError("id boom".into())) }) as BoxValueFuture
    }));
    let mut segment = IdempotentConsumerSegment::new(
        repo.clone(),
        source,
        OutcomeSegment::new(Box::new(child)),
        false,
        false,
        OnMissingKey::Fail,
        None,
        Arc::new(NoopRuntimeObservability),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let outcome = segment.run(exchange_with_id("any")).await;

    assert!(
        matches!(outcome, PipelineOutcome::Failed(ref e) if e.to_string().contains("id boom")),
        "an async message-id failure must fail the step"
    );
    assert!(
        !invoked.was_invoked(),
        "child must NOT run when the message-id expression fails"
    );
    assert!(!repo.contains_key("any").await);
}

// ── on_missing_key: parse matrix ─────────────────────────────────────

#[test]
fn on_missing_key_parse_matrix() {
    assert_eq!(
        OnMissingKey::parse(None).expect("None is the default"),
        OnMissingKey::Fail
    );
    assert_eq!(
        OnMissingKey::parse(Some("fail")).expect("fail parses"),
        OnMissingKey::Fail
    );
    assert_eq!(
        OnMissingKey::parse(Some("process")).expect("process parses"),
        OnMissingKey::Process
    );
    let err = OnMissingKey::parse(Some("skip"))
        .expect_err("invalid on_missing_key must be rejected")
        .to_string();
    assert!(
        err.contains("on_missing_key"),
        "error must name the field: {err}"
    );
    assert!(err.contains("skip"), "error must name the value: {err}");
    assert!(
        err.contains("\"fail\"") && err.contains("\"process\""),
        "error must name the accepted values: {err}"
    );
}

// ── on_missing_key: fail is the default (sync + async arms) ─────────

#[tokio::test]
async fn missing_key_fail_is_default_sync_arm() {
    let repo = Arc::new(MockRepo::new());
    let (mut segment, child_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        false,
        false,
    );

    // Exchange WITHOUT a messageId header → the sync extractor returns None.
    let outcome = segment.run(Exchange::new(Message::new("no-id"))).await;

    assert!(
        matches!(
            outcome,
            PipelineOutcome::Failed(ref e)
                if e.to_string().contains("idempotent_consumer")
                    && e.to_string().contains("mock")
        ),
        "missing key under fail must name the step and the repository"
    );
    assert!(
        !child_invoked.was_invoked(),
        "child must NOT run when the key is missing under fail"
    );
    assert!(
        !repo.contains_key("").await,
        "a missing key must never be registered as an empty key"
    );
}

#[tokio::test]
async fn missing_key_fail_is_default_async_arm() {
    use camel_api::BoxValueFuture;

    let repo = Arc::new(MockRepo::new());
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: PipelineOutcome::Completed(stub_exchange()),
        invoked: invoked.clone(),
        gate: None,
    };
    let source = MessageIdSource::Async(Arc::new(|_: &Exchange| {
        Box::pin(async { Ok(Value::Null) }) as BoxValueFuture
    }));
    let mut segment = IdempotentConsumerSegment::new(
        repo,
        source,
        OutcomeSegment::new(Box::new(child)),
        false,
        false,
        OnMissingKey::Fail,
        None,
        Arc::new(NoopRuntimeObservability),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let outcome = segment.run(exchange_with_id("any")).await;

    assert!(
        matches!(
            outcome,
            PipelineOutcome::Failed(ref e)
                if e.to_string().contains("idempotent_consumer")
                    && e.to_string().contains("mock")
        ),
        "null async key under fail must name the step and the repository"
    );
    assert!(
        !invoked.was_invoked(),
        "child must NOT run when the async key is null under fail"
    );
}

// ── on_missing_key: empty string is treated as an absent key ────────

#[tokio::test]
async fn empty_key_treated_as_absent_sync_arm() {
    let repo = Arc::new(MockRepo::new());
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: PipelineOutcome::Completed(stub_exchange()),
        invoked: invoked.clone(),
        gate: None,
    };
    let source = MessageIdSource::Sync(Arc::new(|_: &Exchange| Some(String::new())));
    let mut segment = IdempotentConsumerSegment::new(
        repo.clone(),
        source,
        OutcomeSegment::new(Box::new(child)),
        false,
        false,
        OnMissingKey::Fail,
        None,
        Arc::new(NoopRuntimeObservability),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let outcome = segment.run(Exchange::new(Message::new("empty-key"))).await;

    assert!(
        matches!(
            outcome,
            PipelineOutcome::Failed(ref e)
                if e.to_string().contains("idempotent_consumer")
                    && e.to_string().contains("mock")
        ),
        "Some(\"\") must behave exactly like an absent key under fail"
    );
    assert!(
        !invoked.was_invoked(),
        "child must NOT run when the sync key is empty under fail"
    );
    assert!(
        !repo.contains_key("").await,
        "an empty-string key must never be registered in the repository"
    );
}

#[tokio::test]
async fn empty_key_treated_as_absent_async_arm() {
    use camel_api::BoxValueFuture;

    // `failing_contains` makes any repository access fail loudly.
    let repo = Arc::new(MockRepo::failing_contains());
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: PipelineOutcome::Completed(stub_exchange()),
        invoked: invoked.clone(),
        gate: None,
    };
    let source = MessageIdSource::Async(Arc::new(|_: &Exchange| {
        Box::pin(async { Ok(Value::String(String::new())) }) as BoxValueFuture
    }));
    let mut segment = IdempotentConsumerSegment::new(
        repo,
        source,
        OutcomeSegment::new(Box::new(child)),
        false,
        false,
        OnMissingKey::Process,
        None,
        Arc::new(NoopRuntimeObservability),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let outcome = segment.run(exchange_with_id("any")).await;

    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "an empty async key under process must forward to the child"
    );
    assert!(
        invoked.was_invoked(),
        "child must run when the async key is empty under process"
    );
}

// ── on_missing_key: process forwards on both arms, repo untouched ───

#[tokio::test]
async fn missing_key_process_forwards_with_warning() {
    use camel_api::BoxValueFuture;

    // Sync arm: extractor returns None; `failing_contains` proves the
    // repository is never consulted.
    let sync_repo = Arc::new(MockRepo::failing_contains());
    let sync_invoked = InvocationCounter::new();
    let sync_child = ScriptedChild {
        outcome: PipelineOutcome::Completed(stub_exchange()),
        invoked: sync_invoked.clone(),
        gate: None,
    };
    let sync_source = MessageIdSource::Sync(Arc::new(|_: &Exchange| None));
    let mut sync_segment = IdempotentConsumerSegment::new(
        sync_repo,
        sync_source,
        OutcomeSegment::new(Box::new(sync_child)),
        false,
        false,
        OnMissingKey::Process,
        None,
        Arc::new(NoopRuntimeObservability),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let (sync_sink, sync_guard) = capture_events();
    let sync_outcome = sync_segment.run(Exchange::new(Message::new("no-id"))).await;
    assert!(
        matches!(sync_outcome, PipelineOutcome::Completed(_)),
        "sync missing key under process must complete"
    );
    assert!(
        sync_invoked.was_invoked(),
        "child must run for a missing sync key under process"
    );
    let sync_warns: Vec<String> = captured_events(&sync_sink)
        .into_iter()
        .filter(CapturedEvent::is_warn)
        .map(|event| event.message)
        .collect();
    drop(sync_guard);
    assert_eq!(
        sync_warns.len(),
        1,
        "sync arm must emit exactly one WARN: {sync_warns:?}"
    );
    assert!(
        sync_warns[0].contains("on_missing_key = 'process'"),
        "sync WARN must name the process policy, got: {:?}",
        sync_warns[0]
    );

    // Async arm: expression evaluates to null; repository untouched.
    let async_repo = Arc::new(MockRepo::failing_contains());
    let async_invoked = InvocationCounter::new();
    let async_child = ScriptedChild {
        outcome: PipelineOutcome::Completed(stub_exchange()),
        invoked: async_invoked.clone(),
        gate: None,
    };
    let async_source = MessageIdSource::Async(Arc::new(|_: &Exchange| {
        Box::pin(async { Ok(Value::Null) }) as BoxValueFuture
    }));
    let mut async_segment = IdempotentConsumerSegment::new(
        async_repo,
        async_source,
        OutcomeSegment::new(Box::new(async_child)),
        false,
        false,
        OnMissingKey::Process,
        None,
        Arc::new(NoopRuntimeObservability),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let (async_sink, async_guard) = capture_events();
    let async_outcome = async_segment.run(exchange_with_id("any")).await;
    assert!(
        matches!(async_outcome, PipelineOutcome::Completed(_)),
        "async null key under process must complete"
    );
    assert!(
        async_invoked.was_invoked(),
        "child must run for a null async key under process"
    );
    let async_warns: Vec<String> = captured_events(&async_sink)
        .into_iter()
        .filter(CapturedEvent::is_warn)
        .map(|event| event.message)
        .collect();
    drop(async_guard);
    assert_eq!(
        async_warns.len(),
        1,
        "async arm must emit exactly one WARN: {async_warns:?}"
    );
    assert!(
        async_warns[0].contains("on_missing_key = 'process'"),
        "async WARN must name the process policy, got: {:?}",
        async_warns[0]
    );
}

// ── Duplicate / bookkeeping observability (task 1.2) ────────────────

fn recording_rt() -> (Arc<dyn RuntimeObservability>, Arc<RecordingMetrics>) {
    let collector = Arc::new(RecordingMetrics::default());
    let rt = Arc::new(RecordingRt {
        collector: Arc::clone(&collector),
    });
    (rt, collector)
}

#[tokio::test]
async fn duplicate_contains_hit_sets_property_and_counter() {
    let repo = Arc::new(MockRepo::new());
    repo.pre_add("dup-1").await;
    let (rt, metrics) = recording_rt();
    let (mut segment, child_invoked) = build_segment_with_rt(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        false,
        false,
        rt,
    );

    let outcome = segment.run(exchange_with_id("dup-1")).await;

    let ex = match outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => panic!("expected Completed for a duplicate, got {other:?}"),
    };
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        Some(&Value::Bool(true)),
        "duplicate skip must set the camel.idempotent.duplicate property"
    );
    assert!(
        !child_invoked.was_invoked(),
        "child must NOT run when key is a duplicate"
    );
    let counters = metrics.counters();
    let duplicates: Vec<_> = counters
        .iter()
        .filter(|(name, _, _)| name == "camel.idempotent.duplicates")
        .collect();
    assert_eq!(
        duplicates.len(),
        1,
        "duplicate counter must be recorded exactly once: {counters:?}"
    );
    assert_eq!(duplicates[0].1, 1.0_f64);
    assert!(
        duplicates[0]
            .2
            .contains(&("repository".to_string(), "mock".to_string())),
        "duplicate counter must carry the repository label: {:?}",
        duplicates[0]
    );
}

#[tokio::test]
async fn eager_race_duplicate_sets_property_and_counter() {
    // `force_claim_committed` reports `Committed` for the first claim: the
    // eager claim loses the race without the key being pre-added (pre-adding
    // would also report Committed, but the op log is what pins the mechanism).
    let repo = Arc::new(MockRepo::new());
    repo.force_claim_committed("race-1");
    let (rt, metrics) = recording_rt();
    let (mut segment, child_invoked) = build_segment_with_rt(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        true, // eager
        true, // remove_on_failure
        rt,
    );

    let outcome = segment.run(exchange_with_id("race-1")).await;

    let ex = match outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => panic!("expected Completed for a race duplicate, got {other:?}"),
    };
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        Some(&Value::Bool(true)),
        "eager race duplicate must set the camel.idempotent.duplicate property"
    );
    assert!(
        !child_invoked.was_invoked(),
        "child must NOT run when the eager claim reports Committed"
    );
    assert_eq!(
        repo.ops().await,
        vec!["claim"],
        "the race path must be decided by the atomic claim, with no contains"
    );
    let counters = metrics.counters();
    let duplicates: Vec<_> = counters
        .iter()
        .filter(|(name, _, _)| name == "camel.idempotent.duplicates")
        .collect();
    assert_eq!(
        duplicates.len(),
        1,
        "duplicate counter must be recorded exactly once: {counters:?}"
    );
    assert!(
        duplicates[0]
            .2
            .contains(&("repository".to_string(), "mock".to_string())),
        "duplicate counter must carry the repository label: {:?}",
        duplicates[0]
    );
}

#[tokio::test]
async fn non_eager_add_failure_keeps_success_with_error_metric() {
    let repo = Arc::new(MockRepo::failing_add());
    let (rt, metrics) = recording_rt();
    let (mut segment, child_invoked) = build_segment_with_rt(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        false, // non-eager: add happens post-success
        false,
        rt,
    );

    let (sink, guard) = capture_events();
    let outcome = segment.run(exchange_with_id("add-fail")).await;
    let errors: Vec<CapturedEvent> = captured_events(&sink)
        .into_iter()
        .filter(CapturedEvent::is_error)
        .collect();
    drop(guard);

    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "a post-success add failure must keep the exchange successful"
    );
    assert!(
        child_invoked.was_invoked(),
        "child must run before the post-success add"
    );
    assert!(
        !repo.contains_key("add-fail").await,
        "the failed add must leave the key absent from the repository"
    );
    let counters = metrics.counters();
    let add_failures: Vec<_> = counters
        .iter()
        .filter(|(name, _, _)| name == "camel.idempotent.add_failures")
        .collect();
    assert_eq!(
        add_failures.len(),
        1,
        "add-failure counter must be recorded exactly once: {counters:?}"
    );
    assert!(
        add_failures[0]
            .2
            .contains(&("repository".to_string(), "mock".to_string())),
        "add-failure counter must carry the repository label: {:?}",
        add_failures[0]
    );
    assert_eq!(
        errors.len(),
        1,
        "post-success add failure must emit exactly one ERROR log: {:?}",
        errors.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    assert!(
        errors[0].message.contains("post-success"),
        "ERROR log must describe the post-success add failure, got: {:?}",
        errors[0].message
    );
}

// ── The eager rollback retry runs the child again (claim/release) ──
#[tokio::test]
async fn eager_rollback_then_retry_runs_child_again() {
    let repo = Arc::new(MockRepo::new());
    let (mut first, first_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        true,
        true,
    );

    let first_outcome = first.run(exchange_with_id("eager-retry")).await;

    match &first_outcome {
        PipelineOutcome::Failed(_) => {}
        other => panic!("the first delivery must fail with the child error, got {other:?}"),
    }
    assert!(
        first_invoked.was_invoked(),
        "the first delivery must run the child"
    );
    assert_eq!(
        repo.ops().await,
        vec!["claim", "release"],
        "eager rollback must release the claim on a failed child"
    );
    assert!(
        !repo.contains_key("eager-retry").await,
        "eager release must drop the reservation"
    );

    let (mut second, second_invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        true,
        true,
    );
    let second_outcome = second.run(exchange_with_id("eager-retry")).await;

    match &second_outcome {
        PipelineOutcome::Failed(e) => assert!(
            e.to_string().contains("child failed"),
            "the retry must surface the child failure, got: {e}"
        ),
        other => {
            panic!("the retry must run the child again, not skip it as a duplicate, got {other:?}")
        }
    }
    assert!(
        second_invoked.was_invoked(),
        "the eager rollback retry must run the child a second time"
    );
    assert_eq!(
        repo.ops().await,
        vec!["claim", "release", "claim", "release"],
        "the retry must claim again, never read the released key as committed"
    );
}

// ── Test 1.3-8: eager without rollback keeps at-most-once, observably ──
#[tokio::test]
async fn eager_without_rollback_keeps_at_most_once_with_observable_skip() {
    let repo = Arc::new(MockRepo::new());
    let (rt, metrics) = recording_rt();
    let (mut segment, child_invoked) = build_segment_with_rt(
        repo.clone(),
        PipelineOutcome::Failed(stub_error()),
        true,  // eager
        false, // explicit at-most-once opt-in
        rt,
    );

    let first_outcome = segment.run(exchange_with_id("at-most-once")).await;

    match &first_outcome {
        PipelineOutcome::Failed(_) => {}
        other => panic!("the first delivery must fail with the child error, got {other:?}"),
    }
    assert!(
        child_invoked.was_invoked(),
        "the first delivery must run the child"
    );
    assert!(
        repo.contains_key("at-most-once").await,
        "eager without rollback must keep the reservation committed"
    );
    assert_eq!(
        repo.ops().await,
        vec!["claim", "commit"],
        "eager without rollback must commit the claim after the failed child"
    );

    let second_outcome = segment.run(exchange_with_id("at-most-once")).await;

    let ex = match second_outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => {
            panic!("the retry must skip the child as an observable duplicate, got {other:?}")
        }
    };
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        Some(&Value::Bool(true)),
        "the at-most-once skip must set the duplicate property"
    );
    assert_eq!(
        repo.ops().await,
        vec!["claim", "commit", "claim"],
        "the duplicate retry must claim once and never reach the child or commit"
    );
    let counters = metrics.counters();
    let duplicates: Vec<_> = counters
        .iter()
        .filter(|(name, _, _)| name == "camel.idempotent.duplicates")
        .collect();
    assert_eq!(
        duplicates.len(),
        1,
        "the at-most-once skip must increment the duplicate counter once: {counters:?}"
    );
}

// ── Namespace composition (task 1.1) ────────────────────────────────

#[tokio::test]
async fn namespace_separates_two_routes_on_a_shared_repository() {
    let repo = Arc::new(MockRepo::new());
    let rt: Arc<dyn RuntimeObservability> = Arc::new(NoopRuntimeObservability);

    let counter_a = InvocationCounter::new();
    let child_a = ScriptedChild {
        outcome: PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        invoked: counter_a.clone(),
        gate: None,
    };
    let mut segment_a = IdempotentConsumerSegment::new(
        repo.clone(),
        header_message_id(),
        OutcomeSegment::new(Box::new(child_a)),
        false,
        false,
        OnMissingKey::Fail,
        Some("a".into()),
        rt.clone(),
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let counter_b = InvocationCounter::new();
    let child_b = ScriptedChild {
        outcome: PipelineOutcome::Completed(Exchange::new(Message::new(""))),
        invoked: counter_b.clone(),
        gate: None,
    };
    let mut segment_b = IdempotentConsumerSegment::new(
        repo.clone(),
        header_message_id(),
        OutcomeSegment::new(Box::new(child_b)),
        false,
        false,
        OnMissingKey::Fail,
        Some("b".into()),
        rt,
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let outcome_a = segment_a.run(exchange_with_id("k")).await;
    let outcome_b = segment_b.run(exchange_with_id("k")).await;

    assert!(
        matches!(outcome_a, PipelineOutcome::Completed(_)),
        "namespace 'a' must complete, got {outcome_a:?}"
    );
    assert!(
        matches!(outcome_b, PipelineOutcome::Completed(_)),
        "namespace 'b' must complete, got {outcome_b:?}"
    );
    assert_eq!(
        counter_a.count(),
        1,
        "namespace 'a' child must run exactly once"
    );
    assert_eq!(
        counter_b.count(),
        1,
        "namespace 'b' child must run exactly once"
    );
    assert!(
        repo.contains_key("a:k").await,
        "namespace 'a' must store the composed key"
    );
    assert!(
        repo.contains_key("b:k").await,
        "namespace 'b' must store the composed key"
    );
    assert!(
        !repo.contains_key("k").await,
        "the plain key must never reach the shared repository"
    );
    let ops = repo.keyed_ops().await;
    for expected in [
        ("contains", "a:k"),
        ("add", "a:k"),
        ("contains", "b:k"),
        ("add", "b:k"),
    ] {
        assert!(
            ops.iter()
                .any(|(op, key)| op == expected.0 && key == expected.1),
            "expected keyed op {expected:?} in {ops:?}"
        );
    }
}

#[tokio::test]
async fn absent_namespace_keeps_the_key_unchanged() {
    let repo = Arc::new(MockRepo::new());
    let (mut segment, _invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        false,
        false,
    );

    let outcome = segment.run(exchange_with_id("k")).await;

    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "no namespace must complete, got {outcome:?}"
    );
    assert!(
        repo.contains_key("k").await,
        "no namespace must store the plain key"
    );
    let ops = repo.keyed_ops().await;
    assert!(
        ops.iter().any(|(op, key)| op == "add" && key == "k"),
        "no namespace must add the plain key: {ops:?}"
    );
    assert!(
        !ops.iter().any(|(_, key)| key == "a:k"),
        "no namespace must never compose a prefixed key: {ops:?}"
    );
}

#[tokio::test]
async fn empty_key_is_still_missing_before_prefixing() {
    let repo = Arc::new(MockRepo::new());
    let rt: Arc<dyn RuntimeObservability> = Arc::new(NoopRuntimeObservability);
    let invoked = InvocationCounter::new();
    let child = ScriptedChild {
        outcome: PipelineOutcome::Completed(stub_exchange()),
        invoked: invoked.clone(),
        gate: None,
    };
    let mut segment = IdempotentConsumerSegment::new(
        repo.clone(),
        header_message_id(),
        OutcomeSegment::new(Box::new(child)),
        false,
        false,
        OnMissingKey::Fail,
        Some("a".into()),
        rt,
        DEFAULT_RESERVATION_TTL,
    )
    .expect("valid namespace");

    let mut exchange = Exchange::new(Message::new("empty-key"));
    exchange
        .input
        .set_header("messageId", Value::String("".into()));
    let outcome = segment.run(exchange).await;

    match &outcome {
        PipelineOutcome::Failed(e) => assert!(
            e.to_string().contains("idempotent_consumer"),
            "an empty key must fail through the missing-key policy, got: {e}"
        ),
        other => panic!("an empty key must fail before composition, got {other:?}"),
    }
    assert!(
        repo.keyed_ops().await.is_empty(),
        "the missing-key decision must happen before any repository operation"
    );
}

#[test]
fn namespace_validator_rejects_invalid_values() {
    let cases = [
        String::new(),
        " ".to_string(),
        "a:b".to_string(),
        "a".repeat(65),
        "a/b".to_string(),
    ];
    for case in cases {
        let err = validate_idempotent_namespace(&case)
            .expect_err("invalid namespace must be rejected")
            .to_string();
        assert!(
            err.contains("namespace"),
            "error must name the field for {case:?}: {err}"
        );
    }
}

#[test]
fn namespace_validator_accepts_boundary_values() {
    let cases = [
        "a".to_string(),
        "a".repeat(64),
        "a.b-c_d".to_string(),
        "A9._-".to_string(),
        "0-._".to_string(),
    ];
    for case in cases {
        assert!(
            validate_idempotent_namespace(&case).is_ok(),
            "valid namespace {case:?} must be accepted"
        );
    }
}

#[test]
fn constructor_backstop_rejects_invalid_namespace() {
    for invalid in ["a:b", "", " "] {
        let repo = Arc::new(MockRepo::new());
        let invoked = InvocationCounter::new();
        let child = ScriptedChild {
            outcome: PipelineOutcome::Completed(stub_exchange()),
            invoked,
            gate: None,
        };
        let err = match IdempotentConsumerSegment::new(
            repo,
            header_message_id(),
            OutcomeSegment::new(Box::new(child)),
            false,
            false,
            OnMissingKey::Fail,
            Some(invalid.to_string()),
            Arc::new(NoopRuntimeObservability),
            DEFAULT_RESERVATION_TTL,
        ) {
            Ok(_) => panic!("invalid namespace {invalid:?} must fail construction"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("namespace"),
            "constructor error must name the field for {invalid:?}: {err}"
        );
    }
}

#[tokio::test]
async fn mock_repo_fenced_ops_roundtrip() {
    let repo = MockRepo::new();
    let token_a = ReservationToken::new("token-a").expect("non-empty token");
    let token_b = ReservationToken::new("token-b").expect("non-empty token");
    let ttl = Duration::from_secs(60);

    assert_eq!(
        repo.claim("k", &token_a, ttl).await.expect("claim"),
        ClaimOutcome::Claimed
    );
    assert_eq!(
        repo.commit("k", &token_b).await.expect("commit"),
        CommitOutcome::LostLease
    );
    assert_eq!(
        repo.take_over("k", &token_a, &token_b, ttl)
            .await
            .expect("take_over"),
        TakeOverOutcome::TakenOver
    );
    assert_eq!(
        repo.release("k", &token_a).await.expect("release"),
        ReleaseOutcome::NotHeld
    );
    assert_eq!(
        repo.commit("k", &token_b).await.expect("commit"),
        CommitOutcome::Committed
    );
    assert!(
        repo.contains_key("k").await,
        "a committed key must read as present"
    );
}

#[tokio::test]
async fn mock_repo_ttl_recorded() {
    let repo = MockRepo::new();
    let token = ReservationToken::new("token-ttl").expect("non-empty token");
    let ttl = Duration::from_secs(30);

    assert_eq!(
        repo.claim("ttl-key", &token, ttl).await.expect("claim"),
        ClaimOutcome::Claimed
    );
    assert_eq!(
        repo.ttl_ops().await,
        vec![("claim".to_string(), "ttl-key".to_string(), ttl)],
        "the mock's op log must record the ttl each reservation op receives"
    );
}

// ── Reservation TTL parse (task 1.2) ─────────────────────────────────

#[test]
fn parse_reservation_ttl_default_bounds_and_errors() {
    assert_eq!(
        parse_reservation_ttl(None).expect("absent reservation_ttl uses the default"),
        DEFAULT_RESERVATION_TTL,
        "absent reservation_ttl must resolve to the documented default"
    );
    assert_eq!(
        parse_reservation_ttl(None).expect("absent reservation_ttl uses the default"),
        Duration::from_secs(300),
        "the default is 300 s"
    );
    assert_eq!(
        parse_reservation_ttl(Some("30s")).expect("30s is within bounds"),
        Duration::from_secs(30)
    );
    for invalid in ["abc", "0s", "25h"] {
        let err = parse_reservation_ttl(Some(invalid))
            .expect_err("an invalid reservation_ttl must be rejected");
        assert!(
            matches!(err, CamelError::Config(_)),
            "{invalid:?} must reject with CamelError::Config, got {err:?}"
        );
        assert!(
            err.to_string().contains("reservation_ttl"),
            "the error for {invalid:?} must name the field: {err}"
        );
    }
}

// ── Abandoned-token registry + drop guard (task 1.2) ─────────────────

#[test]
fn abandoned_registry_purges_expired_and_bounds_capacity() {
    // Settable clock: expiry is driven by moving the clock, never by sleeping.
    let clock = Arc::new(std::sync::Mutex::new(Instant::now()));
    let clock_handle = Arc::clone(&clock);
    let mut registry = AbandonedTokenRegistry::new(move || {
        *clock_handle.lock().expect("test clock lock poisoned")
    });
    let base = *clock.lock().expect("test clock lock poisoned");

    for index in 0..1100 {
        let token = ReservationToken::new(format!("overflow-{index}")).expect("non-empty token");
        registry.mark_abandoned(token, Duration::from_secs(1));
        assert!(
            registry.len() <= 1024,
            "the registry must stay within its 1024-entry bound (after index {index})"
        );
    }
    assert_eq!(
        registry.len(),
        1024,
        "overflow must evict earliest-deadline marks down to the bound"
    );

    // A longer-lived mark survives the eviction and stays observable.
    let fresh = ReservationToken::new("purge-me").expect("non-empty token");
    registry.mark_abandoned(fresh.clone(), Duration::from_secs(2));
    assert!(
        registry.is_abandoned(&fresh),
        "a live mark must report abandoned"
    );
    assert_eq!(
        registry.len(),
        1024,
        "the longer-deadline mark evicts one earliest-deadline peer"
    );

    // Advance past every deadline: the next access purges them all.
    *clock.lock().expect("test clock lock poisoned") = base + Duration::from_secs(3);
    assert!(
        !registry.is_abandoned(&fresh),
        "a purged (expired) mark must report not-abandoned: loud failure until expiry, never a skip"
    );
    assert_eq!(
        registry.len(),
        0,
        "expired marks must be purged on the next registry access"
    );
}

#[test]
fn abandon_guard_marks_current_token_on_drop() {
    let registry: Arc<std::sync::Mutex<AbandonedTokenRegistry>> = Arc::new(std::sync::Mutex::new(
        AbandonedTokenRegistry::new(Instant::now),
    ));
    let token1 = ReservationToken::new("token-1").expect("non-empty token");
    let token2 = ReservationToken::new("token-2").expect("non-empty token");
    let ttl = Duration::from_secs(60);

    // token1's own abandonment is arranged explicitly: the retarget must not
    // be what marks it.
    registry
        .lock()
        .expect("registry lock poisoned")
        .mark_abandoned(token1.clone(), ttl);

    let mut guard = AbandonGuard::arm(Arc::clone(&registry), token1.clone(), ttl);
    guard.retarget(token2.clone(), ttl);
    {
        let mut live = registry.lock().expect("registry lock poisoned");
        assert!(
            !live.is_abandoned(&token2),
            "retarget must not mark the new token"
        );
        assert_eq!(
            live.len(),
            1,
            "retarget must not add a mark; only the arranged token1 mark exists"
        );
        assert!(
            live.is_abandoned(&token1),
            "the arranged token1 mark must remain untouched by the retarget"
        );
    }

    drop(guard);
    let mut after_drop = registry.lock().expect("registry lock poisoned");
    assert!(
        after_drop.is_abandoned(&token2),
        "Drop must mark the CURRENT (retargeted) token abandoned"
    );
    assert_eq!(
        after_drop.len(),
        2,
        "Drop must add exactly the current token's mark"
    );
    drop(after_drop);

    let token3 = ReservationToken::new("token-3").expect("non-empty token");
    let disarmed = AbandonGuard::arm(Arc::clone(&registry), token3.clone(), ttl);
    disarmed.disarm();
    assert!(
        !registry
            .lock()
            .expect("registry lock poisoned")
            .is_abandoned(&token3),
        "disarm must consume the guard without marking its token"
    );
}

// ── Red probes: ADR-0105 eager claim/commit windows (mission 708) ────
//
// Each probe drives only the segment (never `claim`/`commit` directly) and
// asserts what the claim/commit lifecycle must make true. Against the
// add/remove tree this mission replaces they are RED; the rewrite turns them
// green without touching their assertions. Interleaving is driven by gate
// handshakes + `tokio::spawn`/`abort`, never by sleeping.

/// A delivery dropped while parked inside the child must not consume the key:
/// the claim was never committed, so the next delivery re-runs the child.
#[tokio::test]
async fn eager_delivery_dropped_during_child_recovers_on_next_delivery() {
    const KEY: &str = "eager-drop-during-child";
    let repo = Arc::new(MockRepo::new());
    let child_gate = ChildGate::new();
    let (base, invoked) = build_segment_with_child_gate(
        Arc::clone(&repo),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        Arc::clone(&child_gate),
    );
    let mut child_handle = child_gate.arm_child_gate();

    let mut first = base.clone();
    let task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });
    child_handle
        .child_entered()
        .await
        .expect("the delivery must reach the child sub-pipeline");
    task.abort();
    let joined = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("aborted delivery task must finish");
    assert!(
        matches!(&joined, Err(e) if e.is_cancelled()),
        "the delivery join must report cancellation, got {joined:?}"
    );
    child_handle.release_child();

    let mut second = base.clone();
    let second_outcome =
        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
            .await
            .expect("the follow-up delivery must not block");
    let ex = match second_outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => {
            panic!("the follow-up delivery must complete after re-running the child, got {other:?}")
        }
    };
    assert_eq!(
        invoked.count(),
        2,
        "the follow-up delivery must re-run the child after the dropped delivery"
    );
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        None,
        "a delivery that ran the child must never carry the duplicate property"
    );
}

/// The true reservation window: an abandoned claim is never read as
/// processed, so `contains` stays false until the child's outcome commits.
#[tokio::test]
async fn eager_true_reservation_window_never_reads_as_processed() {
    const KEY: &str = "eager-true-reservation-window";
    let repo = Arc::new(MockRepo::new());
    let child_gate = ChildGate::new();
    let (base, invoked) = build_segment_with_child_gate(
        Arc::clone(&repo),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        Arc::clone(&child_gate),
    );
    let mut child_handle = child_gate.arm_child_gate();

    let mut first = base.clone();
    let task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });
    child_handle
        .child_entered()
        .await
        .expect("the delivery must reach the child sub-pipeline");
    task.abort();
    let joined = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("aborted delivery task must finish");
    assert!(
        matches!(&joined, Err(e) if e.is_cancelled()),
        "the delivery join must report cancellation, got {joined:?}"
    );
    child_handle.release_child();

    assert!(
        !repo.contains_key(KEY).await,
        "an abandoned claim must never read as processed while the child is unresolved"
    );

    let mut second = base.clone();
    let second_outcome =
        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
            .await
            .expect("the follow-up delivery must not block");
    let ex = match second_outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => {
            panic!("the follow-up delivery must complete after re-running the child, got {other:?}")
        }
    };
    assert_eq!(
        invoked.count(),
        2,
        "the follow-up delivery must re-run the child after the abandoned claim"
    );
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        None,
        "a delivery that ran the child must never carry the duplicate property"
    );
}

/// A delivery dropped inside the reservation call must not wedge the key: the
/// detached write lands, and the next delivery heals through the takeover
/// path instead of silently skipping.
#[tokio::test]
async fn drop_during_reservation_call_does_not_wedge() {
    const KEY: &str = "drop-during-reservation";
    let repo = Arc::new(MockRepo::new());
    let mut reservation_gate = repo.arm_reservation_gate();
    let (base, invoked) = build_segment(
        Arc::clone(&repo),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
    );

    let mut first = base.clone();
    let task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });
    reservation_gate
        .entered()
        .await
        .expect("the delivery must enter the reservation operation");
    task.abort();
    let joined = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("aborted delivery task must finish");
    assert!(
        matches!(&joined, Err(e) if e.is_cancelled()),
        "the delivery join must report cancellation, got {joined:?}"
    );
    reservation_gate.release();
    reservation_gate
        .settled()
        .await
        .expect("the detached reservation write must land");

    let mut second = base.clone();
    let second_outcome =
        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
            .await
            .expect("the follow-up delivery must not block");
    let ex = match second_outcome {
        PipelineOutcome::Completed(ex) => ex,
        PipelineOutcome::Failed(e) => panic!(
            "the follow-up delivery must not fail with a reservation-held or recovery error, got: {e}"
        ),
        other => {
            panic!("the follow-up delivery must complete after re-running the child, got {other:?}")
        }
    };
    assert_eq!(
        invoked.count(),
        1,
        "the follow-up delivery must run the child exactly once after the detached reservation landed"
    );
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        None,
        "a delivery that ran the child must never carry the duplicate property"
    );
}

/// A claim whose write lands but whose response is lost fails loudly and
/// never skips: the retry reports the live claim, and expiry heals it.
#[tokio::test]
async fn claim_lost_response_fails_loudly_and_never_skips() {
    const KEY: &str = "claim-lost-response";
    let repo = Arc::new(MockRepo::new());
    repo.fail_claim_lost_response();
    let (mut segment, invoked) = build_segment(
        Arc::clone(&repo),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
    );

    let first_outcome =
        tokio::time::timeout(Duration::from_secs(5), segment.run(exchange_with_id(KEY)))
            .await
            .expect("the first delivery must not block");
    match first_outcome {
        PipelineOutcome::Failed(_) => {}
        other => panic!(
            "the first delivery must fail when the claim write lands without a response, got {other:?}"
        ),
    }
    assert_eq!(
        invoked.count(),
        0,
        "the child must not run when the claim call fails"
    );

    let second_outcome =
        tokio::time::timeout(Duration::from_secs(5), segment.run(exchange_with_id(KEY)))
            .await
            .expect("the retry must not block");
    match second_outcome {
        PipelineOutcome::Failed(e) => assert!(
            e.to_string().contains("live reservation claim"),
            "the retry must name the reservation-held reason, got: {e}"
        ),
        PipelineOutcome::Completed(ex) => panic!(
            "the retry must never skip as a duplicate (duplicate property: {:?})",
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE)
        ),
        other => panic!("the retry must fail loudly, got {other:?}"),
    }
    assert_eq!(
        invoked.count(),
        0,
        "the child must never run while the landed claim is live"
    );

    repo.expire_claim(KEY).await;

    let third_outcome =
        tokio::time::timeout(Duration::from_secs(5), segment.run(exchange_with_id(KEY)))
            .await
            .expect("the delivery after expiry must not block");
    let ex = match third_outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => panic!("the delivery after expiry must run the child and complete, got {other:?}"),
    };
    assert_eq!(
        invoked.count(),
        1,
        "the delivery after expiry must run the child exactly once"
    );
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        None,
        "the healed delivery must never carry the duplicate property"
    );
}

/// A failed release leaves a live claim; a restarted process must fail loudly
/// (never skip) until the claim expires, then re-run the child.
#[tokio::test]
async fn failed_release_then_restart_does_not_skip() {
    const KEY: &str = "failed-release-restart";
    let repo = Arc::new(MockRepo::failing_remove_once());
    repo.failing_release_once();
    let (mut first, first_invoked) = build_segment(
        Arc::clone(&repo),
        PipelineOutcome::Failed(CamelError::Io("redis down".into())),
        true,
        true,
    );

    let first_outcome =
        tokio::time::timeout(Duration::from_secs(5), first.run(exchange_with_id(KEY)))
            .await
            .expect("the first delivery must not block");
    match &first_outcome {
        PipelineOutcome::Failed(CamelError::Io(msg)) => assert!(
            msg.contains("redis down"),
            "the child's Io error must survive the failed release verbatim, got: {msg}"
        ),
        other => panic!("the first delivery must fail with the child's Io error, got {other:?}"),
    }
    assert_eq!(
        first_invoked.count(),
        1,
        "the first delivery must run the child"
    );

    // Restart: the new segment shares only the repository, not the in-process
    // abandonment registry.
    let (mut restarted, restarted_invoked) = build_segment(
        Arc::clone(&repo),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        true,
    );

    let second_outcome =
        tokio::time::timeout(Duration::from_secs(5), restarted.run(exchange_with_id(KEY)))
            .await
            .expect("the restarted delivery must not block");
    match second_outcome {
        PipelineOutcome::Failed(e) => assert!(
            e.to_string().contains("live reservation claim"),
            "the restarted delivery must name the reservation-held reason, got: {e}"
        ),
        PipelineOutcome::Completed(ex) => panic!(
            "the restarted delivery must never skip as a duplicate (duplicate property: {:?})",
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE)
        ),
        other => panic!("the restarted delivery must fail loudly, got {other:?}"),
    }
    assert_eq!(
        restarted_invoked.count(),
        0,
        "the restarted delivery must not run the child while the claim is held"
    );

    repo.expire_claim(KEY).await;

    let third_outcome =
        tokio::time::timeout(Duration::from_secs(5), restarted.run(exchange_with_id(KEY)))
            .await
            .expect("the delivery after expiry must not block");
    let ex = match third_outcome {
        PipelineOutcome::Completed(ex) => ex,
        other => panic!("the delivery after expiry must run the child and complete, got {other:?}"),
    };
    assert_eq!(
        restarted_invoked.count(),
        1,
        "the delivery after expiry must run the child exactly once"
    );
    assert_eq!(
        ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
        None,
        "the healed delivery must never carry the duplicate property"
    );
}

// ── Claim/commit lifecycle pins (ADR-0105 mission 2) ────────────────

/// A completed child on the eager path produces exactly `claim` then
/// `commit`: no `contains` read and no unconditional `add`.
#[tokio::test]
async fn eager_claim_commit_ordering_pins_op_log() {
    const KEY: &str = "claim-commit-order";
    let repo = Arc::new(MockRepo::new());
    let (mut segment, invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
    );

    let outcome = segment.run(exchange_with_id(KEY)).await;

    match &outcome {
        PipelineOutcome::Completed(ex) => assert_eq!(
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
            None,
            "a delivery that ran the child must never carry the duplicate property"
        ),
        other => panic!("expected Completed for a committed child, got {other:?}"),
    }
    assert_eq!(invoked.count(), 1, "the child must run exactly once");
    assert_eq!(
        repo.ops().await,
        vec!["claim", "commit"],
        "the eager path must claim before the child and commit after it"
    );
    let keyed = repo.keyed_ops().await;
    assert!(
        !keyed
            .iter()
            .any(|(op, _)| *op == "contains" || *op == "add"),
        "no contains and no add may appear on the eager path: {keyed:?}"
    );
    assert!(
        repo.contains_key(KEY).await,
        "commit must leave the key committed"
    );
}

/// A failed release preserves the child error, logs both errors, and marks
/// the claim abandoned so the next delivery heals through takeover.
#[tokio::test]
async fn failed_release_preserves_child_error_and_marks_claim() {
    const KEY: &str = "failed-release-pin";
    let repo = Arc::new(MockRepo::new());
    repo.failing_release_once();
    let registry = shared_abandon_registry();
    let (mut first, first_invoked) = build_segment_with_registry(
        repo.clone(),
        PipelineOutcome::Failed(CamelError::Io("redis down".into())),
        true,
        true,
        DEFAULT_RESERVATION_TTL,
        Arc::clone(&registry),
    );

    let (sink, guard) = capture_events();
    let outcome = first.run(exchange_with_id(KEY)).await;
    let errors: Vec<CapturedEvent> = captured_events(&sink)
        .into_iter()
        .filter(CapturedEvent::is_error)
        .collect();
    drop(guard);

    match &outcome {
        PipelineOutcome::Failed(CamelError::Io(msg)) => assert!(
            msg.contains("redis down"),
            "the child's Io error must survive the failed release verbatim, got: {msg}"
        ),
        other => panic!("expected Failed(CamelError::Io), got {other:?}"),
    }
    assert_eq!(
        first_invoked.count(),
        1,
        "the first delivery must run the child"
    );
    assert_eq!(
        errors.len(),
        1,
        "a failed release must emit exactly one ERROR log: {:?}",
        errors.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    let message = &errors[0].message;
    assert!(
        message.contains("child_error") && message.contains("redis down"),
        "the ERROR log must carry the child error, got: {message:?}"
    );
    assert!(
        message.contains("release_error") && message.contains("synthetic release failure"),
        "the ERROR log must carry the release error, got: {message:?}"
    );

    let (mut recovery, recovery_invoked) = build_segment_with_registry(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        true,
        DEFAULT_RESERVATION_TTL,
        registry,
    );
    let recovery_outcome = recovery.run(exchange_with_id(KEY)).await;
    assert!(
        matches!(recovery_outcome, PipelineOutcome::Completed(_)),
        "the successor must complete after taking over the abandoned claim, got {recovery_outcome:?}"
    );
    assert_eq!(
        recovery_invoked.count(),
        1,
        "the successor must run the child exactly once via takeover"
    );
    assert!(
        repo.keyed_ops()
            .await
            .iter()
            .any(|(op, key)| op == "take_over" && key == KEY),
        "the successor must heal through a fenced take_over"
    );
}

/// A delivery racing a live claim fails loudly, never skips as a duplicate,
/// and the winner proceeds to commit.
#[tokio::test]
async fn raced_delivery_against_live_claim_fails_loudly() {
    const KEY: &str = "raced-live-claim";
    let repo = Arc::new(MockRepo::new());
    let child_gate = ChildGate::new();
    let (base, invoked) = build_segment_with_child_gate(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        Arc::clone(&child_gate),
    );
    let mut child_handle = child_gate.arm_child_gate();

    // A: claims the key and parks inside the child.
    let mut first = base.clone();
    let first_task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });
    child_handle
        .child_entered()
        .await
        .expect("the first delivery must reach the child sub-pipeline");

    // B: same key while A's claim is live.
    let mut racer = base.clone();
    let racer_outcome =
        tokio::time::timeout(Duration::from_secs(5), racer.run(exchange_with_id(KEY)))
            .await
            .expect("the raced delivery must not block");
    let ops_at_racer_return = repo.ops().await;

    match &racer_outcome {
        PipelineOutcome::Failed(e) => assert!(
            e.to_string().contains("live reservation claim"),
            "the raced delivery must name the reservation-held reason, got: {e}"
        ),
        PipelineOutcome::Completed(ex) => panic!(
            "the raced delivery must never skip as a duplicate (duplicate property: {:?})",
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE)
        ),
        other => panic!("the raced delivery must fail loudly, got {other:?}"),
    }
    assert_eq!(
        ops_at_racer_return,
        vec!["claim", "claim"],
        "the raced delivery must perform only its own claim, no add/commit"
    );
    assert_eq!(
        invoked.count(),
        1,
        "the raced delivery must not run the child"
    );

    // Release the winner: it runs and commits.
    child_handle.release_child();
    let first_outcome = tokio::time::timeout(Duration::from_secs(5), first_task)
        .await
        .expect("the winner must complete once released")
        .expect("the winner task must not panic");
    match &first_outcome {
        PipelineOutcome::Completed(ex) => assert_eq!(
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
            None,
            "the winner must not be a duplicate"
        ),
        other => panic!("the winner must complete, got {other:?}"),
    }
    assert_eq!(
        invoked.count(),
        1,
        "the winner must run the child exactly once"
    );
    assert_eq!(
        repo.ops().await,
        vec!["claim", "claim", "commit"],
        "the winner must commit after the child"
    );
}

/// The composed namespace key reaches `claim` and `take_over`, and the
/// configured TTL reaches both reservation operations.
#[tokio::test]
async fn claim_and_takeover_use_the_composed_key() {
    const KEY: &str = "k";
    const TTL: Duration = Duration::from_secs(30);
    let repo = Arc::new(MockRepo::new());
    repo.failing_release_once();
    let registry = shared_abandon_registry();

    let (mut first, first_invoked) = build_segment_namespaced_with_registry(
        repo.clone(),
        PipelineOutcome::Failed(CamelError::Io("redis down".into())),
        true,
        true,
        TTL,
        "a",
        Arc::clone(&registry),
    );
    let first_outcome = first.run(exchange_with_id(KEY)).await;
    assert!(
        matches!(first_outcome, PipelineOutcome::Failed(_)),
        "the failed release must fail the delivery, got {first_outcome:?}"
    );
    assert_eq!(
        first_invoked.count(),
        1,
        "the first delivery must run the child"
    );

    let (mut recovery, recovery_invoked) = build_segment_namespaced_with_registry(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        true,
        TTL,
        "a",
        registry,
    );
    let recovery_outcome = recovery.run(exchange_with_id(KEY)).await;
    assert!(
        matches!(recovery_outcome, PipelineOutcome::Completed(_)),
        "the successor must complete through the composed-key takeover, got {recovery_outcome:?}"
    );
    assert_eq!(
        recovery_invoked.count(),
        1,
        "the successor must run the child exactly once"
    );

    let keyed = repo.keyed_ops().await;
    assert!(
        keyed
            .iter()
            .any(|(op, key)| op == "take_over" && key == "a:k"),
        "take_over must receive the composed key: {keyed:?}"
    );
    assert!(
        !keyed.iter().any(|(_, key)| key == "k"),
        "the plain key must never reach the repository: {keyed:?}"
    );

    let ttl_ops = repo.ttl_ops().await;
    assert!(
        ttl_ops
            .iter()
            .any(|(op, key, ttl)| op == "claim" && key == "a:k" && *ttl == TTL),
        "claim must carry the configured ttl: {ttl_ops:?}"
    );
    assert!(
        ttl_ops
            .iter()
            .any(|(op, key, ttl)| op == "take_over" && key == "a:k" && *ttl == TTL),
        "take_over must carry the configured ttl: {ttl_ops:?}"
    );
}

/// An absent `reservation_ttl` reaches the claim as the documented default.
#[tokio::test]
async fn ttl_reaches_claim_default() {
    let repo = Arc::new(MockRepo::new());
    let (mut segment, _invoked) = build_segment(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
    );

    let outcome = segment.run(exchange_with_id("ttl-default")).await;

    assert!(matches!(outcome, PipelineOutcome::Completed(_)));
    assert_eq!(
        repo.ttl_ops().await,
        vec![(
            "claim".to_string(),
            "ttl-default".to_string(),
            DEFAULT_RESERVATION_TTL
        )],
        "the claim must carry the default reservation ttl"
    );
    assert_eq!(DEFAULT_RESERVATION_TTL, Duration::from_secs(300));
}

/// A configured `reservation_ttl` reaches the claim verbatim.
#[tokio::test]
async fn ttl_reaches_claim_configured() {
    let repo = Arc::new(MockRepo::new());
    let ttl = Duration::from_secs(30);
    let (mut segment, _invoked) = build_segment_with_ttl(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        ttl,
    );

    let outcome = segment.run(exchange_with_id("ttl-configured")).await;

    assert!(matches!(outcome, PipelineOutcome::Completed(_)));
    assert_eq!(
        repo.ttl_ops().await,
        vec![("claim".to_string(), "ttl-configured".to_string(), ttl)],
        "the claim must carry the configured reservation ttl"
    );
}

/// A lost lease at commit keeps the child outcome (the child ran), logs an
/// error, and increments the lost-lease counter with the repository label.
#[tokio::test]
async fn lost_lease_at_commit_keeps_outcome_and_counter() {
    let repo = Arc::new(MockRepo::new());
    repo.fail_commit_lost_lease();
    let (rt, metrics) = recording_rt();
    let (mut segment, invoked) = build_segment_with_rt(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        rt,
    );

    let (sink, guard) = capture_events();
    let outcome = segment.run(exchange_with_id("lost-lease")).await;
    let errors: Vec<CapturedEvent> = captured_events(&sink)
        .into_iter()
        .filter(CapturedEvent::is_error)
        .collect();
    drop(guard);

    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "the child ran, so a lost lease must keep the Completed outcome, got {outcome:?}"
    );
    assert_eq!(invoked.count(), 1, "the child must run once");
    assert_eq!(
        errors.len(),
        1,
        "a lost lease must emit exactly one ERROR log: {:?}",
        errors.iter().map(|e| &e.message).collect::<Vec<_>>()
    );
    assert!(
        errors[0].message.contains("lost the lease"),
        "the ERROR log must record the lost lease, got: {:?}",
        errors[0].message
    );

    let counters = metrics.counters();
    let lost: Vec<_> = counters
        .iter()
        .filter(|(name, _, _)| name == "camel.idempotent.commit_lost_leases")
        .collect();
    assert_eq!(
        lost.len(),
        1,
        "the lost-lease counter must be recorded exactly once: {counters:?}"
    );
    assert_eq!(lost[0].1, 1.0_f64);
    assert!(
        lost[0]
            .2
            .contains(&("repository".to_string(), "mock".to_string())),
        "the lost-lease counter must carry the repository label: {:?}",
        lost[0]
    );
}

/// A delivery dropped inside the gated `take_over` marks the retargeted
/// `token2` abandoned: the detached takeover lands and the next delivery
/// recognizes the mark and heals.
#[tokio::test]
async fn drop_during_take_over_heals_via_retargeted_token() {
    const KEY: &str = "drop-during-takeover";
    let repo = Arc::new(MockRepo::new());
    let registry = shared_abandon_registry();
    let child_gate = ChildGate::new();
    let (base, _base_invoked) = build_segment_with_child_gate_and_registry(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        Arc::clone(&child_gate),
        Arc::clone(&registry),
    );
    let mut child_handle = child_gate.arm_child_gate();

    // A: claims token1, parks in the child, then is dropped -> token1 marked.
    let mut first = base.clone();
    let first_task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });
    child_handle
        .child_entered()
        .await
        .expect("the first delivery must reach the child sub-pipeline");
    first_task.abort();
    let joined = tokio::time::timeout(Duration::from_secs(5), first_task)
        .await
        .expect("aborted delivery task must finish");
    assert!(
        matches!(&joined, Err(e) if e.is_cancelled()),
        "the delivery join must report cancellation, got {joined:?}"
    );
    child_handle.release_child();

    // B: takes over token1 and is aborted inside the gated take_over, which
    // lands token2 detached. The retarget must have marked token2.
    let mut takeover_gate = repo.arm_take_over_gate();
    let mut second = base.clone();
    let second_task = tokio::spawn(async move { second.run(exchange_with_id(KEY)).await });
    takeover_gate
        .entered()
        .await
        .expect("the second delivery must enter take_over");
    second_task.abort();
    let joined = tokio::time::timeout(Duration::from_secs(5), second_task)
        .await
        .expect("aborted takeover delivery must finish");
    assert!(
        matches!(&joined, Err(e) if e.is_cancelled()),
        "the takeover join must report cancellation, got {joined:?}"
    );
    takeover_gate.release();
    takeover_gate
        .settled()
        .await
        .expect("the detached takeover write must land");

    // C: token2 is marked abandoned -> fence over it and run the child once.
    let (mut third, third_invoked) = build_segment_with_registry(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        DEFAULT_RESERVATION_TTL,
        registry,
    );
    let third_outcome =
        tokio::time::timeout(Duration::from_secs(5), third.run(exchange_with_id(KEY)))
            .await
            .expect("the healing delivery must not block");
    match &third_outcome {
        PipelineOutcome::Completed(ex) => assert_eq!(
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE),
            None,
            "the healing delivery must never carry the duplicate property"
        ),
        other => {
            panic!("the healing delivery must complete after re-running the child, got {other:?}")
        }
    }
    assert_eq!(
        third_invoked.count(),
        1,
        "the healing delivery must run the child exactly once"
    );
    let take_overs = repo
        .keyed_ops()
        .await
        .iter()
        .filter(|(op, _)| op == "take_over")
        .count();
    assert_eq!(
        take_overs, 2,
        "both takeovers must be attempted: the aborted token1->token2 and the healed token2->token4"
    );
    assert!(
        repo.contains_key(KEY).await,
        "the healing delivery must commit"
    );
}

/// A purged abandoned mark degrades to the loud reservation-held failure,
/// never a silent skip (the bounded registry may lose a mark on overflow or
/// expiry).
#[tokio::test]
async fn registry_bound_respected_under_load() {
    const KEY: &str = "purged-mark";
    let repo = Arc::new(MockRepo::new());
    let clock = Arc::new(std::sync::Mutex::new(Instant::now()));
    let clock_for_registry = Arc::clone(&clock);
    let registry: SharedAbandonRegistry =
        Arc::new(std::sync::Mutex::new(AbandonedTokenRegistry::new(
            move || *clock_for_registry.lock().expect("test clock lock poisoned"),
        )));
    let base_instant = *clock.lock().expect("test clock lock poisoned");
    let child_gate = ChildGate::new();
    let (base, _base_invoked) = build_segment_with_child_gate_and_registry(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        Arc::clone(&child_gate),
        Arc::clone(&registry),
    );
    let mut child_handle = child_gate.arm_child_gate();

    // Claim token1, park in the child, drop -> token1 marked abandoned.
    let mut first = base.clone();
    let first_task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });
    child_handle
        .child_entered()
        .await
        .expect("the first delivery must reach the child sub-pipeline");
    first_task.abort();
    let joined = tokio::time::timeout(Duration::from_secs(5), first_task)
        .await
        .expect("aborted delivery task must finish");
    assert!(
        matches!(&joined, Err(e) if e.is_cancelled()),
        "the delivery join must report cancellation, got {joined:?}"
    );
    child_handle.release_child();

    // Advance past the mark's deadline: the next registry access purges it.
    *clock.lock().expect("test clock lock poisoned") =
        base_instant + DEFAULT_RESERVATION_TTL + Duration::from_secs(1);

    let (mut second, second_invoked) = build_segment_with_registry(
        repo.clone(),
        PipelineOutcome::Completed(stub_exchange()),
        true,
        false,
        DEFAULT_RESERVATION_TTL,
        registry,
    );
    let second_outcome =
        tokio::time::timeout(Duration::from_secs(5), second.run(exchange_with_id(KEY)))
            .await
            .expect("the delivery must not block");
    match &second_outcome {
        PipelineOutcome::Failed(e) => assert!(
            e.to_string().contains("live reservation claim"),
            "a purged mark must fail loudly with the reservation-held reason, got: {e}"
        ),
        PipelineOutcome::Completed(ex) => panic!(
            "a purged mark must never skip as a duplicate (duplicate property: {:?})",
            ex.property(CAMEL_IDEMPOTENT_DUPLICATE)
        ),
        other => panic!("a purged mark must fail loudly, got {other:?}"),
    }
    assert_eq!(
        second_invoked.count(),
        0,
        "a purged mark must not run the child"
    );
}
