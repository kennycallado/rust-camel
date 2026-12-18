use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tower::Service;
use tower::ServiceExt;

use camel_api::endpoint_pipeline::{CAMEL_SLIP_ENDPOINT, EndpointPipelineConfig};
use camel_api::recipient_list::RecipientListConfig;
use camel_api::{Body, CamelError, Exchange, Value};

use crate::branch_set::BranchSet;
use crate::endpoint_pipeline::EndpointPipelineService;

#[derive(Clone)]
pub struct RecipientListService {
    config: RecipientListConfig,
    pipeline: EndpointPipelineService,
}

impl RecipientListService {
    pub fn new(
        config: RecipientListConfig,
        endpoint_resolver: camel_api::EndpointResolver,
    ) -> Result<Self, CamelError> {
        config.validate()?;
        let pipeline_config = EndpointPipelineConfig {
            cache_size: EndpointPipelineConfig::from_signed(1000),
            ignore_invalid_endpoints: false,
        };
        Ok(Self {
            config,
            pipeline: EndpointPipelineService::new(endpoint_resolver, pipeline_config),
        })
    }
}

impl Service<Exchange> for RecipientListService {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let config = self.config.clone();
        let pipeline = self.pipeline.clone();

        Box::pin(async move {
            let uris_raw = config.expression.resolve(&exchange).await?;
            if uris_raw.is_empty() {
                return Ok(exchange);
            }

            // H13 Batch 1: cap the resolved-URI list BEFORE any endpoint
            // resolution. A malicious expression yielding millions of URIs
            // would otherwise allocate a Vec of millions of &str references
            // and resolve each one (multicast) or call each one (sequential).
            // The default cap is 1_000 (camel-api::recipient_list).
            let cap = config.max_recipients;
            let uris: Vec<&str> = uris_raw
                .split(&config.delimiter)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .take(cap)
                .collect();
            if uris.is_empty() {
                return Ok(exchange);
            }

            if config.parallel {
                let original_for_aggregate = exchange.branch_clone();
                let mut endpoints_to_call = Vec::with_capacity(uris.len());
                for uri in &uris {
                    if let Some(endpoint) = pipeline.resolve(uri)? {
                        endpoints_to_call.push((uri.to_string(), endpoint));
                    }
                }

                let mut results: Vec<Exchange> = Vec::with_capacity(endpoints_to_call.len());
                let mut join_set = BranchSet::new()?;
                let mut iter = endpoints_to_call.into_iter();
                let raw_limit = config.parallel_limit.unwrap_or(results.capacity());
                let limit = raw_limit.max(1).min(results.capacity().max(1));
                let mut last_parallel_error: Option<CamelError> = None;

                for _ in 0..limit {
                    if let Some((uri, mut endpoint)) = iter.next() {
                        let mut cloned = original_for_aggregate.branch_clone();
                        cloned.set_property(CAMEL_SLIP_ENDPOINT, Value::String(uri));
                        join_set.spawn(
                            async move { endpoint.ready().await?.call(cloned).await },
                            |raw| {
                                Err(CamelError::ProcessorError(format!(
                                    "recipient task panicked: {raw}"
                                )))
                            },
                        );
                    }
                }

                while let Some(result) = join_set.join_next().await {
                    match result {
                        Ok(Ok(ex)) => results.push(ex),
                        Ok(Err(e)) if config.stop_on_exception => {
                            join_set.abort_all();
                            return Err(e);
                        }
                        Ok(Err(e)) => {
                            // stop_on_exception=false: track the representative
                            // error — the last failing task to complete via
                            // join_next order (ADR-0058). Pending tasks continue.
                            last_parallel_error = Some(e);
                        }
                        Err(join_err) if join_err.is_panic() => {
                            // OD-2 (bd rc-u1cak.2): a panicking recipient is a
                            // failed recipient — under stop_on_exception=true it
                            // follows the same fail-fast path as an ordinary
                            // recipient error: abort the outstanding recipients
                            // and return the first failure observed by
                            // join_next (the primary failure is preserved; a
                            // later panic never replaces an already-returned
                            // ordinary error). The zero-success guard below
                            // still covers stop_on_exception=false (ADR-0058):
                            // the panic-mapped error participates in the
                            // representative-error accounting and the remaining
                            // recipients continue.
                            let err = CamelError::ProcessorError(format!(
                                "recipient task panicked: {join_err}"
                            ));
                            if config.stop_on_exception {
                                join_set.abort_all();
                                return Err(err);
                            }
                            last_parallel_error = Some(err);
                        }
                        Err(_) => {} // Cancellation (JoinSet abort); ignore.
                    }

                    if let Some((uri, mut endpoint)) = iter.next() {
                        let mut cloned = original_for_aggregate.branch_clone();
                        cloned.set_property(CAMEL_SLIP_ENDPOINT, Value::String(uri));
                        join_set.spawn(
                            async move { endpoint.ready().await?.call(cloned).await },
                            |raw| {
                                Err(CamelError::ProcessorError(format!(
                                    "recipient task panicked: {raw}"
                                )))
                            },
                        );
                    }
                }

                // ADR-0058: zero-success operational failure. At least one
                // recipient was called and zero returned Ok — report the
                // representative error instead of laundering to Ok(original).
                let zero_success_error = if results.is_empty() {
                    last_parallel_error
                } else {
                    None
                };
                if let Some(err) = zero_success_error {
                    return Err(err);
                }

                exchange = aggregate_results(config.strategy, original_for_aggregate, results);
            } else {
                let mut results: Vec<Exchange> = Vec::new();
                let mut last_error: Option<CamelError> = None;
                let original_for_aggregate = exchange.branch_clone();
                for uri in &uris {
                    let endpoint = match pipeline.resolve(uri)? {
                        Some(e) => e,
                        None => continue,
                    };
                    exchange.set_property(CAMEL_SLIP_ENDPOINT, Value::String(uri.to_string()));
                    let mut endpoint = endpoint;
                    let result = endpoint.ready().await?.call(exchange.branch_clone()).await;
                    match result {
                        Ok(ex) => {
                            results.push(ex.branch_clone());
                            exchange = ex;
                        }
                        Err(e) if config.stop_on_exception => return Err(e),
                        Err(e) => {
                            // stop_on_exception=false: track the iteration-last
                            // error (ADR-0058) and continue to remaining recipients.
                            last_error = Some(e);
                            continue;
                        }
                    }
                }
                // ADR-0058: zero-success operational failure. At least one
                // recipient was called and zero returned Ok — report the
                // iteration-last error instead of laundering to Ok(original),
                // which would poison an outer cache write-back with the inbound body.
                let zero_success_error = if results.is_empty() { last_error } else { None };
                if let Some(err) = zero_success_error {
                    return Err(err);
                }
                exchange = aggregate_results(config.strategy, original_for_aggregate, results);
            }

            Ok(exchange)
        })
    }
}

