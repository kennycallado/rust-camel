//! Regression guard for `master-wrapped-security`: a loopback wrapped HTTP
//! delegate with no security declaration must serve after leadership is
//! acquired.

mod support;

use std::sync::Arc;
use std::time::Duration;

use camel_api::NoopPlatformService;
use camel_api::Value;
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_api::ComponentBundle;
use camel_component_http::HttpComponent;
use camel_component_log::LogComponent;
use camel_core::CamelContext;
use camel_master::MasterBundle;
use reqwest::Client;
use support::stage_http_listener;

#[tokio::test(flavor = "multi_thread")]
async fn loopback_master_http_public_delegate_serves_after_leadership() {
    let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1"))
        .await
        .expect("staged listener within deadline");

    let build_future = CamelContext::builder()
        .platform_service(Arc::new(NoopPlatformService::default()))
        .build();
    let mut ctx = tokio::time::timeout(Duration::from_secs(10), build_future)
        .await
        .expect("context build within deadline")
        .expect("context build succeeds");

    MasterBundle::from_toml(toml::Value::Table(toml::map::Map::new()))
        .expect("empty master bundle parses")
        .register_all(&mut ctx);
    ctx.register_component(HttpComponent::new());
    ctx.register_component(LogComponent::new());

    let uri = format!("master:wrapguard:http://127.0.0.1:{port}/x");
    let route = RouteBuilder::from(&uri)
        .route_id("master-wrap-guard")
        .set_body(Value::String("ok".into()))
        .set_header("CamelHttpResponseCode", Value::Number(200.into()))
        .to("log:info?showBody=false")
        .build()
        .expect("wrapped route builds");

    let add_future = ctx.add_route_definition(route);
    tokio::time::timeout(Duration::from_secs(10), add_future)
        .await
        .expect("add_route_definition within deadline")
        .expect("route definition accepted");

    let start_future = ctx.start();
    tokio::time::timeout(Duration::from_secs(10), start_future)
        .await
        .expect("ctx.start within deadline")
        .expect("context starts");

    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("HTTP client built with ambient proxy and redirects disabled");
    let url = format!("http://127.0.0.1:{port}/x");
    let body = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(resp) = client.get(&url).send().await {
                let status = resp.status();
                if let Ok(body) = resp.text().await
                    && status == 200
                {
                    return body;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("delegate served status 200 within 5s deadline");
    assert!(
        body.contains("ok"),
        "expected body to contain \"ok\", got {body:?}"
    );

    let stop_future = ctx.stop();
    tokio::time::timeout(Duration::from_secs(10), stop_future)
        .await
        .expect("ctx.stop within deadline")
        .expect("context stops");
}
