# simple-language Specification

## Purpose
TBD - created by archiving change simple-body-size-functions. Update Purpose after archive.
## Requirements
### Requirement: Simple function-call surface is closed

The Simple language SHALL accept function-call syntax only for the fixed name
set `int`, `string`, `default`, `min`, `max`, `has_header`, `has_property`,
with arities 1 for `int`, `string`, `has_header`, `has_property` and 2 for
`default`, `min`, `max`. Simple source outside a `${language:expr}` delegate
payload (delegate payloads are opaque) that calls any other function name —
bare (`size()`, `isEmpty()`) or receiver-dotted (`body.size()`,
`body.isEmpty()`) — SHALL fail compilation with `LanguageError::ParseError`
and reason `unknown function`, in predicate mode and in template slots alike.
Compilation SHALL NOT fall back to a null body-field read for a dotted name
followed by `(`.

#### Scenario: Receiver call form is rejected in predicate mode

- **GIVEN** the predicate source `${body.size()} > 5`
- **WHEN** the Simple language compiles a predicate from it
- **THEN** compilation SHALL return `LanguageError::ParseError` whose reason contains `unknown function`

#### Scenario: Receiver emptiness call is rejected in predicate mode

- **GIVEN** the predicate source `${body.isEmpty()} == false`
- **WHEN** the Simple language compiles a predicate from it
- **THEN** compilation SHALL return `LanguageError::ParseError` whose reason contains `unknown function`

#### Scenario: Bare size and emptiness calls are rejected

- **GIVEN** the predicate sources `size() > 5` and `isEmpty() == false`
- **WHEN** the Simple language compiles a predicate from each source
- **THEN** each compilation SHALL return `LanguageError::ParseError` whose reason contains `unknown function`

#### Scenario: All four rejected call forms fail in template slots

- **GIVEN** the template sources `count=${body.size()}`, `empty=${body.isEmpty()}`, `n=${size()}`, and `e=${isEmpty()}`
- **WHEN** the Simple language compiles an expression from each source
- **THEN** each compilation SHALL return `LanguageError::ParseError` whose reason contains `unknown function`

#### Scenario: Known calls keep compiling

- **GIVEN** the predicate source `has_header('trace') && (int(header.n) > 5 || default(header.n, '0') == '0')`
- **WHEN** the Simple language compiles a predicate from it
- **THEN** compilation SHALL succeed

#### Scenario: Delegate payload is opaque

- **GIVEN** the template source `${rhai:body.size()}` (registry state is irrelevant at compile time)
- **WHEN** the Simple language compiles an expression from it
- **THEN** compilation SHALL succeed because the delegate payload is not parsed as Simple

### Requirement: Dotted lookup without call syntax stays a field path

A dotted lookup word (for example `body.size`) not followed by `(` SHALL keep
the existing field-path reading: `${body.size}` is a body-field lookup,
`Value::Null` on non-JSON bodies and missing keys, the native value on a JSON
key that exists, and the existing stream error for `Body::Stream`. Only the
call form (name followed by `(`) selects the closed function set.

#### Scenario: Field path without parentheses is not a function call

- **GIVEN** a `Bytes` body and the expression source `${body.size}`
- **WHEN** the Simple language compiles and evaluates the expression
- **THEN** evaluation SHALL return `Value::Null` and no unknown-function error SHALL occur

#### Scenario: JSON key named size resolves natively

- **GIVEN** a JSON body `{"size": 3}` and the expression source `${body.size}`
- **WHEN** the Simple language compiles and evaluates the expression
- **THEN** evaluation SHALL return `Value::Number(3)` and no unknown-function error SHALL occur

### Requirement: Simple documents the closed surface and supported predicate forms

The crate documentation (`CONTEXT.md`, `README.md`) SHALL state that
method-call syntax over lookups (`${body.size()}`, `${body.isEmpty()}`) is
rejected at parse time with the `unknown function` error, and SHALL list the
supported predicate forms: the comparison operators (`==`, `!=`, `>`, `<`,
`>=`, `<=`), `contains`, `&&` / `||`, `has_header`, `has_property`, and the
`date:` sub-language, with bounded scalar arithmetic (`+`, `-`, `*`, unary
minus) inside operands. The docs SHALL list the seven-name closed set
(`int`, `string`, `default`, `min`, `max`, `has_header`, `has_property`) in
both files and SHALL NOT describe the call set as five calls. The docs SHALL
NOT present `${body} != null && ${body} != ''` as a general body-emptiness
test (an empty `Bytes` body satisfies it). The docs SHALL tell route authors
who need body size or emptiness predicates to use a delegate language (for
example `${rhai:...}`) or precompute the value into a header or property.

#### Scenario: Documentation names the rejection

- **GIVEN** the crate `CONTEXT.md` and `README.md`
- **WHEN** a reader looks for `body.size()`
- **THEN** the docs SHALL state that the call form fails with the `unknown function` parse error and name the supported predicate forms

