# Master component

This file defines crate-local terms and invariants for the Master component. The parent
`crates/components/CONTEXT.md` defines the Component, Endpoint, Consumer, Producer, and Master
terms. The operator page lives in `docs/src/components/master.md`.

## Language

**Delegate**:
The Consumer that `MasterConsumer` creates from `master:<lockname>:<delegate-uri>` while the node
holds leadership. Creation occurs on the initial leadership gain and on retry or epoch replacement.
A route runs no delegate before leadership. On leadership loss, the wrapper stops the delegate and
drains accepted work within `drain_timeout_ms`.
_Avoid_: wrapped consumer, inner route, sub-consumer

**Leadership task**:
The single background task spawned by `MasterConsumer::start`. It watches the platform leadership
stream and reconciles each event into one `DelegateState`. It is the only owner of delegate creation
and stop.

**Leader epoch**:
The monotonic term counter on each leadership acquisition. The epoch bridge stamps every emitted
`ExchangeEnvelope` with `x-camel-leader-epoch`. The bridge snapshots the epoch at spawn time. Sink
comparison is opt-in: a downstream sink must opt in to compare the property against the current
leader's epoch and reject older envelopes. The Master stamps the token and does not enforce
split-brain rejection. Split-brain protection is not automatic (ADR-0035).

**Delegate URI binding**:
The effective delegate URI determines the listener authority for the per-bind exposure gate. For
`http`, `https`, `ws`, `wss`, and `grpc` delegates, the gate keys on the delegate listener
authority and aggregates wrapped and unwrapped siblings on that bind. `mcp:` and `wasm:` delegates
keep their component-owned gates (ADR-0061).

## Consumer contract

`MasterConsumer` gates a delegate Consumer on leadership. A non-leader stays inactive and creates no
delegate. The wrapper stops the delegate on leadership loss and drains accepted work through the
epoch bridge. When the node wins again, the wrapper creates a new delegate for the new epoch.

The wrapper creates no delegate before leadership is observed. While leading, the initial
leadership gain and retry or epoch replacement enter the same creation path. Retry is not a
leadership gain.

## Security-context forwarding

`MasterConsumer` stores the `SecurityContext` delivered through `Consumer::set_security_context`.
Before each delegate starts, the wrapper applies `set_security_context` with a clone of the stored
context. This applies to every delegate consumer created while leading, including the initial
leadership gain and retry or epoch replacement. No delegate receives a security context before
leadership.

Each delegate owns its context value and drops it when its task exits. The stored context is never
moved, consumed, or mutated by delegate creation. Shared `Arc` policy and provider registry
dependencies are shared by design. When the route delivers no context, the wrapper does not call
the delegate setter.

## Error and shutdown rules

The wrapper preserves the existing post-leadership-loss drain of accepted work. A stopped or
released delegate task exits and drops its context value.

Nested wrapper chains, over-depth wrapper chains, and security declarations over non-server
delegates fail route loading with an error that names the route. Route plan classification lives in
`camel-core` (ADR-0061). This crate transports the compiled `SecurityContext` value. It never builds
plans, providers, or principals.

## Related decisions

- ADR-0035: leader-epoch fencing token.
- ADR-0061: unified transport authentication kernel.
