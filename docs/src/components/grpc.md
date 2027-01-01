# gRPC

The gRPC component produces and consumes gRPC with runtime proto resolution. No compile-time code generation is required. No `protoc` binary is needed at runtime. The component resolves `.proto` files at runtime through `camel-proto-compiler` and `prost-reflect`. It supports unary, server-streaming, client-streaming, and bidirectional streaming. The mode is auto-detected from the proto method descriptor.

The grpc-example wires a consumer on port 50051 and a timer-driven producer:

```rust,ignore
{{#include ../../../examples/grpc-example/src/main.rs:grpc-consumer-route}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: grpc-consumer
    from: "grpc://0.0.0.0:50051/helloworld.Greeter/SayHello?protoFile=helloworld.proto&transport=plaintext"
    steps:
      - set_body:
          value:
            message: Hello from consumer!
      - to: "log:grpc-consumer?showBody=true"
```

The Rust example builds `protoFile` from `CARGO_MANIFEST_DIR`. Substitute the real path to your `.proto` file. The `transport=plaintext` parameter is required (ADR-0033).

</details>

```rust,ignore
{{#include ../../../examples/grpc-example/src/main.rs:grpc-producer-route}}
```

<details>
<summary>YAML equivalent</summary>

```yaml
routes:
  - id: grpc-producer
    from: "timer:grpc-tick?period=3000&repeatCount=3"
    steps:
      - set_body:
          value:
            name: World
      - to: "grpc://127.0.0.1:50051/helloworld.Greeter/SayHello?protoFile=helloworld.proto&transport=plaintext"
      - to: "log:grpc-response?showBody=true"
```

The Rust example builds `protoFile` from `CARGO_MANIFEST_DIR`. Substitute the real path to your `.proto` file.

</details>

## URI

```text
grpc://<host>:<port>/<package>.<Service>/<Method>?protoFile=<path>&transport=<mode>
```

| Parameter | Required | Default | Description |
| --- | --- | --- | --- |
| `protoFile` | yes | — | Path to the `.proto` file or to a precompiled descriptor set (`.binpb`, `.pb`, `.desc`, `.protoset`) for runtime descriptor resolution |
| `transport` | yes | — | `plaintext` or `tls` (ADR-0033) |
| `serverCertPath` | consumer (tls) | — | Path to the server TLS certificate |
| `serverKeyPath` | consumer (tls) | — | Path to the server TLS key |
| `clientCaPath` | consumer (mtls) | — | Path to the client CA certificate for mTLS |
| `clientCertPath` | producer (mtls) | — | Path to the client TLS certificate |
| `clientKeyPath` | producer (mtls) | — | Path to the client TLS key |
| `connectTimeoutMs` | no | `10000` | Producer: time limit to open the connection, in milliseconds |
| `defaultDeadlineMs` | no | `30000` | Producer: deadline for a call that has no `deadline_ms`. `0` disables it |
| `deadline_ms` | no | — | Producer: deadline for each call. It overrides `defaultDeadlineMs` |

## Consumer

`grpc://0.0.0.0:50051/helloworld.Greeter/SayHello?protoFile=helloworld.proto&transport=plaintext` binds an HTTP/2 listener. The Consumer dispatches each inbound gRPC request to the Route. The Exchange body carries the decoded protobuf message as JSON. The Exchange headers carry gRPC metadata.

Multiple GrpcConsumers on the same `(host, port)` share one HTTP/2 server. Each consumer registers dispatch by URI path. The shared-server registry refuses to mix TLS and plaintext on one listener.

The Consumer supports four RPC modes. It auto-detects the mode from the proto method descriptor. The same Consumer handles unary, server-streaming, client-streaming, and bidirectional calls without configuration changes.

## Producer

`grpc://127.0.0.1:50051/helloworld.Greeter/SayHello?protoFile=helloworld.proto&transport=plaintext` sends the Exchange body as a gRPC call. The Producer holds a lazy pool of connections. It reports endpoint health through `RuntimeObservability`.

