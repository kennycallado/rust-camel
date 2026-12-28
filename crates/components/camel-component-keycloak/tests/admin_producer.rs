use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use camel_component_api::test_support::PanicRuntimeObservability;
use camel_component_api::test_support::http::{HttpTestServer, Responder, Response};
fn test_rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
    std::sync::Arc::new(PanicRuntimeObservability)
}

use async_trait::async_trait;
use camel_auth::oauth2::TokenProvider;
use camel_auth::types::AuthError;
use camel_component_api::{Body, CamelError, Exchange, Message};
use camel_component_keycloak::{
    AdminEndpointConfig, AdminOperation, KeycloakAdminProducer, KeycloakEndpointConfig,
};
use tower::Service;
use wiremock::matchers::{body_json, body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Debug, Clone)]
struct MockTokenProvider;

#[async_trait]
impl TokenProvider for MockTokenProvider {
    async fn get_token(&self) -> Result<String, AuthError> {
        Ok("test-admin-token".to_string())
    }
}

#[derive(Debug)]
struct CountingTokenProvider {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl TokenProvider for CountingTokenProvider {
    async fn get_token(&self) -> Result<String, AuthError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok("test-admin-token".to_string())
    }
}

fn counting_provider() -> (Arc<CountingTokenProvider>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(CountingTokenProvider {
        calls: Arc::clone(&calls),
    });
    (provider, calls)
}

#[derive(Debug)]
struct PanicTokenProvider;

#[async_trait]
impl TokenProvider for PanicTokenProvider {
    async fn get_token(&self) -> Result<String, AuthError> {
        panic!("token provider must not be called")
    }
}

fn make_config_with_provider(
    server_url: &str,
    operation: AdminOperation,
    realm: &str,
    user_id: Option<&str>,
    token_provider: Arc<dyn TokenProvider>,
    http: reqwest::Client,
) -> AdminEndpointConfig {
    AdminEndpointConfig {
        server_url: server_url.to_string(),
        target_realm: Some(realm.to_string()),
        operation,
        user_id: user_id.map(|s| s.to_string()),
        token_provider,
        http,
    }
}

fn make_config(
    server_url: &str,
    operation: AdminOperation,
    realm: &str,
    user_id: Option<&str>,
) -> AdminEndpointConfig {
    make_config_with_provider(
        server_url,
        operation,
        realm,
        user_id,
        Arc::new(MockTokenProvider),
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("test http client"),
    )
}

#[tokio::test]
async fn admin_producer_create_user_success() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/admin/realms/test/users"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .and(body_partial_json(
            serde_json::json!({ "username": "testuser" }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": "user-123",
            "username": "testuser"
        })))
        .mount(&server)
        .await;

    let config = make_config(&server.uri(), AdminOperation::CreateUser, "test", None);
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Json(serde_json::json!({
        "username": "testuser",
        "email": "test@example.com"
    }))));

    let result = producer.call(exchange).await.unwrap();
    match &result.input.body {
        Body::Json(val) => {
            assert_eq!(val["id"], "user-123");
            assert_eq!(val["username"], "testuser");
        }
        _ => panic!("expected JSON body"),
    }
}

#[tokio::test]
async fn admin_producer_delete_user_success() {
    let server = MockServer::start().await;

    Mock::given(method("DELETE"))
        .and(path("/admin/realms/test/users/user-123"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let config = make_config(
        &server.uri(),
        AdminOperation::DeleteUser,
        "test",
        Some("user-123"),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));

    let result = producer.call(exchange).await.unwrap();
    assert!(matches!(result.input.body, Body::Empty));
}

#[tokio::test]
async fn admin_producer_get_user_success() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/admin/realms/test/users/user-456"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "user-456",
            "username": "getuser",
            "email": "get@example.com"
        })))
        .mount(&server)
        .await;

    let config = make_config(
        &server.uri(),
        AdminOperation::GetUser,
        "test",
        Some("user-456"),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));

    let result = producer.call(exchange).await.unwrap();
    match &result.input.body {
        Body::Json(val) => {
            assert_eq!(val["id"], "user-456");
            assert_eq!(val["username"], "getuser");
        }
        _ => panic!("expected JSON body"),
    }
}

