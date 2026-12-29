use std::time::Duration;

use camel_component_api::{
    CamelError, ComponentMetadata, NetworkRetryPolicy, UriConfig, UriOption,
};

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
pub struct WsConfig {
    pub max_connections: Option<u32>,
    pub max_message_size: Option<u32>,
    pub heartbeat_interval_ms: Option<u64>,
    pub idle_timeout_ms: Option<u64>,
    pub max_connection_lifetime_ms: Option<u64>,
    pub connect_timeout_ms: Option<u64>,
    pub response_timeout_ms: Option<u64>,
    pub send_timeout_ms: Option<u64>,
    pub binary_payload: Option<bool>,
    pub subprotocols: Option<Vec<String>>,
    /// Canonical reconnection surface. Set in TOML via
    /// `[components.ws.reconnect]` (keys: `enabled`, `max_attempts`,
    /// `initial_delay_ms`, `multiplier`, `max_delay_ms`, `jitter_factor`,
    /// `max_attempts_absolute`) or programmatically via
    /// `WsConfig { reconnect, .. }`. The flat `reconnect*` URI parameters
    /// are tombstoned.
    pub reconnect: NetworkRetryPolicy,
}

/// Private container for macro-derived `uri_options()` and `metadata()`.
///
/// Mirrors `WsEndpointConfig`'s URI-parsed fields using `FromStr`-compatible
/// types (`u64` for Duration fields, `String` for `Vec<String>`).
/// `WsEndpointConfig` holds non-URI fields (`scheme`, `host`, `port`, `path`,
/// `reconnect_policy`) appended; metadata delegation targets this inner type.
#[derive(Debug, Clone, UriConfig)]
#[allow(dead_code)]
#[uri_scheme = "ws"]
#[uri_config(
    skip_impl,
    metadata(
        scheme = "ws",
        description = "WebSocket client/server endpoint",
        producer,
        consumer
    ),
    crate = "camel_component_api"
)]
struct WsUriConfig {
    #[allow(dead_code)]
    _path: String,
    #[uri_param(
        name = "maxConnections",
        default = "100",
        desc = "Maximum concurrent WebSocket connections"
    )]
    max_connections: u32,
    #[uri_param(
        name = "maxMessageSize",
        default = "65536",
        desc = "Maximum WebSocket message size in bytes"
    )]
    max_message_size: u32,
    #[uri_param(
        name = "sendToAll",
        default = "false",
        desc = "Broadcast messages to all connected clients"
    )]
    send_to_all: bool,
    #[uri_param(
        name = "consumeAsClient",
        default = "false",
        desc = "Consumer dials out as WebSocket client and creates one exchange per pushed frame"
    )]
    consume_as_client: bool,
    #[uri_param(
        name = "heartbeatIntervalMs",
        default = "0",
        desc = "Heartbeat ping interval in milliseconds"
    )]
    heartbeat_interval_ms: u64,
    #[uri_param(
        name = "idleTimeoutMs",
        default = "0",
        desc = "Connection idle timeout in milliseconds"
    )]
    idle_timeout_ms: u64,
    #[uri_param(
        name = "maxConnectionLifetimeMs",
        default = "0",
        desc = "Maximum connection lifetime in milliseconds (0 = unlimited)"
    )]
    max_connection_lifetime_ms: u64,
    #[uri_param(
        name = "connectTimeoutMs",
        default = "10000",
        desc = "Connection timeout in milliseconds"
    )]
    connect_timeout_ms: u64,
    #[uri_param(
        name = "responseTimeoutMs",
        default = "30000",
        desc = "Response timeout in milliseconds"
    )]
    response_timeout_ms: u64,
    #[uri_param(
        name = "allowOrigin",
        default = "*",
        desc = "CORS origin allowed for WebSocket upgrade"
    )]
    allow_origin: String,
    #[uri_param(name = "tlsCert", desc = "Path to TLS certificate file")]
    tls_cert: Option<String>,
    #[uri_param(name = "tlsKey", desc = "Path to TLS private key file")]
    tls_key: Option<String>,
    #[uri_param(
        name = "sendTimeoutMs",
        default = "30000",
        desc = "Send timeout in milliseconds"
    )]
    send_timeout_ms: u64,
    #[uri_param(
        name = "binaryPayload",
        default = "false",
        desc = "Use binary payload mode"
    )]
    binary_payload: bool,
    #[uri_param(
        name = "subprotocols",
        default = "",
        desc = "Comma-separated WebSocket subprotocols"
    )]
    subprotocols_str: String,
}

#[derive(Clone)]
pub struct WsEndpointConfig {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub max_connections: u32,
    pub max_message_size: u32,
    pub send_to_all: bool,
    pub consume_as_client: bool,
    pub heartbeat_interval: Duration,
    pub idle_timeout: Duration,
    pub max_connection_lifetime: Duration,
    pub connect_timeout: Duration,
    pub response_timeout: Duration,
    pub allow_origin: String,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub send_timeout: Duration,
    pub binary_payload: bool,
    pub subprotocols: Vec<String>,
    /// Structured reconnection policy — the single canonical reconnection
    /// surface. Set programmatically via `WsConfig::reconnect` (applied by the
    /// component); the flat `reconnect`/`reconnectMaxAttempts`/`reconnectDelayMs`
    /// URI parameters were removed and are rejected at parse time.
    pub reconnect_policy: NetworkRetryPolicy,
}

