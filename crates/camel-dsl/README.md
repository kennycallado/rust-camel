# camel-dsl

>
> DSL support for rust-camel (YAML, JSON)

## Overview

`camel-dsl` provides Domain Specific Language support for defining routes in rust-camel declaratively. Routes can be defined in YAML or JSON files and loaded at runtime, enabling external configuration without recompiling the application.

 This crate is useful when you want to:
- Externalize route configuration
- Define routes without writing Rust code
- Enable non-developers to modify routes via configuration files

## Features

- **YAML and JSON route definitions**: Define routes using YAML or JSON syntax
- **Declarative integration flows**: Use all available EIPs and DSL
- **External configuration**: Load routes from files at runtime
- **Language expressions**: Use `simple:` and `rhai:` syntax for dynamic values
- **Route-level configuration**: Auto-startup, startup ordering, concurrency, error handling, circuit breaker, unit-of-work hooks

- **Environment variable interpolation**: Inject env vars in route files using `${env:VAR_NAME}` syntax with optional defaults `${env:VAR_NAME:-default}`
- **All step types**: to, set_header, set_property, set_body, remove_header, convert_body_to, dynamic_router, filter, function, load_balance, log, choice, split, aggregate, wire_tap, multicast, routing_slip, recipient_list, stop, throttle, script, stream_cache, marshal, unmarshal, validate, bean, delay, loop, enrich, poll_enrich, idempotent_consumer, claim_check, sampling, sort, resequence, do_try, transform, scatter_gather, cache, cache_lookup, cache_peek_stale, cache_put, cache_evict, cache_invalidate (`set_header_if_absent` is internal-only, not a YAML verb)
- **REST DSL** — declarative `rest:` blocks in YAML/JSON that lower to HTTP
  consumer routes with automatic JSON binding, path templates (`/users/{id}`),
  and optional request schema validation.
- **OpenAPI code-first generation** — generate OpenAPI 3.0.3 documents from
  `rest:` AST blocks via `camel openapi generate <file>`.

## Supported YAML Steps

### Core Steps
to, log, set_header, set_body, transform, filter, choice, split, aggregate, delay, wire_tap, multicast, recipient_list, stop, script, bean, do_try

### Delay
Delay exchange processing:

```yaml
steps:
  - delay: 500                      # shorthand: 500ms fixed
  - delay:                          # full form:
      delay_ms: 1000
      dynamic_header: CamelDelayMs
```

### Throttle
Rate-limit message processing:

```yaml
steps:
  - throttle:
      max_requests: 10
      period_secs: 1
      strategy: "delay"
      steps:
        - to: "mock:result"
```

### Load Balance
Distribute across endpoints:

```yaml
steps:
  - load_balance:
      strategy: "round_robin"
      parallel: false
      steps:
        - to: "mock:a"
        - to: "mock:b"
```