#[tokio::test]
async fn admin_producer_create_role_success() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/admin/realms/test/roles"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .and(body_partial_json(
            serde_json::json!({ "name": "admin-role" }),
        ))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    let config = make_config(&server.uri(), AdminOperation::CreateRole, "test", None);
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Json(serde_json::json!({
        "name": "admin-role",
        "description": "Admin role"
    }))));

    let result = producer.call(exchange).await.unwrap();
    assert!(matches!(result.input.body, Body::Empty));
}

#[tokio::test]
async fn admin_producer_assign_role_success() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path(
            "/admin/realms/test/users/user-789/role-mappings/realm",
        ))
        .and(header("Authorization", "Bearer test-admin-token"))
        .and(body_json(
            serde_json::json!([{ "id": "role-1", "name": "admin" }]),
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let config = make_config(
        &server.uri(),
        AdminOperation::AssignRole,
        "test",
        Some("user-789"),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Json(serde_json::json!([
        { "id": "role-1", "name": "admin" }
    ]))));

    let result = producer.call(exchange).await.unwrap();
    assert!(matches!(result.input.body, Body::Empty));
}

#[tokio::test]
async fn admin_producer_create_client_success() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/admin/realms/test/clients"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .and(body_partial_json(
            serde_json::json!({ "clientId": "my-client" }),
        ))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    let config = make_config(&server.uri(), AdminOperation::CreateClient, "test", None);
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Json(serde_json::json!({
        "clientId": "my-client",
        "publicClient": true
    }))));

    let result = producer.call(exchange).await.unwrap();
    assert!(matches!(result.input.body, Body::Empty));
}

#[tokio::test]
async fn admin_producer_create_realm_success() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/admin/realms"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .and(body_partial_json(
            serde_json::json!({ "realm": "new-realm" }),
        ))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    let config = make_config(&server.uri(), AdminOperation::CreateRealm, "ignored", None);
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Json(serde_json::json!({
        "realm": "new-realm",
        "enabled": true
    }))));

    let result = producer.call(exchange).await.unwrap();
    assert!(matches!(result.input.body, Body::Empty));
}

#[tokio::test]
async fn admin_producer_api_error() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/admin/realms/test/users/secret-id"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "error": "User not found",
            "path": "/admin/realms/test/users/secret-id"
        })))
        .mount(&server)
        .await;

    let config = make_config(
        &server.uri(),
        AdminOperation::GetUser,
        "test",
        Some("secret-id"),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));

    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(msg.contains("getUser"), "message: {msg}");
            assert!(msg.contains("404"), "message: {msg}");
            assert!(!msg.contains("secret-id"), "message: {msg}");
            assert!(!msg.contains("/admin/realms"), "message: {msg}");
            assert!(!msg.contains("User not found"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
}

#[tokio::test]
async fn admin_producer_user_id_from_header() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/admin/realms/test/users/from-property"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "from-property",
            "username": "propertyuser"
        })))
        .mount(&server)
        .await;

    let config = make_config(&server.uri(), AdminOperation::GetUser, "test", None);
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property("camel.keycloak.userId", serde_json::json!("from-property"));

    let result = producer.call(exchange).await.unwrap();
    match &result.input.body {
        Body::Json(val) => {
            assert_eq!(val["id"], "from-property");
            assert_eq!(val["username"], "propertyuser");
        }
        _ => panic!("expected JSON body"),
    }
}

