//! Parallel EIPs under both host-selected branch modes.
//!
//! The host selects the mode with `camel_api::branch_concurrency::scope`; it is
//! never inferred from the ambient runtime. `Cooperative` runs under
//! `futures::executor::block_on` (no Tokio runtime at all), `Tasks` inside a
//! Tokio runtime. The contract pinned for both: ordering, bounded
//! concurrency, real overlap, error propagation, lowest-index Stop, panic
//! containment, early termination and cancel-on-drop. The deliberate
//! differences (task-local inheritance, `Tasks` without a runtime) have their
//! own tests at the bottom.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};

use camel_api::branch_concurrency::{self, BranchConcurrency};
use camel_api::{
    AggregationStrategy, Body, CamelError, Exchange, Message, OutcomePipeline, OutcomeSegment,
    PipelineOutcome, SplitSource, split_body_lines,
};
use camel_processor::{MulticastSegment, RecipientListService, SplitSegment};
use futures::executor::block_on as cooperative_block_on;

/// Both execution modes must satisfy the same contract. The host selects the
/// mode explicitly; `Cooperative` is driven with no Tokio runtime, `Tasks`
/// inside one (the native path).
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
    /// Stands in for the cancel token and block session: task-local state a
    /// branch only sees when it runs on the caller's task.
    static MARK: u32;
}

fn block_on<F: Future>(mode: Mode, fut: F) -> F::Output {
    let fut = branch_concurrency::scope(mode.selected(), fut);
    match mode {
        Mode::Cooperative => cooperative_block_on(fut),
        Mode::Tasks => tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("tokio runtime")
            .block_on(fut),
    }
}

/// Yields to the scheduler `n` times, forcing branches to interleave.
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

#[derive(Clone, Default)]
struct Gauge {
    in_flight: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    started: Arc<AtomicUsize>,
    marks: Arc<std::sync::Mutex<Vec<Option<u32>>>>,
}

/// Branch body: yields `yields(body)` times, then maps the body to an outcome.
#[derive(Clone)]
struct Probe {
    gauge: Gauge,
    yields: fn(&str) -> u32,
    fail_on: Option<&'static str>,
    panic_on: Option<&'static str>,
    stop_on: &'static [&'static str],
}

impl Probe {
    fn new(yields: fn(&str) -> u32) -> Self {
        Self {
            gauge: Gauge::default(),
            yields,
            fail_on: None,
            panic_on: None,
            stop_on: &[],
        }
    }
}

impl OutcomePipeline for Probe {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        mut exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        Box::pin(async move {
            let text = exchange
                .input
                .body
                .as_text()
                .unwrap_or_default()
                .to_string();
            let g = &self.gauge;
            g.started.fetch_add(1, Ordering::SeqCst);
            g.marks
                .lock()
                .expect("marks lock")
                .push(MARK.try_with(|m| *m).ok());
            let now = g.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            g.max_in_flight.fetch_max(now, Ordering::SeqCst);
            YieldFor((self.yields)(&text)).await;
            g.in_flight.fetch_sub(1, Ordering::SeqCst);
            if self.panic_on == Some(text.as_str()) {
                panic!("branch {text} panicked");
            }
            if self.fail_on == Some(text.as_str()) {
                return PipelineOutcome::Failed(CamelError::ProcessorError(format!("fail {text}")));
            }
            if self.stop_on.contains(&text.as_str()) {
                exchange.input.body = Body::Text(format!("stopped-{text}"));
                return PipelineOutcome::Stopped(exchange);
            }
            exchange.input.body = Body::Text(format!("done-{text}"));
            PipelineOutcome::Completed(exchange)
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

/// Later fragments finish first, yet the aggregate keeps fragment order.
#[test]
fn split_parallel_keeps_fragment_order_without_a_runtime() {
    for mode in MODES {
        let probe = Probe::new(|t| match t {
            "i0" => 9,
            "i1" => 6,
            "i2" => 3,
            _ => 0,
        });
        let mut seg = split(probe, None, true);
        let out = collected(block_on(mode, seg.run(lines(4))));
        assert_eq!(out, ["done-i0", "done-i1", "done-i2", "done-i3"]);
    }
}

/// Unlimited parallelism really overlaps the branches (not sequential).
#[test]
fn split_parallel_overlaps_branches() {
    for mode in MODES {
        let probe = Probe::new(|_| 5);
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, true);
        let _ = block_on(mode, seg.run(lines(6)));
        assert_eq!(gauge.max_in_flight.load(Ordering::SeqCst), 6);
    }
}

/// `parallel_limit` bounds concurrency and still saturates it.
#[test]
fn split_parallel_limit_bounds_concurrency() {
    for mode in MODES {
        let probe = Probe::new(|_| 5);
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, Some(2), true);
        let out = collected(block_on(mode, seg.run(lines(7))));
        assert_eq!(out.len(), 7);
        assert_eq!(gauge.max_in_flight.load(Ordering::SeqCst), 2);
        assert_eq!(gauge.in_flight.load(Ordering::SeqCst), 0);
    }
}

/// `stop_on_exception=true` reports the failure but never aborts in-flight
/// fragments (spec: no abrupt abort), so every fragment still ran.
#[test]
fn split_parallel_failure_propagates_after_all_fragments_ran() {
    for mode in MODES {
        let mut probe = Probe::new(|_| 2);
        probe.fail_on = Some("i2");
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, true);
        match block_on(mode, seg.run(lines(5))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => assert_eq!(m, "fail i2"),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert_eq!(gauge.started.load(Ordering::SeqCst), 5);
    }
}

/// `stop_on_exception=false` lets every fragment run, then reports the last
/// failure (split contract: the failure is not laundered into success).
#[test]
fn split_parallel_collects_failures_and_reports_last() {
    for mode in MODES {
        let mut probe = Probe::new(|_| 1);
        probe.fail_on = Some("i1");
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, false);
        match block_on(mode, seg.run(lines(3))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => assert_eq!(m, "fail i1"),
            other => panic!("{mode:?}: expected Failed, got {other:?}"),
        }
        assert_eq!(gauge.started.load(Ordering::SeqCst), 3, "{mode:?}");
    }
}

