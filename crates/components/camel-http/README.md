# camel-component-http

> HTTP client and server component for rust-camel

## Overview

The HTTP component provides HTTP client (producer) and HTTP server (consumer) capabilities for rust-camel. Built on `reqwest` for clients and `axum` for servers, it enables REST API integration, webhook handling, and HTTP-based messaging.

## Features

- **HTTP Server (Consumer)**: Listen for incoming HTTP requests
- **HTTP Client (Producer)**: Make outgoing HTTP requests
- **HTTPS Support**: Secure connections with `https` scheme
- **Configurable Timeouts**: Connect, response, and pool idle timeouts
- **Connection Pooling**: Shared `reqwest::Client` with configurable pool settings
- **SSRF Protection**: Optional private IP blocking
- **Streaming**: Direct stream-to-HTTP piping without materialization
- **Native Request Streaming**: Incoming bodies arrive as `Body::Stream`, no RAM materialization
- **Native Response Streaming**: `Body::Stream` responses use chunked transfer encoding automatically
- **Header Mapping**: Automatic header forwarding
- **Status Code Handling**: Configurable success ranges
- **Health Check**: Async TCP listener/connect probe

## Installation

Add to your `Cargo.toml`:

```toml
[dependencies]
camel-component-http = "*"
```

## URI Format

```
http://host:port/path[?options]
https://host:port/path[?options]
```

## Consumer Options (Server)

| Option | Default | Description |
|--------|---------|-------------|
| Host/path from URI | - | e.g., `http://0.0.0.0:8080/api` |
| `maxRequestBody` | `2097152` (2 MB) | If request `Content-Length` exceeds this value, responds 413 before opening the stream. Chunked uploads without `Content-Length` are not limited at the consumer level. |
| `maxInflightRequests` | `1024` | Maximum concurrently in-flight requests per `(host,port)` server. When saturated, the handler returns HTTP 503 immediately (before enqueueing into the consumer channel). Upper bound `tokio::sync::Semaphore::MAX_PERMITS` (2^61-1 on 64-bit targets); oversized values fail configuration with a typed error instead of panicking. |
| `maxResponseBody` | `10485760` (10MB) | Maximum response body size for materialized replies (Bytes, Text, Xml, Json). Returns HTTP 500 if exceeded. `Body::Stream` is excluded. |

## Producer Options (Client)

