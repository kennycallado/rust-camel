//! Host-selected branch mode propagation tests (host-branch-mode Task 2.4).
//!
//! Every production pipeline entry installs the host-selected
//! [`BranchConcurrency`] through a [`BranchModeScope`](super::branch_mode::BranchModeScope)
//! wrapper. Each removal test below asserts the mode observed by a probe
//! processor inside the pipeline; with the placement wrapper removed, a direct
//! pipeline call observes [`BranchConcurrency::Tasks`] (the ambient default)
//! and the assertion fails. That is the removal-failure property of each test.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use camel_api::branch_concurrency::{self, BranchConcurrency};
use camel_api::splitter::{SplitterConfig, split_body_lines};
use camel_api::{
    AggregatorConfig, BatchCompletion, BoxProcessor, Exchange, Message, MulticastConfig,
    NoopPlatformService, OpaqueProcessor, ProcessorFn, ResequenceMode, ResequencePolicyConfig,
    RouteController, StepShutdownReason, SupervisionConfig, Value, ValueSourceDef,
};
use camel_component_api::consumer::ExchangeEnvelope;
use camel_component_timer::TimerComponent;
use camel_language_simple::SimpleLanguage;
use camel_processor::aggregator::LanguageEntry;
use tokio::sync::{mpsc, oneshot};
use tower::{Service, ServiceExt};

use crate::CamelContext;
use crate::hot_reload::application::execute_reload_actions;
use crate::hot_reload::domain::ReloadAction;
use crate::lifecycle::adapters::route_controller::DefaultRouteController;
use crate::lifecycle::application::route_definition::{BuilderStep, RouteDefinition};
use crate::shared::components::domain::Registry;

type ProbeSlot = Arc<Mutex<Option<BranchConcurrency>>>;

/// Build the shared probe processor and its recording slot.
///
/// The probe records [`branch_concurrency::current`] when its future is
/// polled, so the outer scope wrapper must be installed around the pipeline
/// call for the host selection to be visible.
fn probe_processor(ack_tx: Option<mpsc::Sender<()>>) -> (BoxProcessor, ProbeSlot) {
    let slot = Arc::new(Mutex::new(None));
    let slot_for_probe = Arc::clone(&slot);
    let processor = BoxProcessor::new(ProcessorFn::new(move |ex: Exchange| {
        let slot = Arc::clone(&slot_for_probe);
        let ack_tx = ack_tx.clone();
        async move {
            *slot.lock().expect("probe slot") = Some(branch_concurrency::current());
            if let Some(tx) = ack_tx {
                let _ = tx.send(()).await;
            }
            Ok(ex)
        }
    }));
    (processor, slot)
}

fn probe_step() -> (BuilderStep, ProbeSlot) {
    let (processor, slot) = probe_processor(None);
    (BuilderStep::Processor(OpaqueProcessor(processor)), slot)
}

fn probe_step_with_ack(ack_tx: mpsc::Sender<()>) -> (BuilderStep, ProbeSlot) {
    let (processor, slot) = probe_processor(Some(ack_tx));
    (BuilderStep::Processor(OpaqueProcessor(processor)), slot)
}

fn recorded(slot: &ProbeSlot) -> Option<BranchConcurrency> {
    *slot.lock().expect("probe slot")
}

fn default_controller() -> DefaultRouteController {
    DefaultRouteController::new(
        Arc::new(Mutex::new(Registry::new())),
        Arc::new(NoopPlatformService::default()),
    )
}

fn cooperative_controller() -> DefaultRouteController {
    let mut controller = default_controller();
    controller.set_branch_concurrency(BranchConcurrency::Cooperative);
    controller
}

fn cooperative_controller_with_timer() -> DefaultRouteController {
    let registry = Arc::new(Mutex::new(Registry::new()));
    registry
        .lock()
        .expect("registry lock")
        .register(Arc::new(TimerComponent::new()));
    let mut controller =
        DefaultRouteController::new(registry, Arc::new(NoopPlatformService::default()));
    controller.set_branch_concurrency(BranchConcurrency::Cooperative);
    controller
}

