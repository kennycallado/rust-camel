# Design: cxf-typed-transport-errors

## Probe: typed evidence inventory (tonic 0.14.9, verified from registry source)

Read `producer.rs`, `consumer.rs`, `error.rs`, `pool.rs`, `proto/cxf_bridge.proto`,
and the tonic 0.14.9 registry source. Findings:

1. **Remote statuses carry no source chain.** A status decoded from gRPC
   response trailers (`Status::from_header_map` → client path) is constructed
   from wire fields only. A remote `INTERNAL` — including one whose message
   text happens to say "connection" (the bridge relaying a downstream CXF
   connect refusal) — has `Error::source() == None`.
2. **Client-side transport failures preserve the source chain**
   (`Status::try_from_error` sets `status.0.source`; status.rs:398-401):
   - connect failures: `ConnectError` downcast → `Code::Unavailable` with
     source (status.rs:678);
   - h2 protocol breaks (peer reset with protocol reasons, PROTOCOL_ERROR/
     INTERNAL_ERROR/…): `Code::Internal` + source, message
     `"h2 protocol error: …"` (`code_from_h2`);
   - unmatched `from_error` fallback → `Code::Unknown` + source.
   `impl Error for Status` exposes `source()` (status.rs:794). Note (spec-
   bless round 2): hyper may discard an h2 reset reason entirely — a
   `RST_STREAM(NO_ERROR)` termination becomes a clean end-of-stream, and the
   missing `grpc-status` trailer is then synthesized locally as `Unknown`
   (status.rs:837-855, see caveat 5b).
3. **The current defect.** `producer.rs` `is_transport_error` (:34-46)
   classifies `Internal` as transport by lowercased message substring. The
   call site (:349-364) refreshes/restarts the slot for transport-classified
   failures and returns the error without replay (correct, and required by
   canon `cxf-oneway` "Lost bridge response does not replay a send"). The
   text heuristic is the only defect: `Internal` + transport-y text triggers
   pool bookkeeping as if transport evidence existed.
   **Java-side grounding (source in-repo, `bridges/cxf/`):**
   `CxfBridgeService.invoke` maps every downstream failure through its
   catch-all (`CxfBridgeService.java:286-312`): the cause chain is unwrapped
   to the root and surfaced as `Status.INTERNAL.withDescription(<root
   class>: <root message>)`. Downstream connect refusals and TLS handshake
   failures therefore arrive as REMOTE `Internal` statuses whose text
   contains `ConnectException`/`SSLHandshakeException` wording — exactly the
   text the old heuristic trusted, and exactly what the typed classifier
   must NOT trust. (The `withCause(e)` Java-side cause does not travel the
   gRPC wire: only code+description arrive in Rust.)
4. **The consumer shares the defect class.** `consumer.rs:188-191`
   `is_bridge_transport_error(&CamelError)` string-matches the rendered
   error (which embeds the remote status Display) to decide whether the
   consecutive-failure counter drives a channel refresh (:344, :480). It has
   the `Status` in hand before wrapping, so the same typed classifier applies
   at both call sites.
5. **Caveats that bound the classifier's meaning (spec-bless round 1):**
   a. A source-less `Internal` does NOT prove a remote origin: tonic can
      synthesize `Internal` locally without a source (e.g.
      `"Missing response message."`, tonic `client/grpc.rs:277`). The
      correct reading: source-less `Internal` is INSUFFICIENT recovery
      evidence — treated as non-transport, whatever the text says.
   b. tonic maps a missing `grpc-status` trailer (stream truncated by a
      dead proxy/bridge) to a locally synthesized
      `Unknown("protocol error: missing grpc-status trailer …")`
      (status.rs:837-855) — a truncation signal that is classified
      non-transport here, INTENTIONALLY: it triggers no slot recovery.
      Residual: a truncated stream does not refresh the slot; the health
      monitor independently detects dead bridges, and replay never happens
      for ANY classification (see semantics below).
6. **The Java bridge status surface is grounded in-repo** (`bridges/cxf/`):
   remote statuses arrive WITHOUT source; its downstream connect/TLS
   failures are remote `Internal` text (probe item 3). The classifier treats
   wire text as untrusted by construction — no Java change required.

## Chosen classifier (recovery evidence — never replay evidence)

Shared `pub(crate) fn is_transport_status(status: &tonic::Status) -> bool`
(new home: `error.rs`, beside the typed `CxfError::Transport` constructor).
It is sufficient evidence **for slot recovery only**; it is never evidence
for replay:

- `Unavailable` → transport (gRPC transport-availability code; local connect
  failures land here; covers real TLS/connect failures),
- `Internal` AND `Error::source(&status).is_some()` → transport (local stack
  failure: h2 protocol break),
- everything else — including `Internal` without a source chain (wire
  statuses AND tonic-local synthesized ones) and `Unknown` (including the
  locally synthesized truncation signal) — → NOT transport. No message
  reading, no `to_lowercase`, no substring matching.