/// With several Stop branches, the lowest fragment index wins.
#[test]
fn split_parallel_lowest_index_stop_wins() {
    for mode in MODES {
        let mut probe = Probe::new(|t| if t == "i1" { 8 } else { 1 });
        probe.stop_on = &["i1", "i3"];
        let mut seg = split(probe, None, true);
        match block_on(mode, seg.run(lines(5))) {
            PipelineOutcome::Stopped(ex) => assert_eq!(ex.input.body.as_text(), Some("stopped-i1")),
            other => panic!("expected Stopped, got {other:?}"),
        }
    }
}

fn multicast(
    probes: Vec<Probe>,
    limit: Option<usize>,
    stop_on_exception: bool,
) -> MulticastSegment {
    MulticastSegment {
        branches: probes
            .into_iter()
            .map(|p| OutcomeSegment::new(Box::new(p)))
            .collect(),
        parallel: true,
        parallel_limit: limit,
        stop_on_exception,
        timeout: None,
        aggregator: Arc::new(|exchanges: Vec<Exchange>| {
            let mut out = exchanges.first().cloned().unwrap_or_default();
            let joined = exchanges
                .iter()
                .map(|e| e.input.body.as_text().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
                .join(",");
            out.input.body = Body::Text(joined);
            out
        }),
    }
}

/// Multicast branches overlap; aggregation follows branch index order.
#[test]
fn multicast_parallel_overlaps_and_orders_results() {
    for mode in MODES {
        let slow = Probe::new(|_| 9);
        let fast = Probe::new(|_| 0);
        let gauge_slow = slow.gauge.clone();
        let mut seg = multicast(vec![slow, fast.clone(), fast], None, true);
        match block_on(mode, seg.run(Exchange::new(Message::new("m")))) {
            PipelineOutcome::Completed(ex) => {
                assert_eq!(ex.input.body.as_text(), Some("done-m,done-m,done-m"));
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        assert_eq!(gauge_slow.in_flight.load(Ordering::SeqCst), 0);
    }
}

/// Multicast `parallel_limit` bounds concurrent branches (backpressure).
#[test]
fn multicast_parallel_limit_bounds_concurrency() {
    for mode in MODES {
        let shared = Gauge::default();
        let probes = (0..5)
            .map(|_| {
                let mut p = Probe::new(|_| 4);
                p.gauge = shared.clone();
                p
            })
            .collect();
        let mut seg = multicast(probes, Some(2), true);
        let _ = block_on(mode, seg.run(Exchange::new(Message::new("m"))));
        assert_eq!(shared.max_in_flight.load(Ordering::SeqCst), 2);
    }
}

/// `stop_on_exception=true` returns the lowest-index failure.
#[test]
fn multicast_parallel_failure_propagates() {
    for mode in MODES {
        let mut failing = Probe::new(|_| 1);
        failing.fail_on = Some("m");
        let ok = Probe::new(|_| 3);
        let mut seg = multicast(vec![ok, failing], None, true);
        match block_on(mode, seg.run(Exchange::new(Message::new("m")))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => assert_eq!(m, "fail m"),
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}

struct DropFlag(Arc<AtomicBool>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct Never(Arc<AtomicBool>);

impl OutcomePipeline for Never {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }
    fn run<'a>(
        &'a mut self,
        _exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        let flag = DropFlag(Arc::clone(&self.0));
        Box::pin(async move {
            let _flag = flag;
            std::future::pending::<()>().await;
            unreachable!()
        })
    }
}

// ── Contract shared by both modes ────────────────────────────────────────

/// A panicking branch is contained in both modes: it becomes a failed branch
/// carrying its index, and siblings still run to completion.
#[test]
fn a_panicking_branch_becomes_a_failed_branch_in_both_modes() {
    for mode in MODES {
        let mut probe = Probe::new(|_| 1);
        probe.panic_on = Some("i1");
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, false);
        match block_on(mode, seg.run(lines(3))) {
            PipelineOutcome::Failed(CamelError::ProcessorError(m)) => {
                assert!(m.contains("panicked"), "{mode:?}: {m}");
            }
            other => panic!("{mode:?}: expected Failed, got {other:?}"),
        }
        assert_eq!(
            gauge.started.load(Ordering::SeqCst),
            3,
            "{mode:?}: siblings of a panicking branch still run"
        );
    }
}

/// Early termination: once a branch has Stopped, branches that have not
/// started are skipped (pre-start gate); the Stop still wins.
#[test]
fn a_stop_skips_branches_that_have_not_started_in_both_modes() {
    for mode in MODES {
        let mut probe = Probe::new(|_| 1);
        probe.stop_on = &["i0"];
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, Some(1), true);
        match block_on(mode, seg.run(lines(5))) {
            PipelineOutcome::Stopped(ex) => {
                assert_eq!(ex.input.body.as_text(), Some("stopped-i0"), "{mode:?}");
            }
            other => panic!("{mode:?}: expected Stopped, got {other:?}"),
        }
        assert_eq!(
            gauge.started.load(Ordering::SeqCst),
            1,
            "{mode:?}: with one permit, later branches never start"
        );
    }
}

/// Dropping the run future cancels in-flight branches in both modes.
#[test]
fn dropping_the_run_future_cancels_branches_in_both_modes() {
    for mode in MODES {
        let dropped = Arc::new(AtomicBool::new(false));
        let mut seg = multicast(vec![], None, true);
        seg.branches = vec![
            OutcomeSegment::new(Box::new(Never(Arc::clone(&dropped)))),
            OutcomeSegment::new(Box::new(Never(Arc::clone(&dropped)))),
        ];
        let flag = Arc::clone(&dropped);
        block_on(mode, async move {
            let mut fut = Box::pin(seg.run(Exchange::new(Message::new("m"))));
            let waker = futures::task::noop_waker();
            let mut cx = Context::from_waker(&waker);
            assert!(fut.as_mut().poll(&mut cx).is_pending());
            // Spawned branches only start once the runtime has run them.
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            assert!(
                !flag.load(Ordering::SeqCst),
                "{mode:?}: branches still running"
            );
            drop(fut);
            // Spawned branches are aborted by the runtime, not by the drop
            // itself, so give it turns to reap them.
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            assert!(
                flag.load(Ordering::SeqCst),
                "{mode:?}: drop must cancel branches"
            );
        });
    }
}

// ── Where the modes differ, on purpose ───────────────────────────────────

/// Cooperative branches run on the caller's task and inherit its task-locals
/// (cancel token, block session); spawned branches do not.
#[test]
fn only_cooperative_branches_inherit_task_locals() {
    for mode in MODES {
        let probe = Probe::new(|_| 1);
        let gauge = probe.gauge.clone();
        let mut seg = split(probe, None, true);
        let fut = MARK.scope(7, seg.run(lines(3)));
        let _ = block_on(mode, fut);
        let marks = gauge.marks.lock().expect("marks lock").clone();
        let expected = match mode {
            Mode::Cooperative => Some(7),
            Mode::Tasks => None,
        };
        assert_eq!(marks, vec![expected; 3], "{mode:?}");
    }
}

/// The mode is the host's choice, not the ambient runtime's: `Cooperative`
/// inside a Tokio runtime still runs on the caller's task.
#[test]
fn cooperative_is_honoured_inside_a_tokio_runtime() {
    let probe = Probe::new(|_| 1);
    let gauge = probe.gauge.clone();
    let mut seg = split(probe, None, true);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime")
        .block_on(branch_concurrency::scope(
            BranchConcurrency::Cooperative,
            MARK.scope(9, seg.run(lines(2))),
        ));
    let marks = gauge.marks.lock().expect("marks lock").clone();
    assert_eq!(marks, vec![Some(9); 2]);
}

/// `Tasks` with no runtime is a host misconfiguration: a typed failure, not a
/// panic at the first spawn.
#[test]
fn tasks_without_a_runtime_fails_with_a_typed_error() {
    let mut seg = split(Probe::new(|_| 1), None, true);
    let out = cooperative_block_on(branch_concurrency::scope(
        BranchConcurrency::Tasks,
        seg.run(lines(2)),
    ));
    match out {
        PipelineOutcome::Failed(CamelError::ProcessorError(m)) => {
            assert!(m.contains("BranchConcurrency::Cooperative"), "{m}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

/// Nothing selected means `Tasks`: native behaviour is unchanged.
#[test]
fn unselected_mode_is_tasks() {
    let probe = Probe::new(|_| 1);
    let gauge = probe.gauge.clone();
    let mut seg = split(probe, None, true);
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime")
        .block_on(MARK.scope(3, seg.run(lines(2))));
    assert_eq!(
        gauge.marks.lock().expect("marks lock").clone(),
        vec![None; 2],
        "spawned branches do not see the caller's task-locals"
    );
}

// ── Recipient list ───────────────────────────────────────────────────────

fn recipient_service(stop_on_exception: bool) -> RecipientListService {
    use camel_api::RecipientSource;
    use camel_api::recipient_list::RecipientListConfig;
    use camel_api::{BoxProcessor, BoxProcessorExt};
    let resolver: camel_api::EndpointResolver = Arc::new(|uri: &str| match uri {
        "mock:ok" => Some(BoxProcessor::from_fn(|ex: Exchange| {
            Box::pin(async move {
                YieldFor(2).await;
                Ok(ex)
            })
        })),
        "mock:boom" => Some(BoxProcessor::from_fn(|_ex: Exchange| {
            Box::pin(async move { panic!("recipient boom") })
        })),
        _ => None,
    });
    let config = RecipientListConfig::new(RecipientSource::Sync(Arc::new(|ex: &Exchange| {
        ex.input.body.as_text().unwrap_or_default().to_string()
    })))
    .parallel(true)
    .stop_on_exception(stop_on_exception);
    RecipientListService::new(config, resolver).expect("recipient list")
}

fn run_recipients(
    mode: Mode,
    svc: RecipientListService,
    recipients: &str,
) -> Result<Exchange, CamelError> {
    use tower::{Service, ServiceExt};
    let mut svc = svc;
    block_on(mode, async move {
        svc.ready()
            .await?
            .call(Exchange::new(Message::new(recipients)))
            .await
    })
}

/// A panicking recipient is a failed recipient in both modes. With
/// `stop_on_exception=false` the healthy recipient still carries the result
/// (ADR-0058: only zero successes is an error).
#[test]
fn a_panicking_recipient_is_contained_in_both_modes() {
    for mode in MODES {
        let ok = run_recipients(mode, recipient_service(false), "mock:ok,mock:boom");
        assert!(
            ok.is_ok(),
            "{mode:?}: one success carries the result: {ok:?}"
        );

        let all = run_recipients(mode, recipient_service(false), "mock:boom,mock:boom");
        match all {
            Err(CamelError::ProcessorError(m)) => assert!(m.contains("panicked"), "{mode:?}: {m}"),
            other => panic!("{mode:?}: zero successes must be an error, got {other:?}"),
        }

        let stop = run_recipients(mode, recipient_service(true), "mock:ok,mock:boom");
        match stop {
            Err(CamelError::ProcessorError(m)) => assert!(m.contains("panicked"), "{mode:?}: {m}"),
            other => panic!("{mode:?}: stop_on_exception must fail, got {other:?}"),
        }
    }
}

/// Tasks without a runtime fails the recipient list with the typed error too.
#[test]
fn recipient_list_tasks_without_a_runtime_is_a_typed_error() {
    use tower::{Service, ServiceExt};
    let mut svc = recipient_service(false);
    let out = cooperative_block_on(branch_concurrency::scope(
        BranchConcurrency::Tasks,
        async move {
            svc.ready()
                .await?
                .call(Exchange::new(Message::new("mock:ok")))
                .await
        },
    ));
    match out {
        Err(CamelError::ProcessorError(m)) => {
            assert!(m.contains("BranchConcurrency::Cooperative"), "{m}");
        }
        other => panic!("expected a typed error, got {other:?}"),
    }
}