fn register_simple_language(controller: &mut DefaultRouteController) {
    controller.languages.lock().expect("languages lock").insert(
        "simple".into(),
        LanguageEntry::registered(Arc::new(SimpleLanguage::new())),
    );
}

async fn drive_probe(processor: &mut BoxProcessor) {
    processor.ready().await.expect("processor ready");
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        processor.call(Exchange::new(Message::new("probe"))),
    )
    .await
    .expect("probe pipeline call timed out")
    .expect("probe pipeline call failed");
}

/// Registration installs the host-selected mode on the registered pipeline.
///
/// Removal-failure property: removing the registration wrapper in
/// `build_managed_route` leaves the direct pipeline call observing the default
/// `Tasks` mode, so this assertion fails.
#[tokio::test]
async fn registration_installs_host_branch_mode() {
    let mut controller = cooperative_controller();
    let (step, slot) = probe_step();
    controller
        .add_route(
            RouteDefinition::new("timer:tick?period=60000", vec![step])
                .with_route_id("registration-mode"),
        )
        .await
        .expect("add route");
    let mut pipeline = controller
        .get_pipeline("registration-mode")
        .expect("registered pipeline");
    drive_probe(&mut pipeline).await;
    assert_eq!(
        recorded(&slot),
        Some(BranchConcurrency::Cooperative),
        "registered pipeline must carry the host-selected Cooperative mode"
    );
}

/// Compilation installs the host-selected mode on the compiled pipeline.
///
/// Removal-failure property: removing the compilation wrapper in
/// `compile_route_impl` leaves the direct pipeline call observing the default
/// `Tasks` mode, so this assertion fails.
#[tokio::test]
async fn compilation_installs_host_branch_mode() {
    let controller = cooperative_controller();
    let (step, slot) = probe_step();
    let mut pipeline = controller
        .compile_route_definition(
            RouteDefinition::new("timer:tick?period=60000", vec![step])
                .with_route_id("compilation-mode"),
        )
        .expect("compile route");
    drive_probe(&mut pipeline).await;
    assert_eq!(
        recorded(&slot),
        Some(BranchConcurrency::Cooperative),
        "compiled pipeline must carry the host-selected Cooperative mode"
    );
}

/// Hot-reload swap carries the host mode into the swapped pipeline.
///
/// The old and new pipelines use distinct probes, and the swap is driven
/// through the production [`execute_reload_actions`] seam; its completion is
/// the awaited executor result.
///
/// Removal-failure property: removing the compilation wrapper in
/// `compile_route_impl` (used by the dry compilation inside `apply_swap`)
/// leaves the swapped pipeline's direct call observing the default `Tasks`
/// mode, so this assertion fails.
#[tokio::test]
async fn hot_reload_swap_carries_host_branch_mode() {
    let mut ctx = CamelContext::builder()
        .branch_concurrency(BranchConcurrency::Cooperative)
        .build()
        .await
        .expect("build context");
    ctx.register_component(TimerComponent::new());
    ctx.start().await.expect("start context");

    let route_id = "hot-reload-mode";
    let (old_step, old_slot) = probe_step();
    ctx.add_route_definition(
        RouteDefinition::new("timer:tick?period=60000", vec![old_step]).with_route_id(route_id),
    )
    .await
    .expect("add route");

    let handle = ctx.runtime_execution_handle();
    let mut old_pipeline = handle
        .controller
        .get_pipeline(route_id)
        .await
        .expect("get old pipeline")
        .expect("old pipeline present");

    let (new_step, new_slot) = probe_step();
    let new_def =
        RouteDefinition::new("timer:tick?period=60000", vec![new_step]).with_route_id(route_id);
    let errors = tokio::time::timeout(
        Duration::from_secs(5),
        execute_reload_actions(
            vec![ReloadAction::Swap {
                route_id: route_id.into(),
            }],
            vec![new_def],
            &handle,
            Duration::from_secs(2),
            None,
        ),
    )
    .await
    .expect("reload swap timed out");
    assert!(errors.is_empty(), "reload swap errors: {errors:?}");

    let mut new_pipeline = handle
        .controller
        .get_pipeline(route_id)
        .await
        .expect("get new pipeline")
        .expect("new pipeline present");
    drive_probe(&mut old_pipeline).await;
    drive_probe(&mut new_pipeline).await;
    assert_eq!(
        recorded(&old_slot),
        Some(BranchConcurrency::Cooperative),
        "old pipeline carried the host-selected Cooperative mode"
    );
    assert_eq!(
        recorded(&new_slot),
        Some(BranchConcurrency::Cooperative),
        "swapped pipeline must carry the host-selected Cooperative mode"
    );

    ctx.stop().await.expect("stop context");
}