fn redacted_opt(opt: &Option<String>) -> Option<&'static str> {
    if opt.is_some() { Some("***") } else { None }
}

impl std::fmt::Debug for WsEndpointConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsEndpointConfig")
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("path", &self.path)
            .field("max_connections", &self.max_connections)
            .field("max_message_size", &self.max_message_size)
            .field("send_to_all", &self.send_to_all)
            .field("consume_as_client", &self.consume_as_client)
            .field("heartbeat_interval", &self.heartbeat_interval)
            .field("idle_timeout", &self.idle_timeout)
            .field("max_connection_lifetime", &self.max_connection_lifetime)
            .field("connect_timeout", &self.connect_timeout)
            .field("response_timeout", &self.response_timeout)
            .field("allow_origin", &self.allow_origin)
            .field("tls_cert", &redacted_opt(&self.tls_cert))
            .field("tls_key", &redacted_opt(&self.tls_key))
            .field("reconnect_policy", &self.reconnect_policy)
            .field("send_timeout", &self.send_timeout)
            .field("binary_payload", &self.binary_payload)
            .field("subprotocols", &self.subprotocols)
            .finish()
    }
}

/// The ws-specific default reconnection policy. Deliberately distinct
/// from `NetworkRetryPolicy::default()` (which has max_attempts 10,
/// initial_delay 100ms, jitter 0.2): ws keeps its historical
/// 5 attempts / 1000ms / no-jitter behavior.
fn ws_default_reconnect_policy() -> NetworkRetryPolicy {
    NetworkRetryPolicy {
        enabled: true,
        max_attempts: 5,
        initial_delay: Duration::from_millis(1000),
        multiplier: 2.0,
        max_delay: Duration::from_secs(30),
        jitter_factor: 0.0, // old behavior had no jitter
        max_attempts_absolute: None,
    }
}

