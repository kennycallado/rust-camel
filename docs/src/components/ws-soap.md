# WebSocket and SOAP (CXF)

The WebSocket component (`ws`, `wss`) serves and connects to real-time bidirectional endpoints. The CXF component (`cxf`) calls and hosts SOAP services through a supervised Java bridge. Both speak plain URI syntax. No code generation. No SOAP engine in the Rust data plane.

The ws-server example wires a chat broadcast and a per-connection echo against the same port:

```rust,ignore
use camel_api::{CamelError, Value};
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_ws::WsComponent;
use camel_core::context::CamelContext;

#[tokio::main]
async fn main() -> Result<(), CamelError> {
    let mut ctx = CamelContext::builder().build().await.unwrap();
    ctx.register_component(WsComponent::new());

    // Echo: CamelWsConnectionKey arrives on the inbound message; the producer
    // targets the same key on the same path, so the reply reaches the sender.
    let echo_route = RouteBuilder::from("ws://0.0.0.0:9000/echo")
        .route_id("ws-echo")
        .to("ws://0.0.0.0:9000/echo")
        .build()?;

    // Chat: CamelWsSendToAll=true tells the producer to fan out to every
    // local client connected to /chat.
    let chat_route = RouteBuilder::from("ws://0.0.0.0:9000/chat")
        .route_id("ws-chat")
        .set_header("CamelWsSendToAll", Value::Bool(true))
        .to("ws://0.0.0.0:9000/chat")
        .build()?;

    ctx.add_route_definition(echo_route).await?;
    ctx.add_route_definition(chat_route).await?;
    ctx.start().await?;
    Ok(())
}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: ws-echo
    from: "ws://0.0.0.0:9000/echo"
    steps:
      - to: "ws://0.0.0.0:9000/echo"
  - id: ws-chat
    from: "ws://0.0.0.0:9000/chat"
    steps:
      - set_header:
          key: "CamelWsSendToAll"
          value: "true"
      - to: "ws://0.0.0.0:9000/chat"
```

The echo route replies to the sender. The chat route broadcasts to every local client on `/chat`. The two routes share one port because `ServerRegistry` keys servers by port and paths register independently.

</details>

## WebSocket URI

```text
ws://host:port/path[?options]
wss://host:port/path[?options]
```

| Parameter | Default | Description |
| --- | --- | --- |
| `maxConnections` | `100` | Maximum concurrent connections for the path |
| `maxMessageSize` | `65536` | Inbound message size limit in bytes; server mode also applies it at the protocol layer as the message and frame limit on upgrade (rejects fragmented oversize before assembly; close 1009 when the transport permits delivery) |
| `heartbeatIntervalMs` | `0` | Ping interval in ms; `0` disables heartbeat |
| `idleTimeoutMs` | `0` | Idle close timeout in ms; `0` disables it |
| `maxConnectionLifetimeMs` | `0` | Maximum connection lifetime in ms; `0` disables it |
| `connectTimeoutMs` | `10000` | Client connect timeout in ms |
| `responseTimeoutMs` | `30000` | Client response timeout in ms |
| `allowOrigin` | `*` | Allowed `Origin` header for upgrade requests |
| `tlsCert` | required for `wss` | Path to TLS certificate |
| `tlsKey` | required for `wss` | Path to TLS private key |
| `subprotocols` | empty (none requested) | Comma-separated WebSocket subprotocols sent as `Sec-WebSocket-Protocol` on client connect |

Reconnection is not a URI parameter. It is configured once as a structured policy under `[components.ws.reconnect]` (`enabled`, `max_attempts`, `initial_delay_ms`, `multiplier`, `max_delay_ms`, `jitter_factor`, and the optional `max_attempts_absolute` hard cap). The flat parameters `reconnect`, `reconnectMaxAttempts`, and `reconnectDelayMs` were removed: a URI that still carries any of them fails endpoint creation with an error naming the replacement. Without the section, the ws defaults apply (enabled, 5 attempts, 1000 ms initial delay, no jitter). See the camel-ws crate README for a full example.

TLS uses rustls. No OpenSSL dependency.

## WebSocket consumer

`ws://0.0.0.0:9000/chat` accepts inbound upgrade requests and submits one Exchange per received frame. The Consumer sets three headers on every inbound message:

| Header | Value |
| --- | --- |
| `CamelWsConnectionKey` | UUID that identifies the connection for targeted replies |
| `CamelWsPath` | URL path that received the frame |
| `CamelWsRemoteAddress` | Peer socket address as a string |

A `ServerRegistry` keys servers by port. The first Consumer to register on a port fixes the host and TLS mode; sharing a server requires the same bind host and TLS mode, because a matching port alone is not enough. A later registration with a different host fails with `EndpointCreationFailed` (`ws server on port {p} bound to {a}, requested {b}`), and with the other TLS mode fails (`Server on port N already running with different TLS mode`). Host comparison strips surrounding IPv6 brackets, is case-insensitive, and compares parsed IP addresses when both sides parse (`[::1]` equals `::1`); host aliases fail closed (`localhost` does not match `127.0.0.1`, `0.0.0.0` does not match `127.0.0.1`). In server mode `maxMessageSize` is applied at the protocol layer as both the message and frame limit on upgrade: oversized or fragmented-over-limit messages are rejected before assembly; the connection closes with code 1009 when the transport permits delivery (bounded close-send deadline). The frame cap also covers control frames, so a limit below 125 bytes rejects larger control frames, and a limit above 16 MiB raises the frame ceiling. Multiple Consumers on the same port share one server and register independent paths. Consumer shutdown removes the path, the security policy, and the connection registry. The server stays alive until the process exits.