/// Dry-run compilation carries the host mode into the dry pipeline.
///
/// Removal-failure property: removing the compilation wrapper in
/// `compile_route_impl` leaves the dry pipeline's direct call observing the
/// default `Tasks` mode, so this assertion fails.
#[tokio::test]
async fn dry_run_pipeline_carries_host_branch_mode() {
    let controller = cooperative_controller();
    let (step, slot) = probe_step();
    let compiled = controller
        .compile_route_definition_dry_pipeline(
            RouteDefinition::new("timer:tick?period=60000", vec![step])
                .with_route_id("dry-run-mode"),
        )
        .expect("dry compile route");
    let mut pipeline = compiled.processor;
    drive_probe(&mut pipeline).await;
    assert_eq!(
        recorded(&slot),
        Some(BranchConcurrency::Cooperative),
        "dry-run pipeline must carry the host-selected Cooperative mode"
    );
}

struct AggregateProbes {
    pre: ProbeSlot,
    post: ProbeSlot,
}

async fn drive_aggregate_split() -> AggregateProbes {
    let mut controller = cooperative_controller_with_timer();
    let (pre_step, pre_slot) = probe_step();
    let (post_step, post_slot) = probe_step();
    let agg_config = AggregatorConfig::correlate_by("key")
        .complete_on_size_or_timeout(1, Duration::from_secs(2))
        .build()
        .expect("aggregator config");
    let route = RouteDefinition::new(
        "timer:tick?period=60000",
        vec![
            BuilderStep::DeclarativeSetHeader {
                key: "key".into(),
                value: ValueSourceDef::Literal(Value::String("order-1".into())),
            },
            pre_step,
            BuilderStep::Aggregate { config: agg_config },
            post_step,
        ],
    )
    .with_route_id("agg-split-mode");
    controller
        .add_route(route)
        .await
        .expect("add aggregate split route");
    controller
        .start_route("agg-split-mode")
        .await
        .expect("start aggregate split route");
    controller.cohort.open();

    let sender = controller
        .routes
        .get("agg-split-mode")
        .and_then(|route| route.channel_sender.clone())
        .expect("channel sender after start");
    let (reply_tx, reply_rx) = oneshot::channel();
    sender
        .send(ExchangeEnvelope {
            exchange: Exchange::new(Message::new("agg-probe")),
            reply_tx: Some(reply_tx),
            in_flight_claim: None,
        })
        .await
        .expect("send envelope");
    let reply = tokio::time::timeout(Duration::from_secs(2), reply_rx)
        .await
        .expect("aggregate reply timed out")
        .expect("aggregate reply channel closed");
    reply.expect("aggregate split pipeline failed");
    controller
        .stop_route("agg-split-mode")
        .await
        .expect("stop aggregate split route");

    AggregateProbes {
        pre: pre_slot,
        post: post_slot,
    }
}

/// The aggregate-split pre pipeline carries the host-selected mode.
///
/// Removal-failure property: removing the pre-pipeline wrapper in
/// `detect_and_validate_route_split` leaves the pre probe observing the default
/// `Tasks` mode, so this assertion fails.
#[tokio::test]
async fn aggregate_split_pre_pipeline_carries_host_branch_mode() {
    let probes = drive_aggregate_split().await;
    assert_eq!(
        recorded(&probes.pre),
        Some(BranchConcurrency::Cooperative),
        "aggregate-split pre pipeline must carry the host-selected Cooperative mode"
    );
}