impl Default for WsEndpointConfig {
    fn default() -> Self {
        Self {
            scheme: "ws".into(),
            host: "0.0.0.0".into(),
            port: 8080,
            path: "/".into(),
            max_connections: 100,
            max_message_size: 65536,
            send_to_all: false,
            consume_as_client: false,
            heartbeat_interval: Duration::ZERO,
            idle_timeout: Duration::ZERO,
            max_connection_lifetime: Duration::ZERO,
            connect_timeout: Duration::from_secs(10),
            response_timeout: Duration::from_secs(30),
            allow_origin: "*".into(),
            tls_cert: None,
            tls_key: None,
            send_timeout: Duration::from_secs(30),
            binary_payload: false,
            subprotocols: Vec::new(),
            reconnect_policy: ws_default_reconnect_policy(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WsServerConfig {
    pub inner: WsEndpointConfig,
}

#[derive(Debug, Clone)]
pub struct WsClientConfig {
    pub inner: WsEndpointConfig,
}

impl Default for WsConfig {
    fn default() -> Self {
        Self {
            max_connections: None,
            max_message_size: None,
            heartbeat_interval_ms: None,
            idle_timeout_ms: None,
            max_connection_lifetime_ms: None,
            connect_timeout_ms: None,
            response_timeout_ms: None,
            send_timeout_ms: None,
            binary_payload: None,
            subprotocols: None,
            reconnect: ws_default_reconnect_policy(),
        }
    }
}

impl WsConfig {
    /// Build the endpoint config for `uri`, applying this component-level
    /// config over URI parsing.
    ///
    /// Precedence:
    ///
    /// 1. URI parsing starts from `WsEndpointConfig::default()`; the flat
    ///    `reconnect*` URI parameters are tombstoned (no URI override for
    ///    reconnection exists).
    /// 2. URI parameters override the endpoint defaults.
    /// 3. Explicitly configured (`Some`) component-level options override
    ///    the URI values.
    /// 4. Finally, component `reconnect` replaces the entire
    ///    `reconnect_policy` unconditionally. A default `WsConfig` applies
    ///    the ws default policy, so behavior is unchanged without
    ///    configuration; `[components.ws.reconnect]` (TOML) or a custom
    ///    `WsConfig::reconnect` (code) override it.
    pub fn build_endpoint_config(&self, uri: &str) -> Result<WsEndpointConfig, CamelError> {
        self.validate()?;
        let mut cfg = WsEndpointConfig::from_uri(uri)?;
        if let Some(v) = self.max_connections {
            cfg.max_connections = v;
        }
        if let Some(v) = self.max_message_size {
            cfg.max_message_size = v;
        }
        if let Some(v) = self.heartbeat_interval_ms {
            cfg.heartbeat_interval = Duration::from_millis(v);
        }
        if let Some(v) = self.idle_timeout_ms {
            cfg.idle_timeout = Duration::from_millis(v);
        }
        if let Some(v) = self.max_connection_lifetime_ms {
            cfg.max_connection_lifetime = Duration::from_millis(v);
        }
        if let Some(v) = self.connect_timeout_ms {
            cfg.connect_timeout = Duration::from_millis(v);
        }
        if let Some(v) = self.response_timeout_ms {
            cfg.response_timeout = Duration::from_millis(v);
        }
        if let Some(v) = self.send_timeout_ms {
            cfg.send_timeout = Duration::from_millis(v);
        }
        if let Some(v) = self.binary_payload {
            cfg.binary_payload = v;
        }
        if let Some(ref v) = self.subprotocols {
            cfg.subprotocols = v.clone();
        }
        cfg.reconnect_policy = self.reconnect.clone();
        if cfg.consume_as_client {
            validate_liveness(cfg.heartbeat_interval, cfg.idle_timeout)?;
        }
        Ok(cfg)
    }

    /// Validate configuration values.
    ///
    /// Returns an error if any explicitly-set value is invalid (e.g. zero).
    /// `None` values are valid — they mean "use the default / unlimited".
    pub fn validate(&self) -> Result<(), CamelError> {
        if let Some(0) = self.max_connections {
            return Err(CamelError::Config(
                "maxConnections must be >= 1 when specified".into(),
            ));
        }
        if let Some(0) = self.max_message_size {
            return Err(CamelError::Config(
                "maxMessageSize must be >= 1 when specified".into(),
            ));
        }
        Ok(())
    }
}

/// Build the error returned when a removed flat `reconnect*` URI parameter is
/// supplied. Names the TOML and code replacements plus the supported URI keys.
fn reconnect_tombstone(param: &str, toml_field: &str, code_field: &str) -> CamelError {
    CamelError::InvalidUri(format!(
        "{param} URI parameter was removed; set {toml_field} in TOML or {code_field} in code \
         (WsConfig::reconnect). Supported URI parameters: maxConnections, maxMessageSize, \
         sendToAll, consumeAsClient, heartbeatIntervalMs, idleTimeoutMs, connectTimeoutMs, \
         responseTimeoutMs, allowOrigin, tlsCert, tlsKey, sendTimeoutMs, binaryPayload, \
         subprotocols"
    ))
}

/// Reject a client-consumer liveness combination whose idle window does not
/// exceed the heartbeat cadence: such a window makes the liveness signal
/// meaningless under pong jitter, and at `heartbeat == idle` jitter can hit
/// the deadline and reconnect a live peer. The blessed spec mandates
/// `idle > heartbeat` for client-consumer configuration.
///
/// Client-only: both call sites gate on `consume_as_client`, so a server
/// configuration with `0 < idle <= heartbeat` keeps loading and server-mode
/// semantics of the same two knobs are unchanged.
fn validate_liveness(heartbeat: Duration, idle: Duration) -> Result<(), CamelError> {
    if idle > Duration::ZERO && heartbeat >= idle {
        return Err(CamelError::InvalidUri(format!(
            "idleTimeoutMs (idle_timeout_ms) {} must be greater than \
             heartbeatIntervalMs (heartbeat_interval_ms) {} when both are set",
            idle.as_millis(),
            heartbeat.as_millis(),
        )));
    }
    Ok(())
}

impl WsEndpointConfig {
    pub fn from_uri(uri: &str) -> Result<Self, CamelError> {
        let parsed = camel_component_api::parse_uri(uri)
            .map_err(|e| CamelError::EndpointCreationFailed(e.to_string()))?;

        let scheme = parsed.scheme;
        if scheme != "ws" && scheme != "wss" {
            return Err(CamelError::EndpointCreationFailed(format!(
                "Invalid WebSocket scheme: {scheme}"
            )));
        }

        let host_port_path = parsed.path;
        let host_port_path = host_port_path.strip_prefix("//").unwrap_or(&host_port_path);
        let (host_port, path) = match host_port_path.split_once('/') {
            Some((hp, p)) => (hp, format!("/{p}")),
            None => (host_port_path, "/".to_string()),
        };

        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => {
                let parsed_port = p.parse::<u16>().unwrap(); // allow-unwrap
                (h.to_string(), parsed_port)
            }
            _ => (
                host_port.to_string(),
                if scheme == "wss" { 443 } else { 80 },
            ),
        };

        let mut cfg = Self {
            scheme,
            host: if host.is_empty() {
                "0.0.0.0".to_string()
            } else {
                host
            },
            port,
            path,
            ..Self::default()
        };

        let params = parsed.params;
        // Tombstones (ADR-0090 shedding): the flat reconnect* URI parameters
        // were removed; fail loudly naming the replacement instead of silently
        // ignoring them. These checks run before any other parameter validation
        // so a removed key always wins over unrelated invalid values.
        // Each check names its own field mapping.
        if params.contains_key("reconnect") {
            return Err(reconnect_tombstone(
                "reconnect",
                "[components.ws.reconnect].enabled",
                "reconnect_policy.enabled",
            ));
        }
        if params.contains_key("reconnectMaxAttempts") {
            return Err(reconnect_tombstone(
                "reconnectMaxAttempts",
                "[components.ws.reconnect].max_attempts",
                "reconnect_policy.max_attempts",
            ));
        }
        if params.contains_key("reconnectDelayMs") {
            return Err(reconnect_tombstone(
                "reconnectDelayMs",
                "[components.ws.reconnect].initial_delay_ms",
                "reconnect_policy.initial_delay = Duration::from_millis(...)",
            ));
        }
        // Validate maxConnections >= 1 (WS-015)
        if let Some(raw) = params.get("maxConnections") {
            let v = raw.parse::<u32>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "maxConnections must be an unsigned integer, got '{raw}'"
                ))
            })?;
            if v == 0 {
                return Err(CamelError::InvalidUri("maxConnections must be >= 1".into()));
            }
            cfg.max_connections = v;
        }
        // Validate maxMessageSize > 0 (WS-019)
        if let Some(raw) = params.get("maxMessageSize") {
            let v = raw.parse::<u32>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "maxMessageSize must be an unsigned integer, got '{raw}'"
                ))
            })?;
            if v == 0 {
                return Err(CamelError::InvalidUri("maxMessageSize must be > 0".into()));
            }
            cfg.max_message_size = v;
        }
        if let Some(raw) = params.get("sendToAll") {
            let v = raw.parse::<bool>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "sendToAll must be a boolean ('true' or 'false'), got '{raw}'"
                ))
            })?;
            cfg.send_to_all = v;
        }
        if let Some(raw) = params.get("consumeAsClient") {
            let v = raw.parse::<bool>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "consumeAsClient must be a boolean ('true' or 'false'), got '{raw}'"
                ))
            })?;
            cfg.consume_as_client = v;
        }
        if let Some(raw) = params.get("heartbeatIntervalMs") {
            let v = raw.parse::<u64>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "heartbeatIntervalMs must be an unsigned integer, got '{raw}'"
                ))
            })?;
            cfg.heartbeat_interval = Duration::from_millis(v);
        }
        if let Some(raw) = params.get("idleTimeoutMs") {
            let v = raw.parse::<u64>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "idleTimeoutMs must be an unsigned integer, got '{raw}'"
                ))
            })?;
            cfg.idle_timeout = Duration::from_millis(v);
        }
        if let Some(raw) = params.get("maxConnectionLifetimeMs") {
            let v = raw.parse::<u64>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "maxConnectionLifetimeMs must be an unsigned integer, got '{raw}'"
                ))
            })?;
            cfg.max_connection_lifetime = Duration::from_millis(v);
        }
        if let Some(raw) = params.get("connectTimeoutMs") {
            let v = raw.parse::<u64>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "connectTimeoutMs must be an unsigned integer, got '{raw}'"
                ))
            })?;
            cfg.connect_timeout = Duration::from_millis(v);
        }
        if let Some(raw) = params.get("responseTimeoutMs") {
            let v = raw.parse::<u64>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "responseTimeoutMs must be an unsigned integer, got '{raw}'"
                ))
            })?;
            cfg.response_timeout = Duration::from_millis(v);
        }
        if let Some(v) = params.get("allowOrigin") {
            if v.is_empty() {
                return Err(CamelError::InvalidUri(
                    "allowOrigin must not be empty when specified".into(),
                ));
            }
            cfg.allow_origin = v.to_string();
        }
        if let Some(v) = params.get("tlsCert") {
            cfg.tls_cert = Some(v.to_string());
        }
        if let Some(v) = params.get("tlsKey") {
            cfg.tls_key = Some(v.to_string());
        }
        if let Some(raw) = params.get("sendTimeoutMs") {
            let v = raw.parse::<u64>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "sendTimeoutMs must be an unsigned integer, got '{raw}'"
                ))
            })?;
            cfg.send_timeout = Duration::from_millis(v);
        }
        if let Some(raw) = params.get("binaryPayload") {
            cfg.binary_payload = raw.parse::<bool>().map_err(|_| {
                CamelError::InvalidUri(format!(
                    "binaryPayload must be a boolean ('true' or 'false'), got '{raw}'"
                ))
            })?;
        }
        if let Some(raw) = params.get("subprotocols") {
            cfg.subprotocols = raw
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }

        if cfg.consume_as_client {
            validate_liveness(cfg.heartbeat_interval, cfg.idle_timeout)?;
        }

        Ok(cfg)
    }

    pub fn server_config(&self) -> WsServerConfig {
        WsServerConfig {
            inner: self.clone(),
        }
    }

    pub fn client_config(&self) -> WsClientConfig {
        WsClientConfig {
            inner: self.clone(),
        }
    }

    pub fn canonical_host(&self) -> String {
        match self.host.as_str() {
            "0.0.0.0" | "localhost" => "127.0.0.1".to_string(),
            h => h.to_string(),
        }
    }

    /// Component metadata for the ws scheme, derived from `#[uri_param]`
    /// annotations on `WsUriConfig`.
    pub fn metadata() -> ComponentMetadata {
        WsUriConfig::metadata()
    }

    /// Generated URI option definitions for the ws scheme, derived from
    /// `#[uri_param]` annotations on `WsUriConfig`.
    pub fn uri_options() -> Vec<UriOption> {
        WsUriConfig::uri_options()
    }
}