#[tokio::test]
async fn admin_producer_rejects_traversal_user_id_with_zero_hits() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/admin/realms/other"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let (provider, calls) = counting_provider();
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::DeleteUser,
        "test",
        None,
        provider,
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property("camel.keycloak.userId", serde_json::json!("../../other"));

    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(msg.contains("deleteUser"), "message: {msg}");
            assert!(!msg.contains("../../other"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn admin_producer_rejects_each_invalid_user_id_with_zero_hits() {
    let values = [
        "", ".", "..", "a/b", "a\\b", "a?b", "a#b", "a%b", "a\nb", "a\u{0}b", "user-id ",
    ];
    for value in values {
        let server = MockServer::start().await;
        let (provider, calls) = counting_provider();
        let config = make_config_with_provider(
            &server.uri(),
            AdminOperation::DeleteUser,
            "test",
            None,
            provider,
            reqwest::Client::new(),
        );
        let mut producer = KeycloakAdminProducer::new(config, test_rt());

        let mut exchange = Exchange::new(Message::new(Body::Empty));
        exchange.set_property("camel.keycloak.userId", serde_json::json!(value));

        let result = producer.call(exchange).await;
        match result {
            Err(CamelError::ProcessorError(msg)) => {
                assert!(msg.contains("deleteUser"), "message: {msg}");
                if value.is_empty() {
                    assert_eq!(
                        msg,
                        "keycloak admin operation deleteUser: invalid userId: must be a single URL path segment"
                    );
                } else {
                    assert!(
                        !msg.contains(value),
                        "message must not contain {value:?}: {msg}"
                    );
                }
            }
            Err(other) => panic!("expected ProcessorError for {value:?}, got {other:?}"),
            Ok(_) => panic!("expected ProcessorError for {value:?}, got Ok"),
        }
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "no request for {value:?}"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "no token call for {value:?}"
        );
    }
}

#[tokio::test]
async fn admin_producer_rejects_config_sourced_invalid_user_id() {
    let server = MockServer::start().await;
    let (provider, calls) = counting_provider();
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::DeleteUser,
        "test",
        Some("../../other"),
        provider,
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property(
        "camel.keycloak.userId",
        serde_json::json!("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"),
    );

    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(msg.contains("deleteUser"), "message: {msg}");
            assert!(!msg.contains("../../other"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn admin_producer_rejects_config_sourced_invalid_realm() {
    let cases = [
        (AdminOperation::CreateUser, None, "createUser"),
        (
            AdminOperation::DeleteUser,
            Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"),
            "deleteUser",
        ),
    ];
    for (operation, user_id, name) in cases {
        let server = MockServer::start().await;
        let (provider, calls) = counting_provider();
        let config = make_config_with_provider(
            &server.uri(),
            operation,
            "../other",
            user_id,
            provider,
            reqwest::Client::new(),
        );
        let mut producer = KeycloakAdminProducer::new(config, test_rt());

        let exchange = Exchange::new(Message::new(Body::Empty));
        let result = producer.call(exchange).await;
        match result {
            Err(CamelError::ProcessorError(msg)) => {
                assert!(msg.contains(name), "message: {msg}");
                assert!(!msg.contains("../other"), "message: {msg}");
            }
            Err(other) => panic!("expected ProcessorError for {name}, got {other:?}"),
            Ok(_) => panic!("expected ProcessorError for {name}, got Ok"),
        }
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "no request for {name}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "no token call for {name}");
    }
}

#[tokio::test]
async fn admin_producer_rejects_uri_sourced_invalid_user_id() {
    let server = MockServer::start().await;
    let (provider, calls) = counting_provider();
    let config = KeycloakEndpointConfig::from_uri(
        "keycloak:admin?operation=deleteUser&realm=test&userId=../../other",
        &server.uri(),
        true,
        provider,
    )
    .expect("endpoint config parses");
    let KeycloakEndpointConfig::Admin(admin) = config else {
        panic!("expected Admin config");
    };
    assert_eq!(admin.user_id.as_deref(), Some("../../other"));
    assert_eq!(admin.target_realm.as_deref(), Some("test"));
    let mut producer = KeycloakAdminProducer::new(admin, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert_eq!(
                msg,
                "keycloak admin operation deleteUser: invalid userId: must be a single URL path segment"
            );
            assert!(msg.contains("deleteUser"), "message: {msg}");
            assert!(!msg.contains("../../other"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn admin_producer_rejects_uri_sourced_invalid_realm() {
    let server = MockServer::start().await;
    let (provider, calls) = counting_provider();
    let config = KeycloakEndpointConfig::from_uri(
        "keycloak:admin?operation=createUser&realm=../other",
        &server.uri(),
        true,
        provider,
    )
    .expect("endpoint config parses");
    let KeycloakEndpointConfig::Admin(admin) = config else {
        panic!("expected Admin config");
    };
    assert_eq!(admin.target_realm.as_deref(), Some("../other"));
    assert_eq!(admin.operation, AdminOperation::CreateUser);
    let mut producer = KeycloakAdminProducer::new(admin, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(msg.contains("createUser"), "message: {msg}");
            assert!(!msg.contains("../other"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn admin_producer_config_user_id_wins_over_property() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/admin/realms/test/users/config-id"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "config-id",
            "username": "configuser"
        })))
        .mount(&server)
        .await;

    let (provider, calls) = counting_provider();
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::GetUser,
        "test",
        Some("config-id"),
        provider,
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property("camel.keycloak.userId", serde_json::json!("property-id"));

    let result = producer.call(exchange).await;
    assert!(result.is_ok(), "expected Ok, got {:?}", result.err());
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/admin/realms/test/users/config-id");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn admin_producer_create_realm_ignores_invalid_identifiers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/admin/realms"))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    let (provider, calls) = counting_provider();
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::CreateRealm,
        "../other",
        None,
        provider,
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property("camel.keycloak.userId", serde_json::json!("a/b"));

    let result = producer.call(exchange).await;
    assert!(result.is_ok(), "expected Ok, got {:?}", result.err());
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url.path(), "/admin/realms");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn admin_producer_valid_uuid_user_id_still_works() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path(
            "/admin/realms/test/users/5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b",
        ))
        .and(header("Authorization", "Bearer test-admin-token"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let (provider, calls) = counting_provider();
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::DeleteUser,
        "test",
        Some("5f1e0c8a-2b3d-4e5f-8a9b-0c1d2e3f4a5b"),
        provider,
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = producer.call(exchange).await;
    assert!(result.is_ok(), "expected Ok, got {:?}", result.err());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn admin_producer_validation_precedes_token_acquisition() {
    let server = MockServer::start().await;
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::DeleteUser,
        "test",
        None,
        Arc::new(PanicTokenProvider),
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property("camel.keycloak.userId", serde_json::json!("a?b"));

    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(msg.contains("deleteUser"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
}

#[tokio::test]
async fn admin_producer_rejects_valid_trailing_space_segment() {
    let server = MockServer::start().await;
    let (provider, _calls) = counting_provider();
    let config = make_config_with_provider(
        &server.uri(),
        AdminOperation::GetUser,
        "test",
        None,
        provider,
        reqwest::Client::new(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let mut exchange = Exchange::new(Message::new(Body::Empty));
    exchange.set_property("camel.keycloak.userId", serde_json::json!("user-id "));

    let result = producer.call(exchange).await;
    match result {
        Err(CamelError::ProcessorError(_)) => {}
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn admin_producer_transport_error_redacts_request_url_identifier() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{addr}");
    let (provider, _calls) = counting_provider();
    let config = make_config_with_provider(
        &server_url,
        AdminOperation::GetUser,
        "realm-marker-7f3",
        Some("accepted-secret-id"),
        provider,
        reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_millis(100))
            .build()
            .unwrap(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = producer.call(exchange).await;
    drop(listener);

    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(
                msg.contains("keycloak admin request failed"),
                "message: {msg}"
            );
            assert!(!msg.contains("accepted-secret-id"), "message: {msg}");
            assert!(!msg.contains("realm-marker-7f3"), "message: {msg}");
            assert!(!msg.contains(server_url.as_str()), "message: {msg}");
            assert!(!msg.contains("/admin/realms"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
}

#[tokio::test]
async fn admin_producer_body_read_error_redacts_request_url_identifier() {
    let server = HttpTestServer::start(Responder::Fixed(Response::raw(
        b"HTTP/1.1 200 OK\r\nContent-Length: 32\r\nConnection: close\r\n\r\nshort".to_vec(),
    )))
    .await
    .expect("truncated-body server");
    let server_url = format!("http://{}", server.local_addr());
    let (provider, _calls) = counting_provider();
    let config = make_config_with_provider(
        &server_url,
        AdminOperation::GetUser,
        "realm-marker-7f3",
        Some("accepted-secret-id"),
        provider,
        reqwest::Client::builder().no_proxy().build().unwrap(),
    );
    let mut producer = KeycloakAdminProducer::new(config, test_rt());

    let exchange = Exchange::new(Message::new(Body::Empty));
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), producer.call(exchange))
        .await
        .expect("producer completes before deadline");
    let recorded_len = server.recorded().len();
    server.shutdown().await;

    match result {
        Err(CamelError::ProcessorError(msg)) => {
            assert!(msg.contains("failed to read response"), "message: {msg}");
            assert!(!msg.contains(server_url.as_str()), "message: {msg}");
            assert!(!msg.contains("accepted-secret-id"), "message: {msg}");
            assert!(!msg.contains("realm-marker-7f3"), "message: {msg}");
            assert!(!msg.contains("/admin/realms"), "message: {msg}");
        }
        Err(other) => panic!("expected ProcessorError, got {other:?}"),
        Ok(_) => panic!("expected ProcessorError, got Ok"),
    }
    assert_eq!(recorded_len, 1);
}