The upgrade handler (`dispatch_handler`) checks `Origin` against `allowOrigin` before any auth step. When a `SecurityContext` is attached, the handler fails closed on missing credentials, denied policy decisions, and future `AuthorizationDecision` variants. Query-token values are redacted before logging (ADR-0051). TLS certificate and key paths in `WsEndpointConfig::fmt` are redacted as well. The crate applies a stricter diagnostic policy than ADR-0051 because the cert and key paths sit on the same boundary.

A server-mode connection has a lifetime deadline from the token `exp` claim (integer Unix seconds) and the optional `maxConnectionLifetimeMs` parameter or `max_connection_lifetime_ms` setting. At the deadline the server removes the connection from the registry. It sends close code 1008 when the writer is idle and the sink accepts the close frame within the close deadline; otherwise it disconnects without 1008. An in-place policy change through `WsAppState::publish_path_policy` re-evaluates established connections on a 1 s tick and closes connections that no longer satisfy the current provider entry or effective audience binding. A managed path with a missing plan rejects new upgrades with 403; a legacy unplanned path stays Public pass-through. A per-frame policy denial does not close the socket (accepted residual). See the camel-ws crate README and the authorization guide for the full rules.

## WebSocket producer

The Producer has two modes. The mode is selected by the inbound Exchange and the URI:

- **Outbound client mode** when no local Consumer matches the URI. The Producer opens a Tokio-tungstenite connection, sends the body, and reads the first reply.
- **Server-send mode** when a local Consumer matches the URI. The Producer never opens a new socket. It writes to the local connection registry.

The mode picker inspects three signals: the `CamelWsSendToAll` header, the `CamelWsConnectionKey` header, and the presence of a local Consumer on `(host, port, path)`. Any one of them selects server-send mode. The producer then targets the keys in `CamelWsConnectionKey` (comma-separated) or, with `CamelWsSendToAll=true`, every active connection on the path.

The body becomes a `Text` frame by default. Set `CamelWsMessageType` to `binary` for a `Binary` frame. The URI parameter `binaryPayload=true` makes binary the default for that endpoint.

The client mode reconnects on transient failures with the `NetworkRetryPolicy` configured under `[components.ws.reconnect]`. The producer also surfaces backpressure: when a server-send channel is full, it sets `CamelWsDeliveryDropped` and returns `Err` on the next `poll_ready` call.

## WebSocket security

Auth rides the unified transport auth kernel (ADR-0061; see [Authentication and authorization](../services/auth.md)). When a route carries a compiled security plan, the upgrade handler authenticates per the plan's credential sources via `kernel_authenticate` and stamps the typed principal carrier onto every message Exchange; a non-Public route without the carrier is denied pre-pipeline by the strict dispatch check. Failed authentication returns `401` at the upgrade. Policy evaluation errors return `500` and increment the `e:ws:policy-eval` metric (ADR-0012 class e). The health pin becomes the operator signal for bind failures (ADR-0012 class g).

## CXF URI

```text
cxf://http://host:port/path?wsdl=file.wsdl&service={ns}Name&port={ns}Port[&operation=opName][&profile=profile_name][&timeout_ms=N][&mtom_enabled=true|false]
```

| Parameter | Required | Description |
| --- | --- | --- |
| `wsdl` | yes | Path to the WSDL file |
| `service` | yes | Service name in `{namespace}Name` form |
| `port` | yes | Port name in `{namespace}Name` form |
| `operation` | no | SOAP operation; falls back to the `CamelCxfOperation` header |
| `profile` | yes (resolver) | Profile name from `Camel.toml` |
| `timeout_ms` | no | Per-request timeout in ms |
| `mtom_enabled` | no | `true` sets `multipart/related` and `SOAPAction` headers; MTOM encoding is partial ([CXF-014]) |
| `address` (path) | yes | Producer: SOAP target URL. Consumer: bind address override |

The Rust component treats the SOAP envelope and WSDL as opaque bytes. No XML parser runs in this crate. The supervised Java bridge owns parsing, DTD handling, and entity resolution. The XXE boundary lives in the bridge process (ADR-0032).

The cxf-example ships a producer that fires every ten seconds and a consumer that returns a fixed response:

```yaml
routes:
  - id: cxf-producer-hello
    from: "timer:hello-tick?period=10000"
    steps:
      - set_body:
          value: "<sayHello><name>World</name></sayHello>"
      - to: "cxf://http://localhost:8080/hello?wsdl=wsdl/hello.wsdl&service={http://example.com/hello}HelloService&port={http://example.com/hello}HelloPort&operation=sayHello&profile=hello"
      - log: "SOAP response: ${body}"
```

<details>
<summary>Consumer route (YAML)</summary>

