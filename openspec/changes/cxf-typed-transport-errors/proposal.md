# Proposal: cxf-typed-transport-errors

## Why

`camel-component-cxf` classifies gRPC invoke failures from the Java CXF bridge
with a message-TEXT heuristic. `producer.rs::is_transport_error` treats
`Unavailable` as transport, and `Internal` as transport only when the status
message contains `transport`/`connection`/`channel`/`broken pipe`/`io error`.
`consumer.rs::is_bridge_transport_error` string-matches the same words against
a rendered `CamelError`. The Java bridge (source in this repo under
`bridges/cxf/`) surfaces every downstream failure through its catch-all as a
remote `INTERNAL` status whose description embeds the root exception class
and message — connect and TLS failures therefore arrive as `INTERNAL` text
carrying representative exception wording, indistinguishable from other
remote failures by text alone. The classification feeds the slot
refresh/restart bookkeeping, so text matching silently widens (or narrows)
recovery, and mission 361 review O7 flagged it as the defect class behind
possible re-invocation concerns (bd rc-esji8).

tonic 0.14.9 provides typed evidence the heuristic ignores: remote statuses
decoded from trailers carry no `std::error::Error::source()`, while
client-side transport failures preserve the source chain — connect failures
map to `Unavailable` and h2 protocol breaks surface as `Internal` carrying
the local h2/hyper error as source. Classification can therefore rely on
`code()` + source-chain presence alone.

## What Changes

- Replace `is_transport_error` text matching in `producer.rs` with a typed
  classifier over `&tonic::Status` (code + source chain). Transport-classified
  failures construct the redacted `CxfError::Transport` shape (status preserved
  as `source`) so the decision is observable; the no-replay guarantee is kept
  byte-identical.
- Align `consumer.rs` stream failure classification to the same typed
  classifier (the refresh counter currently counts text-matched failures).
- Keep everything inside `crates/components/camel-cxf` (+ this change dir).
  No Java bridge change, no Docker/JDK, no `docs/**`.
- Spec delta on the producer/consumer transport-classification contract; see
  `design.md` for the probe evidence and safe-retry semantics.

## Acceptance criteria

- No `message().contains(...)` / `to_lowercase()` matching on remote status
  text anywhere in the crate's transport decisions.
- Attempt-count tests prove a transport-classified invoke failure is invoked
  exactly once (never silently re-invoked), and a remote non-transport
  `Internal` takes the non-transport path (no refresh).
- Existing crate tests stay green (recorded before/after counts).

## Risk budget

- Acceptable: remote `Unavailable` (if the bridge ever emits one for a
  non-transport reason) still counts as transport — refresh is bookkeeping
  only and never re-invokes; residual documented in `design.md`.
- Out of bounds: replaying any failed send, changing pool lifecycle, touching
  other crates, requiring the Java bridge.

Affected crates: `camel-component-cxf`. bd: rc-esji8.