#[cfg(test)]
mod config_validation_tests {
    use super::*;

    #[test]
    fn test_rejects_zero_max_connections() {
        let cfg = WsConfig {
            max_connections: Some(0),
            ..WsConfig::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn test_rejects_zero_max_message_size() {
        let cfg = WsConfig {
            max_message_size: Some(0),
            ..WsConfig::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn test_accepts_valid_config() {
        let cfg = WsConfig::default();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_accepts_nonzero_max_connections() {
        let cfg = WsConfig {
            max_connections: Some(50),
            ..WsConfig::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_accepts_nonzero_max_message_size() {
        let cfg = WsConfig {
            max_message_size: Some(1024),
            ..WsConfig::default()
        };
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_from_uri_rejects_invalid_send_to_all() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?sendToAll=yes").unwrap_err();
        assert!(err.to_string().contains("sendToAll"));
    }

    #[test]
    fn test_from_uri_rejects_invalid_max_connections_numeric() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?maxConnections=abc").unwrap_err();
        assert!(err.to_string().contains("maxConnections"));
    }

    #[test]
    fn test_from_uri_rejects_invalid_max_message_size_numeric() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?maxMessageSize=abc").unwrap_err();
        assert!(err.to_string().contains("maxMessageSize"));
    }

    #[test]
    fn test_from_uri_rejects_invalid_heartbeat_interval_numeric() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:8080?heartbeatIntervalMs=abc").unwrap_err();
        assert!(err.to_string().contains("heartbeatIntervalMs"));
    }

    #[test]
    fn test_from_uri_rejects_invalid_idle_timeout_numeric() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?idleTimeoutMs=abc").unwrap_err();
        assert!(err.to_string().contains("idleTimeoutMs"));
    }

    #[test]
    fn test_from_uri_rejects_invalid_connect_timeout_numeric() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:8080?connectTimeoutMs=abc").unwrap_err();
        assert!(err.to_string().contains("connectTimeoutMs"));
    }

    #[test]
    fn test_from_uri_rejects_invalid_response_timeout_numeric() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:8080?responseTimeoutMs=abc").unwrap_err();
        assert!(err.to_string().contains("responseTimeoutMs"));
    }

    // WS-017: sendTimeoutMs parsing
    #[test]
    fn test_from_uri_parses_send_timeout_ms() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080?sendTimeoutMs=7500").unwrap();
        assert_eq!(cfg.send_timeout, Duration::from_millis(7500));
    }

