//! Both-mode contract suite for the parallel EIPs (`split`, `multicast`,
//! `recipient_list`).
//!
//! The host selects the branch mode with
//! `camel_api::branch_concurrency::scope`; the EIPs never infer it from the
//! ambient runtime. Every contract test loops over both modes unless its
//! name/comment says otherwise. Ordering, saturation and cancellation proofs
//! use bounded gates/rendezvous (no sleeps, no tuned yield counts).

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;

use camel_api::AggregationStrategy;
use camel_api::Body;
use camel_api::BoxProcessor;
use camel_api::BoxProcessorExt;
use camel_api::CamelError;
use camel_api::EndpointResolver;
use camel_api::Exchange;
use camel_api::Message;
use camel_api::MulticastStrategy;
use camel_api::OutcomePipeline;
use camel_api::OutcomeSegment;
use camel_api::PipelineOutcome;
use camel_api::RecipientSource;
use camel_api::SplitSource;
use camel_api::Value;
use camel_api::branch_concurrency;
use camel_api::branch_concurrency::BranchConcurrency;
use camel_api::recipient_list::RecipientListConfig;
use camel_api::split_body_lines;
use camel_processor::MulticastSegment;
use camel_processor::RecipientListService;
use camel_processor::SplitSegment;
use futures::executor::block_on as futures_block_on;
use tower::Service;
use tower::ServiceExt;

const TURN_LIMIT: usize = 128;

/// Both execution modes must satisfy the same contract. The host selects the
/// mode explicitly; `Cooperative` is driven with no Tokio runtime, `Tasks`
/// inside one.
#[derive(Clone, Copy, Debug)]
enum Mode {
    Cooperative,
    Tasks,
}

const MODES: [Mode; 2] = [Mode::Cooperative, Mode::Tasks];

impl Mode {
    fn selected(self) -> BranchConcurrency {
        match self {
            Mode::Cooperative => BranchConcurrency::Cooperative,
            Mode::Tasks => BranchConcurrency::Tasks,
        }
    }
}

tokio::task_local! {
    /// Stands in for the cancel token / block session: task-local state a
    /// branch only sees when it runs on the caller's task.
    static MARK: u32;
}

fn block_on<F: Future>(mode: Mode, fut: F) -> F::Output {
    let fut = branch_concurrency::scope(mode.selected(), fut);
    match mode {
        Mode::Cooperative => futures_block_on(fut),
        Mode::Tasks => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
            .block_on(fut),
    }
}

/// Yield to the scheduler once. In `Tasks` mode this lets spawned tasks run;
/// in `Cooperative` mode it hands control back to the futures executor.
async fn turn(mode: Mode) {
    match mode {
        Mode::Tasks => tokio::task::yield_now().await,
        Mode::Cooperative => YieldFor(1).await,
    }
}

async fn wait_until(mode: Mode, max_turns: usize, cond: impl Fn() -> bool) {
    for _ in 0..max_turns {
        if cond() {
            return;
        }
        turn(mode).await;
    }
    assert!(cond(), "condition not reached within {max_turns} turns");
}

/// Yields to the scheduler `n` times.
struct YieldFor(u32);

impl Future for YieldFor {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 == 0 {
            Poll::Ready(())
        } else {
            self.0 -= 1;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// Bounded gate: `Ready(true)` once `check` holds, otherwise self-wakes up to
/// `budget` polls, then `Ready(false)`. No sleeps and no deadlock.
struct Gate {
    polls: usize,
    budget: usize,
    check: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Gate {
    fn wait(budget: usize, check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            polls: 0,
            budget,
            check: Arc::new(check),
        }
    }
}

impl Future for Gate {
    type Output = bool;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<bool> {
        if (self.check)() {
            return Poll::Ready(true);
        }
        if self.polls >= self.budget {
            return Poll::Ready(false);
        }
        self.polls += 1;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

type BodyFuture = Pin<Box<dyn Future<Output = PipelineOutcome> + Send>>;
type BodyAction = Arc<dyn Fn(Exchange, Gauge) -> BodyFuture + Send + Sync>;

fn boxed_body<F>(fut: F) -> BodyFuture
where
    F: Future<Output = PipelineOutcome> + Send + 'static,
{
    Box::pin(fut)
}

/// Per-branch gauge: in-flight max tracker, started counter, marks and modes.
#[derive(Clone, Default)]
struct Gauge {
    in_flight: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    started: Arc<AtomicUsize>,
    marks: Arc<Mutex<Vec<Option<u32>>>>,
    modes: Arc<Mutex<Vec<BranchConcurrency>>>,
}

struct FlightGuard {
    in_flight: Arc<AtomicUsize>,
    ordinal: usize,
}

impl FlightGuard {
    fn ordinal(&self) -> usize {
        self.ordinal
    }
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Gauge {
    fn enter(&self) -> FlightGuard {
        let ordinal = self.started.fetch_add(1, Ordering::SeqCst) + 1;
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight.fetch_max(now, Ordering::SeqCst);
        self.marks
            .lock()
            .expect("marks lock")
            .push(MARK.try_with(|m| *m).ok());
        self.modes
            .lock()
            .expect("modes lock")
            .push(branch_concurrency::current());
        FlightGuard {
            in_flight: Arc::clone(&self.in_flight),
            ordinal,
        }
    }

    fn started(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }

    fn max_in_flight(&self) -> usize {
        self.max_in_flight.load(Ordering::SeqCst)
    }

    fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }

    fn marks(&self) -> Vec<Option<u32>> {
        self.marks.lock().expect("marks lock").clone()
    }

    fn modes(&self) -> Vec<BranchConcurrency> {
        self.modes.lock().expect("modes lock").clone()
    }
}

/// In-poll exclusivity probe: each branch body's poll window holds the shared
/// `active` flag; a re-entrant/simultaneous poll increments `violations`
/// instead of panicking. Asserted outside the EIP.
#[derive(Default)]
struct ExclusivityProbe {
    active: AtomicBool,
    violations: AtomicUsize,
    entries: AtomicUsize,
}

impl ExclusivityProbe {
    fn enter(&self) -> bool {
        if self
            .active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.entries.fetch_add(1, Ordering::SeqCst);
            true
        } else {
            self.violations.fetch_add(1, Ordering::SeqCst);
            false
        }
    }

    fn exit(&self) {
        self.active.store(false, Ordering::SeqCst);
    }

    fn violations(&self) -> usize {
        self.violations.load(Ordering::SeqCst)
    }

    fn entries(&self) -> usize {
        self.entries.load(Ordering::SeqCst)
    }
}

/// Wraps one future's poll calls with the shared exclusivity probe.
struct ExclusiveFuture<T> {
    inner: Pin<Box<dyn Future<Output = T> + Send>>,
    probe: Arc<ExclusivityProbe>,
}

impl<T> ExclusiveFuture<T> {
    fn new(inner: Pin<Box<dyn Future<Output = T> + Send>>, probe: Arc<ExclusivityProbe>) -> Self {
        Self { inner, probe }
    }
}

impl<T> Future for ExclusiveFuture<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let this = self.as_mut().get_mut();
        let acquired = this.probe.enter();
        let out = this.inner.as_mut().poll(cx);
        if acquired {
            this.probe.exit();
        }
        out
    }
}

/// Probe pipeline for `split`/`multicast`: runs the configured action on each
/// branch and optionally wraps every poll with an exclusivity probe.
#[derive(Clone)]
struct Probe {
    gauge: Gauge,
    action: BodyAction,
    exclusivity: Option<Arc<ExclusivityProbe>>,
}

impl Probe {
    fn new<F>(action: F) -> Self
    where
        F: Fn(Exchange, Gauge) -> BodyFuture + Send + Sync + 'static,
    {
        Self {
            gauge: Gauge::default(),
            action: Arc::new(action),
            exclusivity: None,
        }
    }

    fn shared(gauge: Gauge, action: BodyAction) -> Self {
        Self {
            gauge,
            action,
            exclusivity: None,
        }
    }

    fn with_exclusivity(mut self, exclusivity: Arc<ExclusivityProbe>) -> Self {
        self.exclusivity = Some(exclusivity);
        self
    }

    fn gauge(&self) -> Gauge {
        self.gauge.clone()
    }
}

impl OutcomePipeline for Probe {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        let action = Arc::clone(&self.action);
        let gauge = self.gauge.clone();
        let exclusivity = self.exclusivity.clone();
        Box::pin(async move {
            let inner: BodyFuture = boxed_body(async move { action(exchange, gauge).await });
            match exclusivity {
                Some(probe) => ExclusiveFuture::new(inner, probe).await,
                None => inner.await,
            }
        })
    }
}

fn split(probe: Probe, parallel_limit: Option<usize>, stop_on_exception: bool) -> SplitSegment {
    SplitSegment {
        splitter: SplitSource::Sync(split_body_lines()),
        body: OutcomeSegment::new(Box::new(probe)),
        parallel: true,
        parallel_limit,
        stop_on_exception,
        max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
        aggregation: AggregationStrategy::CollectAll,
    }
}

