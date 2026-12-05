use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tower::Service;

use crate::error::CamelError;
use crate::exchange::Exchange;

/// A Processor is a Tower Service that transforms an Exchange.
///
/// Any type implementing `Service<Exchange, Response = Exchange, Error = CamelError>`
/// that is also `Clone + Send + Sync + 'static` automatically implements `Processor`.
pub trait Processor:
    Service<Exchange, Response = Exchange, Error = CamelError> + Clone + Send + Sync + 'static
{
}

// Blanket implementation: anything satisfying the bounds is a Processor.
impl<P> Processor for P where
    P: Service<Exchange, Response = Exchange, Error = CamelError> + Clone + Send + Sync + 'static
{
}

/// An identity processor that passes the exchange through unchanged.
#[derive(Debug, Clone)]
pub struct IdentityProcessor;

impl Service<Exchange> for IdentityProcessor {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        Box::pin(async move { Ok(exchange) })
    }
}

/// A type-erased, cloneable processor. This is the main runtime representation
/// of a processor pipeline — a composed chain of Tower Services erased to a
/// single boxed type.
///
/// The erased type is `Send + Sync`, so pipeline snapshots can be shared
/// between threads directly. Cloning is a lock-free virtual `clone_box()`
/// call on the inner trait object.
pub type BoxProcessor = tower::util::BoxCloneSyncService<Exchange, Exchange, CamelError>;

/// Opaque newtype around [`BoxProcessor`] for `Debug` redaction.
///
/// `BoxProcessor` is a type alias for Tower's `BoxCloneSyncService`, which
/// doesn't have a useful `Debug` impl. This newtype lets the rest of the codebase use
/// `#[derive(Debug)]` on data structures that hold processors while keeping
/// the `Debug` output bounded. Use `op.0` to get the inner `BoxProcessor`
/// for invocation or further wrapping.
///
/// Pre-v1.0: introduced to enable `#[derive(Debug)]` on `BuilderStep` (H2).
/// Once the data model is more stable, the inner type may grow a structured
/// `Debug` impl and this wrapper can be removed.
#[derive(Clone)]
pub struct OpaqueProcessor(pub BoxProcessor);

impl std::fmt::Debug for OpaqueProcessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoxProcessor(...)")
    }
}

/// A pre-built processor together with a statement of what it needs from the
/// host that runs it.
///
/// [`OpaqueProcessor`] says nothing about its contents, so a restricted host
/// has to treat it as unknown. A `ClassifiedProcessor` is built by code that
/// knows what the processor does (a built-in lowering, or an author who
/// vouches for a custom one) and records it as [`Requirements`](crate::capability::Requirements). Declaring
/// [`Requirements::none`](crate::capability::Requirements::none) means "needs nothing"; it is a claim by the
/// constructor and is only as trustworthy as that constructor, so classify at
/// the boundary that creates the processor, not downstream.
///
/// [`OpaqueProcessor`] stays unchanged for compatibility; a route step holding
/// one is unclassified.
#[derive(Clone)]
pub struct ClassifiedProcessor {
    processor: BoxProcessor,
    requirements: crate::capability::Requirements,
}

impl ClassifiedProcessor {
    /// Pair a processor with its declared requirements.
    #[must_use]
    pub fn new(processor: BoxProcessor, requirements: crate::capability::Requirements) -> Self {
        Self {
            processor,
            requirements,
        }
    }

    /// A processor declared to need nothing from the host.
    #[must_use]
    pub fn pure(processor: BoxProcessor) -> Self {
        Self::new(processor, crate::capability::Requirements::none())
    }

    /// What the processor was declared to need.
    #[must_use]
    pub fn requirements(&self) -> &crate::capability::Requirements {
        &self.requirements
    }

    /// The wrapped processor.
    #[must_use]
    pub fn processor(&self) -> &BoxProcessor {
        &self.processor
    }

    /// Take the wrapped processor, dropping the classification.
    #[must_use]
    pub fn into_processor(self) -> BoxProcessor {
        self.processor
    }
}

impl std::fmt::Debug for ClassifiedProcessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BoxProcessor(..) needs {:?}", self.requirements)
    }
}

/// Shareable wrapper for [`BoxProcessor`].
///
/// `BoxProcessor` (`BoxCloneSyncService`) is `Send + Sync`, so this wrapper
/// needs no mutex: it holds the processor directly and `clone_inner()` is a
/// lock-free virtual `clone_box()` call, giving each caller an independent
/// `BoxProcessor` copy.
///
/// Vestigial wrapper: with the `Send + Sync` erased type the newtype adds no
/// safety anymore. Collapsing it into a plain `BoxProcessor` alias is a
/// separate follow-up, not this change.
pub struct SyncBoxProcessor(BoxProcessor);

impl SyncBoxProcessor {
    pub fn new(processor: BoxProcessor) -> Self {
        SyncBoxProcessor(processor)
    }

    pub fn clone_inner(&self) -> BoxProcessor {
        self.0.clone()
    }
}

impl Clone for SyncBoxProcessor {
    fn clone(&self) -> Self {
        SyncBoxProcessor(self.0.clone())
    }
}

// Regression lock: the erased pipeline type must stay `Sync` so no wrapper
// mutex is ever needed to share pipeline snapshots between threads.
#[allow(dead_code)]
const _: () = {
    fn is_sync<T: Sync>() {}
    fn _check() {
        is_sync::<BoxProcessor>();
    }
};