Producer: `is_transport_error` is replaced by the shared function; the
transport arm returns
`CamelError::ProcessorErrorWithSource(msg, Arc::new(OpaqueErrorSource::new(Arc::new(CxfError::Transport { … }))))`.
The `OpaqueErrorSource` wrapper is REQUIRED (camel-api/src/error.rs:230,
rationale at :818-830): a bare `Arc<CxfError>` node would forward `source()`
through std's `Error for Arc<T>` impl and SKIP the concrete `CxfError` node
entirely. With the wrapper the probed chain (pinned thiserror) is: hop 1 =
the outer `Arc<OpaqueErrorSource>` node (thiserror hands out the `Arc`
field itself), hop 2 = `CxfError::Transport` — `OpaqueErrorSource::source()`
returns the pointee DIRECTLY, so `downcast_ref::<CxfError>()` succeeds at
hop 2, hop 3 = the original `tonic::Status` as the `CxfError`'s own direct
source (`downcast_ref::<tonic::Status>()`). The `endpoint` field is
`redact_url(...)`-redacted. Non-transport failures keep the existing plain
`ProcessorError` shape (structurally never touches the refresh path).

Consumer: `is_bridge_transport_error(&CamelError)` is deleted; both call
sites classify the `tonic::Status` directly with the shared function and
advance/reset the counter through a small pure counter-decision function
(unit-tested exhaustively); the local `CamelError` render bindings that
existed only to feed the text matcher are deleted (the logs print the
status directly).

## Recovery observation seam (spec-bless rounds 2-3 fix)

Recovery REQUESTS are made directly observable in-crate, recorded from the
INVOKE PATH itself (not inferred from the returned error shape):

- `pub(crate) enum RecoveryRequest { None, RefreshSlot, RestartSlot }` and a
  pure `recovery_request(...)` mapping (classification, refresh outcome) →
  request, unit-pinned: non-qualifying failure → `None` (zero recovery
  requests); qualifying failure → `RefreshSlot` (exactly one refresh);
  refresh failure → `RestartSlot` (restart requested only when refresh
  fails).
- The invoke arm computes the request and pushes it into an optional
  crate-private recorder (`Vec<RecoveryRequest>` behind `Arc<Mutex<…>>`)
  BEFORE executing it; production constructors leave the recorder `None`
  (zero overhead); the `from_channel` test harness installs one. Invoke-path
  assertions: non-qualifying failure → recorder sees NO request; qualifying
  failure → exactly one `RefreshSlot`. The refresh-FAILURE branch is NOT
  reachable on the invoke path in-crate — `get_or_create_slot`
  re-creates a missing slot before the arm runs, and `process.connect()`
  failures need a live bridge — so the refresh-then-restart SEQUENCE on the
  live path is CI-owned (docker lane); in-crate the escalation is pinned by
  the pure decision function and the executor unit tests below, and a
  mechanical executor removal from the arm is a compile error (the refresh
  `Result` feeds both the escalation decision and the surfaced error's
  refresh-failure parameter). The executor applying the request is
  unit-tested against the pool: `RestartSlot` with an existing slot →
  `state_rx` becomes `Restarting` (observable transition); `RefreshSlot`
  with `process: None` → Ok, no state change; `RefreshSlot` with a missing
  slot → Err (the escalation input, executor-level test — sound because
  `refresh_slot_channel` looks the key up directly in the slots map).

## Safe retry semantics (normative)