fn multicast(
    branches: Vec<Probe>,
    parallel_limit: Option<usize>,
    stop_on_exception: bool,
) -> MulticastSegment {
    MulticastSegment {
        branches: branches
            .into_iter()
            .map(|p| OutcomeSegment::new(Box::new(p)))
            .collect(),
        parallel: true,
        parallel_limit,
        stop_on_exception,
        timeout: None,
        aggregator: Arc::new(|exchanges: Vec<Exchange>| {
            let bodies: Vec<String> = exchanges
                .iter()
                .map(|e| e.input.body.as_text().unwrap_or_default().to_string())
                .collect();
            let mut out = exchanges.into_iter().last().unwrap_or_default();
            out.input.body = Body::Text(bodies.join(","));
            out
        }),
    }
}

fn lines(n: usize) -> Exchange {
    let body = (0..n)
        .map(|i| format!("i{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    Exchange::new(Message::new(body))
}

fn collected(outcome: PipelineOutcome) -> Vec<String> {
    match outcome {
        PipelineOutcome::Completed(ex) => match ex.input.body {
            Body::Json(serde_json::Value::Array(items)) => items
                .into_iter()
                .map(|v| v.as_str().unwrap_or_default().to_string())
                .collect(),
            other => panic!("unexpected aggregate body {other:?}"),
        },
        other => panic!("expected Completed, got {other:?}"),
    }
}

fn split_index(exchange: &Exchange) -> usize {
    exchange
        .input
        .body
        .as_text()
        .unwrap_or_default()
        .strip_prefix('i')
        .and_then(|s| s.parse().ok())
        .expect("fragment index")
}

fn wave_expectation(ordinal: usize, limit: usize, total: usize) -> usize {
    (((ordinal - 1) / limit + 1) * limit).min(total)
}

fn recipient_config(
    recipients: &'static str,
    stop_on_exception: bool,
    parallel_limit: Option<usize>,
    strategy: MulticastStrategy,
) -> RecipientListConfig {
    let config =
        RecipientListConfig::new(RecipientSource::Sync(Arc::new(move |_ex: &Exchange| {
            recipients.to_string()
        })))
        .parallel(true)
        .stop_on_exception(stop_on_exception)
        .strategy(strategy);
    match parallel_limit {
        Some(limit) => config.parallel_limit(limit),
        None => config,
    }
}

fn run_recipients(
    mode: Mode,
    mut svc: RecipientListService,
    exchange: Exchange,
) -> Result<Exchange, CamelError> {
    block_on(mode, async move {
        let result = svc.ready().await?.call(exchange).await;
        // Let Tasks-mode aborted branches be dropped before assertions.
        for _ in 0..8 {
            turn(mode).await;
        }
        result
    })
}

fn poll_once<F: Future + ?Sized>(fut: Pin<&mut F>) -> Poll<F::Output> {
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    fut.poll(&mut cx)
}

fn guarded_endpoint<F, Fut>(exclusivity: Arc<ExclusivityProbe>, action: F) -> BoxProcessor
where
    F: Fn(Exchange) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Exchange, CamelError>> + Send + 'static,
{
    BoxProcessor::from_fn(move |exchange| {
        let inner = action(exchange);
        ExclusiveFuture::new(Box::pin(inner), Arc::clone(&exclusivity))
    })
}

#[derive(Clone)]
struct BranchFlags {
    started: Arc<Vec<AtomicBool>>,
    dropped: Arc<Vec<AtomicBool>>,
    completed: Arc<Vec<AtomicBool>>,
}

impl BranchFlags {
    fn new(n: usize) -> Self {
        Self {
            started: Arc::new((0..n).map(|_| AtomicBool::new(false)).collect()),
            dropped: Arc::new((0..n).map(|_| AtomicBool::new(false)).collect()),
            completed: Arc::new((0..n).map(|_| AtomicBool::new(false)).collect()),
        }
    }

    fn started_count(&self) -> usize {
        self.started
            .iter()
            .filter(|f| f.load(Ordering::SeqCst))
            .count()
    }

    fn dropped_count(&self) -> usize {
        self.dropped
            .iter()
            .filter(|f| f.load(Ordering::SeqCst))
            .count()
    }

    fn completed_count(&self) -> usize {
        self.completed
            .iter()
            .filter(|f| f.load(Ordering::SeqCst))
            .count()
    }

    fn started_at(&self, i: usize) -> bool {
        self.started[i].load(Ordering::SeqCst)
    }

    fn completed_at(&self, i: usize) -> bool {
        self.completed[i].load(Ordering::SeqCst)
    }

    fn mark_started(&self, i: usize) {
        self.started[i].store(true, Ordering::SeqCst);
    }

    fn mark_dropped(&self, i: usize) {
        self.dropped[i].store(true, Ordering::SeqCst);
    }

    fn mark_completed(&self, i: usize) {
        self.completed[i].store(true, Ordering::SeqCst);
    }
}

struct DropMark {
    index: usize,
    flags: BranchFlags,
}

impl Drop for DropMark {
    fn drop(&mut self) {
        self.flags.mark_dropped(self.index);
    }
}

struct PanicDropMark {
    index: usize,
    flags: BranchFlags,
}

impl Drop for PanicDropMark {
    fn drop(&mut self) {
        self.flags.mark_dropped(self.index);
        if !std::thread::panicking() {
            panic!("pending branch {} destructor panicked", self.index);
        }
    }
}

// The fields are never read: they exist only so their `Drop` runs when the
// pending branch future is dropped.
#[allow(dead_code)]
enum PendingGuard {
    Ordinary(DropMark),
    Panicking(PanicDropMark),
}

fn pending_guard(flags: BranchFlags, index: usize, panicking: bool) -> PendingGuard {
    if panicking {
        PendingGuard::Panicking(PanicDropMark { index, flags })
    } else {
        PendingGuard::Ordinary(DropMark { index, flags })
    }
}

fn split_pending_probe(flags: BranchFlags, panicking: bool) -> Probe {
    Probe::new(move |exchange, _gauge| {
        let idx = split_index(&exchange);
        let flags = flags.clone();
        boxed_body(async move {
            flags.mark_started(idx);
            let _guard = pending_guard(flags, idx, panicking);
            std::future::pending::<PipelineOutcome>().await
        })
    })
}

fn fixed_pending_probe(flags: BranchFlags, index: usize, panicking: bool) -> Probe {
    Probe::new(move |_exchange, _gauge| {
        let flags = flags.clone();
        boxed_body(async move {
            flags.mark_started(index);
            let _guard = pending_guard(flags, index, panicking);
            std::future::pending::<PipelineOutcome>().await
        })
    })
}

fn pending_recipient_resolver(flags: BranchFlags, panicking: bool) -> EndpointResolver {
    Arc::new(move |uri: &str| {
        let idx = match uri {
            "mock:a" => 0usize,
            "mock:b" => 1usize,
            _ => return None,
        };
        let flags = flags.clone();
        Some(BoxProcessor::from_fn(move |_ex| {
            let flags = flags.clone();
            Box::pin(async move {
                flags.mark_started(idx);
                let _guard = pending_guard(flags, idx, panicking);
                std::future::pending::<Result<Exchange, CamelError>>().await
            })
        }))
    })
}

// ── Split contracts ──────────────────────────────────────────────────────

#[test]
fn split_parallel_keeps_fragment_order_both_modes() {
    for mode in MODES {
        let completion_order = Arc::new(Mutex::new(Vec::new()));
        let later_done = Arc::new(AtomicBool::new(false));
        let order_for_action = Arc::clone(&completion_order);
        let done_for_action = Arc::clone(&later_done);
        let probe = Probe::new(move |exchange, gauge| {
            let text = exchange
                .input
                .body
                .as_text()
                .unwrap_or_default()
                .to_string();
            let order = Arc::clone(&order_for_action);
            let later_done = Arc::clone(&done_for_action);
            boxed_body(async move {
                let mut exchange = exchange;
                let _flight = gauge.enter();
                if text == "i0" {
                    let gate_done = Arc::clone(&later_done);
                    let admitted =
                        Gate::wait(4 + 4, move || gate_done.load(Ordering::SeqCst)).await;
                    assert!(admitted, "{mode:?}: i0 gate must be released by i3");
                }
                if text == "i3" {
                    order.lock().expect("order lock").push("i3".to_string());
                    later_done.store(true, Ordering::SeqCst);
                } else {
                    order.lock().expect("order lock").push(text.clone());
                }
                exchange.input.body = Body::Text(format!("done-{text}"));
                PipelineOutcome::Completed(exchange)
            })
        });
        let mut seg = split(probe, None, true);
        let out = collected(block_on(mode, OutcomePipeline::run(&mut seg, lines(4))));
        assert_eq!(
            out,
            ["done-i0", "done-i1", "done-i2", "done-i3"],
            "{mode:?}: aggregate must keep fragment order"
        );
        let order = completion_order.lock().expect("order lock").clone();
        let pos_i0 = order
            .iter()
            .position(|item| item == "i0")
            .expect("i0 completed");
        let pos_i3 = order
            .iter()
            .position(|item| item == "i3")
            .expect("i3 completed");
        assert!(
            pos_i3 < pos_i0,
            "{mode:?}: later fragment i3 must finish before i0; order={order:?}"
        );
    }
}

#[test]
fn split_parallel_overlaps_branches_both_modes() {
    for mode in MODES {
        let all_gate_results = Arc::new(Mutex::new(Vec::new()));
        let results_for_action = Arc::clone(&all_gate_results);
        let probe = Probe::new(move |exchange, gauge| {
            let results = Arc::clone(&results_for_action);
            let gate_gauge = gauge.clone();
            boxed_body(async move {
                let mut exchange = exchange;
                let _flight = gauge.enter();
                let admitted = Gate::wait(6 + 4, move || gate_gauge.started() >= 6).await;
                results.lock().expect("results lock").push(admitted);
                exchange.input.body = Body::Text(format!("ok-{admitted}"));
                PipelineOutcome::Completed(exchange)
            })
        });
        let gauge = probe.gauge();
        let mut seg = split(probe, None, true);
        let out = collected(block_on(mode, OutcomePipeline::run(&mut seg, lines(6))));
        assert_eq!(out.len(), 6, "{mode:?}");
        assert_eq!(
            gauge.max_in_flight(),
            6,
            "{mode:?}: all 6 branches must overlap"
        );
        assert_eq!(gauge.in_flight(), 0, "{mode:?}: drained");
        let results = all_gate_results.lock().expect("results lock").clone();
        assert_eq!(results.len(), 6, "{mode:?}");
        assert!(
            results.iter().all(|&admitted| admitted),
            "{mode:?}: all rendezvous gates must release; results={results:?}"
        );
    }
}

#[test]
fn split_parallel_limit_bounds_and_saturates_both_modes() {
    for mode in MODES {
        let all_gate_results = Arc::new(Mutex::new(Vec::new()));
        let results_for_action = Arc::clone(&all_gate_results);
        let probe = Probe::new(move |exchange, gauge| {
            let results = Arc::clone(&results_for_action);
            let gate_gauge = gauge.clone();
            boxed_body(async move {
                let mut exchange = exchange;
                let flight = gauge.enter();
                let expected = wave_expectation(flight.ordinal(), 2, 7);
                let admitted = Gate::wait(7 + 4, move || gate_gauge.started() >= expected).await;
                results.lock().expect("results lock").push(admitted);
                let text = exchange
                    .input
                    .body
                    .as_text()
                    .unwrap_or_default()
                    .to_string();
                exchange.input.body = Body::Text(format!("done-{text}"));
                PipelineOutcome::Completed(exchange)
            })
        });
        let gauge = probe.gauge();
        let mut seg = split(probe, Some(2), true);
        let out = collected(block_on(mode, OutcomePipeline::run(&mut seg, lines(7))));
        assert_eq!(out.len(), 7, "{mode:?}");
        assert_eq!(
            gauge.max_in_flight(),
            2,
            "{mode:?}: limit must saturate at 2"
        );
        assert_eq!(gauge.in_flight(), 0, "{mode:?}: drained");
        let results = all_gate_results.lock().expect("results lock").clone();
        assert_eq!(results.len(), 7, "{mode:?}");
        assert!(
            results.iter().all(|&admitted| admitted),
            "{mode:?}: every limit-admitting gate must release; results={results:?}"
        );
    }
}

#[test]
fn split_parallel_stop_gate_skips_unstarted_lowest_index_wins_both_modes() {
    for mode in MODES {
        for fail_first in [false, true] {
            let flags = BranchFlags::new(5);
            let branch2_started = Arc::new(AtomicBool::new(false));
            let flags_for_action = flags.clone();
            let branch2_for_action = Arc::clone(&branch2_started);
            let probe = Probe::new(move |exchange, _gauge| {
                let text = exchange
                    .input
                    .body
                    .as_text()
                    .unwrap_or_default()
                    .to_string();
                let idx = split_index(&exchange);
                let flags = flags_for_action.clone();
                let branch2_started = Arc::clone(&branch2_for_action);
                boxed_body(async move {
                    flags.mark_started(idx);
                    let mut exchange = exchange;
                    match text.as_str() {
                        "i0" => {
                            flags.mark_completed(idx);
                            if fail_first {
                                return PipelineOutcome::Failed(CamelError::ProcessorError(
                                    "branch0 failed".to_string(),
                                ));
                            }
                            exchange.input.body = Body::Text("done-i0".to_string());
                            PipelineOutcome::Completed(exchange)
                        }
                        "i1" => {
                            let admitted =
                                Gate::wait(5 + 4, move || branch2_started.load(Ordering::SeqCst))
                                    .await;
                            assert!(
                                admitted,
                                "{mode:?}: branch1 gate must be released by branch2 start"
                            );
                            flags.mark_completed(idx);
                            exchange.input.body = Body::Text("stopped-i1".to_string());
                            PipelineOutcome::Stopped(exchange)
                        }
                        "i2" => {
                            branch2_started.store(true, Ordering::SeqCst);
                            flags.mark_completed(idx);
                            exchange.input.body = Body::Text("stopped-i2".to_string());
                            PipelineOutcome::Stopped(exchange)
                        }
                        _ => {
                            flags.mark_completed(idx);
                            exchange.input.body = Body::Text("done-other".to_string());
                            PipelineOutcome::Completed(exchange)
                        }
                    }
                })
            });
            let mut seg = split(probe, None, true);
            match block_on(mode, OutcomePipeline::run(&mut seg, lines(5))) {
                PipelineOutcome::Stopped(ex) => assert_eq!(
                    ex.input.body.as_text(),
                    Some("stopped-i1"),
                    "{mode:?} fail_first={fail_first}: lowest stopped index wins"
                ),
                other => {
                    panic!("{mode:?} fail_first={fail_first}: expected Stopped, got {other:?}")
                }
            }
            let expected = [true, true, true, false, false];
            for (i, want) in expected.iter().enumerate() {
                assert_eq!(
                    flags.started_at(i),
                    *want,
                    "{mode:?} fail_first={fail_first}: branch {i} start mismatch"
                );
                assert_eq!(
                    flags.completed_at(i),
                    *want,
                    "{mode:?} fail_first={fail_first}: branch {i} completion mismatch"
                );
            }
        }
    }
}

#[test]
fn split_panicking_branch_failed_not_dropped_both_modes() {
    for mode in MODES {
        for stop_on_exception in [true, false] {
            let probe = Probe::new(|exchange, _gauge| {
                let text = exchange
                    .input
                    .body
                    .as_text()
                    .unwrap_or_default()
                    .to_string();
                boxed_body(async move {
                    if text == "i1" {
                        panic!("branch one boom");
                    }
                    let mut exchange = exchange;
                    exchange.input.body = Body::Text(format!("done-{text}"));
                    PipelineOutcome::Completed(exchange)
                })
            });
            let mut seg = split(probe, None, stop_on_exception);
            match block_on(mode, OutcomePipeline::run(&mut seg, lines(3))) {
                PipelineOutcome::Failed(err) => assert!(
                    err.to_string().contains("split branch 1 panicked"),
                    "{mode:?} stop_on_exception={stop_on_exception}: got {err}"
                ),
                other => panic!(
                    "{mode:?} stop_on_exception={stop_on_exception}: expected Failed, got {other:?}"
                ),
            }
        }
    }
}

#[test]
fn split_run_future_drop_cancels_both_modes() {
    for mode in MODES {
        let flags = BranchFlags::new(2);
        let probe = split_pending_probe(flags.clone(), false);
        let mut seg = split(probe, None, true);
        let flags_in = flags.clone();
        block_on(mode, async move {
            let mut fut = Box::pin(OutcomePipeline::run(&mut seg, lines(2)));
            assert!(
                poll_once(fut.as_mut()).is_pending(),
                "{mode:?}: run future must be pending"
            );
            wait_until(mode, TURN_LIMIT, || flags_in.started_count() == 2).await;
            let dropped = std::panic::catch_unwind(AssertUnwindSafe(move || drop(fut)));
            assert!(
                dropped.is_ok(),
                "{mode:?}: dropping run future must not panic"
            );
            wait_until(mode, TURN_LIMIT, || flags_in.dropped_count() == 2).await;
            assert_eq!(
                flags_in.completed_count(),
                0,
                "{mode:?}: pending branches must not complete"
            );
        });
    }
}

// ── Multicast contracts ──────────────────────────────────────────────────

#[test]
fn multicast_aggregate_follows_branch_index_both_modes() {
    for mode in MODES {
        let completion = Arc::new(Mutex::new(Vec::new()));
        let b2_done = Arc::new(AtomicBool::new(false));
        let completion_for_make = Arc::clone(&completion);
        let b2_for_make = Arc::clone(&b2_done);
        let make = move |tag: &'static str, wait_for_b2: bool, signal_b2: bool| -> Probe {
            let completion = Arc::clone(&completion_for_make);
            let b2_done = Arc::clone(&b2_for_make);
            Probe::new(move |exchange, gauge| {
                let completion = Arc::clone(&completion);
                let b2_done = Arc::clone(&b2_done);
                boxed_body(async move {
                    let mut exchange = exchange;
                    let _flight = gauge.enter();
                    if wait_for_b2 {
                        let gate_done = Arc::clone(&b2_done);
                        let admitted =
                            Gate::wait(3 + 4, move || gate_done.load(Ordering::SeqCst)).await;
                        assert!(admitted, "{mode:?}: b0 gate must release");
                    }
                    completion
                        .lock()
                        .expect("completion lock")
                        .push(tag.to_string());
                    if signal_b2 {
                        b2_done.store(true, Ordering::SeqCst);
                    }
                    exchange.input.body = Body::Text(tag.to_string());
                    PipelineOutcome::Completed(exchange)
                })
            })
        };
        let branches = vec![
            make("b0", true, false),
            make("b1", false, false),
            make("b2", false, true),
        ];
        let mut mc = multicast(branches, None, true);
        match block_on(
            mode,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
        ) {
            PipelineOutcome::Completed(ex) => assert_eq!(
                ex.input.body.as_text(),
                Some("b0,b1,b2"),
                "{mode:?}: aggregate must follow branch index"
            ),
            other => panic!("{mode:?}: expected Completed, got {other:?}"),
        }
        let order = completion.lock().expect("completion lock").clone();
        let pos_b0 = order.iter().position(|t| t == "b0").expect("b0 done");
        let pos_b2 = order.iter().position(|t| t == "b2").expect("b2 done");
        assert!(
            pos_b2 < pos_b0,
            "{mode:?}: b2 must complete before b0; order={order:?}"
        );
    }
}

#[test]
fn multicast_parallel_limit_bounds_both_modes() {
    for mode in MODES {
        let all_gate_results = Arc::new(Mutex::new(Vec::new()));
        let results_for_action = Arc::clone(&all_gate_results);
        let gauge = Gauge::default();
        let action: BodyAction = Arc::new(move |exchange, gauge_arg| {
            let results = Arc::clone(&results_for_action);
            let gate_gauge = gauge_arg.clone();
            boxed_body(async move {
                let mut exchange = exchange;
                let flight = gauge_arg.enter();
                let expected = wave_expectation(flight.ordinal(), 2, 5);
                let admitted = Gate::wait(5 + 4, move || gate_gauge.started() >= expected).await;
                results.lock().expect("results lock").push(admitted);
                exchange.input.body = Body::Text("ok".to_string());
                PipelineOutcome::Completed(exchange)
            })
        });
        let branches: Vec<Probe> = (0..5)
            .map(|_| Probe::shared(gauge.clone(), Arc::clone(&action)))
            .collect();
        let mut mc = multicast(branches, Some(2), true);
        match block_on(
            mode,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
        ) {
            PipelineOutcome::Completed(_) => {}
            other => panic!("{mode:?}: expected Completed, got {other:?}"),
        }
        assert_eq!(
            gauge.max_in_flight(),
            2,
            "{mode:?}: multicast limit must saturate at 2"
        );
        assert_eq!(gauge.started(), 5, "{mode:?}: every branch must be called");
        assert_eq!(gauge.in_flight(), 0, "{mode:?}: drained");
        let results = all_gate_results.lock().expect("results lock").clone();
        assert_eq!(results.len(), 5, "{mode:?}");
        assert!(
            results.iter().all(|&admitted| admitted),
            "{mode:?}: every limit-admitting gate must release; results={results:?}"
        );
    }
}

#[test]
fn multicast_panicking_branch_failed_both_modes() {
    for mode in MODES {
        let make = |panics: bool| {
            Probe::new(move |exchange, gauge| {
                boxed_body(async move {
                    let _flight = gauge.enter();
                    if panics {
                        panic!("branch boom");
                    }
                    PipelineOutcome::Completed(exchange)
                })
            })
        };
        let branches = vec![make(false), make(true), make(false)];
        let mut mc = multicast(branches, None, true);
        match block_on(
            mode,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
        ) {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("multicast branch 1 panicked"),
                "{mode:?}: got {err}"
            ),
            other => panic!("{mode:?}: expected Failed, got {other:?}"),
        }
    }
}