| Option | Default | Description |
|--------|---------|-------------|
| `httpMethod` | Auto | HTTP method (GET, POST, etc.) |
| `throwExceptionOnFailure` | `true` | Throw on non-2xx responses |
| `okStatusCodeRange` | `200-299` | Success status code range |
| `responseTimeout` | Global default | Response timeout (ms) |
| `allowInternal` | Global default | Allow requests to private IPs |
| `allowCleartext` | `false` | Allow cleartext `http://` to public targets (ADR-0081 transport consent) |
| `blockedHosts` | Global default | Comma-separated blocked hosts; applies to the initial URL and every followed redirect hop (before DNS). IPv6 literal entries match by parsed address in bracketed (`[::1]`) or bare (`::1`) form |
| `maxBodySize` | Global default | Max response body size (bytes) |
| `bridgeEndpoint` | `false` | When `true`, ignore exchange URL headers (`CamelHttpUri`, `CamelHttpPath`, `CamelHttpQuery`) and send to the endpoint URI as-is. Also skips configured auth/`userAgent` headers and OTel trace-context injection. See [URL header inheritance and bridgeEndpoint](#url-header-inheritance-and-bridgeendpoint). |

> **Connection-level settings** (`connect_timeout_ms`, `pool_max_idle_per_host`, `pool_idle_timeout_ms`, `follow_redirects`) are configured globally in `Camel.toml` and cannot be overridden per URI. See [Global Configuration](#global-configuration).

## Usage

### HTTP Server (Consumer)

```rust
use camel_builder::RouteBuilder;
use camel_component_http::HttpComponent;
use camel_core::CamelContext;

let mut ctx = CamelContext::new();
ctx.register_component("http", Box::new(HttpComponent::new()));

// Simple API endpoint
let route = RouteBuilder::from("http://0.0.0.0:8080/hello")
    .process(|ex| async move {
        let mut ex = ex;
        ex.input.body = camel_component_api::Body::Text("Hello, World!".to_string());
        Ok(ex)
    })
    .build()?;
```

### HTTP Client (Producer)

```rust
// GET request
let route = RouteBuilder::from("timer:tick?period=60000")
    .to("https://api.example.com/data")
    .log("Response received", camel_processor::LogLevel::Info)
    .build()?;

// POST request (body becomes request body)
let route = RouteBuilder::from("direct:submit")
    .to("https://api.example.com/submit?httpMethod=POST")
    .build()?;
```

### Dynamic HTTP Method

```rust
// Method from header
let route = RouteBuilder::from("direct:api")
    .set_header("CamelHttpMethod", Value::String("DELETE".into()))
    .to("https://api.example.com/resource")
    .build()?;
```

### Dynamic URL

```rust
// URL from header
let route = RouteBuilder::from("direct:proxy")
    .set_header("CamelHttpUri", Value::String("http://backend.service/api".into()))
    .to("http://localhost/dummy")  // Base URL, overridden by header
    .build()?;
```

### URL header inheritance and bridgeEndpoint

The HTTP consumer sets `CamelHttpMethod`, `CamelHttpPath`, and `CamelHttpQuery` on each inbound Exchange. When the same Exchange reaches an `http:` producer, the producer reads these headers to build the outbound request.

The `bridgeEndpoint` option defaults to `false`. In the default mode:

- `CamelHttpPath` appends to the endpoint URI path. A `/` separator is inserted when needed. If `CamelHttpUri` is set, the path appends to the override URI path instead.
- `CamelHttpQuery` composes with the endpoint query. In the no-override case, endpoint pairs come first and win collisions. Header pairs append for keys that the higher-precedence source does not contain. With a `CamelHttpUri` override, the override URI's own query is the higher-precedence source and the endpoint query does not ride (see [ADR-0071](../../../docs/adr/0071-http-outbound-url-policy.md)).
- `CamelHttpMethod` overrides the method unless the `httpMethod` URI option is set. The full order is the `httpMethod` option, then the `CamelHttpMethod` header, then the body fallback (empty body selects `GET`, non-empty body selects `POST`).

Path inheritance follows Apache Camel semantics. A route entered at `/_forms/contact` that calls `to: http://host/_actions/contact` sends the request to `/_actions/contact/_forms/contact`.

To drop one inherited header, remove it before the producer call:

```yaml
- remove_header:
    key: CamelHttpPath
- to: "http://host/_actions/contact"
```

`remove_header` takes the exact header name and has no wildcard support. Remove `CamelHttpQuery` in a second step when the inherited query is also unwanted.

With `bridgeEndpoint=true`, the producer ignores all exchange URL headers (`CamelHttpUri`, `CamelHttpPath`, `CamelHttpQuery`):

```rust
.to("http://host/endpoint?bridgeEndpoint=true")
```

The request goes to the endpoint base URL with only the endpoint query. `bridgeEndpoint` is a consumed option and adds nothing to the wire query. Bridging also skips the configured auth headers (`authMethod=Basic` or `Bearer`), the configured `userAgent` header, and the OTel W3C trace-context headers when the `otel` feature is enabled. It suits a bridge to a full URL, but it is not a drop-in proxy switch.

When only one header is unwanted, prefer the `remove_header` step. Bridging also disables auth, `userAgent`, and OTel injection, and it ignores `CamelHttpQuery`.

Default path inheritance and `bridgeEndpoint=true` semantics are Apache Camel parity. The `CamelHttpQuery` composition rules are a rust-camel divergence, documented in [ADR-0071](../../../docs/adr/0071-http-outbound-url-policy.md). Neither is a defect. The component emits no runtime warning because a warning would fire on every normal producer call.

### HTTPS

```rust
let route = RouteBuilder::from("timer:secure")
    .to("https://secure.api.com/endpoint")
    .build()?;
```

## Exchange Headers

### Request Headers (Consumer)

| Header | Description |
|--------|-------------|
| `CamelHttpMethod` | HTTP method (GET, POST, etc.) |
| `CamelHttpPath` | Request path |
| `CamelHttpQuery` | Query string |
| All HTTP headers | Forwarded from request |

### Response Headers (Producer)

| Header | Description |
|--------|-------------|
| `CamelHttpResponseCode` | HTTP status code |
| `CamelHttpResponseText` | Status text |
| All response headers | Forwarded from response |

### Request Control Headers (Producer)

| Header | Description |
|--------|-------------|
| `CamelHttpUri` | Override target URL |
| `CamelHttpPath` | Append to base URL path. The http consumer sets it on the inbound Exchange. Appends to the `CamelHttpUri` override path when that header is set. Ignored when `bridgeEndpoint=true`. See [URL header inheritance and bridgeEndpoint](#url-header-inheritance-and-bridgeendpoint). |
| `CamelHttpQuery` | Composes with the endpoint query: header pairs append for keys absent from the higher-precedence source (override URI query first, else endpoint query); collisions keep the higher-precedence pair. The http consumer sets it on the inbound Exchange. Ignored when `bridgeEndpoint=true`. See [URL header inheritance and bridgeEndpoint](#url-header-inheritance-and-bridgeendpoint). |
| `CamelHttpMethod` | Override HTTP method. The http consumer sets it on the inbound Exchange. The `httpMethod` URI option takes precedence. See [URL header inheritance and bridgeEndpoint](#url-header-inheritance-and-bridgeendpoint). |

Outbound URL composition and the `allowedUriHosts` override-host fence follow [ADR-0071](../../../docs/adr/0071-http-outbound-url-policy.md).

## Example: REST API Server

```rust
use camel_builder::RouteBuilder;
use camel_component_http::{HttpComponent, HttpsComponent};
use camel_core::CamelContext;
use camel_component_api::Body;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut ctx = CamelContext::new();
    ctx.register_component("http", Box::new(HttpComponent::new()));

    // GET /api/users
    ctx.add_route(
        RouteBuilder::from("http://0.0.0.0:8080/api/users")
            .process(|ex| async move {
                let mut ex = ex;
                ex.input.body = Body::Text(r#"[{"id":1,"name":"Alice"}]"#.to_string());
                ex.input.set_header("Content-Type", serde_json::Value::String("application/json".into()));
                Ok(ex)
            })
            .build()?
    ).await?;

    // POST /api/users
    ctx.add_route(
        RouteBuilder::from("http://0.0.0.0:8080/api/users")
            .filter(|ex| ex.input.header("CamelHttpMethod").and_then(|v| v.as_str()) == Some("POST"))
                .process(|ex| async move {
                    // Create user from request body
                    Ok(ex)
                })
                .set_body(Body::Text(r#"{"status":"created"}"#))
            .end_filter()
            .build()?
    ).await?;

    ctx.start().await?;
    tokio::signal::ctrl_c().await?;
    ctx.stop().await?;

    Ok(())
}
```

## Example: HTTP Client with Error Handling

```rust
let route = RouteBuilder::from("direct:api-call")
    .to("https://api.service.com/endpoint?throwExceptionOnFailure=true&responseTimeout=5000")
    .build()?;

// With custom error handling
let route = RouteBuilder::from("direct:resilient")
    .error_handler(ErrorHandlerConfig::log_only())
    .to("https://api.service.com/endpoint?throwExceptionOnFailure=false")
    .process(|ex| async move {
        let status = ex.input.header("CamelHttpResponseCode")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if status >= 400 {
            // Handle error response
        }
        Ok(ex)
    })
    .build()?;
```

## Global Configuration

Configure default HTTP settings in `Camel.toml` that apply to all HTTP endpoints:

```toml
[default.components.http]
connect_timeout_ms = 5000           # Connection timeout (default: 5000)
pool_max_idle_per_host = 100        # Max idle connections per host (default: 100)
pool_idle_timeout_ms = 90000        # Idle connection timeout (default: 90000)
follow_redirects = false            # Follow HTTP redirects (default: false)
response_timeout_ms = 30000         # Response timeout (default: 30000)
max_body_size = 10485760            # Max response body size, 10MB (default: 10MB)
max_request_body = 2097152          # Max request body for server, 2MB (default: 2MB)
allow_internal = false           # Allow requests to private IPs (default: false)
blocked_hosts = []                  # Blocked host list (default: empty)
```

URI parameters override **request-level** defaults (`responseTimeout`, `allowInternal`, `blockedHosts`, `maxBodySize`). Connection-level settings (`connect_timeout_ms`, `pool_*`, `follow_redirects`) are baked into the shared connection pool and cannot be overridden per URI.

### Profile-Specific Configuration

```toml
[default.components.http]
connect_timeout_ms = 30000
pool_max_idle_per_host = 100

[production.components.http]
connect_timeout_ms = 5000   # Faster fail in production
pool_idle_timeout_ms = 60000
allow_internal = false

[development.components.http]
connect_timeout_ms = 60000  # More lenient in dev
allow_internal = true    # Allow internal services in dev
```

## SSRF Protection

By default, the HTTP client blocks requests to private IP addresses for security. To allow:

```rust
.to("http://internal.service/api?allowInternal=true")
```

To block specific hosts:

```rust
.to("https://api.example.com?blockedHosts=localhost,127.0.0.1,internal.local")
```

## Streaming & Memory Management

The HTTP component supports native streaming for both producer and consumer.

### Producer (Client) Streaming

The HTTP producer supports streaming request bodies directly without materializing them in memory. Stream bodies are piped to reqwest using `wrap_stream()`.

Memory limits apply when materialization is required (default: 10MB).

### Consumer (Server) Streaming

**Request Bodies:** Incoming HTTP request bodies arrive as `Body::Stream` in the Exchange, with no RAM materialization by default. The `Content-Length` header (if present) populates `StreamMetadata.size_hint`, and `Content-Type` populates `StreamMetadata.content_type`.

**413 Protection:** If the `Content-Length` header exceeds `maxRequestBody`, the server responds with HTTP 413 before opening the stream. Chunked uploads without a `Content-Length` header are not limited at the consumer level.

**In-flight backpressure (`503`):** The per-route `RequestEnvelope` channel capacity equals `maxInflightRequests` with a minimum of 1. The channel is not a second backpressure point. Saturation is enforced at the HTTP handler through the listener's shared semaphore (`maxInflightRequests`). When the permit check fails, the handler returns HTTP 503 before any task starts. The dispatcher acquires the permit and moves it into the `RequestEnvelope`. The per-request consumer task holds the permit until the task ends. A 30 s HTTP handler timeout or a client disconnect releases the handler future, not the permit. The per-request task stops on reply closure before pipeline admission. An already-admitted task keeps the permit until it ends.

**Response Bodies:** 
- `Body::Stream` responses use `Transfer-Encoding: chunked` automatically (no buffering)
- `Body::Bytes` / `Body::Text` responses use standard `Content-Length`

### Streaming Response Example

```rust
// Streaming response example (server-sent data)
from("http://0.0.0.0:8080/stream")
    .process(|exchange| Box::pin(async move {
        let chunks = vec![
            Ok(Bytes::from("chunk1\n")),
            Ok(Bytes::from("chunk2\n")),
        ];
        let stream = Box::pin(futures::stream::iter(chunks));
        exchange.input.body = Body::Stream(StreamBody {
            stream: Arc::new(tokio::sync::Mutex::new(Some(stream))),
            metadata: StreamMetadata::default(),
        });
        Ok(())
    }))
    .build()
```

### Request Body Access

```rust
// Access request body as stream (default) or materialize it
from("http://0.0.0.0:8080/upload")
    .process(|exchange| Box::pin(async move {
        // Option A: keep as stream (zero-copy)
        // exchange.input.body is already Body::Stream
        
        // Option B: materialize when you need the bytes
        let bytes = exchange.input.body.into_bytes(10 * 1024 * 1024).await?;
        exchange.input.body = Body::Bytes(bytes);
        Ok(())
    }))
    .build()
```

## Health Check

The `http` component registers an async health check via `AsyncHealthCheck`.

- **Probe**: TCP connect to the configured `host:port` (wildcard addresses like `0.0.0.0` are remapped to `127.0.0.1`)
- **Healthy**: TCP socket is reachable
- **Unhealthy**: Connection refused or probe times out (3s default)

Health checks are exposed via the health server:

```toml
[observability.health]
enabled = true
port = 8080
```

## Documentation

- [API Documentation](https://docs.rs/camel-component-http)
- [Repository](https://github.com/kennycallado/rust-camel)

## http-static: Static File Serving & SPA Fallback

### Overview

The `http-static` scheme serves static files with optional SPA fallback, custom error pages, and port sharing with API routes. It co-hosts on the same port as `http:` API routes, using longest-prefix routing to dispatch requests.

### URI Format

You can supply the directory in three forms:

- **Path-as-dir at root** — the URI path is the directory, mounted at `/`:
  - `http-static:/srv/www` — `dir=/srv/www`, `mount_path="/"`
- **`?dir=` with an optional prefix** — the URI path is the mount-path prefix, `dir` is the directory:
  - `http-static:/assets?dir=/srv/www` — `dir=/srv/www`, `mount_path="/assets"`
  - `http-static:/app?dir=/var/www/spa&spaFallback=true` — SPA mode on `/app`
- **Camel.toml default** — `[default.components.http-static] dir = "..."` supplies the directory, and the URI `http-static:/` keeps it.

A bare `http-static:/` is an error. It needs a `dir`, from the `dir` query parameter or from Camel.toml.

### Consumer Options

| Parameter | Default | Description |
|-----------|---------|-------------|
| `dir` | (required) | Root directory to serve static files from |
| `port` | `8080` | TCP port |
| `host` | `0.0.0.0` | Bind address |
| `spaFallback` | `false` | Enable SPA mode (serve index.html for unmatched paths) |
| `cacheControl` | `public, max-age=0` | Cache-Control header value |
| `errorPages` | (none) | JSON map of status code → file path, e.g. `{"404":"404.html"}` |

### Features

- **Co-hosting**: Shares port with `http:` API routes
- **Mount path prefix**: URI path derived prefix, longest prefix wins
- **SPA fallback**: GET/HEAD + `Accept: text/html` + no file extension → index.html
- **Directory redirects**: A directory request without a trailing slash returns `307 Temporary Redirect` with a mount-aware `Location`
- **Custom error pages**: Per-mount error pages for 404, 500, etc.; the HTML 404 page is served only for HTML-qualified navigation requests
- **Precompressed serving**: gzip, brotli (`ServeDir`)
- **Cache-Control headers**: Configurable per mount
- **Path traversal prevention**: `..` segments are rejected
- **Directory index**: `index.html` appended for directory requests

### TOML Configuration (Camel.toml)

```toml
[default.components.http-static]
dir = "/var/www"
port = 8080
spaFallback = true
cacheControl = "public, max-age=3600"
```

Error pages are configured as a table:

```toml
[default.components.http-static]
dir = "/var/www"

[default.components.http-static.errorPages]
404 = "errors/404.html"
500 = "errors/500.html"
```

### Routing Precedence

API exact match → static file (longest prefix) → directory redirect (307, prefix-aware) → SPA fallback (if qualified) → custom HTML 404 (HTML-qualified requests only) → plain 404

### Redirects and Error Pages

A request for a directory without a trailing slash (for example `/about` when `about/` exists) returns `307 Temporary Redirect`. `ServeDir` builds the `Location` from the mount-stripped path, so the dispatch re-adds the matched mount prefix before returning it. A root mount (`/`) does not double-prefix, and the query string is preserved. Absolute-URI (`scheme://...`) and authority-form (`//host/...`) targets are treated as external and forwarded untouched; 304 Not Modified responses pass through unchanged.

The custom HTML 404 page is content-aware. It is served only for HTML-qualified requests: GET/HEAD with `Accept: text/html` or `*/*` and a path without a file extension, the same rule as the SPA fallback. Missing assets and non-HTML accepts get a plain `404 Not Found`, even when `errorPages` configures a 404 page. Error-page scoping by mount is unchanged.

```text
http-static:/srv/www  mounted at /   GET /about?a=1     -> 307  Location: /about/?a=1
http-static:/docs?dir=...            GET /docs/about    -> 307  Location: /docs/about/
                                     GET /missing.js    -> 404  Not Found (plain)
                                     GET /missing-page  -> 404  custom 404 page (Accept: text/html)
```

## License

Apache-2.0

## Contributing

Contributions are welcome! Please see the [main repository](https://github.com/kennycallado/rust-camel) for details.