/// The aggregate-split post pipeline carries the host-selected mode.
///
/// Removal-failure property: removing the post-pipeline wrapper in
/// `detect_and_validate_route_split` leaves the post probe observing the
/// default `Tasks` mode, so this assertion fails.
#[tokio::test]
async fn aggregate_split_post_pipeline_carries_host_branch_mode() {
    let probes = drive_aggregate_split().await;
    assert_eq!(
        recorded(&probes.post),
        Some(BranchConcurrency::Cooperative),
        "aggregate-split post pipeline must carry the host-selected Cooperative mode"
    );
}

/// The resequencer post-continuation carries the host-selected mode.
///
/// Removal-failure property: removing the continuation wrapper in
/// `detect_and_validate_route_split` leaves the probe inside the continuation
/// observing the default `Tasks` mode, so this assertion fails.
#[tokio::test]
async fn resequencer_continuation_carries_host_branch_mode() {
    let mut controller = cooperative_controller();
    register_simple_language(&mut controller);
    let (ack_tx, mut ack_rx) = mpsc::channel::<()>(4);
    let (post_step, slot) = probe_step_with_ack(ack_tx);
    let route = RouteDefinition::new(
        "timer:tick?period=60000",
        vec![
            BuilderStep::Resequence {
                policy_config: ResequencePolicyConfig {
                    mode: ResequenceMode::Batch {
                        correlation: "${header.id}".into(),
                        sort: "${header.seq}".into(),
                        completion: BatchCompletion::Size(1),
                    },
                },
            },
            post_step,
        ],
    )
    .with_route_id("resequencer-mode");
    let compiled = controller
        .compile_route_definition_pipeline(route, 1)
        .expect("compile resequencer route");
    let mut pipeline = compiled.processor.clone();
    pipeline.ready().await.expect("pipeline ready");
    let mut input = Exchange::new(Message::new("resequencer-probe"));
    input.input.set_header("id", "group-1");
    input.input.set_header("seq", "1");
    let _ack = tokio::time::timeout(Duration::from_secs(2), pipeline.call(input))
        .await
        .expect("resequencer call timed out")
        .expect("resequencer call failed");
    tokio::time::timeout(Duration::from_secs(2), ack_rx.recv())
        .await
        .expect("resequencer continuation ack timed out")
        .expect("resequencer continuation ack channel closed");

    assert_eq!(
        recorded(&slot),
        Some(BranchConcurrency::Cooperative),
        "resequencer continuation must carry the host-selected Cooperative mode"
    );

    tokio::time::timeout(Duration::from_secs(10), async {
        for lifecycle in &compiled.lifecycle {
            lifecycle
                .shutdown(StepShutdownReason::RouteStop)
                .await
                .expect("lifecycle shutdown");
        }
    })
    .await
    .expect("lifecycle shutdown timed out");
}

async fn nested_probe_for(mode: BranchConcurrency) -> Option<BranchConcurrency> {
    let mut controller = if mode == BranchConcurrency::Cooperative {
        cooperative_controller()
    } else {
        default_controller()
    };
    let (step, slot) = probe_step();
    let route = RouteDefinition::new(
        "timer:tick?period=60000",
        vec![BuilderStep::Multicast {
            steps: vec![BuilderStep::Split {
                config: SplitterConfig::new(split_body_lines()).parallel(true),
                steps: vec![step],
            }],
            config: MulticastConfig::new().parallel(true),
        }],
    )
    .with_route_id("nested-mode");
    controller.add_route(route).await.expect("add nested route");
    let mut pipeline = controller
        .get_pipeline("nested-mode")
        .expect("registered nested pipeline");
    pipeline.ready().await.expect("pipeline ready");
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        pipeline.call(Exchange::new(Message::new("a\nb"))),
    )
    .await
    .expect("nested pipeline call timed out")
    .expect("nested pipeline call failed");
    recorded(&slot)
}