```yaml
routes:
  - id: cxf-consumer-hello
    from: "cxf://http://0.0.0.0:9090/cxf/hello?wsdl=wsdl/hello.wsdl&service={http://example.com/hello}HelloService&port={http://example.com/hello}HelloPort&profile=hello"
    steps:
      - log: "Received SOAP request: ${body}"
      - set_body:
          simple: "<sayHelloResponse><message>Hello from rust-camel!</message></sayHelloResponse>"
```

The body of the response Exchange is what the bridge writes back as the SOAP body. The bridge wraps it in an envelope and signs it with the profile's certificates.

</details>

The example ships with `Camel.toml` that declares the profile:

```toml
[components.cxf]
# Uses the component default from camel_cxf::BRIDGE_VERSION.
bind_address = "http://0.0.0.0:9090/cxf"

[[components.cxf.profiles]]
name = "hello"
wsdl_path = "wsdl/hello.wsdl"
service_name = "{http://example.com/hello}HelloService"
port_name = "{http://example.com/hello}HelloPort"
```

## CXF bridge

The component spawns a single GraalVM native Java bridge process on first use. The Rust side calls `ensure_binary_for_spec` to download (or reuse) the bridge binary, then starts it with `CXF_PROFILES` and `CXF_PROFILE_<NAME>_*` environment variables. The bridge prints a JSON readiness line on stdout; the Rust side reads the ephemeral gRPC port and the health endpoint URL from that line.

Profile names must match `[a-z0-9_]+`. The validator rejects uppercase, hyphens, and spaces at config load time. Each profile owns its own WSDL, service, port, and optional keystore and truststore. Multiple profiles share one bridge process.

A background health monitor probes the bridge on a configurable interval (default 5s). On a failed health check the monitor moves the slot to `Degraded` and triggers a restart with exponential backoff (capped at 30s). After 10 failed restart attempts the monitor transitions the slot to permanent `Degraded`. The route startup fails fast when the initial probe returns `Degraded` or `Stopped`.

On shutdown the order matters. Call `pool.begin_shutdown()` before `ctx.stop()` so the health monitor does not race a restart against shutdown. The CLI handles this for you with Ctrl+C.

## CXF configuration

The TOML surface is validated level by level before the typed decode.

#### Accepted configuration keys per level

| Level | Accepted keys |
| --- | --- |
| `[components.cxf]` | `profiles`, `max_bridges`, `bridge_start_timeout_ms`, `health_check_interval_ms`, `bridge_cache_dir`, `version`, `bind_address`, `soap_tls_cert_path`, `soap_tls_key_path`, `soap_tls_client_ca_path`, `soap_tls_pkcs12_path`, `soap_tls_pkcs12_password`, `reconnect` |
| `[[components.cxf.profiles]]` | `name`, `address`, `wsdl_path`, `service_name`, `port_name`, `security` |
| `profiles.<name>.security` | `keystore_path`, `keystore_password`, `truststore_path`, `truststore_password`, `sig_username`, `sig_password`, `enc_username`, `security_actions_out`, `security_actions_in`, `signature_algorithm`, `signature_digest_algorithm`, `signature_c14n_algorithm`, `signature_parts`, `allowed_signature_algorithms`, `allowed_digest_algorithms`, `allow_expired_pinned_certificate`, `timestamp_ttl_seconds`, `timestamp_future_tolerance_seconds`, `fault_status`, `exposed_soap_headers`, `tls` |
| `profiles.<name>.security.tls` | `keystore_path`, `keystore_password`, `keystore_type`, `truststore_path`, `truststore_password`, `truststore_type` |

An unknown key, or a known key placed in the wrong table, fails the load with an error that names the profile (or `[components.cxf]`), the key, and where the key is accepted. Keys accepted at more than one level (`keystore_path`, `keystore_password`, `truststore_path`, `truststore_password`) name every location. The list above is the contract: it is derived from the config structs and enforced fail-closed at load, so a key that is not listed for a level is dead config and is rejected (dead-config-policy).

A `listener_tls` table is not TOML surface — configure pool listener TLS with the five flat `soap_tls_*` keys. The `CXF_PROFILE_*` environment-variable surface handed to the bridge is unchanged: environment variables are not config keys and are not validated here.

One boundary: the strict check validates the `reconnect` KEY at pool level but does not look inside its value; the nested retry-policy keys are owned by the shared `NetworkRetryPolicy` type (camel-component-api) and keep their own validation.

## CXF producer

`cxf://http://host:port/path?...` sends the Exchange body as a SOAP request. The body bytes go over gRPC with the configured `security_profile` selector. The bridge resolves the profile, signs the envelope with the profile's certificate when WS-Security is configured, and POSTs the request to the SOAP target. The response bytes come back as the Exchange body.

The `profile` query parameter is required. The endpoint resolver looks up the profile in `CxfBridgePool::configured_profiles`; an unknown name fails endpoint creation with `unknown profile 'X'`. The `operation` parameter is optional when the WSDL declares a single operation. Use the `CamelCxfOperation` header to override the operation per Exchange.

The producer dispatch runs `Service.Mode.PAYLOAD`. The Exchange body is the bare operation element. Do not wrap it in a SOAP envelope yourself: the bridge emits exactly one `Envelope` with exactly one `Body`, and the operation element is a direct child of that `Body`.

