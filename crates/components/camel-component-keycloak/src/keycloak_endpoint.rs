use std::net::SocketAddr;
use std::sync::Arc;

use camel_api::CamelError;
use camel_auth::oauth2::TokenProvider;
use camel_component_api::{
    BoxProcessor, Consumer, Endpoint, ProducerContext, RuntimeObservability,
};

use crate::admin_endpoint_config::AdminEndpointConfig;
use crate::admin_operation::AdminOperation;
use crate::events_endpoint_config::EventsEndpointConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeycloakEndpointKind {
    Admin,
    Events,
}

impl KeycloakEndpointKind {
    pub fn from_uri_prefix(prefix: &str) -> Option<Self> {
        match prefix {
            "admin" => Some(Self::Admin),
            "events" => Some(Self::Events),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum KeycloakEndpointConfig {
    Admin(AdminEndpointConfig),
    Events(EventsEndpointConfig),
}

impl KeycloakEndpointConfig {
    /// Build an endpoint config from an already-validated `keycloak:` URI and a
    /// caller-supplied HTTP client.
    ///
    /// Holds the shared URI parse, endpoint-kind match, and parameter mapping
    /// used by every constructor.
    fn build_config(
        uri: &str,
        server_url: &str,
        token_provider: Arc<dyn TokenProvider>,
        http: reqwest::Client,
    ) -> Result<Self, CamelError> {
        let components = camel_endpoint::parse_uri(uri)?;

        let kind = KeycloakEndpointKind::from_uri_prefix(&components.path).ok_or_else(|| {
            CamelError::InvalidUri(format!(
                "unknown keycloak endpoint kind: '{}'",
                components.path
            ))
        })?;

        match kind {
            KeycloakEndpointKind::Admin => {
                let operation_str = components.params.get("operation").ok_or_else(|| {
                    CamelError::InvalidUri(
                        "keycloak admin endpoint requires 'operation' parameter".into(),
                    )
                })?;

                let operation: AdminOperation = operation_str.parse()?;
                let target_realm = components.params.get("realm").cloned();
                let user_id = components.params.get("userId").cloned();

                Ok(Self::Admin(AdminEndpointConfig {
                    server_url: server_url.to_string(),
                    target_realm,
                    operation,
                    user_id,
                    token_provider,
                    http,
                }))
            }
            KeycloakEndpointKind::Events => {
                let events_config = EventsEndpointConfig::from_params(
                    &components.params,
                    server_url,
                    token_provider,
                    http,
                )?;
                Ok(Self::Events(events_config))
            }
        }
    }

    /// Shared resolver-driven constructor core.
    ///
    /// Validates and resolves `server_url` via [`crate::resolve_validated_addrs`].
    /// A nonempty address set yields a DNS-pinned client
    /// ([`crate::pinned_http_client`]); an empty set (only produced under
    /// `allow_internal = true` on lookup failure or an empty answer set) falls
    /// back to the unpinned no-proxy client ([`crate::hardened_http_client`]).
    /// Resolver errors always propagate — validation failures never fall back.
    fn from_uri_resolved(
        uri: &str,
        server_url: &str,
        allow_internal: bool,
        token_provider: Arc<dyn TokenProvider>,
        lookup: &dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
    ) -> Result<Self, CamelError> {
        let (host, addrs) = crate::resolve_validated_addrs(server_url, allow_internal, lookup)?;
        let client = if addrs.is_empty() {
            crate::hardened_http_client()?
        } else {
            crate::pinned_http_client(&host, &addrs)?
        };
        Self::build_config(uri, server_url, token_provider, client)
    }

    /// Build a Keycloak endpoint config, validating the server URL and building
    /// its own HTTP client.
    ///
    /// Validation matches [`crate::validate_server_url`]: http/https scheme,
    /// required host, and (unless `allow_internal`) no address matched by
    /// [`camel_api::is_ssrf_blocked_ip`]. The validated resolution is pinned
    /// into a no-proxy HTTP client so the host is never re-resolved at request
    /// time. With `allow_internal = true`, a lookup failure or an empty answer
    /// set falls back to a no-proxy unpinned client; validation failures never
    /// fall back.
    pub fn from_uri(
        uri: &str,
        server_url: &str,
        allow_internal: bool,
        token_provider: Arc<dyn TokenProvider>,
    ) -> Result<Self, CamelError> {
        Self::from_uri_resolved(
            uri,
            server_url,
            allow_internal,
            token_provider,
            &crate::real_lookup,
        )
    }

    /// Build a Keycloak endpoint config using a caller-supplied HTTP client.
    ///
    /// Framework path used by [`crate::KeycloakComponent`], which already owns
    /// an SSRF-pinned client built in [`crate::KeycloakComponent::new`]. Runs
    /// the legacy [`crate::validate_server_url`] check first.
    pub(crate) fn from_uri_with_client(
        uri: &str,
        server_url: &str,
        allow_internal: bool,
        token_provider: Arc<dyn TokenProvider>,
        http: reqwest::Client,
    ) -> Result<Self, CamelError> {
        // Set allow_internal=true on KeycloakRealmConfig for local development.
        crate::validate_server_url(server_url, allow_internal)?;
        Self::build_config(uri, server_url, token_provider, http)
    }

    /// Test-only seam: same as [`Self::from_uri`] but with a stub lookup in
    /// place of [`crate::real_lookup`].
    #[cfg(test)]
    pub(crate) fn from_uri_with_resolver(
        uri: &str,
        server_url: &str,
        allow_internal: bool,
        token_provider: Arc<dyn TokenProvider>,
        lookup: &dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>>,
    ) -> Result<Self, CamelError> {
        Self::from_uri_resolved(uri, server_url, allow_internal, token_provider, lookup)
    }
}

pub struct KeycloakEndpoint {
    uri: String,
    config: KeycloakEndpointConfig,
}

impl KeycloakEndpoint {
    pub fn new(uri: String, config: KeycloakEndpointConfig) -> Self {
        Self { uri, config }
    }

    pub fn config(&self) -> &KeycloakEndpointConfig {
        &self.config
    }
}

impl Endpoint for KeycloakEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn Consumer>, CamelError> {
        match &self.config {
            KeycloakEndpointConfig::Events(config) => Ok(Box::new(
                crate::keycloak_consumer::KeycloakEventConsumer::new(config.clone(), rt),
            )),
            KeycloakEndpointConfig::Admin(_) => Err(CamelError::EndpointCreationFailed(
                "keycloak admin endpoint does not support consumers".into(),
            )),
        }
    }

    fn create_producer(
        &self,
        rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        match &self.config {
            KeycloakEndpointConfig::Admin(config) => Ok(BoxProcessor::new(
                crate::keycloak_producer::KeycloakAdminProducer::new(config.clone(), rt),
            )),
            KeycloakEndpointConfig::Events(_) => Err(CamelError::EndpointCreationFailed(
                "keycloak events endpoint does not support producers".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use camel_auth::types::AuthError;
    use camel_component_api::Body;
    use camel_component_api::Exchange;
    use camel_component_api::Message;
    use camel_component_api::test_support::PanicRuntimeObservability;
    use camel_component_api::test_support::http::HttpTestServer;
    use camel_component_api::test_support::http::Responder;
    use camel_component_api::test_support::http::Response;
    use std::cell::Cell;
    use tower::Service;

    #[derive(Debug, Clone)]
    struct MockTokenProvider;

    #[async_trait]
    impl TokenProvider for MockTokenProvider {
        async fn get_token(&self) -> Result<String, AuthError> {
            Ok("test-token".to_string())
        }
    }

    fn mock_provider() -> Arc<dyn TokenProvider> {
        Arc::new(MockTokenProvider)
    }

    #[test]
    fn endpoint_kind_from_prefix_admin() {
        assert_eq!(
            KeycloakEndpointKind::from_uri_prefix("admin"),
            Some(KeycloakEndpointKind::Admin)
        );
    }

    #[test]
    fn endpoint_kind_from_prefix_events() {
        assert_eq!(
            KeycloakEndpointKind::from_uri_prefix("events"),
            Some(KeycloakEndpointKind::Events)
        );
    }

    #[test]
    fn endpoint_kind_from_prefix_unknown() {
        assert_eq!(KeycloakEndpointKind::from_uri_prefix("bogus"), None);
    }

    #[test]
    fn endpoint_config_from_uri_admin_valid() {
        // allow_internal=true opts into localhost for the test environment
        let config = KeycloakEndpointConfig::from_uri(
            "keycloak:admin?operation=createUser&realm=test",
            "http://localhost:8080",
            true,
            mock_provider(),
        )
        .unwrap();

        match config {
            KeycloakEndpointConfig::Admin(admin) => {
                assert_eq!(admin.server_url, "http://localhost:8080");
                assert_eq!(admin.target_realm, Some("test".to_string()));
                assert_eq!(admin.operation, AdminOperation::CreateUser);
            }
            KeycloakEndpointConfig::Events(_) => panic!("expected Admin config"),
        }
    }

    #[test]
    fn endpoint_config_from_uri_admin_with_user_id() {
        let config = KeycloakEndpointConfig::from_uri(
            "keycloak:admin?operation=getUser&realm=test&userId=user-123",
            "http://localhost:8080",
            true,
            mock_provider(),
        )
        .unwrap();

        match config {
            KeycloakEndpointConfig::Admin(admin) => {
                assert_eq!(admin.user_id, Some("user-123".to_string()));
            }
            KeycloakEndpointConfig::Events(_) => panic!("expected Admin config"),
        }
    }

    #[test]
    fn endpoint_config_from_uri_admin_missing_operation() {
        let result = KeycloakEndpointConfig::from_uri(
            "keycloak:admin?realm=test",
            "http://localhost:8080",
            true,
            mock_provider(),
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("operation"));
    }

    #[test]
    fn endpoint_config_from_uri_events_valid() {
        let config = KeycloakEndpointConfig::from_uri(
            "keycloak:events?realm=test&eventType=events",
            "http://localhost:8080",
            true,
            mock_provider(),
        )
        .unwrap();

        match config {
            KeycloakEndpointConfig::Events(events) => {
                assert_eq!(events.realm, "test");
            }
            KeycloakEndpointConfig::Admin(_) => panic!("expected Events config"),
        }
    }

    #[test]
    fn endpoint_config_from_uri_events_missing_realm() {
        let result = KeycloakEndpointConfig::from_uri(
            "keycloak:events?eventType=events",
            "http://localhost:8080",
            true,
            mock_provider(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn endpoint_config_from_uri_unknown_kind() {
        let result = KeycloakEndpointConfig::from_uri(
            "keycloak:bogus?realm=test",
            "http://localhost:8080",
            true,
            mock_provider(),
        );
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn from_uri_pins_controlled_resolution_with_single_lookup() {
        let server = HttpTestServer::start(Responder::Fixed(Response::ok(b"{}".to_vec())))
            .await
            .expect("fake keycloak target");
        let target_addr = server.local_addr();
        let calls = Cell::new(0usize);
        let lookup = |host: &str, _port: u16| -> std::io::Result<Vec<SocketAddr>> {
            calls.set(calls.get() + 1);
            if host == "pin-target.invalid" {
                Ok(vec![target_addr])
            } else {
                Ok(vec![])
            }
        };
        let server_url = format!("http://pin-target.invalid:{}", server.port());
        let config = KeycloakEndpointConfig::from_uri_with_resolver(
            "keycloak:admin?operation=getUser&realm=test&userId=user-1",
            &server_url,
            true,
            mock_provider(),
            &lookup,
        )
        .expect("endpoint config resolves");
        let KeycloakEndpointConfig::Admin(admin) = config else {
            panic!("expected Admin config");
        };
        let rt: Arc<dyn RuntimeObservability> = Arc::new(PanicRuntimeObservability);
        let mut producer = crate::keycloak_producer::KeycloakAdminProducer::new(admin, rt);
        let exchange = Exchange::new(Message::new(Body::Json(
            serde_json::json!({"username": "u"}),
        )));
        let result = producer.call(exchange).await;
        assert!(
            result.is_ok(),
            "producer must succeed, got: {:?}",
            result.err()
        );
        assert_eq!(calls.get(), 1, "exactly one lookup");
        assert_eq!(server.recorded().len(), 1, "target saw one request");
    }

    #[test]
    fn from_uri_rejects_blocked_server_url() {
        let err = KeycloakEndpointConfig::from_uri(
            "keycloak:admin?operation=getUser",
            "http://localhost:8080",
            false,
            mock_provider(),
        )
        .expect_err("loopback server URL must be rejected when allow_internal=false");
        let msg = err.to_string();
        assert!(msg.contains("SSRF"), "msg: {msg}");
    }

    #[test]
    fn from_uri_rejects_bad_scheme_with_internal_allowed() {
        let err = KeycloakEndpointConfig::from_uri(
            "keycloak:admin?operation=getUser",
            "ftp://localhost:8080",
            true,
            mock_provider(),
        )
        .expect_err("bad scheme must fail even when allow_internal=true");
        let msg = err.to_string();
        assert!(msg.contains("http/https"), "msg: {msg}");
    }

    #[test]
    fn from_uri_with_client_preserves_caller_client() {
        let config = KeycloakEndpointConfig::from_uri_with_client(
            "keycloak:admin?operation=getUser&realm=test",
            "http://localhost:8080",
            true,
            mock_provider(),
            reqwest::Client::new(),
        )
        .expect("framework path config resolves");
        let KeycloakEndpointConfig::Admin(admin) = config else {
            panic!("expected Admin config");
        };
        assert_eq!(admin.server_url, "http://localhost:8080");
        assert_eq!(admin.operation, AdminOperation::GetUser);

        let err = KeycloakEndpointConfig::from_uri_with_client(
            "keycloak:admin?operation=getUser&realm=test",
            "http://localhost:8080",
            false,
            mock_provider(),
            reqwest::Client::new(),
        )
        .expect_err("legacy validator must reject loopback when allow_internal=false");
        let msg = err.to_string();
        assert!(msg.contains("SSRF"), "msg: {msg}");
    }
}