The Producer requires `transport=plaintext` or `transport=tls` in the URI (ADR-0033). The legacy `tls=true` key is rejected: a URI cannot carry a TLS configuration, so `tls=true` can never be satisfied and fails closed. `tls=false` still parses and means explicit plaintext. Under `tls`, the endpoint URL is rewritten to `https://`. The `insecure_skip_verify=true` option hard-errors. The component fails closed on an incomplete mTLS identity.

### Timeouts

The Producer opens the connection on the first call. `connectTimeoutMs` limits that step.

The Producer sends the deadline to the server as gRPC metadata and also applies a local timer. To turn off the default deadline, set `defaultDeadlineMs=0`. Do not use `deadline_ms=0` for that purpose, because it sets a deadline of zero.

For server-streaming and bidirectional calls, the local timer stops when the response headers arrive. After that point, only the server can apply the deadline to the response stream.

The Producer retries a call that fails with `DEADLINE_EXCEEDED`. The default policy allows 10 attempts. The deadline applies to each attempt, so the total time can be much longer than one deadline.

## Security

The component enforces security through the unified transport auth kernel
(ADR-0061 Rule 1):

1. **Authentication**. The interceptor extracts credentials per the route plan's credential sources, authenticates via `kernel_authenticate`, and installs the typed principal carrier on a fresh Exchange per request in all four RPC modes. `AccessMode::Public` skips extraction entirely; missing or invalid credentials return `Status::unauthenticated` (provider-down maps to `unavailable`).
2. **Authorization**. The route's compiled `RouteSecurityPlan` drives the pre-pipeline dispatch check: a non-Public route requires the kernel carrier on the Exchange or the dispatch is denied before the pipeline runs. Route-level policies evaluate in the pipeline layer against the carrier principal.

Transport setup also fails closed (ADR-0033). Every Endpoint declares `transport=plaintext` or `transport=tls`. The component rejects `insecure_skip_verify=true`, an incomplete mTLS identity, and a TLS/plaintext mismatch on a shared listener.

## Streaming

Routes that send streaming responses use `GrpcStreamObserver`. The observer exposes three methods: `on_next`, `on_error`, and `on_completed`. The route calls these methods to push response messages onto the gRPC stream.

**Reference**: [gRPC crate CONTEXT](https://github.com/kennycallado/rust-camel/blob/main/crates/components/camel-component-grpc/CONTEXT.md). Example source: [`examples/grpc-example`](https://github.com/kennycallado/rust-camel/tree/main/examples/grpc-example).

## HTTP to gRPC

The Producer accepts an Exchange from any consumer, so an HTTP/JSON endpoint can feed a gRPC service on the
same route:

```yaml
routes:
  - id: api-to-grpc
    from: "http://0.0.0.0:8080/api/hello"
    steps:
      # The HTTP consumer hands the route a streaming body. Materialize it,
      # then retype it as JSON: the gRPC producer accepts Json or Text only.
      - stream_cache: true
      - convert_body_to: json
      - to: "grpc://127.0.0.1:50051/helloworld.Greeter/SayHello?protoFile=helloworld.proto&transport=plaintext"
```

The JSON body is validated against the method's proto message: wrong types and unknown fields return a
clear 400 from the HTTP consumer, with no separate JSON Schema. Custom exchange headers become gRPC
metadata. HTTP framing and connection headers (`Content-Length`, `Content-Type`, `Host`, `Connection`,
`Transfer-Encoding`, `TE`, `Trailer`, `Upgrade`, `Keep-Alive`, `Proxy-*`) and gRPC-reserved `grpc-*`
names do not; the transport owns them (the same filter applies to `metadata=` pairs). Add `remove_header`
only for application headers you do not want forwarded. Browser `Authorization` and `Cookie` headers are
still forwarded unless you remove them. The reply's `Content-Type` comes from the inbound request; set
`Content-Type` exactly if a route overrides it.