#[test]
fn multicast_stop_gate_lowest_index_wins_both_modes() {
    for mode in MODES {
        let flags = BranchFlags::new(5);
        let branch2_started = Arc::new(AtomicBool::new(false));
        let flags_for_make = flags.clone();
        let branch2_for_make = Arc::clone(&branch2_started);
        let make = move |idx: usize| -> Probe {
            let flags = flags_for_make.clone();
            let branch2_started = Arc::clone(&branch2_for_make);
            Probe::new(move |exchange, _gauge| {
                let flags = flags.clone();
                let branch2_started = Arc::clone(&branch2_started);
                boxed_body(async move {
                    flags.mark_started(idx);
                    let mut exchange = exchange;
                    match idx {
                        0 => {
                            flags.mark_completed(0);
                            exchange.input.body = Body::Text("ok-0".to_string());
                            PipelineOutcome::Completed(exchange)
                        }
                        1 => {
                            let admitted =
                                Gate::wait(5 + 4, move || branch2_started.load(Ordering::SeqCst))
                                    .await;
                            assert!(admitted, "{mode:?}: branch1 gate must be released");
                            flags.mark_completed(1);
                            exchange.input.body = Body::Text("stopped-1".to_string());
                            PipelineOutcome::Stopped(exchange)
                        }
                        2 => {
                            branch2_started.store(true, Ordering::SeqCst);
                            flags.mark_completed(2);
                            exchange.input.body = Body::Text("stopped-2".to_string());
                            PipelineOutcome::Stopped(exchange)
                        }
                        _ => {
                            flags.mark_completed(idx);
                            exchange.input.body = Body::Text(format!("unexpected-{idx}"));
                            PipelineOutcome::Completed(exchange)
                        }
                    }
                })
            })
        };
        let branches: Vec<Probe> = (0..5).map(&make).collect();
        let mut mc = multicast(branches, None, true);
        match block_on(
            mode,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
        ) {
            PipelineOutcome::Stopped(ex) => assert_eq!(
                ex.input.body.as_text(),
                Some("stopped-1"),
                "{mode:?}: lowest stopped index wins"
            ),
            other => panic!("{mode:?}: expected Stopped, got {other:?}"),
        }
        let expected = [true, true, true, false, false];
        for (i, want) in expected.iter().enumerate() {
            assert_eq!(
                flags.started_at(i),
                *want,
                "{mode:?}: branch {i} start mismatch"
            );
            assert_eq!(
                flags.completed_at(i),
                *want,
                "{mode:?}: branch {i} completion mismatch"
            );
        }
    }
}