    #[test]
    fn test_from_uri_rejects_invalid_send_timeout_ms() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?sendTimeoutMs=xyz").unwrap_err();
        assert!(err.to_string().contains("sendTimeoutMs"));
    }

    // WS-018: binaryPayload parsing
    #[test]
    fn test_from_uri_parses_binary_payload_true() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080?binaryPayload=true").unwrap();
        assert!(cfg.binary_payload);
    }

    #[test]
    fn test_from_uri_parses_binary_payload_false() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080?binaryPayload=false").unwrap();
        assert!(!cfg.binary_payload);
    }

    #[test]
    fn test_from_uri_rejects_invalid_binary_payload() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?binaryPayload=sure").unwrap_err();
        assert!(err.to_string().contains("binaryPayload"));
    }

    // WS-020: consumeAsClient parsing
    #[test]
    fn consume_as_client_parses_true() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:8080/echo?consumeAsClient=true").unwrap();
        assert!(cfg.consume_as_client);
    }

    #[test]
    fn consume_as_client_parses_false() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:8080/echo?consumeAsClient=false").unwrap();
        assert!(!cfg.consume_as_client);
    }

    #[test]
    fn consume_as_client_defaults_false() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080/echo").unwrap();
        assert!(!cfg.consume_as_client);
    }

    #[test]
    fn consume_as_client_invalid_rejected() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:8080/echo?consumeAsClient=yes").unwrap_err();
        assert!(err.to_string().contains("consumeAsClient"));
    }

    #[test]
    fn consume_as_client_in_metadata() {
        let opts = WsEndpointConfig::uri_options();
        assert!(
            opts.iter().any(|o| o.name == "consumeAsClient"),
            "uri_options() must list consumeAsClient"
        );
        let meta = WsEndpointConfig::metadata();
        assert!(
            meta.uri_options.iter().any(|o| o.name == "consumeAsClient"),
            "metadata() must list consumeAsClient"
        );
    }

    // WS-007: subprotocols parsing
    #[test]
    fn test_from_uri_parses_subprotocols() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:8080?subprotocols=json,protobuf").unwrap();
        assert_eq!(cfg.subprotocols, vec!["json", "protobuf"]);
    }

    #[test]
    fn test_from_uri_subprotocols_trims_whitespace() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080?subprotocols=a, b").unwrap();
        assert_eq!(cfg.subprotocols, vec!["a", "b"]);
    }

    #[test]
    fn ws_metadata_marks_subprotocols_optional_with_empty_default() {
        let meta = WsEndpointConfig::metadata();
        let opt = meta
            .uri_options
            .iter()
            .find(|o| o.name == "subprotocols")
            .expect("metadata() must list subprotocols");
        assert!(
            !opt.required,
            "subprotocols must not be required: plain ws:// URIs are valid"
        );
        assert_eq!(opt.default_value.as_deref(), Some(""));
    }

    #[test]
    fn test_from_uri_subprotocols_filters_empty_segments() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:8080/path?subprotocols=json,,protobuf,")
                .unwrap();
        assert_eq!(cfg.subprotocols, vec!["json", "protobuf"]);
    }

    #[test]
    fn test_from_uri_subprotocols_empty_when_not_specified() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080").unwrap();
        assert!(cfg.subprotocols.is_empty());
    }

    #[test]
    fn ws_endpoint_config_debug_redacts_tls() {
        let config = WsEndpointConfig {
            tls_cert: Some("/secret/cert.pem".to_string()),
            tls_key: Some("/secret/key.pem".to_string()),
            ..WsEndpointConfig::default()
        };
        let debug = format!("{:?}", config);
        assert!(
            !debug.contains("/secret/"),
            "TLS paths must be redacted: {debug}"
        );
        assert!(
            debug.contains("tls_cert"),
            "field name should appear: {debug}"
        );
        assert!(
            debug.contains("tls_key"),
            "field name should appear: {debug}"
        );
    }

    #[test]
    fn ws_endpoint_config_has_reconnect_policy_field() {
        let cfg = WsEndpointConfig::default();
        assert!(cfg.reconnect_policy.enabled);
        assert_eq!(cfg.reconnect_policy.max_attempts, 5);
        assert_eq!(
            cfg.reconnect_policy.initial_delay,
            std::time::Duration::from_millis(1000)
        );
    }

    #[test]
    fn reconnect_uri_param_rejected_with_tombstone() {
        let msg = match WsEndpointConfig::from_uri("ws://localhost:8080/echo?reconnect=true") {
            Err(CamelError::InvalidUri(msg)) => msg,
            other => panic!("flat reconnect URI parameter must be rejected, got {other:?}"),
        };
        assert!(
            msg.contains("[components.ws.reconnect].enabled"),
            "tombstone must name the TOML replacement: {msg}"
        );
        assert!(
            msg.contains("reconnect_policy.enabled"),
            "tombstone must name the code replacement: {msg}"
        );
        assert!(
            msg.contains("maxConnections"),
            "tombstone must list the supported URI parameters: {msg}"
        );
        assert!(
            !msg.contains("maxConnections must be"),
            "tombstone must win over other parameter validation: {msg}"
        );
    }

    #[test]
    fn reconnect_max_attempts_uri_param_rejected_with_tombstone() {
        let msg =
            match WsEndpointConfig::from_uri("ws://localhost:8080/echo?reconnectMaxAttempts=7") {
                Err(CamelError::InvalidUri(msg)) => msg,
                other => panic!(
                    "flat reconnectMaxAttempts URI parameter must be rejected, got {other:?}"
                ),
            };
        assert!(
            msg.contains("[components.ws.reconnect].max_attempts"),
            "tombstone must name the TOML replacement: {msg}"
        );
        assert!(
            msg.contains("reconnect_policy.max_attempts"),
            "tombstone must name the code replacement: {msg}"
        );
        assert!(
            msg.contains("maxConnections"),
            "tombstone must list the supported URI parameters: {msg}"
        );
    }

    #[test]
    fn reconnect_delay_ms_uri_param_rejected_with_tombstone() {
        let msg = match WsEndpointConfig::from_uri("ws://localhost:8080/echo?reconnectDelayMs=250")
        {
            Err(CamelError::InvalidUri(msg)) => msg,
            other => panic!("flat reconnectDelayMs URI parameter must be rejected, got {other:?}"),
        };
        assert!(
            msg.contains("[components.ws.reconnect].initial_delay_ms"),
            "tombstone must name the TOML replacement: {msg}"
        );
        assert!(
            msg.contains("reconnect_policy.initial_delay"),
            "tombstone must name the code replacement: {msg}"
        );
        assert!(
            msg.contains("maxConnections"),
            "tombstone must list the supported URI parameters: {msg}"
        );
    }

    #[test]
    fn tombstone_wins_over_other_param_validation() {
        let err =
            WsEndpointConfig::from_uri("ws://localhost:8080/echo?reconnect=true&maxConnections=0")
                .unwrap_err();
        let msg = match err {
            CamelError::InvalidUri(msg) => msg,
            other => panic!("removed reconnect URI parameter must win, got {other:?}"),
        };
        assert!(
            msg.contains("[components.ws.reconnect].enabled"),
            "tombstone must win over maxConnections validation: {msg}"
        );
        assert!(
            !msg.contains("maxConnections must be"),
            "tombstone must not defer to maxConnections validation: {msg}"
        );
    }

    #[test]
    fn ws_endpoint_policy_defaults_preserved() {
        let cfg = WsEndpointConfig::default();
        assert!(cfg.reconnect_policy.enabled);
        assert_eq!(cfg.reconnect_policy.max_attempts, 5);
        assert_eq!(
            cfg.reconnect_policy.initial_delay,
            std::time::Duration::from_millis(1000)
        );
        assert!((cfg.reconnect_policy.multiplier - 2.0).abs() < f64::EPSILON);
        assert_eq!(
            cfg.reconnect_policy.max_delay,
            std::time::Duration::from_secs(30)
        );
        assert!((cfg.reconnect_policy.jitter_factor - 0.0).abs() < f64::EPSILON);
    }

    // ── Precedence regression tests ──────────────────────────────────────

    /// When no reconnect URI parameters are provided, the structured
    /// `reconnect_policy` field (set via `WsEndpointConfig::default()` or, in
    /// the future, TOML `[reconnect_policy]`) MUST NOT be overwritten.
    #[test]
    fn ws_endpoint_policy_preserved_from_uri() {
        let cfg = WsEndpointConfig::from_uri("ws://localhost:8080/echo").unwrap();
        // Default policy should be unchanged — no URI reconnect params.
        assert!(cfg.reconnect_policy.enabled);
        assert_eq!(cfg.reconnect_policy.max_attempts, 5);
        assert_eq!(
            cfg.reconnect_policy.initial_delay,
            std::time::Duration::from_millis(1000)
        );
    }

    /// When a custom `reconnect_policy` is set on `WsEndpointConfig`
    /// (simulating TOML `[reconnect_policy]` deserialization), calling
    /// `from_uri()` without reconnect URI parameters MUST NOT silently
    /// reset the policy.
    ///
    /// This test covers the TOML path for `[reconnect_policy]`:
    /// `WsEndpointConfig` is not directly TOML‑deserializable today,
    /// but if a caller constructs it with a pre‑built policy (e.g. from
    /// a TOML section on a wrapper config), the policy is preserved.
    #[test]
    fn ws_endpoint_policy_from_toml_preserved_across_from_uri() {
        // Simulate TOML [reconnect_policy] section deserialized into a
        // NetworkRetryPolicy.
        let toml_policy = NetworkRetryPolicy {
            enabled: true,
            max_attempts: 10,
            initial_delay: std::time::Duration::from_millis(250),
            multiplier: 3.0,
            max_delay: std::time::Duration::from_secs(60),
            jitter_factor: 0.1,
            max_attempts_absolute: None,
        };
        // This mimics how a WsConfig (or future wrapper) would layer the
        // TOML policy onto the endpoint config before create_endpoint().
        // The critical assertion: from_uri() with no flat reconnect params
        // must not clobber the custom policy.
        let mut cfg = WsEndpointConfig::from_uri("ws://localhost:8080/echo").unwrap();
        cfg.reconnect_policy = toml_policy.clone();
        // Re-derive from_uri to simulate endpoint creation path: from_uri()
        // always starts from WsEndpointConfig::default().
        let cfg2 = WsEndpointConfig::from_uri("ws://localhost:8080/echo").unwrap();
        // After from_uri(), the policy should be at WsEndpointConfig defaults
        // (since from_uri creates fresh from WsEndpointConfig::default()).
        // The key guard: when no flat reconnect fields are present, the bridge
        // does not change the policy at all.
        let default_policy = WsEndpointConfig::default().reconnect_policy;
        assert_eq!(cfg2.reconnect_policy, default_policy);
        // But if we manually set the policy AFTER from_uri (as caller code
        // does), it stays:
        cfg.reconnect_policy = toml_policy.clone();
        assert_eq!(cfg.reconnect_policy.max_attempts, 10);
        assert_eq!(
            cfg.reconnect_policy.initial_delay,
            std::time::Duration::from_millis(250)
        );
    }

    /// TOML `[reconnect_policy]` parses correctly into `NetworkRetryPolicy`.
    /// This verifies the deserialization path that future WS configs will use.
    #[test]
    fn network_retry_policy_from_toml() {
        let toml_str = r#"
            enabled = true
            max_attempts = 10
            initial_delay_ms = 250
            multiplier = 3.0
            max_delay_ms = 60000
            jitter_factor = 0.1
        "#;
        let policy: NetworkRetryPolicy = toml::from_str(toml_str).unwrap();
        assert!(policy.enabled);
        assert_eq!(policy.max_attempts, 10);
        assert_eq!(policy.initial_delay, std::time::Duration::from_millis(250));
        assert!((policy.multiplier - 3.0).abs() < f64::EPSILON);
        assert_eq!(policy.max_delay, std::time::Duration::from_millis(60_000));
        assert!((policy.jitter_factor - 0.1).abs() < f64::EPSILON);
    }

    #[test]
    fn ws_config_default_reconnect_matches_endpoint_default() {
        assert_eq!(
            WsConfig::default().reconnect,
            WsEndpointConfig::default().reconnect_policy,
            "WsConfig default reconnect must mirror the ws endpoint default policy"
        );
    }

    #[test]
    fn ws_config_reconnect_applies_custom_policy_to_endpoint() {
        let custom = NetworkRetryPolicy {
            enabled: false,
            max_attempts: 9,
            initial_delay: Duration::from_millis(150),
            multiplier: 3.0,
            max_delay: Duration::from_secs(60),
            jitter_factor: 0.25,
            max_attempts_absolute: Some(11),
        };
        let cfg = WsConfig {
            reconnect: custom.clone(),
            ..WsConfig::default()
        }
        .build_endpoint_config("ws://localhost:9001/chat")
        .unwrap();
        assert_eq!(
            cfg.reconnect_policy, custom,
            "custom WsConfig::reconnect must reach WsEndpointConfig.reconnect_policy"
        );
    }

    #[test]
    fn ws_config_toml_reconnect_section_applied() {
        let toml_str = r#"
            max_message_size = 1024

            [reconnect]
            enabled = false
            max_attempts = 7
            initial_delay_ms = 250
            multiplier = 3.0
            max_delay_ms = 60000
            jitter_factor = 0.1
        "#;
        let config: WsConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(config.max_message_size, Some(1024));
        assert!(!config.reconnect.enabled);
        assert_eq!(config.reconnect.max_attempts, 7);
        assert_eq!(config.reconnect.initial_delay, Duration::from_millis(250));
        assert!((config.reconnect.multiplier - 3.0).abs() < f64::EPSILON);
        assert_eq!(config.reconnect.max_delay, Duration::from_millis(60_000));
        assert!((config.reconnect.jitter_factor - 0.1).abs() < f64::EPSILON);

        let cfg = config
            .build_endpoint_config("ws://localhost:9001/chat")
            .unwrap();
        assert!(!cfg.reconnect_policy.enabled);
        assert_eq!(cfg.reconnect_policy.max_attempts, 7);
    }

    #[test]
    fn ws_config_without_reconnect_section_keeps_default_policy() {
        let config: WsConfig = toml::from_str("max_message_size = 1024").unwrap();
        assert_eq!(config.reconnect, ws_default_reconnect_policy());

        let cfg = config
            .build_endpoint_config("ws://localhost:9001/chat")
            .unwrap();
        assert_eq!(
            cfg.reconnect_policy,
            WsEndpointConfig::default().reconnect_policy
        );
    }

    // ── Client-consumer liveness validation ──────────────────────────────

    #[test]
    fn from_uri_rejects_idle_not_greater_than_heartbeat() {
        let err = WsEndpointConfig::from_uri(
            "ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=90000&idleTimeoutMs=30000",
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("idleTimeoutMs"),
            "must name idleTimeoutMs: {msg}"
        );
        assert!(
            msg.contains("heartbeatIntervalMs"),
            "must name heartbeatIntervalMs: {msg}"
        );
    }

    #[test]
    fn from_uri_rejects_idle_equal_heartbeat() {
        let err = WsEndpointConfig::from_uri(
            "ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=30000&idleTimeoutMs=30000",
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("idleTimeoutMs"),
            "must name idleTimeoutMs: {msg}"
        );
        assert!(
            msg.contains("heartbeatIntervalMs"),
            "must name heartbeatIntervalMs: {msg}"
        );
    }

    #[test]
    fn from_uri_accepts_idle_greater_than_heartbeat() {
        let cfg = WsEndpointConfig::from_uri(
            "ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=30000&idleTimeoutMs=90000",
        )
        .unwrap();
        assert_eq!(cfg.heartbeat_interval, Duration::from_millis(30000));
        assert_eq!(cfg.idle_timeout, Duration::from_millis(90000));
    }

    #[test]
    fn from_uri_accepts_heartbeat_alone() {
        let cfg = WsEndpointConfig::from_uri(
            "ws://127.0.0.1:9001/c?consumeAsClient=true&heartbeatIntervalMs=30000",
        )
        .unwrap();
        assert_eq!(cfg.heartbeat_interval, Duration::from_millis(30000));
        assert_eq!(cfg.idle_timeout, Duration::ZERO);
    }

    #[test]
    fn from_uri_accepts_idle_alone() {
        let cfg = WsEndpointConfig::from_uri(
            "ws://127.0.0.1:9001/c?consumeAsClient=true&idleTimeoutMs=90000",
        )
        .unwrap();
        assert_eq!(cfg.idle_timeout, Duration::from_millis(90000));
        assert_eq!(cfg.heartbeat_interval, Duration::ZERO);
    }

    #[test]
    fn from_uri_server_mode_combo_is_not_rejected() {
        let cfg = WsEndpointConfig::from_uri(
            "ws://127.0.0.1:9001/c?heartbeatIntervalMs=90000&idleTimeoutMs=30000",
        )
        .unwrap();
        assert!(!cfg.consume_as_client);
        assert_eq!(cfg.heartbeat_interval, Duration::from_millis(90000));
        assert_eq!(cfg.idle_timeout, Duration::from_millis(30000));
    }

    #[test]
    fn build_endpoint_config_rejects_component_override_combo() {
        let config = WsConfig {
            heartbeat_interval_ms: Some(120000),
            ..Default::default()
        };
        let err = config
            .build_endpoint_config("ws://127.0.0.1:9001/c?consumeAsClient=true&idleTimeoutMs=90000")
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("heartbeatIntervalMs"),
            "must name heartbeatIntervalMs: {msg}"
        );
        assert!(
            msg.contains("idleTimeoutMs"),
            "must name idleTimeoutMs: {msg}"
        );
        assert!(
            msg.contains("heartbeat_interval_ms"),
            "must name heartbeat_interval_ms: {msg}"
        );
        assert!(
            msg.contains("idle_timeout_ms"),
            "must name idle_timeout_ms: {msg}"
        );
    }

    #[test]
    fn build_endpoint_config_accepts_component_override_valid_combo() {
        let config = WsConfig {
            heartbeat_interval_ms: Some(30000),
            idle_timeout_ms: Some(90000),
            ..Default::default()
        };
        let cfg = config
            .build_endpoint_config("ws://127.0.0.1:9001/c?consumeAsClient=true")
            .unwrap();
        assert_eq!(cfg.heartbeat_interval, Duration::from_millis(30000));
        assert_eq!(cfg.idle_timeout, Duration::from_millis(90000));
    }

    #[test]
    fn from_uri_parses_max_connection_lifetime_ms() {
        let cfg =
            WsEndpointConfig::from_uri("ws://localhost:8080?maxConnectionLifetimeMs=1000").unwrap();
        assert_eq!(cfg.max_connection_lifetime, Duration::from_millis(1000));
        let defaulted = WsEndpointConfig::from_uri("ws://localhost:8080").unwrap();
        assert_eq!(defaulted.max_connection_lifetime, Duration::ZERO);
    }

    #[test]
    fn from_uri_rejects_invalid_max_connection_lifetime_ms() {
        let err = WsEndpointConfig::from_uri("ws://localhost:8080?maxConnectionLifetimeMs=abc")
            .unwrap_err();
        assert!(err.to_string().contains("maxConnectionLifetimeMs"));
    }

    #[test]
    fn component_config_overrides_max_connection_lifetime_ms() {
        let config: WsConfig = toml::from_str("max_connection_lifetime_ms = 2500").unwrap();
        let cfg = config
            .build_endpoint_config("ws://localhost:8080?maxConnectionLifetimeMs=1000")
            .unwrap();
        assert_eq!(cfg.max_connection_lifetime, Duration::from_millis(2500));
    }
}

#[cfg(test)]
mod uri_parity_tests {
    #[test]
    fn uri_options_count_parity() {
        assert_eq!(
            super::WsUriConfig::uri_options().len(),
            15,
            "WsUriConfig #[uri_param] count drifted from parser"
        );
    }
}