Weighted distribution (follows Apache Camel's `distributionRatio` pattern):

```yaml
steps:
  - load_balance:
      strategy: "weighted"
      distribution_ratio: "4,2,1"
      steps:
        - to: "seda:x"
        - to: "seda:y"
        - to: "seda:z"
```

The `distribution_ratio` string maps weights to steps by position. `"4,2,1"` means for every 7 messages: 4 to `seda:x`, 2 to `seda:y`, 1 to `seda:z`.

### Dynamic Router
Route to endpoints determined at runtime:

```yaml
steps:
  - dynamic_router:
      simple: "${header.dest}"
```

> **Note:** The `dynamic_router` uses a 60s timeout by default. This is a rust-camel extension — Apache Camel's `dynamicRouter` does not expose a timeout option.

### Routing Slip
Dynamic routing slip pattern:

```yaml
steps:
  - routing_slip:
      simple: "${header.slip}"
```

### Recipient List
Dynamically resolve endpoints from an expression at runtime:

```yaml
steps:
  - recipient_list:
      simple: "${header.destinations}"
```

The expression should evaluate to a comma-separated list of endpoint URIs. Supports parallel execution and aggregation strategies.

### Bean
Invoke a registered bean:

```yaml
steps:
  - bean:
      name: "myProcessor"
      method: "handle"
```

## REST DSL

The `rest:` top-level block defines REST APIs declaratively. It lowers to
`http:` consumer routes with JSON binding, path template matching, and
optional schema validation.

```yaml
rest:
  - host: 0.0.0.0
    port: 8080
    path: /api/users
    operations:
      - method: GET
        operation_id: listUsers
        to: direct:listUsers
      - method: POST
        operation_id: createUser
        consumes: application/json
        produces: application/json
        success_status: 201
        to: direct:createUser
        request_schema:
          type: object
          properties:
            name: { type: string }
          required: [name]
      - method: DELETE
        path: /{id}
        operation_id: deleteUser
        success_status: 204
        to: direct:deleteUser
```

Key features:
- **Path templates**: `/api/users/{id}` — path params extracted and injected
  as `CamelHttpPath_<name>` headers.
- **Schema validation**: when `request_schema` is present, the request body
  is validated after unmarshaling. Failures return `ValidationError → 400`.
- **Default status**: `success_status` sets the initial `CamelHttpResponseCode`
  (200 for GET/PUT, 201 for POST, 204 for DELETE by default).
- **Multiple operations per verb**: declare any number of operations with the
  same HTTP method in one `rest:` block by repeating the `method:` field with
  different sub-paths.

### OpenAPI generation

Generate an OpenAPI 3.0.3 document from `rest:` blocks:

```rust
use camel_dsl::openapi::generate_openapi;
use camel_dsl::yaml::extract_rest_blocks;

let blocks = extract_rest_blocks(&yaml_string)?;
let result = generate_openapi(&blocks, "My API", "1.0.0");
println!("{}", serde_json::to_string_pretty(&result.document)?);
```

Or via CLI:

```bash
camel openapi generate routes.yaml --title "My API"
```

Missing schemas produce weak stubs (`type: object`) with generation warnings.

## MCP DSL

The `mcp:` top-level block declares an MCP server catalog. It lowers each tool
to an `mcp:<server>/tool/<name>` consumer route and each resource to an
`mcp:<server>/resource/<name>` consumer route (ADR-0060):

```yaml
mcp:
  - server:
      name: crm
      bind: 127.0.0.1:9100
      security_policy: { roles: [mcp-client] }
    tools:
      - name: lookup
        input_schema:
          type: object
          properties:
            id: { type: string }
          required: [id]
        to: log:audit
    resources:
      - name: customers
        uri: crm://customers
```

The input schema and resource URI travel percent-encoded on the lowered
route's query string, never in Exchange headers or bodies. The block owns
server runtime config (bind, TLS, caps): these values lower onto every
route of the block as `mcp.declared.*` endpoint parameters and are the
runtime values for the shared listener. TOML `mcp.servers.<name>` still
must carry the entry (the block's server `name` must match a TOML key or
the consumer start fails) and remains the source for keys with no DSL
counterpart, such as `allowed_hosts`. Overlapping keys must agree: a key
declared by both sides with different values fails consumer start, while
a key declared by one side only takes that side's value. The
block's server `security_policy` propagates to every lowered tool and
resource route, where the route-level `SecurityPolicy` enforces it per
request. A declaration without `to` or `steps` keeps the identity
pipeline: a `tools/call` returns its own arguments (v1 behavior).

An opt-in `to` or `steps` — not both — lowers onto the consumer route
through the same step machinery the route and rest surfaces use: `to` is
the single-endpoint shorthand, `steps` the explicit pipeline. Declaring
both is rejected at lowering with a `RouteError` naming the tool or
resource.

## Installation
Add to your `Cargo.toml`:

```toml
[dependencies]
camel-dsl = "0.8"
```

## Quick Start

### Basic Route

Create a YAML file `routes.yaml`:

```yaml
routes:
  - id: "hello-timer"
    from: "timer:tick?period=2000"
    steps:
      - log: "Timer fired!"
      - to: "log:info"
```

Load and add to context:

```rust
use camel_dsl::load_from_file;
use camel_core::context::CamelContext;
use camel_component_timer::TimerComponent;
use camel_component_log::LogComponent;

let mut ctx = CamelContext::builder().build().await?;
ctx.register_component(TimerComponent::new());
ctx.register_component(LogComponent::new());

let routes = load_from_file("routes.yaml")?;
for route in routes {
    ctx.add_route_definition(route).await?;
}

ctx.start().await?;
```

### With Language Expressions

```yaml
routes:
  - id: "filter-demo"
    from: "timer:tick?period=1000"
    steps:
      - set_header:
          key: "type"
          value: "allowed"
      - filter:
          simple: "${header.type} == 'allowed'"
          steps:
            - log: "Passed filter!"
            - to: "log:filtered"
```

## JSON Route Definitions

JSON route definitions use the same shape as YAML — the only difference is the serialization format. This means all step types, route-level configuration, and language expressions work identically in both formats.

### Example

Create a JSON file `routes.json`:

```json
{
  "routes": [
    {
      "id": "hello-timer",
      "from": "timer:tick?period=2000",
      "steps": [
        { "log": "Timer fired!" },
        { "to": "log:info" }
      ]
    }
  ]
}
```

### Programmatic Loading

```rust
// Parse a JSON string directly
use camel_dsl::parse_json;

let routes = parse_json(&json_string)?;

// Load from a file
use camel_dsl::json::load_json_from_file;
use std::path::Path;

let routes = load_json_from_file(Path::new("routes.json"))?;
```

The canonical route-DSL AST types are `RouteDslRoutes`, `RouteDslRoute`, and `RouteDslStep` (defined in `crates/camel-dsl/src/route_ast.rs`). Both the YAML and JSON parsers lower into these shared types. Per the JSON-canonical strategy (rc-iq7), JSON is the canonical full-DSL authoring format for SDKs and machine-driven workflows; YAML remains a supported human convenience. SDKs and external consumers that need forward compatibility should target `CanonicalRouteSpec` instead (per ADR-0011).

```rust
use camel_dsl::parse_json_to_canonical;

let specs = parse_json_to_canonical(&json_string)?;
```

### Discovery Behavior

When using [`discover_routes`] to load route files via glob patterns, **JSON files require an explicit `.json` glob pattern**. Broad patterns like `routes/*` will intentionally not load `.json` files — this prevents accidental loading from mixed-format directories.

```rust
use camel_dsl::discover_routes;

// ✅ Explicit .json pattern — loads JSON files
let routes = discover_routes(&["routes/*.json".to_string()])?;

// ❌ Broad pattern — will NOT load .json files (returns an error if any are matched)
let routes = discover_routes(&["routes/*".to_string()])?;

// Mixing both formats in one call is fine:
let routes = discover_routes(&[
    "routes/*.yaml".to_string(),
    "routes/*.json".to_string(),
])?;
```

## Canonical Route Spec

The `canonical` module provides direct parsing of the cross-language route IR, bypassing the YAML/JSON DSL input formats:

```rust
use camel_dsl::canonical::{parse_canonical_json, parse_canonical_route};

// Parse a batch of canonical routes from JSON
let routes = parse_canonical_json(r#"{
    "routes": [{
        "route_id": "my-route",
        "from": "timer:tick?period=1000",
        "steps": [
            { "step": "log", "config": { "message": "Hello" } },
            { "step": "to", "config": { "uri": "log:info" } }
        ],
        "version": 1
    }]
}"#)?;

// Or compile a single CanonicalRouteSpec
let spec = CanonicalRouteSpec::new("my-route", "timer:tick");
let route = parse_canonical_route(spec)?;
```

### Generate Type Artifacts

```bash
cargo run -p xtask schema
```

Produces JSON Schema and TypeScript types in `schemas/`.

## Available Step Types

| Step | Description | Example |
|------|-------------|---------|
| `to` | Send to endpoint | `- to: "log:info"` |
| `log` | Log message | `- log: "Processing"` |
| `set_header` | Set header | `- set_header: { key: "x", value: "y" }` |
| `set_body` | Set body | `- set_body: { value: "content" }` |
| `transform` | Transform body | `- transform: { language: "simple", source: "${body}" }` |
| `marshal` | Serialize body using a data format (e.g., Json → Text) | `- marshal: json` |
| `unmarshal` | Deserialize body using a data format (e.g., Text → Json) | `- unmarshal: xml` |
| `filter` | Filter messages | `- filter: { simple: "${header.type} == 'allowed'", steps: [...] }` |
| `choice` | Content-based router | `- choice: { when: [...], otherwise: [...] }` |
| `split` | Split message | `- split: { expression: "body_lines", steps: [...] }` |
| `aggregate` | Aggregate messages with size/timeout completion | `- aggregate: { header: "id", completion_size: 5, completion_timeout_ms: 5000 }` |
| `delay` | Delay exchange processing | `- delay: 500` or `- delay: { delay_ms: 1000, dynamic_header: "CamelDelayMs" }` |
| `wire_tap` | Fire-and-forget tap | `- wire_tap: "direct:audit"` |
| `multicast` | Fan-out to multiple | `- multicast: { steps: [...] }` |
| `recipient_list` | Dynamic recipient list | `- recipient_list: { simple: "${header.destinations}" }` |
| `stop` | Stop pipeline | `- stop: true` |
| `script` | Execute script (mutating language) | `- script: { language: "rhai", source: "body = \"ok\";" }` |
| `bean` | Invoke bean method | `- bean: { name: "orderService", method: "process" }` |

### Marshal/Unmarshal Example

```yaml
routes:
  - id: "convert-format"
    from: "direct:input"
    steps:
      - unmarshal: json
      - marshal: xml
      - to: "direct:output"
```

This converts the message body from JSON to XML using the built-in data formats.

### Bean Step

The `bean` step allows you to invoke business logic registered in the BeanRegistry:

```yaml
routes:
  - id: "process-order"
    from: "direct:orders"
    steps:
      - bean:
          name: "orderService"
          method: "validate"
      - bean:
          name: "orderService"
          method: "process"
```

**Prerequisites:**
- Register beans in your Rust code using `BeanRegistry`
- Pass the registry to `DefaultRouteController::with_beans()`

```rust
use camel_bean::BeanRegistry;
use camel_core::DefaultRouteController;

let mut bean_registry = BeanRegistry::new();
bean_registry.register("orderService", OrderService);

let controller = DefaultRouteController::with_beans(bean_registry);
```

See `examples/bean-demo` for a complete example.

### Aggregate Step

The `aggregate` step supports size-based, timeout-based, or combined completion:

```yaml
routes:
  - id: "aggregate-demo"
    from: "timer:orders?period=200"
    steps:
      - aggregate:
          header: "orderId"
          completion_size: 3
          completion_timeout_ms: 5000
          force_completion_on_stop: true
          discard_on_timeout: false
      - log: "Batch completed"
      - to: "log:info"
```

| Field | Type | Description |
|-------|------|-------------|
| `header` | string | Correlation header name |
| `completion_size` | integer | Complete when N exchanges aggregated |
| `completion_timeout_ms` | integer | Inactivity timeout in ms (resets per exchange) |
| `force_completion_on_stop` | boolean | Force-complete all buckets on route stop |
| `discard_on_timeout` | boolean | Discard (instead of emit) incomplete exchanges on timeout |

## Environment Variable Interpolation

Use `${env:VAR_NAME}` anywhere in a route file to inject an environment variable at load time. This works for both YAML and JSON formats when loaded via [`discover_routes`]:

```yaml
routes:
  - id: "env-demo"
    from: "timer:tick?period=1000"
    steps:
      - log: "Broker: ${env:BROKER_URL}"
      - to: "${env:OUTPUT_ENDPOINT}"
```

Interpolation is tree-walk-first: the parsed document is interpolated scalar-by-scalar before deserialization (comments are never touched), so placeholders work in any position — URIs, log messages, header values, etc. String and polymorphic positions keep **string** typing. An int-typed field under `routes:` with a whole-scalar placeholder (e.g. `throttle.max_requests: ${env:LIMIT:-3}`) loads through the typed probe when the substituted value parses as an integer, coerced to the number; a value that does not parse fails the load. Placeholders embedded inside a larger string (e.g. `timer:tick?period=${env:POLL_MS:-1000}`) interpolate normally. If an environment variable is not set and no default is provided via the `:-` syntax, discovery returns a `DiscoveryError::Env` error — the literal `${env:VAR_NAME}` string is **not** left in place.

> **Caution:** JSON route files still use the legacy whole-text splice (`interpolate_env_with` — the YAML-shim tree re-serializes to YAML, not JSON), so env values injected into JSON string positions must already be valid for their JSON context. For example, an env var containing an unescaped double quote will produce invalid JSON, causing a `DiscoveryError::Json` parse error.

You can specify a default value when the variable is not set:

```yaml
routes:
  - id: "env-defaults"
    from: "timer:tick?period=${env:POLL_MS:-1000}"
    steps:
      - log: "Target: ${env:OUTPUT_URI:-log:info}"
      - to: "${env:OUTPUT_URI:-log:info}"
```

If `POLL_MS` is not set, the default `1000` is used. The `:-` syntax follows the same convention as shell parameter expansion.

You can escape the placeholder syntax. `$$` yields a single `$`, and `$${env:VAR_NAME}` yields the literal text `${env:VAR_NAME}`:

```yaml
routes:
  - id: "env-escapes"
    from: "timer:tick?period=1000"
    steps:
      - log: "Cost: $${env:PRICE}"   # literal ${env:PRICE}
      - log: "Dollar: $$"            # literal $
```

`Camel.toml` uses the same `${env:...}` engine and escape rules. See [Environment variable interpolation](../../docs/src/configuration/env-interpolation.md) for the unified syntax, the escape table, and the credential-leaf exception.

> **Note:** `load_from_file` (YAML) interpolates `${env:...}` placeholders with the same tree-walk-first strategy as discovery, default-only: a whole-scalar `:-default` token resolves to its default (as a string), a whole-scalar placeholder on an integer- or boolean-typed field fails the load (boot parity), and an unset variable without a default fails the load naming the variable. The JSON loader (`json::load_json_from_file`) does not interpolate. Use [`discover_routes`] for full env-injected discovery of route directories.

## Language Expressions
Many steps support language expressions for dynamic values:
 predicates:

### Syntax
```yaml
# Simple language shortcut
- filter:
    simple: "${header.type} == 'allowed'"
    steps:
      - log: "Match!"

# Explicit language + source
- set_header:
    key: "computed"
    language: "simple"
    source: "${header.base} + '-suffix'"

# Rhai script
- script:
    language: "rhai"
    source: |
      let body = exchange.body();
      body.to_upper()
```

### Available Languages
- `simple` - Built-in Simple language (always registered; supports header/body/property interpolation)
- `js` / `javascript` - JavaScript language, Boa-backed (requires the `camel-core` `lang-js` feature, which enables the `camel-language-js` crate)
- `rhai` - Rhai scripting language (requires the `camel-core` `lang-rhai` feature, which enables the `camel-language-rhai` crate)
- `jsonpath` - JSONPath expressions, RFC 9535 (requires the `camel-core` `lang-jsonpath` feature, which enables the `camel-language-jsonpath` crate)
- `xpath` - XPath 1.0 expressions over `sxd-xpath` (requires the `camel-core` `lang-xpath` feature, which enables the `camel-language-xpath` crate)
- `minijinja` - MiniJinja template rendering (requires the `camel-core` `lang-minijinja` feature, which enables the `camel-language-minijinja` crate)

## Route-Level Configuration
```yaml
routes:
  - id: "my-route"
    from: "timer:tick?period=1000"
    auto_startup: true        # Default: true
    startup_order: 100       # Default: 1000, lower = earlier
    sequential: false          # or concurrent: 8 (max parallel exchanges)
    error_handler:             # Optional error handling
      dead_letter_channel: "log:errors"
      # Legacy single catch-all retry (still supported)
      retry:
        max_attempts: 3
        initial_delay_ms: 100
      # Route-level retry is the default redelivery policy for the whole
      # handler: a clause that omits `retry` inherits it, a clause that
      # declares `retry` overrides it entirely, and an error that matches no
      # clause still gets it.

      # Ordered exception clauses (first-match-wins)
      on_exceptions:
        - kind: "Io"
          handled_by: "log:io-errors"  # clause-level delegate; runs after retries exhaust
          retry:
            max_attempts: 3
            initial_delay_ms: 100
        - kind: "ProcessorError"
          message_contains: "validation"
          retry:
            max_attempts: 1
        - kind: "ProcessorError"
          message_contains: "recoverable"
          continued: true   # clear error, pipeline continues to next step
    circuit_breaker:           # Optional circuit breaker
      failure_threshold: 5
      open_duration_ms: 30000
    on_complete: "direct:on-complete"  # Optional completion hook URI
    on_failure: "direct:on-failure"    # Optional failure hook URI
```

#### `continued` field on `on_exceptions`

Each `on_exceptions` entry accepts `continued: true` to clear the error and allow the pipeline to continue to the next step after the error handler runs. It is mutually exclusive with `handled: true`.

```yaml
error_handler:
  dead_letter_channel: "log:errors"
  on_exceptions:
    - kind: "ProcessorError"
      continued: true           # ← clear error, pipeline continues
```

**Mutual exclusion** — `continued: true` and `handled: true` cannot be set simultaneously; the DSL compiler rejects both with a configuration error.

### Unit of Work Hooks (YAML)

```yaml
routes:
  - id: my-route
    from: "timer:tick"
    on_complete: "log:done"
    on_failure: "log:failed"
    steps:
      - log: "processing"
```

## Security Policy

The `security_policy` directive controls per-route authorization. It is a route-level setting, not a step -- it is evaluated before any step in the pipeline runs.

### `roles:` -- Role-Based Access Control

Require one or more roles. By default the user must have **all** listed roles; set `all_required: false` to accept any one.

```yaml
routes:
  - id: "admin-route"
    from: "direct:admin"
    security_policy:
      roles: ["admin", "operator"]
      all_required: true
    steps:
      - log: "Admin access granted"
```

### `scopes:` -- OAuth Scope Check

Require one or more OAuth scopes. Same `all_required` semantics as roles.

```yaml
routes:
  - id: "scoped-route"
    from: "direct:api"
    security_policy:
      scopes: ["read:orders", "write:orders"]
      all_required: false
    steps:
      - to: "log:info"
```

### `ref:` -- Named Policy Reference

Reference a security policy registered in the `SecurityPolicyRegistry` by name.

```yaml
routes:
  - id: "ref-route"
    from: "direct:secure"
    security_policy:
      ref: "admin-only"
    steps:
      - log: "Referenced policy applied"
```

### `wasm:` -- WASM Policy Evaluator

Delegate authorization to a WASM module registered in the `SecurityPolicyRegistry`. The value is the **registry name** of a policy declared in `[security.policies.wasm.<name>]` in Camel.toml (see `camel-config` README).

```yaml
routes:
  - id: "wasm-policy-route"
    from: "direct:check"
    security_policy:
      wasm: "auth-policy"
    steps:
      - to: "log:info"
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `wasm` | string | yes | Registry name of a WASM policy declared in Camel.toml |

> **Note** — Per-route `config:` is rejected. The policy's `config` is set once at registration time in Camel.toml (ADR-0014 §4). The runtime registry is instance-based, not factory-based; the same `<name>` shares one initialized policy across all referencing routes.

### `permission:` -- Attribute-Based Access Control (ABAC)

Evaluate a permission request against a registered `PermissionEvaluator` (e.g. Keycloak UMA).

```yaml
routes:
  - id: "uma-route"
    from: "direct:resource"
    security_policy:
      permission:
        policy: "resource-access"
        resource:
          header: "resource-id"
        action:
          literal: "read"
        scopes: ["view"]
        context:
          headers: ["X-Tenant"]
          properties: ["orderId"]
        cache_ttl_secs: 60
        cache_negative_ttl_secs: 5
    steps:
      - to: "log:info"
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `policy` | string | yes | Name of the registered permission provider |
| `resource` | value source | no | Resource identifier; defaults to the `x-resource` header |
| `action` | value source | no | Requested action; defaults to the `x-action` header |
| `scopes` | [string] | no | Additional permission scopes |
| `context` | mapping | no | Include-lists of exchange data forwarded to the evaluator: `headers` and `properties`, each a list of names |
| `cache_ttl_secs` | u64 | no | Override positive cache TTL |
| `cache_negative_ttl_secs` | u64 | no | Override negative cache TTL |

A value source is a mapping with `literal`, `header`, or `property`. Declare
exactly one; a mapping with none or several fails at load time, naming the
field and the set of sources found in canonical order (`literal`, then
`header`, then `property`).

`context` selects which exchange headers and properties the evaluator sees.
Each listed name that is present on the exchange is copied into the
evaluation context object passed to the `PermissionEvaluator`; anything not
listed is not forwarded (route_ast.rs `RouteDslPermissionContext`,
consumed by `PermissionContextConfig` in `camel-auth`).

### `credential_sources:` -- Credential Extraction Sources

Declare where the route credential comes from. Sibling of the policy form (`roles`, `scopes`, `ref`, `wasm`, `permission`), not a policy itself. `http://` and `ws://` consumers support it.

```yaml
routes:
  - id: "api-key-route"
    from: "http://0.0.0.0:8080/api"
    security_policy:
      roles: ["api-user"]
      credential_sources:
        - header: { name: "X-API-Key" }
        - authorization_header
    steps:
      - to: "log:info"
```

| Form | Type | Description |
|------|------|-------------|
| `authorization_header` | string (bare) | Bearer token in the `Authorization` header (the default when `credential_sources` is absent) |
| `query_param` | `{ param: string }` | Token in a query parameter |
| `cookie` | `{ name: string }` | Token in a cookie |
| `header` | `{ name: string }` | API key in a named custom header |

Sources are tried in declared order; the first one that supplies a credential wins. A missing credential on every source maps to `401` before policy evaluation.

> **Note** -- Load-time validation rejects unknown forms, an empty cookie name, and header names that are not valid RFC 9110 tokens. The removed `trust_upstream_principal` key is rejected at load (unknown field). Diagnostic records never render a declared credential value (ADR-0051). See the [Authorization](../../docs/src/services/auth.md) page and ADR-0059 for the full contract.

### Limitations

Routes that declare `security_policy` cannot currently use the canonical/hot-reload path. They must be loaded through the standard YAML/JSON DSL loader.

## JSON Schema

This crate's AST is published as JSON Schema. See [workspace `schemas/dsl/README.md`](../../schemas/dsl/README.md).

## Documentation
- [API Documentation](https://docs.rs/camel-dsl)
- [Examples](https://github.com/kennycallado/rust-camel/tree/main/examples)
- [Repository](https://github.com/kennycallado/rust-camel)
