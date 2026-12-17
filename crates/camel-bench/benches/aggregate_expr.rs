//! Route-level benchmark for the Aggregator EIP with expression-based
//! correlation and completion configuration.
//!
//! The production route compiler builds one `AggregatorService`, wraps it in a
//! `BoxProcessor`, and composes it into a pipeline
//! (`crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs`,
//! `BuilderStep::Aggregate`). This bench reproduces that shape and constructs
//! the pipeline ONCE per input size (setup outside the measured loop), so the
//! numbers isolate per-exchange cost of the compiled expression route rather
//! than service reconstruction.
//!
//! Every exchange pays two expression evaluations: the correlation expression
//! extracts the bucket key and the completion predicate evaluates to false.
//! `Size(N)` is the condition that actually completes the bucket.

use std::collections::HashMap;
use std::hint::black_box;
use std::sync::{Arc, Mutex};

use camel_api::aggregator::{
    AggregatorConfig, CompletionCondition, CompletionMode, CorrelationStrategy,
};
use camel_api::{Body, BoxProcessor, Exchange, Message, SpanKindHint, Value};
use camel_core::route::{CompiledStep, PipelineRuntimeCtx, compose_pipeline};
use camel_language_api::Language;
use camel_language_simple::SimpleLanguage;
use camel_processor::AggregatorService;
use camel_processor::aggregator::{
    AggregateEmission, CAMEL_AGGREGATED_SIZE, CAMEL_AGGREGATOR_PENDING, LanguageEntry,
    SharedLanguageRegistry,
};
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// Registry populated with the `simple` language under the name it advertises,
/// so both the correlation expression and the completion predicate resolve.
fn language_registry() -> SharedLanguageRegistry {
    let simple = SimpleLanguage::new();
    let mut languages: HashMap<String, LanguageEntry> = HashMap::new();
    languages.insert(
        simple.name().to_string(),
        LanguageEntry::registered(Arc::new(simple)),
    );
    Arc::new(Mutex::new(languages))
}

/// Correlate by expression and complete on `Size(size)` while a
/// legal-but-false predicate condition is also configured. The predicate must
/// evaluate on every exchange (cost paid), but never completes a bucket, so
/// each batch of `size` exchanges completes exactly one bucket.
fn aggregator_config(size: usize) -> AggregatorConfig {
    let mut config = AggregatorConfig::correlate_by("corr-id")
        .complete_when_size(size)
        .build()
        .expect("size completion is a valid aggregator config");
    config.correlation = CorrelationStrategy::Expression {
        expr: "${header.corr-id}".into(),
        language: "simple".into(),
    };
    config.completion = CompletionMode::Any(vec![
        CompletionCondition::Size(size),
        CompletionCondition::PredicateExpr {
            expr: "${header.corr-id} == 'never-matches'".into(),
            language: "simple".into(),
        },
    ]);
    config
}

/// Compile the aggregator into the same composed-pipeline shape the route
/// compiler emits. Called once per input size, outside the measured loop.
fn build_pipeline(size: usize) -> (BoxProcessor, mpsc::Receiver<AggregateEmission>) {
    let (late_tx, late_rx) = mpsc::channel(1024);
    let service = AggregatorService::new(
        aggregator_config(size),
        late_tx,
        language_registry(),
        CancellationToken::new(),
    );
    let aggregator_step = CompiledStep::Process {
        kind_hint: SpanKindHint::Internal,
        processor: BoxProcessor::new(service),
        body_contract: None,
        lifecycle: None,
        label: None,
        to_uri: None,
    };
    let pipeline = compose_pipeline(vec![aggregator_step], PipelineRuntimeCtx::compile_time());
    (pipeline, late_rx)
}

fn build_exchanges(size: usize) -> Vec<Exchange> {
    (0..size)
        .map(|i| {
            let mut exchange = Exchange::new(Message::new(format!("msg-{i}")));
            exchange
                .input
                .set_header("corr-id", Value::String("bucket-1".into()));
            exchange
        })
        .collect()
}

async fn send_pipeline_batch(pipeline: BoxProcessor, exchanges: Vec<Exchange>) -> Exchange {
    let mut last = None;
    for exchange in exchanges {
        let out = pipeline
            .clone()
            .oneshot(exchange)
            .await
            .expect("aggregator pipeline call succeeds");
        last = Some(out);
    }
    last.expect("non-empty batch")
}

fn verify_expr_batch_completion(rt: &tokio::runtime::Runtime, size: usize) {
    let (pipeline, _late_rx) = build_pipeline(size);
    let expected_last = Value::String(format!("msg-{}", size - 1));

    rt.block_on(async {
        for _ in 0..2 {
            let exchanges = build_exchanges(size);
            for (idx, exchange) in exchanges.into_iter().enumerate() {
                let out = pipeline
                    .clone()
                    .oneshot(exchange)
                    .await
                    .expect("aggregator pipeline call succeeds");
                if idx + 1 < size {
                    assert_eq!(
                        out.property(CAMEL_AGGREGATOR_PENDING),
                        Some(&serde_json::json!(true)),
                        "exchange {idx} of {size} must remain pending"
                    );
                    assert!(
                        out.property(CAMEL_AGGREGATED_SIZE).is_none(),
                        "pending exchange {idx} must not report aggregated size"
                    );
                } else {
                    assert!(
                        out.property(CAMEL_AGGREGATOR_PENDING).is_none(),
                        "final exchange of {size} must complete the bucket"
                    );
                    assert_eq!(
                        out.property(CAMEL_AGGREGATED_SIZE),
                        Some(&serde_json::json!(size as u64)),
                        "completed exchange must carry expected aggregated size"
                    );
                    assert!(
                        matches!(
                            &out.input.body,
                            Body::Json(Value::Array(items))
                                if items.len() == size
                                    && items.first() == Some(&Value::String("msg-0".into()))
                                    && items.last() == Some(&expected_last)
                        ),
                        "completed body must contain all {size} aggregated items in order"
                    );
                }
            }
        }
    });
}

fn bench_aggregate_expr(c: &mut Criterion) {
    let mut group = c.benchmark_group("integration/aggregate_expr");
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime builds");

    for size in [10usize, 100, 1000] {
        verify_expr_batch_completion(&rt, size);
        let (pipeline, _late_rx) = build_pipeline(size);

        group.throughput(Throughput::Elements(size as u64));
        group.bench_with_input(BenchmarkId::new("aggregate", size), &size, |b, _| {
            b.to_async(&rt).iter_batched(
                || build_exchanges(size),
                |exchanges| {
                    let pipeline = pipeline.clone();
                    async move { black_box(send_pipeline_batch(pipeline, exchanges).await) }
                },
                BatchSize::SmallInput,
            )
        });
    }

    group.finish();
}

criterion_group!(benches, bench_aggregate_expr);
criterion_main!(benches);