fn aggregate_results(
    strategy: camel_api::MulticastStrategy,
    original: Exchange,
    results: Vec<Exchange>,
) -> Exchange {
    match strategy {
        camel_api::MulticastStrategy::LastWins => results.into_iter().last().unwrap_or(original),
        camel_api::MulticastStrategy::CollectAll => {
            let bodies: Vec<Value> = results
                .iter()
                .map(|ex| match &ex.input.body {
                    Body::Text(s) => Value::String(s.clone()),
                    Body::Json(v) => v.clone(),
                    Body::Xml(s) => Value::String(s.clone()),
                    Body::Bytes(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
                    Body::Stream(s) => serde_json::json!({
                        "_stream": {
                            "origin": s.metadata.origin,
                            "placeholder": true,
                            "hint": "Materialize exchange body with .into_bytes() before recipient-list aggregation"
                        }
                    }),
                    // Empty and future variants contribute no extractable value.
                    _ => Value::Null,
                })
                .collect();
            let mut result = results.into_iter().last().unwrap_or(original);
            result.input.body = camel_api::Body::from(Value::Array(bodies));
            result
        }
        camel_api::MulticastStrategy::Custom(fn_) => {
            results.into_iter().fold(original, |acc, ex| fn_(acc, ex))
        }
        // Original and any future variant return the original exchange.
        _ => original,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camel_api::MulticastStrategy;
    use camel_api::{BoxProcessor, BoxProcessorExt, CamelError, Message};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use tokio::sync::Mutex;
    use tokio::time::sleep;

    /// Panics when dropped unless the thread is already unwinding.
    ///
    /// Stores the detonation flag *before* panicking so the test can observe
    /// that the drop actually ran. Used to prove that a panicking future-local
    /// drop is contained at the task boundary instead of aborting the process.
    struct DropBomb {
        detonated: Arc<AtomicBool>,
    }

    impl DropBomb {
        fn armed(detonated: Arc<AtomicBool>) -> Self {
            Self { detonated }
        }
    }

    impl Drop for DropBomb {
        fn drop(&mut self) {
            self.detonated.store(true, Ordering::SeqCst);
            // A panic while already unwinding is a double panic and aborts the
            // process; keep every detonation a first, containable panic.
            if !std::thread::panicking() {
                panic!("drop bomb detonated");
            }
        }
    }

    /// Future-local guard that records an incomplete (aborted) execution.
    struct DropGuard {
        completed: Arc<AtomicBool>,
        dropped_incomplete: Arc<AtomicBool>,
    }

    impl Drop for DropGuard {
        fn drop(&mut self) {
            if !self.completed.load(Ordering::SeqCst) {
                self.dropped_incomplete.store(true, Ordering::SeqCst);
            }
        }
    }

    fn mock_resolver() -> camel_api::EndpointResolver {
        Arc::new(|uri: &str| {
            if uri.starts_with("mock:") {
                Some(BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })))
            } else {
                None
            }
        })
    }

    #[tokio::test]
    async fn recipient_list_single_destination() {
        let call_count = Arc::new(AtomicUsize::new(0));
        let count_clone = call_count.clone();

        let resolver = Arc::new(move |uri: &str| {
            if uri == "mock:a" {
                let count = count_clone.clone();
                Some(BoxProcessor::from_fn(move |ex| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a".to_string(),
        )));

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(result.is_ok());
        assert_eq!(call_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn recipient_list_multiple_destinations() {
        let call_count = Arc::new(AtomicUsize::new(0));
        let count_clone = call_count.clone();

        let resolver = Arc::new(move |uri: &str| {
            if uri.starts_with("mock:") {
                let count = count_clone.clone();
                Some(BoxProcessor::from_fn(move |ex| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b,mock:c".to_string(),
        )));

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(result.is_ok());
        assert_eq!(call_count.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn recipient_list_empty_expression() {
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| String::new(),
        )));

        let mut svc = RecipientListService::new(config, mock_resolver()).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn recipient_list_invalid_endpoint_error() {
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "invalid:endpoint".to_string(),
        )));

        let mut svc = RecipientListService::new(config, mock_resolver()).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("Invalid endpoint"));
    }

    #[tokio::test]
    async fn recipient_list_custom_delimiter() {
        use std::sync::Mutex;

        let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        let resolver = {
            let order = order.clone();
            Arc::new(move |uri: &str| {
                let order = order.clone();
                let uri = uri.to_string();
                Some(BoxProcessor::from_fn(move |ex| {
                    order.lock().unwrap().push(uri.clone());
                    Box::pin(async move { Ok(ex) })
                }))
            })
        };

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:x|mock:y|mock:z".to_string(),
        )))
        .delimiter("|");

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        svc.ready().await.unwrap().call(ex).await.unwrap();

        let order = order.lock().unwrap();
        assert_eq!(*order, vec!["mock:x", "mock:y", "mock:z"]);
    }

    #[tokio::test]
    async fn recipient_list_expression_evaluated_once() {
        let expr_count = Arc::new(AtomicUsize::new(0));
        let expr_count_clone = expr_count.clone();

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            move |_ex: &Exchange| {
                expr_count_clone.fetch_add(1, Ordering::SeqCst);
                "mock:a,mock:b".to_string()
            },
        )));

        let mut svc = RecipientListService::new(config, mock_resolver()).unwrap();
        let ex = Exchange::new(Message::new("test"));
        svc.ready().await.unwrap().call(ex).await.unwrap();

        assert_eq!(
            expr_count.load(Ordering::SeqCst),
            1,
            "Expression must be evaluated exactly once"
        );
    }

    #[tokio::test]
    async fn recipient_list_ignores_empty_uri_tokens() {
        let call_count = Arc::new(AtomicUsize::new(0));
        let call_count_clone = call_count.clone();

        let resolver = Arc::new(move |uri: &str| {
            if uri.starts_with("mock:") {
                let count = call_count_clone.clone();
                Some(BoxProcessor::from_fn(move |ex| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| " ,mock:a, ,mock:b,, ".to_string(),
        )));

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let result = svc.ready().await.unwrap().call(ex).await;
        assert!(result.is_ok());
        assert_eq!(call_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn recipient_list_mutation_between_steps() {
        let resolver = Arc::new(|uri: &str| {
            if uri == "mock:mutate" {
                Some(BoxProcessor::from_fn(|mut ex| {
                    ex.input.body = camel_api::Body::Text("mutated".to_string());
                    Box::pin(async move { Ok(ex) })
                }))
            } else if uri == "mock:verify" {
                Some(BoxProcessor::from_fn(|ex| {
                    let body = ex.input.body.as_text().unwrap_or("").to_string();
                    assert_eq!(body, "mutated");
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:mutate,mock:verify".to_string(),
        )));

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("original"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn recipient_list_parallel_executes_concurrently() {
        let records: Arc<Mutex<Vec<(String, Instant, Instant)>>> = Arc::new(Mutex::new(Vec::new()));

        let resolver = {
            let records = records.clone();
            Arc::new(move |uri: &str| {
                if uri.starts_with("mock:") {
                    let records = records.clone();
                    let uri = uri.to_string();
                    Some(BoxProcessor::from_fn(move |ex| {
                        let records = records.clone();
                        let uri = uri.clone();
                        Box::pin(async move {
                            let start = Instant::now();
                            sleep(Duration::from_millis(100)).await;
                            let end = Instant::now();
                            records.lock().await.push((uri, start, end));
                            Ok(ex)
                        })
                    }))
                } else {
                    None
                }
            })
        };

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b,mock:c".to_string(),
        )))
        .parallel(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        svc.ready().await.unwrap().call(ex).await.unwrap();

        let records = tokio::time::timeout(Duration::from_secs(5), records.lock())
            .await
            .expect("records lock timeout");
        assert_eq!(records.len(), 3);

        let mut overlap_found = false;
        for i in 0..records.len() {
            for j in (i + 1)..records.len() {
                let (_, a_start, a_end) = records[i];
                let (_, b_start, b_end) = records[j];
                if a_start < b_end && b_start < a_end {
                    overlap_found = true;
                    break;
                }
            }
            if overlap_found {
                break;
            }
        }

        assert!(overlap_found);
    }

    #[tokio::test]
    async fn recipient_list_parallel_stop_on_exception_returns_error() {
        let resolver = Arc::new(|uri: &str| {
            if uri == "mock:err" {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async { Err(CamelError::ProcessorError("boom".to_string())) })
                }))
            } else if uri.starts_with("mock:") {
                Some(BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:err,mock:c".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let result = svc.ready().await.unwrap().call(ex).await;
        assert!(matches!(result, Err(CamelError::ProcessorError(msg)) if msg == "boom"));
    }

    #[tokio::test]
    async fn recipient_list_parallel_limit_respects_limit() {
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b,mock:c,mock:d".to_string(),
        )))
        .parallel(true)
        .parallel_limit(2);

        let resolver = Arc::new(|uri: &str| {
            if uri.starts_with("mock:") {
                Some(BoxProcessor::from_fn(|ex| {
                    Box::pin(async move {
                        sleep(Duration::from_millis(100)).await;
                        Ok(ex)
                    })
                }))
            } else {
                None
            }
        });

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("test"));
        let start = Instant::now();
        svc.ready().await.unwrap().call(ex).await.unwrap();
        let elapsed = start.elapsed();

        assert!(elapsed >= Duration::from_millis(180));
        assert!(elapsed < Duration::from_millis(350));
    }

    #[tokio::test]
    async fn recipient_list_collect_all_strategy() {
        let resolver = Arc::new(|uri: &str| {
            if uri == "mock:a" {
                Some(BoxProcessor::from_fn(|mut ex| {
                    ex.input.body = Body::Text("a".to_string());
                    Box::pin(async move { Ok(ex) })
                }))
            } else if uri == "mock:b" {
                Some(BoxProcessor::from_fn(|mut ex| {
                    ex.input.body = Body::Text("b".to_string());
                    Box::pin(async move { Ok(ex) })
                }))
            } else if uri == "mock:c" {
                Some(BoxProcessor::from_fn(|mut ex| {
                    ex.input.body = Body::Text("c".to_string());
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b,mock:c".to_string(),
        )))
        .strategy(MulticastStrategy::CollectAll);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("seed"));
        let result = svc.ready().await.unwrap().call(ex).await.unwrap();

        assert_eq!(
            result.input.body,
            Body::from(Value::Array(vec![
                Value::String("a".to_string()),
                Value::String("b".to_string()),
                Value::String("c".to_string()),
            ]))
        );
    }

    #[tokio::test]
    async fn recipient_list_original_strategy() {
        let resolver = Arc::new(|uri: &str| {
            if uri.starts_with("mock:") {
                let label = uri.to_string();
                Some(BoxProcessor::from_fn(move |mut ex| {
                    let label = label.clone();
                    ex.input.body = Body::Text(format!("mutated-{label}"));
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b,mock:c".to_string(),
        )))
        .strategy(MulticastStrategy::Original);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("original"));
        let result = svc.ready().await.unwrap().call(ex).await.unwrap();

        assert_eq!(result.input.body.as_text(), Some("original"));
    }

    // ── H13 Batch 1: cap resolved-URI count ──────────────────────────

    /// H13: an expression yielding millions of URIs is truncated to
    /// `max_recipients` before endpoint resolution. The test uses a
    /// cap of 4 to keep the test fast; the principle (cap the list) is
    /// what Batch 1 enforces. The default cap is 1_000 in camel-api.
    #[tokio::test]
    async fn test_huge_recipient_list_is_capped() {
        let call_count = Arc::new(AtomicUsize::new(0));
        let count_clone = call_count.clone();

        let resolver = Arc::new(move |uri: &str| {
            if uri.starts_with("mock:") {
                let count = count_clone.clone();
                Some(BoxProcessor::from_fn(move |ex| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async move { Ok(ex) })
                }))
            } else {
                None
            }
        });

        // Build the untrusted payload: 1_000_000 URIs as one string.
        let mut many = String::with_capacity(8 * 1_000_000);
        for i in 0..1_000_000 {
            if i > 0 {
                many.push(',');
            }
            many.push_str(&format!("mock:k{i}"));
        }

        // Disposition-5 pattern: the untrusted data flows FROM the exchange
        // (a header on the inbound message), NOT from a captured variable.
        // The expression reads it off the passed `&Exchange` — this is what
        // makes the cap an untrusted-data-validation control, not a local
        // limit.
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |ex: &Exchange| {
                ex.input
                    .header("CamelRecipients")
                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                    .unwrap_or_default()
            },
        )))
        .max_recipients(4);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let mut ex = Exchange::new(Message::new("test"));
        ex.input.set_header("CamelRecipients", Value::String(many));
        let result = svc.ready().await.unwrap().call(ex).await;
        assert!(result.is_ok(), "capped execution should still succeed");
        assert_eq!(
            call_count.load(Ordering::SeqCst),
            4,
            "must resolve at most max_recipients (4) endpoints"
        );
    }

    #[tokio::test]
    async fn recipient_list_last_wins_strategy() {
        let payloads: Arc<HashMap<String, String>> = Arc::new(HashMap::from([
            ("mock:a".to_string(), "first".to_string()),
            ("mock:b".to_string(), "second".to_string()),
            ("mock:c".to_string(), "third".to_string()),
        ]));

        let resolver = {
            let payloads = payloads.clone();
            Arc::new(move |uri: &str| {
                if let Some(payload) = payloads.get(uri) {
                    let payload = payload.clone();
                    Some(BoxProcessor::from_fn(move |mut ex| {
                        let payload = payload.clone();
                        ex.input.body = Body::Text(payload);
                        Box::pin(async move { Ok(ex) })
                    }))
                } else {
                    None
                }
            })
        };

        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b,mock:c".to_string(),
        )))
        .strategy(MulticastStrategy::LastWins);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("seed"));
        let result = svc.ready().await.unwrap().call(ex).await.unwrap();

        assert_eq!(result.input.body.as_text(), Some("third"));
    }

    // ── ADR-0058: zero-success operational failure must not launder to Ok(original) ─

    fn err_resolver(uri_to_err: Vec<(&'static str, CamelError)>) -> camel_api::EndpointResolver {
        Arc::new(move |uri: &str| {
            for (pattern, err) in &uri_to_err {
                if uri == *pattern {
                    let err = err.clone();
                    return Some(BoxProcessor::from_fn(move |_ex| {
                        let err = err.clone();
                        Box::pin(async move { Err(err) })
                    }));
                }
            }
            None
        })
    }

    #[tokio::test]
    async fn recipient_list_sequential_all_failed_returns_err() {
        // ADR-0058: zero-success sequential. One recipient errors; zero Ok.
        // MUST return Err, not Ok(original) (which would poison an outer cache).
        let resolver = err_resolver(vec![(
            "mock:a",
            CamelError::Config(String::from("seq-all-failed")),
        )]);
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a".to_string(),
        )))
        .strategy(MulticastStrategy::LastWins);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let mut ex = Exchange::new(Message::new("timer:t tick #1"));
        ex.input.body = Body::Text(String::from("timer:t tick #1"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(
            result.is_err(),
            "zero-success recipient_list must return Err, not Ok(original)"
        );
        assert!(
            matches!(result, Err(CamelError::Config(m)) if m == "seq-all-failed"),
            "returned error must carry the iteration-last error"
        );
    }

    #[tokio::test]
    async fn recipient_list_parallel_all_failed_returns_err() {
        // ADR-0058: zero-success parallel. Two recipients error; zero Ok.
        // MUST return a representative Err, not Ok(original).
        let resolver = err_resolver(vec![
            ("mock:a", CamelError::Config(String::from("par-err-a"))),
            ("mock:b", CamelError::Config(String::from("par-err-b"))),
        ]);
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b".to_string(),
        )))
        .strategy(MulticastStrategy::LastWins)
        .parallel(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(
            result.is_err(),
            "zero-success parallel recipient_list must return Err, not Ok(original)"
        );
    }

    #[tokio::test]
    async fn recipient_list_parallel_last_error_is_join_next_order() {
        // ADR-0058 last-error determinism: the representative error is the one
        // from the task returned by the last `JoinSet::join_next` that completed
        // with an error. mock:a errors immediately; mock:b awaits a oneshot
        // signal then errors. The test sends the signal after a brief yield so
        // mock:a completes first → join_next order yields mock:b's error last.
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let rx = Arc::new(tokio::sync::Mutex::new(Some(rx)));
        let resolver: camel_api::EndpointResolver = Arc::new(move |uri: &str| {
            if uri == "mock:a" {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async move { Err(CamelError::Config(String::from("par-err-a"))) })
                }))
            } else if uri == "mock:b" {
                let rx = rx.clone();
                Some(BoxProcessor::from_fn(move |_ex| {
                    let rx = rx.clone();
                    Box::pin(async move {
                        // Wait for the test's signal before completing.
                        let mut lock = rx.lock().await;
                        if let Some(rx) = lock.take() {
                            let _ = rx.await;
                        }
                        Err(CamelError::Config(String::from("par-err-b")))
                    })
                }))
            } else {
                None
            }
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b".to_string(),
        )))
        .strategy(MulticastStrategy::LastWins)
        .parallel(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));

        // Drive the call concurrently; release mock:b after mock:a has had a
        // chance to error first.
        let join = tokio::spawn(async move { svc.ready().await.unwrap().call(ex).await });
        // Yield the runtime so mock:a (synchronous Err) completes before mock:b.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let _ = tx.send(());
        let result = tokio::time::timeout(Duration::from_secs(5), join)
            .await
            .expect("join timeout")
            .unwrap();

        assert!(
            matches!(result, Err(CamelError::Config(ref m)) if m == "par-err-b"),
            "representative error must be the last failing task to complete (mock:b), got: {result:?}"
        );
    }

    #[tokio::test]
    async fn recipient_list_partial_success_aggregates_and_returns_ok() {
        // ADR-0058: partial success (>=1 Ok) MUST aggregate over successes and
        // return Ok. The invariant fires only on ZERO successes.
        let call_count = Arc::new(AtomicUsize::new(0));
        let ok_count = call_count.clone();
        let resolver: camel_api::EndpointResolver = Arc::new(move |uri: &str| {
            if uri == "mock:ok" {
                let c = ok_count.clone();
                Some(BoxProcessor::from_fn(move |mut ex| {
                    c.fetch_add(1, Ordering::SeqCst);
                    ex.input.body = Body::Text(String::from("ok-body"));
                    Box::pin(async move { Ok(ex) })
                }))
            } else if uri == "mock:fail" {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async move { Err(CamelError::Config(String::from("partial-fail"))) })
                }))
            } else {
                None
            }
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:fail,mock:ok".to_string(),
        )))
        .strategy(MulticastStrategy::LastWins);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(
            result.is_ok(),
            "partial success must return Ok, got: {result:?}"
        );
        assert_eq!(call_count.load(Ordering::SeqCst), 1);
        assert_eq!(result.unwrap().input.body.as_text(), Some("ok-body"));
    }

    #[tokio::test]
    async fn recipient_list_parallel_all_panic_returns_err() {
        // ADR-0058 (e_gpt review gap): a parallel recipient_list where every
        // spawned task PANICS produces only JoinError(panic) results. These
        // MUST NOT launder to Ok(original); convert to a representative error
        // so the zero-success guard fires. Cancels (self-induced abort) stay
        // ignored.
        let resolver: camel_api::EndpointResolver = Arc::new(|uri: &str| {
            if uri.starts_with("mock:panic") {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async move {
                        panic!("recipient panicked");
                    })
                }))
            } else {
                None
            }
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:panic1,mock:panic2".to_string(),
        )))
        .strategy(MulticastStrategy::LastWins)
        .parallel(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = svc.ready().await.unwrap().call(ex).await;

        assert!(
            result.is_err(),
            "all-panic parallel recipient_list must return Err, not Ok(original); got: {result:?}"
        );
        assert!(
            matches!(result, Err(CamelError::ProcessorError(_))),
            "panic must surface as a ProcessorError representative"
        );
    }

    #[tokio::test]
    async fn recipient_list_error_fails_step() {
        use camel_api::{BoxValueFuture, RecipientSource};

        let resolver_calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = resolver_calls.clone();
        let resolver: camel_api::EndpointResolver = Arc::new(move |uri: &str| {
            calls_clone.fetch_add(1, Ordering::SeqCst);
            if uri.starts_with("mock:") {
                Some(BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })))
            } else {
                None
            }
        });

        let config = RecipientListConfig::new(RecipientSource::Async(Arc::new(|_: &Exchange| {
            Box::pin(async { Err(CamelError::ProcessorError("recipient boom".into())) })
                as BoxValueFuture
        })));

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let result = svc
            .ready()
            .await
            .unwrap()
            .call(Exchange::new(Message::new("test")))
            .await;

        assert!(
            result.is_err(),
            "a failed recipient expression must fail the step"
        );
        assert_eq!(
            resolver_calls.load(Ordering::SeqCst),
            0,
            "no endpoint may be resolved when the recipient expression fails"
        );
    }

    // ── recipient-panic-stop: panics under stop_on_exception ──────────

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_stop_on_exception_panicking_recipient_aborts_the_rest() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_tx = Arc::new(Mutex::new(Some(release_tx)));
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        let (fire_tx, fire_rx) = tokio::sync::oneshot::channel::<()>();
        let fire_rx = Arc::new(Mutex::new(Some(fire_rx)));
        let completed = Arc::new(AtomicBool::new(false));
        let dropped_incomplete = Arc::new(AtomicBool::new(false));

        let resolver: camel_api::EndpointResolver = {
            let started_tx = started_tx.clone();
            let release_tx = release_tx.clone();
            let release_rx = release_rx.clone();
            let fire_rx = fire_rx.clone();
            let completed = completed.clone();
            let dropped_incomplete = dropped_incomplete.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:slow" {
                    let started_tx = started_tx.clone();
                    let release_rx = release_rx.clone();
                    let completed = completed.clone();
                    let dropped_incomplete = dropped_incomplete.clone();
                    Some(BoxProcessor::from_fn(move |ex| {
                        let started_tx = started_tx.clone();
                        let release_rx = release_rx.clone();
                        let completed = completed.clone();
                        let dropped_incomplete = dropped_incomplete.clone();
                        Box::pin(async move {
                            if let Some(tx) = started_tx.lock().await.take() {
                                let _ = tx.send(());
                            }
                            let guard = DropGuard {
                                completed: completed.clone(),
                                dropped_incomplete,
                            };
                            if let Some(rx) = release_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            let _keep = guard;
                            completed.store(true, Ordering::SeqCst);
                            Ok(ex)
                        })
                    }))
                } else if uri == "mock:panic" {
                    let fire_rx = fire_rx.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let fire_rx = fire_rx.clone();
                        Box::pin(async move {
                            // Gated on the test: an un-gated panic can be polled
                            // and observed before mock:slow is ever polled.
                            if let Some(rx) = fire_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            panic!("recipient panicked");
                        })
                    }))
                } else if uri == "mock:probe" {
                    let release_tx = release_tx.clone();
                    Some(BoxProcessor::from_fn(move |ex| {
                        let release_tx = release_tx.clone();
                        Box::pin(async move {
                            if let Some(tx) = release_tx.lock().await.take() {
                                let _ = tx.send(());
                            }
                            Ok(ex)
                        })
                    }))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:slow,mock:panic,mock:probe".to_string(),
        )))
        .parallel(true)
        .parallel_limit(2)
        .stop_on_exception(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let handle = tokio::spawn(async move { svc.ready().await.unwrap().call(ex).await });

        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("mock:slow must start within 2s")
            .expect("mock:slow start sender dropped");
        let _ = fire_tx.send(());
        let result = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("recipient list call must not hang")
            .expect("call task must not panic");
        let completed_now = completed.load(Ordering::SeqCst);
        assert!(
            matches!(
                &result,
                Err(CamelError::ProcessorError(msg)) if msg.contains("recipient task panicked")
            ) && !completed_now,
            "a panicking recipient under stop_on_exception must abort the rest and return a panic error; got result {result:?}, completed={completed_now}"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if dropped_incomplete.load(Ordering::SeqCst) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("mock:slow must be dropped before completing");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_panic_and_error_race_first_failure_wins() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));
        let started_rx = Arc::new(Mutex::new(Some(started_rx)));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));

        let resolver: camel_api::EndpointResolver = {
            let started_tx = started_tx.clone();
            let started_rx = started_rx.clone();
            let release_rx = release_rx.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:slow-panic" {
                    let started_tx = started_tx.clone();
                    let release_rx = release_rx.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let started_tx = started_tx.clone();
                        let release_rx = release_rx.clone();
                        Box::pin(async move {
                            if let Some(tx) = started_tx.lock().await.take() {
                                let _ = tx.send(());
                            }
                            if let Some(rx) = release_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            panic!("late panic");
                        })
                    }))
                } else if uri == "mock:err" {
                    let started_rx = started_rx.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let started_rx = started_rx.clone();
                        Box::pin(async move {
                            // Gate the primary error on the panicking task's
                            // start so the first failure is deterministic.
                            if let Some(rx) = started_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            Err(CamelError::ProcessorError("boom".to_string()))
                        })
                    }))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:err,mock:slow-panic".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            svc.ready().await.unwrap().call(ex).await
        })
        .await
        .expect("recipient list call must not hang");
        assert!(
            matches!(result, Err(CamelError::ProcessorError(ref m)) if m == "boom"),
            "the first observed failure must be returned, not the later panic; got: {result:?}"
        );
        // Keep the never-sent release sender bound so the aborted slow task
        // cannot resume and panic.
        let _ = release_tx;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_stop_on_exception_false_panicking_recipient_others_complete() {
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        let completed = Arc::new(AtomicBool::new(false));

        let resolver: camel_api::EndpointResolver = {
            let release_rx = release_rx.clone();
            let completed = completed.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:panic" {
                    Some(BoxProcessor::from_fn(|_ex| {
                        Box::pin(async move {
                            panic!("recipient panicked");
                        })
                    }))
                } else if uri == "mock:slow-ok" {
                    let release_rx = release_rx.clone();
                    let completed = completed.clone();
                    Some(BoxProcessor::from_fn(move |mut ex| {
                        let release_rx = release_rx.clone();
                        let completed = completed.clone();
                        Box::pin(async move {
                            if let Some(rx) = release_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            completed.store(true, Ordering::SeqCst);
                            ex.input.body = Body::Text("ok-body".to_string());
                            Ok(ex)
                        })
                    }))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:panic,mock:slow-ok".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(false)
        .strategy(MulticastStrategy::LastWins);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let handle = tokio::spawn(async move { svc.ready().await.unwrap().call(ex).await });

        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let _ = release_tx.send(());
        let result = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("recipient list call must not hang")
            .expect("call task must not panic");
        assert!(
            result.is_ok(),
            "stop_on_exception=false must let the remaining recipient complete; got: {result:?}"
        );
        assert_eq!(
            result.unwrap().input.body.as_text(),
            Some("ok-body"),
            "the successful recipient's body must be aggregated via LastWins"
        );
        assert!(
            completed.load(Ordering::SeqCst),
            "the remaining recipient must be allowed to complete"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_panicking_endpoint_drop_does_not_escape_and_does_not_launder_ok() {
        let detonated = Arc::new(AtomicBool::new(false));

        let resolver: camel_api::EndpointResolver = {
            let detonated = detonated.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:bomb-ok" {
                    let detonated = detonated.clone();
                    Some(BoxProcessor::from_fn(move |ex| {
                        // Arm as a local of the returned future, never on the
                        // endpoint instance: the pipeline cache clones the
                        // endpoint on insert and a Drop-armed clone would
                        // detonate outside the task at service drop.
                        let bomb = DropBomb::armed(detonated.clone());
                        Box::pin(async move {
                            let _keep = bomb;
                            Ok(ex)
                        })
                    }))
                } else if uri == "mock:ok" {
                    Some(BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:bomb-ok,mock:ok".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            svc.ready().await.unwrap().call(ex).await
        })
        .await
        .expect("recipient list call must not hang");
        assert!(
            matches!(
                &result,
                Err(CamelError::ProcessorError(msg)) if msg.contains("recipient task panicked")
            ),
            "a panicking recipient drop must surface as an error, not launder the other Ok to a partial result; got: {result:?}"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if detonated.load(Ordering::SeqCst) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the drop bomb must detonate inside the task");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_aborted_panicking_drop_does_not_abort_the_process() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));
        let started_rx = Arc::new(Mutex::new(Some(started_rx)));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        let detonated = Arc::new(AtomicBool::new(false));

        let resolver: camel_api::EndpointResolver = {
            let started_tx = started_tx.clone();
            let started_rx = started_rx.clone();
            let release_rx = release_rx.clone();
            let detonated = detonated.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:bomb-slow" {
                    let started_tx = started_tx.clone();
                    let release_rx = release_rx.clone();
                    let detonated = detonated.clone();
                    Some(BoxProcessor::from_fn(move |ex| {
                        // Future-local bomb: detonates when the abort drops the
                        // task future, not when the test's endpoint is dropped.
                        let bomb = DropBomb::armed(detonated.clone());
                        let started_tx = started_tx.clone();
                        let release_rx = release_rx.clone();
                        Box::pin(async move {
                            let _keep = bomb;
                            if let Some(tx) = started_tx.lock().await.take() {
                                let _ = tx.send(());
                            }
                            if let Some(rx) = release_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            Ok(ex)
                        })
                    }))
                } else if uri == "mock:err" {
                    let started_rx = started_rx.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let started_rx = started_rx.clone();
                        Box::pin(async move {
                            // Gate the primary error on the bomb task running.
                            if let Some(rx) = started_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            Err(CamelError::ProcessorError("boom".to_string()))
                        })
                    }))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:bomb-slow,mock:err".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(true);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            svc.ready().await.unwrap().call(ex).await
        })
        .await
        .expect("recipient list call must not hang");
        assert!(
            matches!(result, Err(CamelError::ProcessorError(ref m)) if m == "boom"),
            "the primary failure must survive the aborted bomb task; got: {result:?}"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if detonated.load(Ordering::SeqCst) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the aborted task must drop its bomb inside the task");
        // Keep the never-sent release sender bound (not dropped): the test
        // must observe the abort path, not a released sender.
        let _ = release_tx;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn parallel_success_results_follow_completion_order() {
        let resolver: camel_api::EndpointResolver = Arc::new(|uri: &str| {
            let body = match uri {
                "mock:a" => "A",
                "mock:b" => "B",
                _ => return None,
            };
            Some(BoxProcessor::from_fn(move |mut ex| {
                ex.input.body = Body::Text(body.to_string());
                Box::pin(async move { Ok(ex) })
            }))
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b".to_string(),
        )))
        .parallel(true)
        .parallel_limit(1)
        .strategy(MulticastStrategy::CollectAll);

        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let ex = Exchange::new(Message::new("inbound"));
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            svc.ready().await.unwrap().call(ex).await
        })
        .await
        .expect("recipient list call must not hang")
        .expect("both recipients succeed");
        assert_eq!(
            result.input.body,
            Body::Json(Value::Array(vec![
                Value::String("A".to_string()),
                Value::String("B".to_string()),
            ])),
            "collect-all parallel results must follow completion order"
        );
    }

    // ── Tests: host-selected branch concurrency mode ────────────────────

    #[test]
    fn recipient_list_parallel_cooperative_without_runtime_works() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        fn parallel_service(invocations: &Arc<AtomicUsize>) -> RecipientListService {
            let invocations_for_resolver = Arc::clone(invocations);
            let resolver: camel_api::EndpointResolver = Arc::new(move |uri: &str| {
                if uri.starts_with("mock:") {
                    let invocations = Arc::clone(&invocations_for_resolver);
                    Some(BoxProcessor::from_fn(move |ex| {
                        let invocations = invocations.clone();
                        Box::pin(async move {
                            invocations.fetch_add(1, Ordering::SeqCst);
                            Ok(ex)
                        })
                    }))
                } else {
                    None
                }
            });
            let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
                |_ex: &Exchange| "mock:a,mock:b,mock:c".to_string(),
            )))
            .parallel(true)
            .strategy(MulticastStrategy::LastWins);
            RecipientListService::new(config, resolver).unwrap()
        }

        let cooperative_invocations = Arc::new(AtomicUsize::new(0));
        let mut cooperative_svc = parallel_service(&cooperative_invocations);
        let cooperative = block_on(scope(BranchConcurrency::Cooperative, async {
            cooperative_svc
                .ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("test")))
                .await
        }));

        let tasks_invocations = Arc::new(AtomicUsize::new(0));
        let mut tasks_svc = parallel_service(&tasks_invocations);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build current-thread runtime for the Tasks comparison");
        let tasks = runtime.block_on(scope(BranchConcurrency::Tasks, async {
            tasks_svc
                .ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("test")))
                .await
        }));

        assert_eq!(
            cooperative_invocations.load(Ordering::SeqCst),
            3,
            "cooperative mode must run every recipient"
        );
        assert_eq!(
            tasks_invocations.load(Ordering::SeqCst),
            3,
            "Tasks mode must run every recipient"
        );
        let coop_ex = cooperative.expect("cooperative mode must succeed without a runtime");
        let tasks_ex = tasks.expect("Tasks mode must succeed under a runtime");
        assert_eq!(
            coop_ex.input.body,
            Body::Text("test".to_string()),
            "cooperative result must carry the aggregated body"
        );
        assert_eq!(
            coop_ex.input.body, tasks_ex.input.body,
            "cooperative result must match the Tasks path"
        );
    }

    #[test]
    fn recipient_list_cooperative_panicking_recipient_contained_both_stop_flags() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        // stop_on_exception = true: the contained panic fails fast and cancels
        // the still-pending slow recipient.
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));
        let started_rx = Arc::new(Mutex::new(Some(started_rx)));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        let completed = Arc::new(AtomicBool::new(false));
        let dropped_incomplete = Arc::new(AtomicBool::new(false));
        let resolver: camel_api::EndpointResolver = {
            let started_tx = started_tx.clone();
            let started_rx = started_rx.clone();
            let release_rx = release_rx.clone();
            let completed = completed.clone();
            let dropped_incomplete = dropped_incomplete.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:panic" {
                    let started_rx = started_rx.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let started_rx = started_rx.clone();
                        Box::pin(async move {
                            // Gate the panic on the slow recipient starting so
                            // the slow future is live before fail-fast aborts it.
                            if let Some(rx) = started_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            panic!("recipient panicked");
                        })
                    }))
                } else if uri == "mock:slow" {
                    let started_tx = started_tx.clone();
                    let release_rx = release_rx.clone();
                    let completed = completed.clone();
                    let dropped_incomplete = dropped_incomplete.clone();
                    Some(BoxProcessor::from_fn(move |ex| {
                        let started_tx = started_tx.clone();
                        let release_rx = release_rx.clone();
                        let completed = completed.clone();
                        let dropped_incomplete = dropped_incomplete.clone();
                        Box::pin(async move {
                            let guard = DropGuard {
                                completed: completed.clone(),
                                dropped_incomplete,
                            };
                            if let Some(tx) = started_tx.lock().await.take() {
                                let _ = tx.send(());
                            }
                            if let Some(rx) = release_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            let _keep = guard;
                            completed.store(true, Ordering::SeqCst);
                            Ok(ex)
                        })
                    }))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:slow,mock:panic".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(true);
        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            svc.ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("inbound")))
                .await
        }));
        assert!(
            matches!(
                &result,
                Err(CamelError::ProcessorError(msg))
                    if msg.contains("recipient task panicked")
                        && msg.contains("recipient panicked")
            ),
            "a cooperative panicking recipient under stop_on_exception must fail fast with the panic error; got: {result:?}"
        );
        assert!(
            !completed.load(Ordering::SeqCst),
            "the pending slow recipient must be cancelled, not completed"
        );
        assert!(
            dropped_incomplete.load(Ordering::SeqCst),
            "the cancelled slow recipient must be dropped before completing"
        );
        // Keep the never-sent release sender bound (not dropped): the test
        // must observe the cancellation path, not a released sender.
        let _ = release_tx;

        // stop_on_exception = false: the panic is recorded as the
        // representative error, the remaining recipient completes.
        let resolver: camel_api::EndpointResolver = Arc::new(|uri: &str| {
            if uri == "mock:panic" {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async move {
                        panic!("recipient panicked");
                    })
                }))
            } else if uri == "mock:slow-ok" {
                Some(BoxProcessor::from_fn(|mut ex| {
                    Box::pin(async move {
                        ex.input.body = Body::Text("ok-body".to_string());
                        Ok(ex)
                    })
                }))
            } else {
                None
            }
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:panic,mock:slow-ok".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(false)
        .strategy(MulticastStrategy::LastWins);
        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            svc.ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("inbound")))
                .await
        }));
        let ex = result.expect(
            "stop_on_exception=false must let the remaining cooperative recipient complete",
        );
        assert_eq!(
            ex.input.body,
            Body::Text("ok-body".to_string()),
            "the successful recipient's body must be aggregated via LastWins"
        );

        // stop_on_exception = false with zero successful recipients: the
        // recorded panic still fails the step (ADR-0058 zero-success guard).
        let resolver: camel_api::EndpointResolver = Arc::new(|uri: &str| {
            if uri == "mock:panic" {
                Some(BoxProcessor::from_fn(|_ex| {
                    Box::pin(async move {
                        panic!("recipient panicked");
                    })
                }))
            } else {
                None
            }
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:panic".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(false);
        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            svc.ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("inbound")))
                .await
        }));
        assert!(
            matches!(
                &result,
                Err(CamelError::ProcessorError(msg)) if msg.contains("recipient task panicked")
            ),
            "zero-success cooperative recipients must return the panic representative error; got: {result:?}"
        );
    }

    #[test]
    fn recipient_list_cooperative_disposal_panic_preserves_primary_error() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_tx = Arc::new(Mutex::new(Some(started_tx)));
        let started_rx = Arc::new(Mutex::new(Some(started_rx)));
        let detonated = Arc::new(AtomicBool::new(false));
        let resolver: camel_api::EndpointResolver = {
            let started_tx = started_tx.clone();
            let started_rx = started_rx.clone();
            let detonated = detonated.clone();
            Arc::new(move |uri: &str| {
                if uri == "mock:pending" {
                    let started_tx = started_tx.clone();
                    let detonated = detonated.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let started_tx = started_tx.clone();
                        let detonated = detonated.clone();
                        Box::pin(async move {
                            let bomb = DropBomb::armed(detonated);
                            if let Some(tx) = started_tx.lock().await.take() {
                                let _ = tx.send(());
                            }
                            let _keep = bomb;
                            std::future::pending::<Result<Exchange, CamelError>>().await
                        })
                    }))
                } else if uri == "mock:err" {
                    let started_rx = started_rx.clone();
                    Some(BoxProcessor::from_fn(move |_ex| {
                        let started_rx = started_rx.clone();
                        Box::pin(async move {
                            // Gate the primary error on the bomb branch running
                            // so the pending future is live when abort_all runs.
                            if let Some(rx) = started_rx.lock().await.take() {
                                let _ = rx.await;
                            }
                            Err(CamelError::ProcessorError("primary".to_string()))
                        })
                    }))
                } else {
                    None
                }
            })
        };
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:err,mock:pending".to_string(),
        )))
        .parallel(true)
        .stop_on_exception(true);
        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let result = block_on(scope(BranchConcurrency::Cooperative, async {
            svc.ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("inbound")))
                .await
        }));
        assert!(
            matches!(result, Err(CamelError::ProcessorError(ref m)) if m == "primary"),
            "the primary failure must survive disposal of the pending branch; got: {result:?}"
        );
        assert!(
            detonated.load(Ordering::SeqCst),
            "the pending branch's DropBomb must have detonated and been contained"
        );
    }

    #[test]
    fn recipient_list_tasks_without_runtime_fails_typed() {
        use camel_api::branch_concurrency::{BranchConcurrency, scope};
        use futures::executor::block_on;

        let resolver: camel_api::EndpointResolver = Arc::new(|uri: &str| {
            if uri.starts_with("mock:") {
                Some(BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) })))
            } else {
                None
            }
        });
        let config = RecipientListConfig::new(camel_api::RecipientSource::Sync(Arc::new(
            |_ex: &Exchange| "mock:a,mock:b".to_string(),
        )))
        .parallel(true);
        let mut svc = RecipientListService::new(config, resolver).unwrap();
        let result = block_on(scope(BranchConcurrency::Tasks, async {
            svc.ready()
                .await
                .unwrap()
                .call(Exchange::new(Message::new("test")))
                .await
        }));
        match result {
            Err(CamelError::ProcessorError(msg)) => assert!(
                msg.contains("BranchConcurrency::Tasks"),
                "Tasks without a runtime must name BranchConcurrency::Tasks, got: {msg}"
            ),
            other => {
                panic!("Tasks without a runtime must fail with the typed error, got {other:?}")
            }
        }
    }
}
