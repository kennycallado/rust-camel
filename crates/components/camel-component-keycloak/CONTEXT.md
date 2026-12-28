## Log-level policy

Per ADR-0012, this component's `error!` sites are categorized as:

- **outside-contract** (`fn process_event_batch`, channel-closed arm): a
  channel-closed `context.send()` failure. Calls
  `runtime.metrics().increment_errors(context.route_id(), "b-prime:keycloak:send")`
  before the `error!`. The metric is the operator signal. The `error!` provides
  loud log visibility. Both stay. The caller passes the Runtime from `start()`.

- **outside-contract** (`Consumer::start`, auth-material arm): a transient
  auth-material acquisition failure during the retry loop. Calls
  `self.runtime.metrics().increment_errors(context.route_id(), "e:keycloak:auth-material")`
  before the `error!`. The metric is the operator signal. The `error!` provides
  loud log visibility. Both stay.

- **system-broken** (`Consumer::start`, max-auth-errors arm): exhausted
  consecutive authentication retries terminate the Consumer lifecycle. Keeps
  `error!` with `// log-policy: system-broken`. No metric call exists because
  the `error!` is the operator signal.

Reviewer: r_glm5.1 verifies these classifications against source at Phase C review time.

## Admin producer contract

`AdminOperation::build_path` validates every interpolated identifier (`realm`, `userId`) as one URL path segment. It rejects empty values, `.`, `..`, characters `/`, `\`, `?`, `#`, `%`, whitespace, and control characters. Violations return `CamelError::ProcessorError` naming the operation without the raw value. Validation runs before token acquisition and before any HTTP request. Validation applies only to identifiers the operation uses. `createRealm` uses neither `realm` nor `userId`. Malformed URI syntax can fail earlier with `InvalidUri` at endpoint parsing.

`userId` precedence: the URI parameter `userId` (`AdminEndpointConfig::user_id`) takes precedence over the exchange property `camel.keycloak.userId` when both are set.

Diagnostics redaction: `AdminEndpointConfig` `Debug` redacts `target_realm` and `user_id`. Transport errors strip the request URL with `reqwest::Error::without_url`. Non-2xx responses return `CamelError::ProcessorError` with the operation and the HTTP status only, and omit the response body.