// ── Recipient list contracts ─────────────────────────────────────────────

#[test]
fn recipient_list_results_follow_completion_order_both_modes() {
    for mode in MODES {
        let fast_done = Arc::new(AtomicBool::new(false));
        let gauge = Gauge::default();
        let resolver: EndpointResolver = {
            let fast_done = Arc::clone(&fast_done);
            let gauge = gauge.clone();
            Arc::new(move |uri: &str| match uri {
                "mock:slow" => {
                    let fast_done = Arc::clone(&fast_done);
                    let gauge = gauge.clone();
                    Some(BoxProcessor::from_fn(move |exchange| {
                        let fast_done = Arc::clone(&fast_done);
                        let gauge = gauge.clone();
                        Box::pin(async move {
                            let mut exchange = exchange;
                            let _flight = gauge.enter();
                            let admitted =
                                Gate::wait(2 + 4, move || fast_done.load(Ordering::SeqCst)).await;
                            assert!(admitted, "{mode:?}: slow gate must release");
                            exchange.input.body = Body::Text("slow".to_string());
                            Ok(exchange)
                        })
                    }))
                }
                "mock:fast" => {
                    let fast_done = Arc::clone(&fast_done);
                    let gauge = gauge.clone();
                    Some(BoxProcessor::from_fn(move |exchange| {
                        let fast_done = Arc::clone(&fast_done);
                        let gauge = gauge.clone();
                        Box::pin(async move {
                            let mut exchange = exchange;
                            let _flight = gauge.enter();
                            fast_done.store(true, Ordering::SeqCst);
                            exchange.input.body = Body::Text("fast".to_string());
                            Ok(exchange)
                        })
                    }))
                }
                _ => None,
            })
        };
        let svc = RecipientListService::new(
            recipient_config(
                "mock:slow,mock:fast",
                true,
                None,
                MulticastStrategy::CollectAll,
            ),
            resolver,
        )
        .expect("recipient list service");
        let result = run_recipients(mode, svc, Exchange::new(Message::new("go")))
            .expect("recipient list must succeed");
        assert_eq!(
            result.input.body,
            Body::from(Value::Array(vec![
                Value::String("fast".to_string()),
                Value::String("slow".to_string()),
            ])),
            "{mode:?}: results must follow completion order"
        );
    }
}