(a) **No failed send is ever automatically re-invoked** — for EVERY
classification, not only transport ones (canon `cxf-oneway`: "Neither
invocation failures nor lost bridge replies SHALL automatically resend a
possibly transmitted invocation"). The invoke path contains exactly one
`client.invoke(request).await` and no retry construct; the attempt-count
proofs below pin this at the mock-receipt level.
(b) **Slot refresh/restart is bookkeeping for FUTURE explicit sends** —
`refresh_slot_channel` (reconnect; on failure escalate to `restart_slot`)
gates strictly on typed evidence, never on text.
(c) **Fail-safe default**: `Unavailable` plus source-carrying `Internal` are
recovery evidence; all wire text is ignored. Residuals (accepted): a remote
`Unavailable` emitted by the bridge for a non-transport reason would refresh
the slot — bookkeeping only, never a re-send; a truncated stream (local
`Unknown`) does not refresh the slot — the health monitor owns dead-bridge
detection.

## Test design (classification and recovery separated)

**Classification (pure, exhaustive):**
- Unavailable → true; `Internal("transport channel closed")` WITHOUT source
  → false (legacy heuristic flipped); `Internal` WITH source (built via
  `Status::try_from_error` around a wrapper whose `source()` is a
  remote-shaped `Internal` — deterministic, no h2 dep) → true;
  `DeadlineExceeded`/`Cancelled`/`InvalidArgument` → false;
  `Status::from_error(io-error)` fallback (Unknown+source) → false.
- Producer typed-error shape: the returned `CamelError` is
  `ProcessorErrorWithSource`; walk the source chain to
  `CxfError::Transport` (hop 2, `downcast_ref::<CxfError>()` — hop 1 is the
  outer `Arc<OpaqueErrorSource>` node) and assert its DIRECT source is the
  original `tonic::Status` (hop 3, `downcast_ref::<tonic::Status>()`);
  endpoint redaction asserted separately (`redact_url` already
  unit-covered; the Transport message carries the redacted endpoint).

**Attempt counting (mock receipts + counting connector — deterministic):**
`ScriptedInvokeOutcome` + `invocation_count` (counts receipts before
responding) is the attempt counter for bridge-reported failures.
Scripted `Unavailable` (the code real client-side TLS/connect failures
surface as) → receipt exactly 1, queued success unconsumed. Two scripted
downstream failures mirroring `CxfBridgeService.java:286-312` (catch-all →
`INTERNAL` with root class+message): `Internal("java.net.ConnectException:
Connection refused")` and `Internal("javax.net.ssl.SSLHandshakeException:
...")` — both carry transport-y text AND are the statuses the bridge
actually emits for downstream connect/TLS failure (bd AC explicit) —
receipt exactly 1 each, queued success unconsumed, NON-transport shape
(text never trusted). `DeadlineExceeded` → receipt exactly 1.
Client-side fixture: `Endpoint::connect_with_connector_lazy` with a
counting failing connector (`tower::Service<Uri>` returning a
deterministic `io::Error` connection-refused, `Arc<AtomicUsize>` call
counter) — exact attempt assertion: the connector is invoked exactly once
for one send (no replay construct), and the failure surfaces through the
typed transport shape with the preserved source chain. TCP accept-counting
and just-released ports are rejected as nondeterministic (connect_lazy
pre-connect + tower `Reconnect` re-dial; ADR-0070).

**Recovery wiring (observation seam, see section above):** pure
`recovery_request` unit tests pin zero/one/one (None for non-qualifying,
one RefreshSlot for qualifying, RestartSlot only on refresh failure);
the invoke path itself records its requests into the harness-installed
recorder (non-qualifying → none; qualifying → one refresh); CONCRETE
negative checks pin executor execution (replacing the RestartSlot arm
with `Ok(())` turns the `Restarting`-transition test red; replacing the
RefreshSlot arm turns the missing-slot `Err` test red). The arm→executor
call on the live invoke path is structurally pinned (the refresh
`Result` feeds both the escalation decision and the surfaced error's
refresh-failure parameter). The live invoke-path refresh-then-restart
sequence is UNVERIFIED by any automated suite today — recorded as
accepted unverified surface, not claimed as CI-covered.

**Consumer:** counter-decision pure function unit tests (Opened → reset;
non-qualifying failure → reset; first qualifying → advance; second
qualifying → refresh action); open AND read failure paths exercised
through the mock — `open_stream_rejections` for the open path (assert the
THIRD open is accepted and its stream is live: the mock records each open
before rejecting it, so the count must reach 3) and read-path error
injection via `Err(status)` through the mock's `consumer_requests_tx`
(exercises the `stream.message()` error arm);
`invalid_argument_on_open_is_terminal`
(tests/consumer_profile_test.rs:143) retained as proof of one open and no
reconnect.

## Affected crates

- `camel-component-cxf` only: `error.rs` (classifier + existing Transport
  variant reused), `producer.rs` (classify + error arm), `consumer.rs`
  (classify at 2 sites), test modules (`producer.rs` tests, `consumer/tests.rs`,
  `tests/producer_unit_test.rs`).

## Architecture boundaries

Component-layer only (component exec). No camel-api/model/core change; the
classifier is crate-private; `CxfError` shape unchanged (Transport variant
already has `source: Option<tonic::Status>`). Hexagonal boundary test stays
green (no new outward deps).

## Spec delta

Two ADDED requirements in two separate delta files (spec-bless round 1 fix):
`specs/cxf-producer-transport/spec.md` ("Producer invoke recovery uses typed
evidence and never replays a failed send") and
`specs/cxf-consumer-dispatch/spec.md` ("Consumer stream-failure recovery
counts typed transport evidence only"). `openspec validate` must pass.

## Risks

- `Internal` + source is currently rare (h2 breaks); classification of
  `Unknown` + source as NOT transport is intentional (matches today's
  non-transport set).
- No behavior change for `Unavailable` (still recovery-classified, still no
  replay).
- Residuals are documented in "Safe retry semantics" (c): remote
  `Unavailable` refreshes (bookkeeping only); truncated-stream `Unknown`
  does not refresh (health monitor owns dead-bridge detection).
