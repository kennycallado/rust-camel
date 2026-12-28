# ws-server-binding Specification

## Purpose
Server binding for the WebSocket component. Plain and TLS servers accept a
pre-bound listener, expose the bound address, key registry entries by the
actual port, and the library tests obtain addresses from bound listeners.
## Requirements
### Requirement: Listener-injected server lifecycle

`camel-component-ws` MUST accept a pre-bound TCP listener for both plain
and TLS servers, expose the active registry entry's bound address to the
caller, and key `ServerRegistry` entries by the listener's actual port.
Fresh binds through `get_or_spawn`/`start` are unchanged; reuse is
subject to the bind-host and TLS-mode compatibility checks.

#### Scenario: port-0 listener yields the real bound address

- **Given** an empty `ServerRegistry`
- **When** a caller spawns a server via `get_or_spawn_with_listener` with a listener bound to `127.0.0.1:0`
- **Then** the returned `SocketAddr` carries the OS-assigned port, and a client connecting to that address reaches the server

#### Scenario: same actual port reuses one server

- **Given** a server already spawned via `get_or_spawn_with_listener` on actual port P
- **When** a second caller spawns on port P — either through `get_or_spawn_with_listener` with a handle to the same pre-bound socket, or through `get_or_spawn(host, P, …)` with matching TLS mode and bind host (mixed entry)
- **Then** no second server starts and no rebinding occurs; both holders share the existing entry (ref-count 2), and any address-return assertion applies to the `get_or_spawn_with_listener` return value (the unchanged `get_or_spawn` signature carries no address)

#### Scenario: stopping the injected consumer preserves the server

- **Given** a server spawned via an injected listener on port P
- **When** the consumer that injected the listener stops
- **Then** the process-lifetime server stays up (existing lifecycle semantics); a new consumer on port P reuses it without rebinding

#### Scenario: test-only reset clears injected entries

- **Given** a server spawned via an injected listener on port P
- **When** the test-only `ServerRegistry::reset()` runs
- **Then** injected entries are aborted and cleared like non-injected ones, and a subsequent spawn on port P can bind a fresh listener

#### Scenario: TLS-mode mismatch on the same port errors

- **Given** a plain server already spawned for actual port P
- **When** a caller spawns via `get_or_spawn_with_listener` requesting TLS on port P
- **Then** the call returns an error, matching existing `get_or_spawn` mismatch behavior

#### Scenario: consumer round-trips via injected listener without port guessing

- **Given** a test that binds `127.0.0.1:0`, reads `local_addr()`, and builds the endpoint URI from that real address
- **When** `WsConsumer::start_with_listener` starts the consumer with the live listener
- **Then** the server serves on the listener's address and a producer round-trips a message, with no free-port guess involved

#### Scenario: existing get_or_spawn path is unchanged

- **Given** a vacant registry entry for a port
- **When** a caller spawns a server through the existing `get_or_spawn(host, port, …)` API
- **Then** binding, `WsAppState` return, ref-counting, and error behavior match the pre-change implementation; reuse of an occupied port is governed by the bind-host and TLS-mode compatibility checks

### Requirement: ws lib tests do not guess ports

The `camel-component-ws` Rust library-test suite MUST obtain server addresses exclusively from bound listeners (bind-0 + `local_addr()` + injected listener), not from `free_port()`-style bind-read-drop probes.

#### Scenario: free_port is absent from the ws lib tests

- **Given** the merged change
- **When** searching `crates/components/camel-ws/src/lib.rs` for `free_port`
- **Then** zero matches exist: the helper is deleted and no callsite references it

### Requirement: Shared-port host mismatch fails closed

The `ServerRegistry` SHALL record the bind host of a spawned server on
its `ServerHandle` and SHALL reject a later reuse request for the same
port when the requested host differs from the bound host. The rejection
SHALL return `EndpointCreationFailed` with the message
`ws server on port {p} bound to {a}, requested {b}`. Same-host reuse
SHALL continue to share the existing server, and TLS-mode mismatch
behavior SHALL remain unchanged.

`bind host` is the host identity that fixes the listening interface and
is distinct from the exact staged-listener map key: for `get_or_spawn`
the identity is the requested `host` argument (normal path); for
`get_or_spawn_with_listener` it is the injected listener's
`local_addr().ip()` string. Host comparison strips surrounding IPv6
brackets, compares case-insensitively, and compares parsed IP addresses
when both sides parse (`[::1]` equals `::1`). Host aliases are rejected
fail closed: `localhost` does not match `127.0.0.1`, and unspecified
`0.0.0.0` does not match loopback `127.0.0.1`.

#### Scenario: wide bind then loopback request is rejected

- **GIVEN** a server on port P bound to `0.0.0.0`
- **WHEN** a route requests a server on port P for host `127.0.0.1`
- **THEN** the call returns `EndpointCreationFailed` containing
  `ws server on port {P} bound to 0.0.0.0, requested 127.0.0.1`, the
  existing server stays running, and the rejected caller holds no
  reference

#### Scenario: same host still shares the server

- **GIVEN** a server on port P bound to `0.0.0.0`
- **WHEN** a second route requests a server on port P for host `0.0.0.0`
- **THEN** both routes share the existing server and the reference count
  increases

#### Scenario: injected listener host is the identity on reuse

- **GIVEN** a server on port P spawned via `get_or_spawn_with_listener`
  with a listener bound to `0.0.0.0`
- **WHEN** a route requests a server on port P for host `127.0.0.1`
- **THEN** the call returns `EndpointCreationFailed` naming bound host
  `0.0.0.0` and requested host `127.0.0.1`

#### Scenario: IPv6 bracket form equals bare address

- **GIVEN** a server on port P bound to `[::1]` via `get_or_spawn`
- **WHEN** a second request uses host `::1` on port P
- **THEN** the request reuses the existing server

#### Scenario: host alias is rejected fail closed

- **GIVEN** a server on port P bound to `127.0.0.1`
- **WHEN** a request uses host `localhost` on port P
- **THEN** the call returns `EndpointCreationFailed` naming bound host
  `127.0.0.1` and requested host `localhost`

#### Scenario: TLS mismatch still errors

- **GIVEN** a plain server on port P bound to `127.0.0.1`
- **WHEN** a caller requests TLS on port P for host `127.0.0.1`
- **THEN** the call returns the existing TLS-mode mismatch error and
  holds no reference

#### Scenario: rejected caller does not decrement a replacement entry

- **GIVEN** a caller acquired a reference to an entry that was evicted
  and replaced before its compatibility check runs
- **WHEN** the call is rejected for a host mismatch
- **THEN** rollback decrements only the entry the caller acquired; the
  replacement entry is untouched and rollback is a no-op for it