#[test]
fn recipient_list_parallel_limit_bounds_both_modes() {
    for mode in MODES {
        let gauge = Gauge::default();
        let all_gate_results = Arc::new(Mutex::new(Vec::new()));
        let results_for_resolver = Arc::clone(&all_gate_results);
        let resolver: EndpointResolver = {
            let gauge = gauge.clone();
            Arc::new(move |uri: &str| {
                if !uri.starts_with("mock:") {
                    return None;
                }
                let uri_owned = uri.to_string();
                let gauge = gauge.clone();
                let results = Arc::clone(&results_for_resolver);
                Some(BoxProcessor::from_fn(move |exchange| {
                    let gauge = gauge.clone();
                    let results = Arc::clone(&results);
                    let uri_owned = uri_owned.clone();
                    Box::pin(async move {
                        let mut exchange = exchange;
                        let flight = gauge.enter();
                        let expected = wave_expectation(flight.ordinal(), 2, 5);
                        let gate_gauge = gauge.clone();
                        let admitted =
                            Gate::wait(5 + 4, move || gate_gauge.started() >= expected).await;
                        results.lock().expect("results lock").push(admitted);
                        exchange.input.body = Body::Text(uri_owned);
                        Ok(exchange)
                    })
                }))
            })
        };
        let svc = RecipientListService::new(
            recipient_config(
                "mock:0,mock:1,mock:2,mock:3,mock:4",
                true,
                Some(2),
                MulticastStrategy::LastWins,
            ),
            resolver,
        )
        .expect("recipient list service");
        let result = run_recipients(mode, svc, Exchange::new(Message::new("go")));
        assert!(result.is_ok(), "{mode:?}: {result:?}");
        assert_eq!(
            gauge.max_in_flight(),
            2,
            "{mode:?}: window must saturate at 2"
        );
        assert_eq!(gauge.started(), 5, "{mode:?}: all recipients called");
        assert_eq!(gauge.in_flight(), 0, "{mode:?}: drained");
        let results = all_gate_results.lock().expect("results lock").clone();
        assert_eq!(results.len(), 5, "{mode:?}");
        assert!(
            results.iter().all(|&admitted| admitted),
            "{mode:?}: every limit-admitting gate must release; results={results:?}"
        );
    }
}

#[test]
fn recipient_list_fail_fast_on_first_error_both_modes() {
    for mode in MODES {
        let flags = BranchFlags::new(2);
        let slow_started = Arc::new(AtomicBool::new(false));
        let resolver: EndpointResolver = {
            let flags_for_resolver = flags.clone();
            let slow_started = Arc::clone(&slow_started);
            Arc::new(move |uri: &str| match uri {
                "mock:slow" => {
                    let flags = flags_for_resolver.clone();
                    let slow_started = Arc::clone(&slow_started);
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let flags = flags.clone();
                        let slow_started = Arc::clone(&slow_started);
                        Box::pin(async move {
                            flags.mark_started(0);
                            let _guard = DropMark {
                                index: 0,
                                flags: flags.clone(),
                            };
                            slow_started.store(true, Ordering::SeqCst);
                            std::future::pending::<Result<Exchange, CamelError>>().await
                        })
                    }))
                }
                "mock:err" => {
                    let flags = flags_for_resolver.clone();
                    let slow_started = Arc::clone(&slow_started);
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let flags = flags.clone();
                        let slow_started = Arc::clone(&slow_started);
                        Box::pin(async move {
                            flags.mark_started(1);
                            let admitted =
                                Gate::wait(2 + 4, move || slow_started.load(Ordering::SeqCst))
                                    .await;
                            assert!(admitted, "{mode:?}: err gate must release");
                            flags.mark_completed(1);
                            Err(CamelError::ProcessorError("primary".to_string()))
                        })
                    }))
                }
                _ => None,
            })
        };
        let svc = RecipientListService::new(
            recipient_config(
                "mock:slow,mock:err",
                true,
                None,
                MulticastStrategy::LastWins,
            ),
            resolver,
        )
        .expect("recipient list service");
        match run_recipients(mode, svc, Exchange::new(Message::new("go"))) {
            Err(CamelError::ProcessorError(msg)) => {
                assert_eq!(msg, "primary", "{mode:?}: returns first error observed")
            }
            other => panic!("{mode:?}: expected Err(primary), got {other:?}"),
        }
        assert!(flags.started_at(0), "{mode:?}: slow started");
        assert!(
            !flags.completed_at(0),
            "{mode:?}: slow must be cancelled, not completed"
        );
        assert!(
            flags.dropped_count() == 1,
            "{mode:?}: slow recipient must be dropped"
        );
    }
}

#[test]
fn recipient_list_panicking_recipient_is_a_failed_recipient_both_modes() {
    for mode in MODES {
        // stop_on_exception = true: the panic fails fast and cancels the slow
        // recipient.
        let flags = BranchFlags::new(2);
        let slow_started = Arc::new(AtomicBool::new(false));
        let resolver: EndpointResolver = {
            let flags_for_resolver = flags.clone();
            let slow_started = Arc::clone(&slow_started);
            Arc::new(move |uri: &str| match uri {
                "mock:panic" => {
                    let flags = flags_for_resolver.clone();
                    let slow_started = Arc::clone(&slow_started);
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let flags = flags.clone();
                        let slow_started = Arc::clone(&slow_started);
                        Box::pin(async move {
                            flags.mark_started(0);
                            let admitted =
                                Gate::wait(2 + 4, move || slow_started.load(Ordering::SeqCst))
                                    .await;
                            assert!(admitted, "{mode:?}: panic gate must release");
                            flags.mark_completed(0);
                            panic!("recipient panicked");
                        })
                    }))
                }
                "mock:slow" => {
                    let flags = flags_for_resolver.clone();
                    let slow_started = Arc::clone(&slow_started);
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let flags = flags.clone();
                        let slow_started = Arc::clone(&slow_started);
                        Box::pin(async move {
                            flags.mark_started(1);
                            let _guard = DropMark {
                                index: 1,
                                flags: flags.clone(),
                            };
                            slow_started.store(true, Ordering::SeqCst);
                            std::future::pending::<Result<Exchange, CamelError>>().await
                        })
                    }))
                }
                _ => None,
            })
        };
        let svc = RecipientListService::new(
            recipient_config(
                "mock:panic,mock:slow",
                true,
                None,
                MulticastStrategy::LastWins,
            ),
            resolver,
        )
        .expect("recipient list service");
        match run_recipients(mode, svc, Exchange::new(Message::new("go"))) {
            Err(CamelError::ProcessorError(msg)) => assert!(
                msg.contains("recipient task panicked"),
                "{mode:?}: got {msg}"
            ),
            other => panic!("{mode:?}: expected Err naming panic, got {other:?}"),
        }
        assert!(flags.started_at(0), "{mode:?}: panicking recipient started");
        assert!(flags.started_at(1), "{mode:?}: slow recipient started");
        assert!(
            !flags.completed_at(1),
            "{mode:?}: slow must be cancelled, not completed"
        );
        assert!(flags.dropped_count() == 1, "{mode:?}: slow dropped");

        // stop_on_exception = false: the panic is recorded and the remaining
        // recipient completes.
        let slow_ok_completed = Arc::new(AtomicBool::new(false));
        let resolver: EndpointResolver = {
            let slow_ok_completed = Arc::clone(&slow_ok_completed);
            Arc::new(move |uri: &str| match uri {
                "mock:panic" => Some(BoxProcessor::from_fn(move |_ex| {
                    Box::pin(async move { panic!("recipient panicked") })
                })),
                "mock:slow-ok" => {
                    let slow_ok_completed = Arc::clone(&slow_ok_completed);
                    Some(BoxProcessor::from_fn(move |mut ex| {
                        let slow_ok_completed = Arc::clone(&slow_ok_completed);
                        Box::pin(async move {
                            slow_ok_completed.store(true, Ordering::SeqCst);
                            ex.input.body = Body::Text("ok-body".to_string());
                            Ok(ex)
                        })
                    }))
                }
                _ => None,
            })
        };
        let svc = RecipientListService::new(
            recipient_config(
                "mock:panic,mock:slow-ok",
                false,
                None,
                MulticastStrategy::LastWins,
            ),
            resolver,
        )
        .expect("recipient list service");
        let ex = run_recipients(mode, svc, Exchange::new(Message::new("go")))
            .expect("stop_on_exception=false must let the other recipient complete");
        assert_eq!(
            ex.input.body.as_text(),
            Some("ok-body"),
            "{mode:?}: slow-ok body aggregated"
        );
        assert!(
            slow_ok_completed.load(Ordering::SeqCst),
            "{mode:?}: slow-ok recipient must complete"
        );

        // stop_on_exception = false with zero successes still reports the
        // recorded panic.
        let resolver: EndpointResolver = Arc::new(|uri: &str| {
            if uri == "mock:panic" {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async move { panic!("recipient panicked") })
                }))
            } else {
                None
            }
        });
        let svc = RecipientListService::new(
            recipient_config("mock:panic", false, None, MulticastStrategy::LastWins),
            resolver,
        )
        .expect("recipient list service");
        match run_recipients(mode, svc, Exchange::new(Message::new("go"))) {
            Err(CamelError::ProcessorError(msg)) => assert!(
                msg.contains("recipient task panicked"),
                "{mode:?}: got {msg}"
            ),
            other => {
                panic!("{mode:?}: zero-success panic must return Err naming panic, got {other:?}")
            }
        }
    }
}

