use std::collections::HashMap;
use std::hint::black_box;
use std::sync::{Arc, Mutex};

use camel_api::aggregator::AggregatorConfig;
use camel_api::{Body, Exchange, Message, Value};
use camel_processor::AggregatorService;
use camel_processor::aggregator::{
    CAMEL_AGGREGATED_SIZE, CAMEL_AGGREGATOR_PENDING, SharedLanguageRegistry,
};
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

fn build_exchanges(size: usize) -> Vec<Exchange> {
    (0..size)
        .map(|i| {
            let mut ex = Exchange::new(Message::new(format!("msg-{i}")));
            ex.input
                .set_header("corr-id", Value::String("bucket-1".into()));
            ex
        })
        .collect()
}

async fn send_batch(svc: AggregatorService, exchanges: Vec<Exchange>) -> Exchange {
    let mut last = None;
    for ex in exchanges {
        let out = svc
            .clone()
            .oneshot(ex)
            .await
            .expect("aggregator call succeeds");
        last = Some(out);
    }
    last.expect("non-empty batch")
}

fn verify_batch_completion(rt: &tokio::runtime::Runtime, size: usize) {
    let config = AggregatorConfig::correlate_by("corr-id")
        .complete_when_size(size)
        .build()
        .expect("valid aggregator config");
    let (late_tx, _late_rx) = mpsc::channel(1024);
    let registry: SharedLanguageRegistry = Arc::new(Mutex::new(HashMap::new()));
    let cancel = CancellationToken::new();
    let svc = AggregatorService::new(config, late_tx, registry, cancel);
    let expected_last = Value::String(format!("msg-{}", size - 1));

    rt.block_on(async {
        for _ in 0..2 {
            let exchanges = build_exchanges(size);
            for (idx, ex) in exchanges.into_iter().enumerate() {
                let out = svc
                    .clone()
                    .oneshot(ex)
                    .await
                    .expect("aggregator call succeeds");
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

fn bench_aggregator_sizes(c: &mut Criterion) {
    let mut group = c.benchmark_group("aggregator/messages");
    let rt = tokio::runtime::Runtime::new().unwrap();

    for size in [10, 100, 1000] {
        verify_batch_completion(&rt, size);

        let config = AggregatorConfig::correlate_by("corr-id")
            .complete_when_size(size)
            .build()
            .unwrap();
        let (late_tx, _late_rx) = mpsc::channel(1024);
        let registry: SharedLanguageRegistry = Arc::new(Mutex::new(HashMap::new()));
        let cancel = CancellationToken::new();
        let svc = AggregatorService::new(config, late_tx, registry, cancel);

        group.throughput(Throughput::Elements(size as u64));
        group.bench_with_input(BenchmarkId::new("aggregate", size), &size, |b, &size| {
            b.to_async(&rt).iter_batched(
                || build_exchanges(size),
                |exchanges| {
                    let svc = svc.clone();
                    async move { black_box(send_batch(svc, exchanges).await) }
                },
                BatchSize::SmallInput,
            )
        });
    }
    group.finish();
}

criterion_group!(benches, bench_aggregator_sizes);
criterion_main!(benches);
