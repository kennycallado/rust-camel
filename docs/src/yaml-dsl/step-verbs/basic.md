# Basic steps

Send to endpoints, log, set message fields, and call beans.

## Value sources and `${}` interpolation

A bare **top-level** string value that contains `${...}` compiles to a Simple
template. This applies to `set_body`, `transform`, `set_header.value`,
`set_property.value`, and a `log` message. A top-level string without a
`${...}` slot stays a literal, except `log`, whose bare string is always a
Simple expression with or without a slot. A string nested inside an object or
array literal stays literal.

```yaml
- set_body: "Got ${header.h}"                    # template, renders "Got B"
- set_body: "order"                              # literal string "order"
- set_body:
    value: "Got ${header.h}"                     # object value form, template
- set_body:
    value:
      nested: "${header.h}"                      # nested string stays literal
```

This gate is breaking for a formerly-literal string that merely contains
`${...}`. For example, `set_body: "echo ${HOME}"` now fails to compile with an
`unrecognized token` error, because `${HOME}` is not a Simple atom. The `$$`
escape does not preserve a literal either. Escaped `${env:...}` or `${arg:...}`
text becomes a `lang:` slot that fails at runtime. Other unrecognized escaped
tokens still fail to compile. See
[Environment variable interpolation](../../configuration/env-interpolation.md).

`set_header_if_absent` shares the same gate, but REST lowering produces it. It
is not an authorable step.

## `to`
Send the exchange to an endpoint URI.

| Field | Type | Required | Description |
|---|---|---|---|
| `to` | string | yes | Target endpoint URI |
| `parameters` | map | no | Per-endpoint parameters merged into the URI query (`{}` default) |

```yaml
- to: "log:info"
```

### Dynamic destination

`to:` is static. The route resolves the URI when it starts and sends it literally. A runtime template in the URI location is rejected when the route loads: `${header.…}`, `${body}`, `${exchangeProperty.…}`, `${exception.…}`, the `property.` alias, or a `{{…}}` placeholder. The error names `routing_slip` and `recipient_list` as the alternatives. A token in a query-parameter value is not rejected, because components evaluate their own parameters (for example, the `fileName` option of the file component).

Use `routing_slip` for one computed destination:

```yaml
- routing_slip:
    simple: "http://pbx/api/calls/${header.callId}"
```

Two caveats:

- The expression is evaluated once per exchange. The resulting destination list drives the whole send.
- The default `uri_delimiter` is `,`, so a comma inside the URI splits the slip. Set `uri_delimiter` when the computed URI can contain a comma.

Resolved endpoints are cached (`cache_size`, default 1000).

A literal `{{` cannot appear in a destination URI. The route-template `\{{` escape does not help; use percent-encoding (`%7B%7B`) for a literal brace.

## `log`
Log the exchange state.

| Form | Syntax |
|---|---|
| Short | `log: "message"` |
| Full | `log: { message: "...", level: "DEBUG" }` |

The `message` field accepts a bare string or an expression object (`simple`,
`rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, or `language`+`source`). `level` is optional.
A bare `log: "..."` string and a plain `message: "..."` string are always
Simple expressions, with or without a `${...}` slot. The nested
`message: { value: ... }` form goes through the same top-level gate as the
other value sources.

```yaml
- log: "Processing exchange"
- log:
    message: "Body is ${body}"
    level: "DEBUG"
```

## `set_header`
Set a message header.

| Field | Type | Required | Description |
|---|---|---|---|
| `key` | string | yes | Header name |
| `value` | any | no | Literal value |
| `simple` | string | no | Simple expression |
| `rhai` | string | no | Rhai expression |
| `jsonpath` | string | no | JSONPath expression |
| `xpath` | string | no | XPath expression |
| `js` | string | no | JavaScript expression |
| `minijinja` | string | no | MiniJinja template expression |
| `language` | string | no | Named expression language |
| `source` | string | no | Expression source for `language` |

```yaml
- set_header:
    key: "MyHeader"
    value: "hello"
```

## `remove_header`
Remove a message header from the input message. If the header is absent,
the step does nothing (no error). Removal is input-only: output message
headers are not changed.

| Field | Type | Required | Description |
|---|---|---|---|
| `key` | string | yes | Header name to remove |

```yaml
- remove_header:
    key: "CamelHttpPath"
```

## `set_property`
Set an exchange property. Same expression fields as `set_header` but keyed by
`name`.

| Field | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | Property name |
| `value` | any | no | Literal value |
| `simple` | string | no | Simple expression |
| `rhai` | string | no | Rhai expression |
| `jsonpath` | string | no | JSONPath expression |
| `xpath` | string | no | XPath expression |
| `js` | string | no | JavaScript expression |
| `minijinja` | string | no | MiniJinja template expression |
| `language` | string | no | Named expression language |
| `source` | string | no | Expression source for `language` |

```yaml
- set_property:
    name: "MyProperty"
    value: 42
```

## `set_body`
Set the exchange body.

A mapping under `set_body` is always `SetBodyConfig` config, never an implicit
literal body. The config form accepts `value` plus any expression field
(`simple`, `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, `language`+`source`).

| Form | Syntax |
|---|---|
| Scalar | `set_body: "value"` |
| Config mapping | `set_body: { value: ... }` or `set_body: { simple: "..." }` |

> **Migration (BREAKING)**. Wrap object literals in `value:`
> (`set_body: {value: {constant: ok}}`). A bare mapping such as
> `set_body: {constant: ok}` now fails to compile.

```yaml
- set_body: "static value"
- set_body:
    value: "Hello World!"
- set_body:
    simple: "${header.foo}"
- set_body:
    value: { constant: ok }
```

## `stop`
Stop route processing. The exchange returns to the consumer as a successful
response.

```yaml
- stop: true
```

## `stream_cache`
Materialize a stream body into bytes.

| Form | Syntax |
|---|---|
| Bool | `stream_cache: true` |
| Config | `stream_cache: { threshold: 65536 }` |

```yaml
- stream_cache: true
- stream_cache:
    threshold: 65536
```

## `bean`
Invoke a registered bean method.

| Field | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | Bean name |
| `method` | string | yes | Method name |

```yaml
- bean:
    name: "myBean"
    method: "handle"
```

## `function`
Run a function in an external runtime.

| Field | Type | Required | Description |
|---|---|---|---|
| `runtime` | string | yes | Runtime name (`deno`, ...) |
| `source` | string | yes | Function source |
| `timeout_ms` | integer | no | Execution timeout |

```yaml
- function:
    runtime: "deno"
    source: "export default (ctx) => ctx.body = { processed: true }"
```