#[test]
fn recipient_list_disposal_panic_preserves_primary_error() {
    let flags = BranchFlags::new(2);
    let pending_started = Arc::new(AtomicBool::new(false));
    let resolver: EndpointResolver = {
        let flags_for_resolver = flags.clone();
        let pending_started = Arc::clone(&pending_started);
        Arc::new(move |uri: &str| match uri {
            "mock:pending" => {
                let flags = flags_for_resolver.clone();
                let pending_started = Arc::clone(&pending_started);
                Some(BoxProcessor::from_fn(move |_ex| {
                    let flags = flags.clone();
                    let pending_started = Arc::clone(&pending_started);
                    Box::pin(async move {
                        flags.mark_started(1);
                        pending_started.store(true, Ordering::SeqCst);
                        let _guard = PanicDropMark {
                            index: 1,
                            flags: flags.clone(),
                        };
                        std::future::pending::<Result<Exchange, CamelError>>().await
                    })
                }))
            }
            "mock:err" => {
                let flags = flags_for_resolver.clone();
                let pending_started = Arc::clone(&pending_started);
                Some(BoxProcessor::from_fn(move |_ex| {
                    let flags = flags.clone();
                    let pending_started = Arc::clone(&pending_started);
                    Box::pin(async move {
                        flags.mark_started(0);
                        let admitted =
                            Gate::wait(2 + 4, move || pending_started.load(Ordering::SeqCst)).await;
                        assert!(admitted, "err gate must release");
                        flags.mark_completed(0);
                        Err(CamelError::ProcessorError("primary".to_string()))
                    })
                }))
            }
            _ => None,
        })
    };
    let svc = RecipientListService::new(
        recipient_config(
            "mock:pending,mock:err",
            true,
            None,
            MulticastStrategy::LastWins,
        ),
        resolver,
    )
    .expect("recipient list service");
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
        run_recipients(Mode::Cooperative, svc, Exchange::new(Message::new("go")))
    }));
    let result = outcome.expect("destructor panic must not escape the recipient list");
    match result {
        Err(CamelError::ProcessorError(msg)) => assert_eq!(
            msg, "primary",
            "the primary failure must survive disposal of the pending branch"
        ),
        other => panic!("expected Err(primary), got {other:?}"),
    }
    assert!(
        flags.dropped_count() == 1,
        "the pending branch's PanicDropMark must have run and been contained"
    );
}

// ── Drop/cancellation contracts ──────────────────────────────────────────

#[test]
fn run_future_drop_cancels_pending_proves_started_and_dropped() {
    for mode in MODES {
        // Split
        {
            let flags = BranchFlags::new(2);
            let probe = split_pending_probe(flags.clone(), false);
            let mut seg = split(probe, None, true);
            let flags_in = flags.clone();
            block_on(mode, async move {
                let mut fut = Box::pin(OutcomePipeline::run(&mut seg, lines(2)));
                assert!(
                    poll_once(fut.as_mut()).is_pending(),
                    "{mode:?}: split run future must be pending"
                );
                wait_until(mode, TURN_LIMIT, || flags_in.started_count() == 2).await;
                assert_eq!(
                    flags_in.started_count(),
                    2,
                    "{mode:?}: both split pending branches must start"
                );
                let dropped = std::panic::catch_unwind(AssertUnwindSafe(move || drop(fut)));
                assert!(
                    dropped.is_ok(),
                    "{mode:?}: dropping split run future must not panic"
                );
                wait_until(mode, TURN_LIMIT, || flags_in.dropped_count() == 2).await;
                assert_eq!(
                    flags_in.dropped_count(),
                    2,
                    "{mode:?}: both split pending branches must be dropped"
                );
                assert_eq!(
                    flags_in.completed_count(),
                    0,
                    "{mode:?}: no split branch may complete"
                );
            });
        }

        // Multicast
        {
            let flags = BranchFlags::new(2);
            let branches = vec![
                fixed_pending_probe(flags.clone(), 0, false),
                fixed_pending_probe(flags.clone(), 1, false),
            ];
            let mut mc = multicast(branches, None, true);
            let flags_in = flags.clone();
            block_on(mode, async move {
                let mut fut = Box::pin(OutcomePipeline::run(
                    &mut mc,
                    Exchange::new(Message::new("m")),
                ));
                assert!(
                    poll_once(fut.as_mut()).is_pending(),
                    "{mode:?}: multicast run future must be pending"
                );
                wait_until(mode, TURN_LIMIT, || flags_in.started_count() == 2).await;
                assert_eq!(
                    flags_in.started_count(),
                    2,
                    "{mode:?}: both multicast pending branches must start"
                );
                let dropped = std::panic::catch_unwind(AssertUnwindSafe(move || drop(fut)));
                assert!(
                    dropped.is_ok(),
                    "{mode:?}: dropping multicast run future must not panic"
                );
                wait_until(mode, TURN_LIMIT, || flags_in.dropped_count() == 2).await;
                assert_eq!(
                    flags_in.dropped_count(),
                    2,
                    "{mode:?}: both multicast pending branches must be dropped"
                );
                assert_eq!(
                    flags_in.completed_count(),
                    0,
                    "{mode:?}: no multicast branch may complete"
                );
            });
        }

        // Recipient list (the window admits both pending recipients)
        {
            let flags = BranchFlags::new(2);
            let resolver = pending_recipient_resolver(flags.clone(), false);
            let mut svc = RecipientListService::new(
                recipient_config("mock:a,mock:b", false, Some(2), MulticastStrategy::LastWins),
                resolver,
            )
            .expect("recipient list service");
            let flags_in = flags.clone();
            block_on(mode, async move {
                let call_fut = {
                    let ready = svc.ready().await.expect("service ready");
                    ready.call(Exchange::new(Message::new("go")))
                };
                let mut fut = Box::pin(call_fut);
                assert!(
                    poll_once(fut.as_mut()).is_pending(),
                    "{mode:?}: recipient list run future must be pending"
                );
                wait_until(mode, TURN_LIMIT, || flags_in.started_count() == 2).await;
                assert_eq!(
                    flags_in.started_count(),
                    2,
                    "{mode:?}: recipient window must admit both pending branches"
                );
                let dropped = std::panic::catch_unwind(AssertUnwindSafe(move || drop(fut)));
                assert!(
                    dropped.is_ok(),
                    "{mode:?}: dropping recipient list run future must not panic"
                );
                wait_until(mode, TURN_LIMIT, || flags_in.dropped_count() == 2).await;
                assert_eq!(
                    flags_in.dropped_count(),
                    2,
                    "{mode:?}: both pending recipients must be dropped"
                );
                assert_eq!(
                    flags_in.completed_count(),
                    0,
                    "{mode:?}: no recipient may complete"
                );
            });
        }
    }
}