/// Nested split inside multicast observes the enclosing host mode.
///
/// No wrapper exists at the nested step itself: the probe inherits the mode
/// installed by the enclosing pipeline wrapper in both selections.
///
/// Removal-failure property: removing the registration wrapper for the
/// Cooperative-selected route leaves the nested probe observing the default
/// `Tasks` mode, so the Cooperative assertion fails.
#[tokio::test]
async fn nested_split_in_multicast_observes_host_mode_both_selections() {
    assert_eq!(
        nested_probe_for(BranchConcurrency::Cooperative).await,
        Some(BranchConcurrency::Cooperative),
        "nested probe must observe the Cooperative host mode"
    );
    assert_eq!(
        nested_probe_for(BranchConcurrency::Tasks).await,
        Some(BranchConcurrency::Tasks),
        "nested probe must observe the Tasks host mode"
    );
}

/// A default-selected pipeline keeps `Tasks` inside a Cooperative ambient scope.
///
/// The pipeline installs its own default wrapper (isolation precedence), so an
/// enclosing manual Cooperative scope must not bleed into this route.
#[tokio::test]
async fn default_pipeline_inline_from_cooperative_scope_stays_default() {
    let mut controller = default_controller();
    let (step, slot) = probe_step();
    controller
        .add_route(
            RouteDefinition::new("timer:tick?period=60000", vec![step])
                .with_route_id("default-isolated"),
        )
        .await
        .expect("add default route");
    let mut pipeline = controller
        .get_pipeline("default-isolated")
        .expect("default pipeline");
    let observed = branch_concurrency::scope(BranchConcurrency::Cooperative, async {
        pipeline.ready().await.expect("pipeline ready");
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            pipeline.call(Exchange::new(Message::new("probe"))),
        )
        .await
        .expect("default pipeline call timed out")
        .expect("pipeline call");
        recorded(&slot)
    })
    .await;
    assert_eq!(
        observed,
        Some(BranchConcurrency::Tasks),
        "default pipeline must stay Tasks even inside an ambient Cooperative scope"
    );
}

/// Context builder non-supervision arm propagates Cooperative into routes.
///
/// Catches an omitted `set_branch_concurrency` in the non-supervision
/// construction arm: the controller would keep `Tasks`, and the registered
/// pipeline's direct call would record `Tasks` instead.
#[tokio::test]
async fn builder_cooperative_flows_through_build_non_supervision_arm() {
    let mut ctx = CamelContext::builder()
        .branch_concurrency(BranchConcurrency::Cooperative)
        .build()
        .await
        .expect("build context");
    let (step, slot) = probe_step();
    let route_id = "builder-non-supervision";
    ctx.add_route_definition(
        RouteDefinition::new("timer:tick?period=60000", vec![step]).with_route_id(route_id),
    )
    .await
    .expect("add route");
    let mut pipeline = ctx
        .runtime_execution_handle()
        .controller
        .get_pipeline(route_id)
        .await
        .expect("get pipeline")
        .expect("pipeline present");
    drive_probe(&mut pipeline).await;
    assert_eq!(
        recorded(&slot),
        Some(BranchConcurrency::Cooperative),
        "non-supervision builder arm must propagate Cooperative to registered routes"
    );
    ctx.stop().await.expect("stop context");
}

/// Context builder supervision arm propagates Cooperative into routes.
///
/// Catches an omitted `set_branch_concurrency` in the supervision construction
/// arm: the controller would keep `Tasks`, and the registered pipeline's direct
/// call would record `Tasks` instead.
#[tokio::test]
async fn builder_cooperative_flows_through_build_supervision_arm() {
    let mut ctx = CamelContext::builder()
        .branch_concurrency(BranchConcurrency::Cooperative)
        .supervision(SupervisionConfig::default())
        .build()
        .await
        .expect("build context");
    let (step, slot) = probe_step();
    let route_id = "builder-supervision";
    ctx.add_route_definition(
        RouteDefinition::new("timer:tick?period=60000", vec![step]).with_route_id(route_id),
    )
    .await
    .expect("add route");
    let mut pipeline = ctx
        .runtime_execution_handle()
        .controller
        .get_pipeline(route_id)
        .await
        .expect("get pipeline")
        .expect("pipeline present");
    drive_probe(&mut pipeline).await;
    assert_eq!(
        recorded(&slot),
        Some(BranchConcurrency::Cooperative),
        "supervision builder arm must propagate Cooperative to registered routes"
    );
    ctx.stop().await.expect("stop context");
}