The SOAP version derives from the selected WSDL port binding, never from a request header. A `soap-version` header is ignored: a port bound to SOAP 1.1 emits a SOAP 1.1 envelope and a port bound to SOAP 1.2 emits a SOAP 1.2 envelope. An unrecognized binding ID fails the invocation. A payload whose root element is already a SOAP `Envelope` is rejected before the network call; no request is sent.

### One-way producer operations

A WSDL operation is one-way (input-only) when the operation in the selected service/port binding has an input and no output. The producer resolves the operation against that binding: an explicit `operation` name, or the bare payload root QName when the name is absent. An unknown or ambiguous selection fails before any HTTP request.

For an input-only operation the bridge calls `Dispatch.invokeOneWay` exactly once with the bare payload. An empty HTTP 200 or 202 acknowledgment completes successfully with empty output bytes. The bridge does not deserialize an absent response body. Resolved WSDL dispatches are cached per profile.

One-way producer dispatch is non-robust: `org.apache.cxf.oneway.robust` is fixed to `false`, and there is no `oneway.robust` option. A successful send does not assert remote business success and does not guarantee observation of a remote SOAP fault. A local bridge or transport failure remains an error, never an empty success, and does not replay or resend the invocation. Recovery is a subsequent explicit send, a separate action.

An operation with WSDL output stays request-reply. An empty response to a request-reply operation is an error: the producer never falls back to one-way, fabricates a payload, or resends.

## CXF consumer

`cxf://http://0.0.0.0:9090/...` hosts a SOAP endpoint. The bridge process publishes the endpoint under `<base>/<profile_name>` over Vert.x. Inbound SOAP requests arrive on the gRPC stream as `ConsumerRequest` messages. The Consumer builds an Exchange with the payload bytes as the body and the headers from the table below.

Each consumer route serves one profile. The consumer opens its own gRPC stream and announces the profile as the `x-cxf-profile` call metadata; the bridge delivers a request only to the stream of the profile in its path and never falls back to another profile's stream. A pool accepts one consumer route per profile: a second route on the same profile fails at start with a configuration error naming the profile. Stopping and restarting a route is allowed.

The response body is what the route writes to `exchange.input.body` (or `exchange.output.body` if the route set it). The bridge wraps the bytes in a SOAP envelope and signs with the profile's certificates.