#[test]
fn cooperative_run_future_drop_panicking_destructors_contained() {
    // Split pending branches with panicking destructors.
    {
        let flags = BranchFlags::new(2);
        let probe = split_pending_probe(flags.clone(), true);
        let mut seg = split(probe, None, true);
        let flags_in = flags.clone();
        block_on(Mode::Cooperative, async move {
            let mut fut = Box::pin(OutcomePipeline::run(&mut seg, lines(2)));
            assert!(
                poll_once(fut.as_mut()).is_pending(),
                "split run future must be pending"
            );
            assert_eq!(
                flags_in.started_count(),
                2,
                "cooperative split branches must start on first poll"
            );
            let dropped = std::panic::catch_unwind(AssertUnwindSafe(move || drop(fut)));
            assert!(
                dropped.is_ok(),
                "panicking split destructors must be contained on drop"
            );
            assert_eq!(
                flags_in.dropped_count(),
                2,
                "both split destructors must have run"
            );
        });
    }

    // Recipient-list pending branches with panicking destructors.
    {
        let flags = BranchFlags::new(2);
        let resolver = pending_recipient_resolver(flags.clone(), true);
        let mut svc = RecipientListService::new(
            recipient_config("mock:a,mock:b", false, Some(2), MulticastStrategy::LastWins),
            resolver,
        )
        .expect("recipient list service");
        let flags_in = flags.clone();
        block_on(Mode::Cooperative, async move {
            let call_fut = {
                let ready = svc.ready().await.expect("service ready");
                ready.call(Exchange::new(Message::new("go")))
            };
            let mut fut = Box::pin(call_fut);
            assert!(
                poll_once(fut.as_mut()).is_pending(),
                "recipient list run future must be pending"
            );
            assert_eq!(
                flags_in.started_count(),
                2,
                "recipient window must admit both pending branches"
            );
            let dropped = std::panic::catch_unwind(AssertUnwindSafe(move || drop(fut)));
            assert!(
                dropped.is_ok(),
                "panicking recipient destructors must be contained on drop"
            );
            assert_eq!(
                flags_in.dropped_count(),
                2,
                "both recipient destructors must have run"
            );
        });
    }
}

// ── Deliberate mode differences ──────────────────────────────────────────

#[test]
fn tasks_without_runtime_is_typed_error_for_all_three_eips() {
    // Split
    {
        let probe = Probe::new(|exchange, gauge| {
            boxed_body(async move {
                let _flight = gauge.enter();
                PipelineOutcome::Completed(exchange)
            })
        });
        let gauge = probe.gauge();
        let mut seg = split(probe, None, true);
        let out = futures_block_on(branch_concurrency::scope(
            BranchConcurrency::Tasks,
            OutcomePipeline::run(&mut seg, lines(2)),
        ));
        match out {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("BranchConcurrency::Tasks"),
                "split error must name BranchConcurrency::Tasks, got: {err}"
            ),
            other => panic!("split: expected typed Failed, got {other:?}"),
        }
        assert_eq!(gauge.started(), 0, "split: no branch may run");
    }

    // Multicast
    {
        let make = || {
            Probe::new(|exchange, gauge| {
                boxed_body(async move {
                    let _flight = gauge.enter();
                    PipelineOutcome::Completed(exchange)
                })
            })
        };
        let b0 = make();
        let b1 = make();
        let gauge = b0.gauge();
        let mut mc = multicast(vec![b0, b1], None, true);
        let out = futures_block_on(branch_concurrency::scope(
            BranchConcurrency::Tasks,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
        ));
        match out {
            PipelineOutcome::Failed(err) => assert!(
                err.to_string().contains("BranchConcurrency::Tasks"),
                "multicast error must name BranchConcurrency::Tasks, got: {err}"
            ),
            other => panic!("multicast: expected typed Failed, got {other:?}"),
        }
        assert_eq!(gauge.started(), 0, "multicast: no branch may run");
    }

    // Recipient list
    {
        let invocations = Arc::new(AtomicUsize::new(0));
        let invocations_for_resolver = Arc::clone(&invocations);
        let resolver: EndpointResolver = Arc::new(move |uri: &str| {
            if !uri.starts_with("mock:") {
                return None;
            }
            let invocations = Arc::clone(&invocations_for_resolver);
            Some(BoxProcessor::from_fn(move |exchange| {
                let invocations = Arc::clone(&invocations);
                Box::pin(async move {
                    invocations.fetch_add(1, Ordering::SeqCst);
                    Ok(exchange)
                })
            }))
        });
        let mut svc = RecipientListService::new(
            recipient_config("mock:a,mock:b", true, None, MulticastStrategy::LastWins),
            resolver,
        )
        .expect("recipient list service");
        let out = futures_block_on(branch_concurrency::scope(
            BranchConcurrency::Tasks,
            async move {
                svc.ready()
                    .await?
                    .call(Exchange::new(Message::new("go")))
                    .await
            },
        ));
        match out {
            Err(CamelError::ProcessorError(msg)) => assert!(
                msg.contains("BranchConcurrency::Tasks"),
                "recipient list error must name BranchConcurrency::Tasks, got: {msg}"
            ),
            other => panic!("recipient list: expected typed Err, got {other:?}"),
        }
        assert_eq!(
            invocations.load(Ordering::SeqCst),
            0,
            "recipient list: no recipient may run"
        );
    }
}

#[test]
fn cooperative_rendezvous_releases_only_when_all_branches_start() {
    // Parallel: all four branches must be started for the gate to release.
    let results = Arc::new(Mutex::new(Vec::new()));
    let results_for_action = Arc::clone(&results);
    let probe = Probe::new(move |exchange, gauge| {
        let results = Arc::clone(&results_for_action);
        let gate_gauge = gauge.clone();
        boxed_body(async move {
            let mut exchange = exchange;
            let _flight = gauge.enter();
            let admitted = Gate::wait(4 + 4, move || gate_gauge.started() >= 4).await;
            results.lock().expect("results lock").push(admitted);
            exchange.input.body = Body::Text(format!("r-{admitted}"));
            PipelineOutcome::Completed(exchange)
        })
    });
    let gauge = probe.gauge();
    let mut seg = split(probe, None, true);
    let out = collected(block_on(
        Mode::Cooperative,
        OutcomePipeline::run(&mut seg, lines(4)),
    ));
    assert_eq!(out, ["r-true", "r-true", "r-true", "r-true"]);
    let parallel_results = results.lock().expect("results lock").clone();
    assert_eq!(parallel_results, vec![true; 4]);
    assert_eq!(
        gauge.max_in_flight(),
        4,
        "all four cooperative branches must overlap at the rendezvous"
    );
    assert_eq!(gauge.in_flight(), 0, "drained");

    // Sequential: the same bodies driven one at a time (no BranchSet) cannot
    // satisfy the rendezvous gate, so at least one gate result is false.
    let seq_gauge = Gauge::default();
    let seq_results = Arc::new(Mutex::new(Vec::new()));
    let seq_results_for_action = Arc::clone(&seq_results);
    let seq_action: BodyAction = Arc::new(move |exchange, gauge| {
        let results = Arc::clone(&seq_results_for_action);
        let gate_gauge = gauge.clone();
        boxed_body(async move {
            let mut exchange = exchange;
            let _flight = gauge.enter();
            let admitted = Gate::wait(4 + 4, move || gate_gauge.started() >= 4).await;
            results.lock().expect("results lock").push(admitted);
            exchange.input.body = Body::Text(format!("r-{admitted}"));
            PipelineOutcome::Completed(exchange)
        })
    });
    let mut bodies: Vec<Probe> = (0..4)
        .map(|_| Probe::shared(seq_gauge.clone(), Arc::clone(&seq_action)))
        .collect();
    for body in &mut bodies {
        let _ = futures_block_on(OutcomePipeline::run(body, Exchange::new(Message::new("i"))));
    }
    let sequential_results = seq_results.lock().expect("results lock").clone();
    assert_eq!(sequential_results.len(), 4);
    assert!(
        sequential_results.iter().any(|&admitted| !admitted),
        "sequential bodies must not satisfy the rendezvous gate; results={sequential_results:?}"
    );
}

