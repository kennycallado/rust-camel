# Proposal: ws-shared-port-limits

## Why

Two security findings in `camel-component-ws`, from the GitHub AI scan
alert list (bd `rc-075s8` and `rc-0zbmv`):

- **Alert #9 (high, CWE-668, bd `rc-075s8`, blocks final v0.76.0).** The
  WebSocket `ServerRegistry` keys shared servers by port only and checks
  the TLS mode on reuse, but not the bind host. A route configured for
  `127.0.0.1:p` attaches to an existing `0.0.0.0:p` server. The route
  controller exposure gate reads the route's own URI, so it treats that
  route as loopback and does not require an exposure acknowledgement,
  while the listener is publicly bound.
- **Alert #12 (medium, CWE-770, bd `rc-0zbmv`).** The upgrade path uses
  the axum 0.8.9 / tungstenite 0.29 defaults (64 MiB per message, 16 MiB
  per frame). The configured `maxMessageSize` (default 64 KiB) is checked
  only after a complete text or binary message is assembled. A fragmented
  oversized message is buffered in full before rejection.

## What Changes

- Pin the bound host on `ServerHandle`. On reuse, reject a host mismatch
  with `EndpointCreationFailed("ws server on port {p} bound to {a},
  requested {b}")`, the same shape as the TLS-mode mismatch. Same-host
  reuse still shares one server. Re-keying by `(host, port)` is not the
  fix.
- Apply `path_config.max_message_size` as the protocol-level message and
  frame limit on `WebSocketUpgrade` before `on_upgrade`, using the
  snapshotted path config. Keep the application-level 1009 close checks
  and close protocol-level size rejection with 1009.
- Add red-first tests for both findings, delta specs for
  `ws-server-binding` and `ws-component`, and minimal wording updates in
  the ws crate CONTEXT/README and ws guide section.

Explicitly excluded: no `(host, port)` re-keying, no changes outside
`crates/components/camel-ws/**`, the change directory, and the minimal
ws guide wording exception `docs/src/components/ws-soap.md`, no GitHub
alert/GHSA state changes, no canonical spec edits.

## Acceptance criteria

- `0.0.0.0:p` then `127.0.0.1:p` fails with the named error; same host
  still shares; TLS mismatch behavior is preserved.
- A fragmented message over `maxMessageSize` is rejected before assembly;
  existing 1009 close tests stay green; in-limit messages still work.
- `cargo test -p camel-component-ws`, `cargo clippy`, workspace build and
  lib tests, `openspec validate --strict`, and `bash
  scripts/gates-local.sh` exit 0 in the worktree.

## Risk budget

Single-crate change with fail-closed errors. Host identity compares
normalized IP literals; `localhost` is not aliased to `127.0.0.1`, so an
alias mismatch fails closed. Protocol-level limits set to the configured
message limit reject at the same threshold the application layer already
rejects, and the close code stays 1009.