/// Extension trait for [`BoxProcessor`] providing ergonomic constructors.
///
/// Since `BoxProcessor` is a type alias for Tower's `BoxCloneSyncService`, we
/// cannot add inherent methods to it. This trait fills that gap.
///
/// # Example
///
/// ```ignore
/// use camel_api::{BoxProcessor, BoxProcessorExt};
///
/// let processor = BoxProcessor::from_fn(|ex| Box::pin(async move { Ok(ex) }));
/// ```
pub trait BoxProcessorExt {
    /// Create a [`BoxProcessor`] from an async closure.
    ///
    /// This is a convenience shorthand for `BoxProcessor::new(ProcessorFn::new(f))`.
    fn from_fn<F, Fut>(f: F) -> BoxProcessor
    where
        F: Fn(Exchange) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Exchange, CamelError>> + Send + 'static;
}

impl BoxProcessorExt for BoxProcessor {
    fn from_fn<F, Fut>(f: F) -> BoxProcessor
    where
        F: Fn(Exchange) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Exchange, CamelError>> + Send + 'static,
    {
        BoxProcessor::new(ProcessorFn::new(f))
    }
}

/// Adapts an `Fn(Exchange) -> Future<Result<Exchange>>` closure into a Tower Service.
/// This allows user-provided async closures (via `.process()`) to participate
/// in the Tower pipeline.
pub struct ProcessorFn<F> {
    f: Arc<F>,
}

// Manual Clone impl: Arc<F> is always Clone, regardless of F.
impl<F> Clone for ProcessorFn<F> {
    fn clone(&self) -> Self {
        Self {
            f: Arc::clone(&self.f),
        }
    }
}

impl<F> ProcessorFn<F> {
    pub fn new(f: F) -> Self {
        Self { f: Arc::new(f) }
    }
}

impl<F, Fut> Service<Exchange> for ProcessorFn<F>
where
    F: Fn(Exchange) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Exchange, CamelError>> + Send + 'static,
{
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        let f = Arc::clone(&self.f);
        Box::pin(async move { f(exchange).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Message;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_identity_processor_passes_through() {
        let exchange = Exchange::new(Message::new("hello"));
        let processor = IdentityProcessor;

        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(result.input.body.as_text(), Some("hello"));
    }

    #[tokio::test]
    async fn test_identity_processor_preserves_headers() {
        let mut exchange = Exchange::new(Message::default());
        exchange
            .input
            .set_header("key", serde_json::Value::String("value".into()));

        let processor = IdentityProcessor;
        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(
            result.input.header("key"),
            Some(&serde_json::Value::String("value".into()))
        );
    }

    #[tokio::test]
    async fn test_identity_processor_preserves_properties() {
        let mut exchange = Exchange::new(Message::default());
        exchange.set_property("prop", serde_json::Value::Bool(true));

        let processor = IdentityProcessor;
        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(
            result.property("prop"),
            Some(&serde_json::Value::Bool(true))
        );
    }

    #[tokio::test]
    async fn test_processor_fn_transforms_exchange() {
        let processor = ProcessorFn::new(|mut ex: Exchange| async move {
            ex.input.body = crate::body::Body::Text("transformed".into());
            Ok(ex)
        });

        let exchange = Exchange::new(Message::new("original"));
        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(result.input.body.as_text(), Some("transformed"));
    }

    #[tokio::test]
    async fn test_processor_fn_can_return_error() {
        let processor = ProcessorFn::new(|_ex: Exchange| async move {
            Err(CamelError::ProcessorError("intentional error".into()))
        });

        let exchange = Exchange::new(Message::default());
        let result: Result<Exchange, CamelError> = processor.oneshot(exchange).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_processor_fn_is_cloneable() {
        let processor = ProcessorFn::new(|ex: Exchange| async move { Ok(ex) });
        let cloned = processor.clone();

        let exchange = Exchange::new(Message::new("test"));
        let result = cloned.oneshot(exchange).await.unwrap();
        assert_eq!(result.input.body.as_text(), Some("test"));
    }

    #[tokio::test]
    async fn test_box_processor_from_identity() {
        let processor: BoxProcessor = BoxProcessor::new(IdentityProcessor);

        let exchange = Exchange::new(Message::new("boxed"));
        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(result.input.body.as_text(), Some("boxed"));
    }

    #[tokio::test]
    async fn test_box_processor_from_processor_fn() {
        let processor: BoxProcessor =
            BoxProcessor::new(ProcessorFn::new(|mut ex: Exchange| async move {
                ex.input.body = crate::body::Body::Text("via_box".into());
                Ok(ex)
            }));

        let exchange = Exchange::new(Message::new("original"));
        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(result.input.body.as_text(), Some("via_box"));
    }

    #[tokio::test]
    async fn test_box_processor_ext_from_fn() {
        let processor = BoxProcessor::from_fn(|mut ex: Exchange| async move {
            ex.input.body = crate::body::Body::Text("via_from_fn".into());
            Ok(ex)
        });

        let exchange = Exchange::new(Message::new("original"));
        let result = processor.oneshot(exchange).await.unwrap();
        assert_eq!(result.input.body.as_text(), Some("via_from_fn"));
    }
}