#[test]
fn cooperative_no_sibling_poll_during_non_yielding_poll_per_eip() {
    // Split: fragment i0 is non-yielding, siblings yield.
    {
        let exclusivity = Arc::new(ExclusivityProbe::default());
        let gauge = Gauge::default();
        let action: BodyAction = Arc::new(|exchange, gauge_arg| {
            let text = exchange
                .input
                .body
                .as_text()
                .unwrap_or_default()
                .to_string();
            boxed_body(async move {
                let mut exchange = exchange;
                let _flight = gauge_arg.enter();
                if text != "i0" {
                    YieldFor(2).await;
                }
                exchange.input.body = Body::Text(format!("ok-{text}"));
                PipelineOutcome::Completed(exchange)
            })
        });
        let probe = Probe::shared(gauge.clone(), action).with_exclusivity(Arc::clone(&exclusivity));
        let mut seg = split(probe, None, true);
        let out = block_on(Mode::Cooperative, OutcomePipeline::run(&mut seg, lines(3)));
        assert!(matches!(out, PipelineOutcome::Completed(_)));
        assert_eq!(gauge.started(), 3, "split: all branches polled");
        assert_eq!(
            exclusivity.violations(),
            0,
            "split: no sibling poll during a non-yielding poll"
        );
        assert!(
            exclusivity.entries() >= 3,
            "split: exclusivity probe must cover every branch poll"
        );
    }

    // Multicast: branch b0 is non-yielding, siblings yield.
    {
        let exclusivity = Arc::new(ExclusivityProbe::default());
        let gauge = Gauge::default();
        let action_for = |tag: &'static str, yields: u32| -> BodyAction {
            Arc::new(move |exchange, gauge_arg| {
                boxed_body(async move {
                    let mut exchange = exchange;
                    let _flight = gauge_arg.enter();
                    if yields > 0 {
                        YieldFor(yields).await;
                    }
                    exchange.input.body = Body::Text(tag.to_string());
                    PipelineOutcome::Completed(exchange)
                })
            })
        };
        let branches = vec![
            Probe::shared(gauge.clone(), action_for("b0", 0))
                .with_exclusivity(Arc::clone(&exclusivity)),
            Probe::shared(gauge.clone(), action_for("b1", 2))
                .with_exclusivity(Arc::clone(&exclusivity)),
            Probe::shared(gauge.clone(), action_for("b2", 2))
                .with_exclusivity(Arc::clone(&exclusivity)),
        ];
        let mut mc = multicast(branches, None, true);
        let out = block_on(
            Mode::Cooperative,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
        );
        assert!(matches!(out, PipelineOutcome::Completed(_)));
        assert_eq!(gauge.started(), 3, "multicast: all branches polled");
        assert_eq!(
            exclusivity.violations(),
            0,
            "multicast: no sibling poll during a non-yielding poll"
        );
        assert!(
            exclusivity.entries() >= 3,
            "multicast: exclusivity probe must cover every branch poll"
        );
    }

    // Recipient list: recipient mock:0 is non-yielding, siblings yield.
    {
        let exclusivity = Arc::new(ExclusivityProbe::default());
        let gauge = Gauge::default();
        let resolver: EndpointResolver = {
            let gauge = gauge.clone();
            let exclusivity_for_resolver = Arc::clone(&exclusivity);
            Arc::new(move |uri: &str| {
                let (idx, yields) = match uri {
                    "mock:0" => (0usize, 0u32),
                    "mock:1" => (1, 2),
                    "mock:2" => (2, 2),
                    _ => return None,
                };
                let exclusivity = Arc::clone(&exclusivity_for_resolver);
                let gauge = gauge.clone();
                Some(guarded_endpoint(exclusivity, move |exchange| {
                    let gauge = gauge.clone();
                    async move {
                        let mut exchange = exchange;
                        let _flight = gauge.enter();
                        if yields > 0 {
                            YieldFor(yields).await;
                        }
                        exchange.input.body = Body::Text(format!("ok-{idx}"));
                        Ok(exchange)
                    }
                }))
            })
        };
        let svc = RecipientListService::new(
            recipient_config(
                "mock:0,mock:1,mock:2",
                true,
                None,
                MulticastStrategy::LastWins,
            ),
            resolver,
        )
        .expect("recipient list service");
        let out = run_recipients(Mode::Cooperative, svc, Exchange::new(Message::new("go")));
        assert!(out.is_ok(), "recipient list: {out:?}");
        assert_eq!(gauge.started(), 3, "recipient list: all recipients polled");
        assert_eq!(
            exclusivity.violations(),
            0,
            "recipient list: no sibling poll during a non-yielding poll"
        );
        assert!(
            exclusivity.entries() >= 3,
            "recipient list: exclusivity probe must cover every branch poll"
        );
    }
}

#[test]
fn task_local_marker_spawned_absent_cooperative_present_per_eip() {
    for mode in MODES {
        let expected = match mode {
            Mode::Cooperative => Some(7u32),
            Mode::Tasks => None,
        };
        // Split
        {
            let gauge = Gauge::default();
            let action: BodyAction = Arc::new(|exchange, gauge_arg| {
                boxed_body(async move {
                    let _flight = gauge_arg.enter();
                    PipelineOutcome::Completed(exchange)
                })
            });
            let probe = Probe::shared(gauge.clone(), action);
            let mut seg = split(probe, None, true);
            let _ = block_on(
                mode,
                MARK.scope(7, OutcomePipeline::run(&mut seg, lines(3))),
            );
            assert_eq!(gauge.marks(), vec![expected; 3], "{mode:?}: split marks");
        }
        // Multicast
        {
            let gauge = Gauge::default();
            let action: BodyAction = Arc::new(|exchange, gauge_arg| {
                boxed_body(async move {
                    let _flight = gauge_arg.enter();
                    PipelineOutcome::Completed(exchange)
                })
            });
            let branches: Vec<Probe> = (0..2)
                .map(|_| Probe::shared(gauge.clone(), Arc::clone(&action)))
                .collect();
            let mut mc = multicast(branches, None, true);
            let _ = block_on(
                mode,
                MARK.scope(
                    7,
                    OutcomePipeline::run(&mut mc, Exchange::new(Message::new("m"))),
                ),
            );
            assert_eq!(
                gauge.marks(),
                vec![expected; 2],
                "{mode:?}: multicast marks"
            );
        }
        // Recipient list
        {
            let marks = Arc::new(Mutex::new(Vec::new()));
            let marks_for_resolver = Arc::clone(&marks);
            let resolver: EndpointResolver = Arc::new(move |uri: &str| {
                if !uri.starts_with("mock:") {
                    return None;
                }
                let marks = Arc::clone(&marks_for_resolver);
                Some(BoxProcessor::from_fn(move |exchange| {
                    let marks = Arc::clone(&marks);
                    Box::pin(async move {
                        marks
                            .lock()
                            .expect("marks lock")
                            .push(MARK.try_with(|m| *m).ok());
                        Ok(exchange)
                    })
                }))
            });
            let mut svc = RecipientListService::new(
                recipient_config("mock:a,mock:b", true, None, MulticastStrategy::LastWins),
                resolver,
            )
            .expect("recipient list service");
            let result = block_on(
                mode,
                MARK.scope(7, async move {
                    let result = svc
                        .ready()
                        .await?
                        .call(Exchange::new(Message::new("go")))
                        .await;
                    for _ in 0..8 {
                        turn(mode).await;
                    }
                    result
                }),
            );
            assert!(result.is_ok(), "{mode:?}: recipient list result {result:?}");
            let seen = marks.lock().expect("marks lock").clone();
            assert_eq!(seen, vec![expected; 2], "{mode:?}: recipient list marks");
        }
    }
}

#[test]
fn nested_split_in_multicast_observes_host_mode() {
    for mode in MODES {
        let gauge = Gauge::default();
        let action: BodyAction = Arc::new(|exchange, gauge_arg| {
            boxed_body(async move {
                let _flight = gauge_arg.enter();
                PipelineOutcome::Completed(exchange)
            })
        });
        let make_branch = || {
            let inner_split = SplitSegment {
                splitter: SplitSource::Sync(split_body_lines()),
                body: OutcomeSegment::new(Box::new(Probe::shared(
                    gauge.clone(),
                    Arc::clone(&action),
                ))),
                parallel: true,
                parallel_limit: None,
                stop_on_exception: true,
                max_fragments: camel_api::splitter::DEFAULT_MAX_FRAGMENTS,
                aggregation: AggregationStrategy::CollectAll,
            };
            OutcomeSegment::new(Box::new(inner_split))
        };
        let mut mc = MulticastSegment {
            branches: vec![make_branch(), make_branch()],
            parallel: true,
            parallel_limit: None,
            stop_on_exception: true,
            timeout: None,
            aggregator: Arc::new(|exchanges: Vec<Exchange>| {
                exchanges.into_iter().last().unwrap_or_default()
            }),
        };
        let out = block_on(
            mode,
            OutcomePipeline::run(&mut mc, Exchange::new(Message::new("a\nb"))),
        );
        assert!(matches!(out, PipelineOutcome::Completed(_)), "{mode:?}");
        let seen_modes = gauge.modes();
        assert_eq!(
            seen_modes.len(),
            4,
            "{mode:?}: two multicast branches x two split fragments"
        );
        for seen in seen_modes {
            assert_eq!(
                seen,
                mode.selected(),
                "{mode:?}: nested split must observe the host mode"
            );
        }
    }
}

#[test]
fn cooperative_inside_runtime_stays_cooperative() {
    let gauge = Gauge::default();
    let action: BodyAction = Arc::new(|exchange, gauge_arg| {
        boxed_body(async move {
            let _flight = gauge_arg.enter();
            PipelineOutcome::Completed(exchange)
        })
    });
    let probe = Probe::shared(gauge.clone(), action);
    let mut seg = split(probe, None, true);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");
    runtime.block_on(branch_concurrency::scope(
        BranchConcurrency::Cooperative,
        MARK.scope(9, OutcomePipeline::run(&mut seg, lines(2))),
    ));
    assert_eq!(
        gauge.modes(),
        vec![BranchConcurrency::Cooperative; 2],
        "ambient runtime must not override the host selection"
    );
    assert_eq!(
        gauge.marks(),
        vec![Some(9); 2],
        "cooperative branches are polled on the calling task and see its MARK"
    );
}
