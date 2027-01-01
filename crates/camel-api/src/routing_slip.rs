use crate::filter::TargetSource;

/// Default cap on the number of hops a routing slip may contain.
///
/// This is the single source for the DSL default.
pub const DEFAULT_MAX_HOPS: usize = 1_000;

#[derive(Clone)]
pub struct RoutingSlipConfig {
    pub expression: TargetSource,
    pub uri_delimiter: String,
    pub cache_size: i32,
    pub ignore_invalid_endpoints: bool,
    /// Cap on the number of hops in a routing slip.
    ///
    /// The routing slip processor counts non-empty trimmed segments before any
    /// cache lookup or endpoint resolution and fails with `ProcessorError`
    /// above this cap.
    pub max_hops: usize,
}

impl RoutingSlipConfig {
    pub fn new(expression: impl Into<TargetSource>) -> Self {
        Self {
            expression: expression.into(),
            uri_delimiter: ",".to_string(),
            cache_size: 1000,
            ignore_invalid_endpoints: false,
            max_hops: DEFAULT_MAX_HOPS,
        }
    }

    pub fn uri_delimiter(mut self, d: impl Into<String>) -> Self {
        self.uri_delimiter = d.into();
        self
    }

    pub fn cache_size(mut self, n: i32) -> Self {
        self.cache_size = n;
        self
    }

    pub fn ignore_invalid_endpoints(mut self, ignore: bool) -> Self {
        self.ignore_invalid_endpoints = ignore;
        self
    }

    /// Sets the maximum number of hops allowed in a routing slip.
    pub fn max_hops(mut self, cap: usize) -> Self {
        self.max_hops = cap;
        self
    }
}

impl std::fmt::Debug for RoutingSlipConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutingSlipConfig")
            .field("uri_delimiter", &self.uri_delimiter)
            .field("cache_size", &self.cache_size)
            .field("ignore_invalid_endpoints", &self.ignore_invalid_endpoints)
            .field("max_hops", &self.max_hops)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn noop_expr() -> TargetSource {
        TargetSource::Sync(Arc::new(|_| None))
    }

    #[test]
    fn new_has_defaults() {
        let cfg = RoutingSlipConfig::new(noop_expr());
        assert_eq!(cfg.uri_delimiter, ",");
        assert_eq!(cfg.cache_size, 1000);
        assert!(!cfg.ignore_invalid_endpoints);
    }

    #[test]
    fn builder_chaining() {
        let cfg = RoutingSlipConfig::new(noop_expr())
            .uri_delimiter("|")
            .cache_size(50)
            .ignore_invalid_endpoints(true);
        assert_eq!(cfg.uri_delimiter, "|");
        assert_eq!(cfg.cache_size, 50);
        assert!(cfg.ignore_invalid_endpoints);
    }

    #[test]
    fn clone_preserves_values() {
        let cfg = RoutingSlipConfig::new(noop_expr()).uri_delimiter(";");
        let cloned = cfg.clone();
        assert_eq!(cloned.uri_delimiter, ";");
    }

    #[test]
    fn debug_format() {
        let cfg = RoutingSlipConfig::new(noop_expr());
        let debug = format!("{cfg:?}");
        assert!(debug.contains("RoutingSlipConfig"));
        assert!(debug.contains("uri_delimiter"));
    }

    #[test]
    fn routing_slip_default_max_hops_is_1000() {
        let cfg = RoutingSlipConfig::new(noop_expr());
        assert_eq!(cfg.max_hops, DEFAULT_MAX_HOPS);
        assert_eq!(cfg.max_hops, 1_000);
    }

    #[test]
    fn routing_slip_max_hops_builder_overrides_and_debug_lists_field() {
        let cfg = RoutingSlipConfig::new(noop_expr()).max_hops(4);
        let debug = format!("{cfg:?}");
        assert_eq!(cfg.max_hops, 4);
        assert!(
            debug.contains("max_hops"),
            "debug missing max_hops: {debug}"
        );
        assert!(debug.contains('4'), "debug missing 4: {debug}");
    }
}