A failed route handler returns a `soap:Server` fault with the error string. A response-marshalling failure (for example a `Stream` body, which CXF does not support) also returns a `soap:Server` fault, increments `b-prime:cxf:response-marshalling`, and logs at `error!` (ADR-0012 class b'). This holds for an input-only operation too: a marshalling failure stays a Receiver fault and never becomes a successful ACK.

The inbound Exchange carries these headers from the bridge:

| Header | Value |
| --- | --- |
| `CxfRequestId` | Bridge-generated correlation ID |
| `CxfOperation` | Operation name from the SOAP body |
| `CxfSoapAction` | Value of the `SOAPAction` header |
| `CxfSecurityProfile` | Profile name that handled the request |

Other HTTP headers from the request land in the Exchange header map.

### One-way consumer operations

Startup builds a per-profile operation catalog from the selected WSDL binding before the HTTP listener binds. Misconfigured or unloadable WSDL metadata fails listener startup before a ready port is announced. Every request resolves the SOAP `Body` root QName against the profile's startup catalog. A supplied SOAPAction must agree with the resolved operation.

An unknown, conflicting, or ambiguous operation faults Sender (SOAP 1.1 HTTP 500, SOAP 1.2 HTTP 400) with zero route dispatch. The WSS-only `fault_status` override never applies to these faults.

For a resolved input-only operation the listener waits for the correlated, non-fault response, including successful Rust response marshalling. It then returns HTTP 202 with a zero-length body and discards the marshalled payload. It writes no outbound ACK envelope and no ACK signature. Route success alone does not bypass marshalling: a route that returns `Body::Stream` marshals to nothing, and that marshalling failure is a Receiver fault (HTTP 500, never 202). Stream unavailability stays HTTP 503 with `Retry-After` and a plain body.

### Consumer fault status

The listener renders a version-matched SOAP fault for every SOAP-processing
failure and maps the fault class to an HTTP status. Malformed XML and a missing
SOAP `Body` are rejected before WS-Security processing, so they never reach a
security override.

| Failure | Class | SOAP 1.1 | SOAP 1.2 |
| --- | --- | --- | --- |
| WS-Security verification | Sender | 500 | 400 |
| Malformed envelope | Sender | 500 | 400 |
| Missing SOAP `Body` | Sender | 500 | 400 |
| Rust `soap:Client` fault code | Sender | 500 | 400 |
| Signer-descriptor validation | Receiver | 500 | 500 |
| Route error | Receiver | 500 | 500 |
| Timeout | Receiver | 500 | 500 |
| Rust `soap:Server` fault code | Receiver | 500 | 500 |
| Any other SOAP 1.2 fault code | Receiver | 500 | 500 |

A successful request-reply response is HTTP 200, wrapped and signed once. A successful input-only operation returns HTTP 202 with a zero-length body only after the correlated, non-fault route completion. A fault never returns 200 or 202.

Transport rejections are not SOAP faults. They never enter the table above:

| Transport rejection | Response | Order |
| --- | --- | --- |
| Body over `CXF_MAX_BODY_BYTES` | HTTP 413, plaintext `request body exceeds CXF_MAX_BODY_BYTES`, connection closed | First: during body accumulation — before XML parsing, WS-Security, and the availability gate |
| No consumer stream for the addressed profile (pre-stream, or lost after the gate) | HTTP 503 + `Retry-After`, plaintext `routes unavailable` | Availability gate for the profile in the request path — before XML parsing and WS-Security |

`security.fault_status` overrides the HTTP status for **security (WSS) faults
only**, on the profile that sets it, on both SOAP versions. It is an integer in
400–599, validated at startup. It does not apply to any other fault class, and
it never applies to the transport rejections above (413, 503). There is no
global override.

```toml
[[components.cxf.profiles]]
name = "esap"
wsdl_path = "wsdl/hello.wsdl"
service_name = "{http://example.com/hello}HelloService"
port_name = "{http://example.com/hello}HelloPort"

[components.cxf.profiles.security]
keystore_path = "/etc/cxf/esap.jks"
keystore_password = "changeit"
truststore_path = "/etc/cxf/esap.jks"
truststore_password = "changeit"
fault_status = 403
```

With this profile, a WSS verification failure returns HTTP 403. A route error still
returns 500, and a malformed envelope still follows the matrix (400 on SOAP 1.2).
The override is not an authentication decision: the listener writes no principal
and no `camel.auth.*` property.

### Consumer signer identity

When inbound WS-Security verification succeeds, the listener exports the signer
of the request as the `SignerIdentity` field of the `ConsumerRequest`. The
descriptor has exactly four string fields and never carries certificate bytes:

| Field | Value |
| --- | --- |
| `subject` | RFC 2253 distinguished name of the certificate subject |
| `issuer` | RFC 2253 distinguished name of the certificate issuer |
| `serial` | Certificate serial number as lowercase hex |
| `fingerprint_sha256` | 64 lowercase hex characters: SHA-256 of the DER certificate |

The certificate must come from a validated, trusted `SIGN` engine result. The
bridge never reads identity from message headers, a `UsernameToken`, or an
unchecked certificate. A certificate whose DER encoding exceeds 64 KiB is
rejected, never truncated. At most 8 `SIGN` results are inspected; a 9th `SIGN`
result rejects the request on the budget alone. Certificates that share one
fingerprint count as one signer; two distinct Body-covering certificates reject
the request as ambiguous. When no signature is present the field stays absent,
meaning unknown. The metadata is signer identity, not authentication: no
principal is written and no `camel.auth.*` property is set.

**Intended breaking change:** a profile whose inbound actions include
`Signature` now requires a signature that covers the SOAP `Body`. Clients that
sign only the timestamp or only a header are now rejected. Profiles without a
`Signature` inbound action are not affected: the bridge runs no signer inspection
or signer policy on them and dispatches with no signer.

## CXF security

Credentials flow through per-profile environment variables. `CxfProfileEnvVars` wraps keystore, truststore, and signature passwords in `Redacted` while it builds the child-process configuration. gRPC requests carry only the `security_profile` selector. They do not carry password bytes. `CxfSecurityFields::fmt` prints `<redacted>` for every password field. The redaction policy follows ADR-0051.

### Inbound algorithm allow-list (breaking change)

Inbound WS-Security verification enforces a per-profile allow-list (ADR-0085). Two settings form it:

| Option | Environment variable | Property | Default |
| --- | --- | --- | --- |
| `allowed_signature_algorithms` | `CXF_PROFILE_<NAME>_ALLOWED_SIGNATURE_ALGORITHMS` | `cxf.security.allowed.signature.algorithms` | `http://www.w3.org/2001/04/xmldsig-more#rsa-sha256`, `http://www.w3.org/2001/04/xmldsig-more#rsa-sha384`, `http://www.w3.org/2001/04/xmldsig-more#rsa-sha512` |
| `allowed_digest_algorithms` | `CXF_PROFILE_<NAME>_ALLOWED_DIGEST_ALGORITHMS` | `cxf.security.allowed.digest.algorithms` | `http://www.w3.org/2001/04/xmlenc#sha256`, `http://www.w3.org/2001/04/xmldsig-more#sha384`, `http://www.w3.org/2001/04/xmlenc#sha512` |

Values are comma-separated absolute URIs and have replacement semantics: a set value replaces the default. The default rejects the SHA-1 family and every URI outside these six, on JVM and native. This is a breaking change: JVM previously accepted more algorithms through the runtime-registered Santuario provider. To migrate, set both options to the URIs the profile must accept, including the modern ones the profile still needs.

The options are exempt from the outbound signing preconditions. A verify-only profile (truststore, no keystore, no outbound actions) can set them. Construction fails when a set value is empty, has a blank segment, has a non-absolute URI, or the profile has neither a truststore nor a keystore. An empty or whitespace-only store path does not count as a store: it is treated as absent, matching the bridge's `hasText` check. An empty list is rejected because WSS4J would skip the suite check and allow every algorithm. The Rust mirror requires `://` in every segment, so a non-`://` scheme URI that Java treats as absolute (for example `mailto:foo`) fails at pool-config load. Java remains the authoritative validator.

On a keystore-only profile (no truststore) the producer in-interceptor has no Signature action: it is null when no other inbound action applies, and decrypt-only when an explicit `Encrypt` in-action applies. The inbound opt-in therefore remains consumer-path-only in all cases, because the Signature action requires a truststore.

The legacy partner signs with exclusive c14n (BSP R5404-conformant). The allow-list scopes algorithms only; the bridge does not constrain canonicalization.

The signature knobs (`signature_algorithm`, `signature_digest_algorithm`, `signature_c14n_algorithm`) control signing only. They do not opt in to inbound SHA-1.

### Expired pinned certificate (consumer opt-in)

A consumer profile can accept an expired inbound certificate only when the certificate is pinned exactly and the operator opts in (ADR-0087).

| Option | Environment variable | Property | Default |
| --- | --- | --- | --- |
| `allow_expired_pinned_certificate` | `CXF_PROFILE_<NAME>_ALLOW_EXPIRED_PINNED_CERTIFICATE` | `cxf.security.allow.expired.pinned.certificate` | `false` |

The option is `false` by default. When it is `true`, verification accepts an expired certificate only when all of these conditions hold:

- Exactly one certificate is presented.
- Revocation is disabled.
- The full DER encoding of the presented certificate byte-equals an entry in the profile's keystore or truststore.

Every other failure is rejected unchanged. The following cases still fail with the opt-in on:

- A not-yet-valid certificate.
- A chain of more than one certificate, including an expired leaf inside a chain.
- An issuer certificate pinned in place of the presented leaf.
- Any verification with revocation enabled. No profile-level revocation setting exists.

The opt-in applies to the consumer inbound verification path only. The producer `ProfileInInterceptor` path always uses stock `CryptoFactory`, so a producer response signed with the pinned expired certificate still fails with `invalidCert`.

Startup validation is fail-closed when the option is `true`:

- The resolved inbound actions must include `Signature`. Blank actions resolve to `Signature` through the existing default; explicit actions without `Signature` fail startup.
- The profile must configure a truststore or a keystore. Without verification material there is nothing to pin.
- The bridge logs a WARN that names the profile and the loss of expiry as a key-lifetime bound and of any expiry-tied rotation.

The option accepts only `true` or `false`. Any other value fails startup with an error that names the environment variable.

The expiry opt-in and the inbound algorithm allow-list (ADR-0085) are independent and may both be enabled. The partner case needs both: its pinned certificate is expired and its signature is RSA-SHA1. A rejection is attributable to one gate by its error:

- Expiry opt-in off: `FAILED_CHECK` with the rendered message `The provided certificate is invalid` (the `invalidCert` Wire key) and a `CertificateExpiredException` cause.
- SHA-1 allow-list off: the generic `INVALID_SECURITY` error. The rejected algorithm URI appears only in the WSS4J WARN log and is never required in the thrown message. Do not parse the response for the URI.

In the profile's `[profiles.security]` table:

```toml
[[components.cxf.profiles]]
name = "partner-112"
wsdl_path = "wsdl/partner.wsdl"
service_name = "{http://example.com/partner}PartnerService"
port_name = "{http://example.com/partner}PartnerPort"

[components.cxf.profiles.security]
keystore_path = "/etc/cxf/partner-112.jks"
keystore_password = "changeit"
truststore_path = "/etc/cxf/partner-112.jks"
truststore_password = "changeit"
allow_expired_pinned_certificate = true
```

### Timestamp freshness window (consumer)

A consumer profile can widen the inbound WS-Security `Timestamp` freshness window. The default is the fixed WSS4J window: `Created` may be at most 300 s old and at most 60 s in the future.

| Option | Environment variable | Default |
| --- | --- | --- |
| `timestamp_ttl_seconds` | `CXF_PROFILE_<NAME>_TIMESTAMP_TTL_SECONDS` | `300` |
| `timestamp_future_tolerance_seconds` | `CXF_PROFILE_<NAME>_TIMESTAMP_FUTURE_TOLERANCE_SECONDS` | `60` |

`timestamp_ttl_seconds` bounds how old `Created` may be. `timestamp_future_tolerance_seconds` bounds how far ahead of our clock `Created` may be. An omitted option keeps the default.

Each option must be an integer number of seconds from 1 to 2147483647 inclusive (about 68 years, the WSS4J `int` limit). Zero is rejected at pool-config load with `CamelError::Config`, and by the bridge with a startup error that names the variable. The bridge also rejects a negative or non-integer value and names the variable. A set option on a profile with neither a keystore nor a truststore is rejected, because the window would be inert without verification material. Larger values are rejected at startup with an error naming the field and the maximum; no value is clamped silently (ADR-0088).

When either value is above its default, the bridge logs one startup WARN that names the profile and both effective values. Values at or below both defaults log no WARN.

The window applies to consumer inbound verification only. The producer path is unchanged and carries no timestamp TTL property. WSS4J validates every `Timestamp` present in the header, so the window also applies to a profile whose inbound actions are `Signature` only. A raised TTL does not accept a `Timestamp` whose `Expires` has passed.

Replay retention does not grow with the window. Each profile has one shared replay cache. For a signed message whose signature follows a `Timestamp`, the replay key is the `Created` string plus a hash of the signature value bytes plus a hash of the verification key encoding; it does not use `wsu:Id`. A byte-identical resend is rejected while the entry is live. An entry is retained until `Expires` when `Expires` is in the future and at most 3600 s away; otherwise it is retained for 300 s. The 300 s case covers no `Expires`, a past `Expires`, and an `Expires` more than 3600 s away. A multi-year fixture is therefore remembered for 300 s. A larger TTL widens acceptance, never retention.

### Exposing application SOAP headers

A consumer profile can export selected application SOAP headers to the route. The allow-list is a per-profile list of QNames in `{namespace}local` form, with at most 16 entries.

| Option | Environment variable | Property | Default |
| --- | --- | --- | --- |
| `exposed_soap_headers` | `CXF_PROFILE_<NAME>_EXPOSED_SOAP_HEADERS` | `cxf.security.exposed.soap.headers` | _(none)_ |

Startup validation is fail-closed. A profile is rejected when:

- An entry is not a `{namespace}local` QName with a non-empty namespace free of `{`, `}`, `,`, and whitespace, and an ASCII local name matching `[A-Za-z_][A-Za-z0-9._-]*`.
- The namespace is one of the reserved WSSE 1.0, WSSE 1.1, WSU, DS, XENC, or SOAP envelope namespaces.
- The list has more than 16 entries.
- Two entries share a QName.
- Two entries have local names that differ only by ASCII case. The exchange key is `CxfSoapHeader.<localName>` and lookup is case-insensitive.

`wsse:Security` is never exported. An absent or empty list exports no SOAP headers.

For each exported element the bridge writes two exchange headers:

| Header | Value |
| --- | --- |
| `CxfSoapHeader.<localName>` | Serialized element XML. Use it in an XPath expression. |
| `CxfSoapHeaderSigned.<localName>` | `"true"` when a verified signature covers the element, otherwise `"false"`. |

An unlisted header is ignored silently. It does not fault the request.

A request fails with a Sender fault before any route dispatch when one exported header exceeds 16,384 UTF-8 bytes of serialized XML, when the exported headers exceed 65,536 UTF-8 bytes in total, or when two elements with the same allow-listed QName appear. The limits are inclusive: exactly 16,384 and 65,536 bytes pass. The cap counts UTF-8 bytes, not characters. The fault is not a WS-Security fault, so the profile `fault_status` override does not rewrite it. Neither the fault message nor a log line contains a header value.

Trust limit: `signed=true` only when a verified `SIGN` result references the exported element itself. A signature that covers only the Body leaves the flag `false`, and an encryption-only reference does not set it. A failed signature remains a WS-Security failure; the bridge never downgrades the request to unsigned dispatch. Treat `CxfSoapHeaderSigned.<localName> = "false"` as untrusted data. Do not drive authorization from an unsigned header unless TLS covers the hop (ADR-0032).

```toml
[[components.cxf.profiles]]
name = "partner-112"
wsdl_path = "wsdl/partner.wsdl"
service_name = "{http://example.com/partner}PartnerService"
port_name = "{http://example.com/partner}PartnerPort"

[components.cxf.profiles.security]
truststore_path = "/etc/cxf/partner-112.jks"
truststore_password = "changeit"
timestamp_ttl_seconds = 315360000
exposed_soap_headers = [
  "{http://tempuri.org/commonSchema}requestHeaderType",
  "{http://tempuri.org/resources}RequestHeaderElement",
]
```

### Producer transport TLS

A producer profile can present a client certificate and validate the server over HTTPS. The material is a nested, all-or-nothing table under `[components.cxf.profiles.security.tls]`:

```toml
[[components.cxf.profiles]]
name = "baleares"
wsdl_path = "wsdl/hello.wsdl"
service_name = "{http://example.com/hello}HelloService"
port_name = "{http://example.com/hello}HelloPort"

[components.cxf.profiles.security.tls]
keystore_path = "/etc/cxf/keystore.p12"
keystore_password = "changeit"
keystore_type = "PKCS12"
truststore_path = "/etc/cxf/truststore.p12"
truststore_password = "changeit"
truststore_type = "PKCS12"
```

| Key | Description |
| --- | --- |
| `keystore_path` | Path to the client key store. |
| `keystore_password` | Password for the client key store. Required with `keystore_path`. |
| `keystore_type` | `PKCS12` (default) or `JKS`. |
| `truststore_path` | Path to the trust store that validates the server certificate. |
| `truststore_password` | Password for the trust store. Required with `truststore_path`. |
| `truststore_type` | `PKCS12` (default) or `JKS`. |

Rules:

- `*_path` and `*_password` are supplied together. A path without a password fails pool validation at startup with an error that names the missing pair member.
- An explicitly supplied empty or whitespace-only path or password fails validation in both layers. Only an omitted key stays unset. A nonblank password keeps its spaces. Rust rejects the value at config load. The Java bridge rejects it before it announces ready.
- The store type defaults to `PKCS12`. Any other spelling is rejected at configuration load.
- A store that a password does not open aborts bridge startup before the `{"status":"ready",...}` line.
- A trust-store-only profile validates the server certificate and sends no client certificate.
- Hostname verification stays enabled. No option disables it. A certificate whose SAN does not match the endpoint host fails the handshake.
- Each profile uses only its own TLS material. Material from one profile never applies to another profile.

Transport TLS is independent of the WS-Security message-layer stores. Transport TLS encrypts the HTTP connection and authenticates the peer at the TLS layer. WS-Security signs and encrypts the SOAP envelope at the message layer. A profile can use either, both, or neither; the two store pairs do not share values.

Transport TLS applies to the producer (`cxf://https://...`) profiles. The consumer listener has its own pool-level transport TLS (Phase 2, operational).

### Consumer listener (pool-level, Phase 2)

The consumer SOAP listener is configured with FLAT keys on the pool (`[components.cxf]`), never per profile:

| Key | Meaning |
| --- | --- |
| `bind_address` | `http://<host>:<port>/<base-path>` or `https://<host>:<port>/<base-path>`. Port `0` binds an OS-assigned port. |
| `soap_tls_cert_path` + `soap_tls_key_path` | Listener server identity (PEM). XOR with the PKCS#12 form. |
| `soap_tls_pkcs12_path` + `soap_tls_pkcs12_password` | Listener server identity (PKCS#12). XOR with the PEM form. |
| `soap_tls_client_ca_path` | Client CA. Always required when listener TLS is configured: client auth is mandatory (mutual TLS). |

Rules:

- Exactly one key-material form (PEM XOR PKCS#12). A partial pair or both forms fails pool validation at startup.
- An explicitly supplied empty or whitespace-only `soap_tls_*` value fails validation in both layers. Only an omitted key stays unset. A nonblank password keeps its spaces. Rust rejects the value at config load. The Java bridge rejects it before the listener binds.
- An `https` bind requires key material; material requires a bind. An `http` bind without material stays valid: ingress termination is still optional and plaintext is an interim deployment form.
- Listener TLS is independent of the WS-Security message-layer stores. A pool with listener TLS can use either, both, or neither WSS store set.
- Required client auth: a client without a certificate, or with a certificate from another CA, is rejected at the TLS handshake — before any SOAP processing.

Startup protocol: the bridge announces `{"status":"ready","port":N}` for gRPC and `{"status":"soap-ready","port":N}` for the SOAP listener, in any order. `N` is the ACTUAL bound port held by the JVM from the first moment it exists (bind port `0` never leaks into the announce). The supervisor (`BridgeProcess`) awaits both lines under one `bridge_start_timeout_ms` budget whenever a SOAP bind is configured; a malformed or out-of-range announced port fails startup. The announced SOAP port is the only port source for clients — no bind-read-drop probe.

Pre-stream availability gate: the gate is per profile. A request to a profile path whose consumer stream is not open receives HTTP 503 with a `Retry-After` header and a plaintext body (`routes unavailable`) — never a SOAP fault — even when another profile has a connected consumer. The same response serves a stream lost after the gate.

Diagnosis: if a profile keeps answering 503 while its route is started, check the log for `CXF bridge rejected consumer profile with INVALID_ARGUMENT`. The bridge rejected the profile the consumer announced (crate and bridge versions out of step, or a profile missing from the bridge configuration); the consumer logged that one error, stopped and does not reconnect. Fix the version pair or profile configuration, then restart the route.

Signer metadata (Body `SIGN` coverage) is an integrity signal, not authentication: the exported `SignerIdentity` fields are exchange properties only and never a principal or authenticated identity (ADR-0032). One-way input-only operations are supported and return an empty HTTP 202 ACK after correlated completion (see [One-way consumer operations](#one-way-consumer-operations)).

Per-profile consumer dispatch, `allow_expired_pinned_certificate`, and one-way operations are current capabilities of the CXF bridge. For the current bridge version, use `camel_cxf::BRIDGE_VERSION` or the bridge release page. One-way acceptance and the mission-361 regressions run against a bridge rebuilt from source: set `CAMEL_CXF_BRIDGE_BINARY_PATH` to the rebuilt `cxf-bridge` binary to use it. Publication of bridge tags and public release assets is an owner-only action (the `*-bridge-release` workflows build and publish on tag push).

The XML parser boundary lives in the Java bridge. The Rust component does not run an XML parser. Audit parser hardening in the bridge process. WSDL files also live in the bridge. The Rust side reads them as paths and forwards them to the bridge over the environment.

[CXF-014]: the MTOM multipart body is not yet fully implemented. The flag sets headers but the binary part is not encoded.

**Reference**: [WebSocket crate CONTEXT](https://github.com/kennycallado/rust-camel/blob/main/crates/components/camel-ws/CONTEXT.md), [CXF crate CONTEXT](https://github.com/kennycallado/rust-camel/blob/main/crates/components/camel-cxf/CONTEXT.md), [ADR-0032 trust boundary](https://github.com/kennycallado/rust-camel/blob/main/docs/adr/0032-exchange-data-trust-boundary.md), [ADR-0012 log levels](https://github.com/kennycallado/rust-camel/blob/main/docs/adr/0012-log-level-convention-handler-contract-boundaries.md), [ADR-0051 credential redaction](https://github.com/kennycallado/rust-camel/blob/main/docs/adr/0051-credential-redaction-at-diagnostic-boundaries.md). Example source: [`examples/ws-server`](https://github.com/kennycallado/rust-camel/tree/main/examples/ws-server), [`examples/cxf-example`](https://github.com/kennycallado/rust-camel/tree/main/examples/cxf-example).
