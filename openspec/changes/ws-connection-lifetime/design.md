# Design: ws-connection-lifetime

## Probe findings (current code, HEAD `2398cfb9d`)

- **Upgrade → registry path** (`crates/components/camel-ws/src/lib.rs`).
  `dispatch_handler` (1061-1285) snapshots the binding (`path_configs`,
  `registries`, `path_policies`, dispatch sender) under the dispatch read
  guard; authenticates via `kernel_authenticate` (1152) and evaluates the
  plan policy for `Authorized` against an admission Exchange (1167-1215).
  `ws_handler` (1288-1585) verifies the binding (`same_channel`, 1310-1317)
  and inserts an `mpsc::Sender<WsMessage>` keyed by a fresh UUID into the
  path's `WsConnectionRegistry` (1314). Registration checks only dispatch
  sender identity, so it cannot detect an in-place policy replacement.
  The admission carrier (`Option<AuthenticatedPrincipal>`) is available in
  `ws_handler`; `principal().claims` may carry `exp`.
- **Sender path.** `WsConnectionRegistry` (872-944) maps key → sender;
  `snapshot_senders` feeds `CamelWsSendToAll`/default broadcast
  (producer `WsProducer::call`, 2301-2313). A handler exit removes its
  registry entry (1570-1572) then drops `out_tx` so the writer drains and
  exits. The writer awaits `sink.send(msg)` inline (1326-1338); `out_tx` is
  a bounded channel (capacity 32) shared by data and control messages.
  `WsConsumer::stop` broadcasts Close 1001 and removes path entries
  (2125-2145).
- **Path-policy storage and reload.** `WsAppState.path_policies`
  (`Arc<DashMap<String, SecurityContext>>`, 848-870) is written only by
  `finish_start` (1880-1892) and removed by `stop` (2140-2145). The
  production file watcher maps any source-hash change to
  `ReloadAction::Restart` (`camel-core/src/hot_reload/application/reload.rs:87-129`);
  `apply_restart` stops (consumer stop → 1001 + map removal), removes,
  re-adds and starts the route (`reload_actions.rs:588+`). The atomic
  `apply_swap` path never updates `path_policies`. There is no notification
  on `path_policies` writes, so the component observes the map directly on
  a bounded per-connection tick. **Scope of the swap fix:** in-place
  publication to `path_policies` for a live binding; ordinary route file
  reload keeps its stop/start 1001 teardown.
- **Config surface.** Component TOML `WsConfig` fields are `Option<u64>`
  `..._ms`; URI parameters are `#[uri_param(name = "...Ms")]` on
  `WsUriConfig`, parsed manually in `WsEndpointConfig::from_uri` and
  overridden by `WsConfig::build_endpoint_config`. `uri_options_count_parity`
  asserts 14 options today. `WsPathConfig` and `WsAppState` are public
  structs constructed as literals by `crates/camel-test/tests/ws_security_test.rs`
  and ws tests, so their field sets MUST NOT change. A path with a dispatch
  entry and no `path_policies` entry is the existing Public pass-through
  (`camel-test` `test_ws_unprotected_path_skips_auth`).
- **Effective audience binding.** `camel_auth::kernel_authenticate`
  (`crates/services/camel-auth/src/kernel.rs:90-98`) resolves the audience
  binding as `plan.audience_binding.or(provider_entry.audience_binding)`: a
  `Some(empty)` plan binding suppresses the provider fallback, `None`
  inherits it. Comparing raw plan fields can therefore miss a tightening.
  `SecurityContext.providers` is an `Arc<ProviderRegistry>` whose
  `register(&self, ..)` replaces a named `Arc<ProviderEntry>` in place
  (`camel-auth/src/registry.rs:60-109`), and a republished context may
  carry a different registry under identical plan fields; neither change
  alters the plan fingerprint.

## Approach

1. **Lifetime.** Add `maxConnectionLifetimeMs` (URI, default `0` =
   unlimited) and `max_connection_lifetime_ms` (component TOML) mapping to
   `WsEndpointConfig.max_connection_lifetime: Duration`. Store the resolved
   lifetime on a private `WsConnectionRegistry` field (set in
   `finish_start`; default zero) so no public struct layout changes.
   Compute `lifetime_deadline` at admission with checked/saturating
   arithmetic only:
   - `exp` is read only when `claims["exp"]` is a non-negative JSON integer
     (Unix seconds), matching camel-auth's authn-cache reading. A
     non-integer/negative `exp` contributes no token deadline.
   - `let Some(exp_wall) = UNIX_EPOCH.checked_add(Duration::from_secs(exp))
     else { no token bound }`; `let wall_now = wall_now();
     let remaining = exp_wall.duration_since(wall_now)
     .unwrap_or(Duration::ZERO);` (preserves subsecond precision; an
     already-past `exp` saturates to zero); `Instant::now()
     .checked_add(remaining)` — `None` omits the bound. The configured
     lifetime uses `Instant::now().checked_add(lifetime)` with `None`
     omitting that bound. No arithmetic can panic.
   - Effective deadline = earlier of the token deadline and the configured
     lifetime when each is present.
   **Already-expired admission never registers:** compute the deadline
   before the registry insert; when `deadline <= now`, skip insertion, send
   Close 1008 via the writer control path, and return.
2. **Liveness-aware read loop.** The deadline and policy checks MUST stay
   live while waiting on `stream.next()`, while an inbound
   `env_tx.send(envelope)` is pending on a full route channel, and while an
   async policy re-evaluation is in flight. One `tokio::select!` state
   machine polls `stream.next`, the policy tick, a pending route send, and
   the lifetime deadline (deadline wins); a frame dropped on deadline
   releases its in-flight claim.
3. **Managed vs legacy paths and the publication protocol.**
   - `policy_managed` is a private `AtomicBool` on `WsConnectionRegistry`
     (no public layout change). `finish_start` sets it to
     `self.security_ctx.is_some()` under the dispatch write guard before
     publication. `WsAppState::publish_path_policy` sets it to `true` under
     the same write guard before writing the plan, so the first supported
     publication converts a legacy binding to managed. Only a later
     `finish_start` without a security context clears it (and that start
     removes the plan). A **managed** binding whose `path_policies` entry
     disappeared is distinct from a legacy unplanned endpoint (never
     managed): legacy absent stays Public pass-through; a managed path with
     an absent plan fails closed for NEW admissions (no upgrade, no
     registration; 403 mapped through `ws_upgrade_auth_error`), while
     established sockets follow the absent-entry rule below.
   - Supported in-place policy publication is
     `pub async fn publish_path_policy(&self, path: &str, ctx:
     SecurityContext) -> bool` on `WsAppState`. Under
     `WsAppState.dispatch.write().await` it returns `false` and writes
     nothing when the path has no dispatch entry or no registry; otherwise
     it marks the registry managed, inserts the plan, and returns `true`.
     `dispatch_handler` snapshots the binding, the plan fingerprint, and the
     authentication snapshot (§5) under the read guard; `ws_handler`
     compares the current plan fingerprint AND the current authentication
     snapshot against the admission snapshot AND inserts the connection key
     into the registry while holding the same dispatch read guard. Because
     publication takes the write guard, comparison and insertion are atomic
     relative to every supported publication; a mismatch refuses
     registration (no insert, close 1008). Direct unguarded map writes and
     provider registry mutation are unsupported for atomicity and are
     observed by the tick.
4. **Bounded close path with one linearizable cutoff.** Each connection
   carries a private `CloseGate` (a `std::sync::Mutex<GateState { closed,
   write_in_flight }>`) plus a capacity-1 control signal channel. The
   registry entry holds this gate/close handle; `close_connection(key,
   signal)` removes the registry key immediately and takes the gate:
   - **close decision** linearizes at the gate mutex when `closed` is set
     true (shared by expiry and revocation). The writer MUST acquire the
     gate and see `closed == false` before starting ANY application
     `sink.send`; it sets `write_in_flight = true` there. Therefore no
     application write starts after the decision (a queued `out_rx` message
     is dropped unseen).
   - if `write_in_flight` was true at the decision, the writer abandons the
     in-flight send and drops the sink (disconnect; no close frame
     interleaved mid-frame);
   - if false, the writer attempts `Close(1008, reason)` on the idle sink
     within `WS_CONTROL_CLOSE_DEADLINE` (1 s); timeout/error drops the sink
     (disconnect);
   - the writer is extracted as a generic helper over `Sink<WsMessage>`
     (unit-testable with a gated sink).
   **Contract:** after the close decision the server initiates NO new
   application write (registry key removed, queued pushes dropped, gate
   closed); bytes already handed to TCP before the decision may still be
   read by the peer. Registry removal is at the decision; the socket
   teardown adds at most the 1 s close deadline. Existing stop (1001),
   idle (1000), and 1009 paths keep their behavior.
5. **Policy re-evaluation on in-place publication.** Keep two distinct
   states per connection:
   - **admitted authentication snapshot** (immutable, protected admissions
     only): the admission plan's `provider_ref`, the `Arc<ProviderEntry>`
     it resolved to in the admission context's `ProviderRegistry` (resolved
     under the dispatch read guard BEFORE authentication, retained, compared
     with `Arc::ptr_eq` — the retained strong reference rules out address
     reuse), and the **effective** audience binding (plan binding when
     `Some`, else that entry's binding). Effective bindings compare as
     order- and duplicate-insensitive normalized sets; `None`/empty-provider
     binding is the empty set, while `Some(empty)` suppresses fallback
     exactly as the kernel does. `provider_ref` compares exactly. A
     different entry instance is never equivalent, even with equal content.
     Plus whether a carrier exists. NEVER overwritten by later
     Public/absent observations.
   - **last observed fingerprint** (updated each tick): plan presence,
     access-mode tag, the `Authorized` policy `Arc` itself (retained and
     compared with `Arc::ptr_eq` — never a bare address), `provider_ref`,
     `credential_sources`, raw `audience_binding`.
   Registration (§3) requires the current fingerprint to equal the
   admission fingerprint AND the current authentication snapshot to be
   equivalent to the admitted one. Provider registry mutation does not take
   the dispatch guard; a change racing registration is caught by the first
   tick (≤ 1 s). Accepted residual: an entry replaced and then restored to
   the identical `Arc` within one authentication is not detected (the
   restored entry is the operator's current provider).
   Every `WS_POLICY_RECHECK_INTERVAL` (1 s) the connection clones the
   current `path_policies` entry:
   - absent entry, absent plan, or `Public` plan → keep the socket, update
     only the last-observed fingerprint (admitted snapshot unchanged; stop
     owns teardown for the absent case);
   - protected plan (`Authenticated`/`Authorized`), checked on EVERY tick
     whether or not the fingerprint changed: no carrier, no providers, an
     unresolvable `provider_ref`, or a current authentication snapshot
     (current plan `provider_ref`, the entry it resolves to now, effective
     binding) not equivalent to the admitted snapshot → close 1008.
     Protected → absent/Public → identical Protected thus keeps a
     still-valid carrier;
   - protected plan with an equivalent snapshot and a fingerprint that
     differs from the last observed one: run `enforce_dispatch` plus, for
     `Authorized`, the plan policy `evaluate` against an empty admission
     Exchange (`CamelWsPath` + `CamelWsRemoteAddress`, stored carrier
     installed) within an evaluation **episode**: the episode starts when
     the first differing fingerprint is observed and carries one 2 s
     deadline. A snapshot supersession detected on a tick aborts the
     in-flight evaluation and starts the latest snapshot with the episode's
     remaining budget; repeated replacements share that budget and cannot
     extend it. Timeout, episode exhaustion, evaluation error, `Denied`, or
     any non-`Granted` decision closes 1008. A result is applied only when
     the current plan fingerprint still equals the evaluated snapshot AND
     the current authentication snapshot is still equivalent to the
     admitted one; a stale result is discarded (a stale grant never keeps
     the socket open) and the latest snapshot is evaluated under the
     remaining budget (a non-equivalent authentication snapshot closes
     1008 immediately). `Granted` under the current snapshot keeps the
     socket and updates the last-observed fingerprint.
   Closure **decision** (registry removal + gate close) occurs within at
   most one tick (1 s) plus the 2 s episode budget; socket teardown adds at
   most the 1 s close deadline. A revocation close increments `e:ws:authz`
   and warns without claims. An equivalent replacement plan with the same
   provider entry grants and is not disturbed.
6. **Per-frame denial.** Unchanged: `SecurityPolicyLayer` denies the
   offending Exchange; the ws loop does not close the socket. Documented as
   accepted in CONTEXT/README/auth docs.
7. **gRPC audit (read-only).** Server-streaming
   (`GrpcServerStreamingHandler`, `camel-component-grpc/src/server.rs:685-701`)
   authenticates via `authenticate_request` (`server.rs:501-530`,
   `kernel_authenticate`); `process_server_streaming_request`
   (`consumer.rs:1034-1125`) installs the carrier + `enforce_dispatch`
   (`apply_to`, `consumer.rs:44-62`) and sends the Exchange through the
   route pipeline, which carries `SecurityPolicyLayer`
   (`route_compiler_ext.rs:280-330`); a pipeline denial reaches the
   observer (`consumer.rs:1110-1120`). Unary/client/bidi use the same
   per-Exchange policy path (`consumer.rs:986,1172,1211,1330`). **No
   authn-without-policy admission gap.** Residual master follow-up
   recommendation: long-lived streaming responses are not re-checked
   against token `exp` after admission (no deadline on the observer stream),
   analogous to the WS lifetime residual, not a bypass.

## Affected crates

- `camel-component-ws`: `src/config.rs` (option + parsing/metadata),
  `src/lib.rs` (registry close gate + lifetime + managed flag, liveness-aware
  loop, generic bounded writer helper, admitted-binding/fingerprint
  re-evaluation, `publish_path_policy`, helpers, unit tests),
  `tests/ws_connection_lifetime_test.rs` (new), `CONTEXT.md`, `README.md`.
- Docs: `docs/src/services/auth.md` (ws paragraph) — `docs/src/components/ws.md`
  does not exist in the repo; README is the component reference page.
- Change dir: proposal/design/specs/tasks, `.bless.json`, `.review.json`.

## Architecture boundaries

Stays inside the component transport boundary: no `camel-api`/`camel-auth`/
`camel-core` contract changes, no new public struct fields, no new
dependency. Policy evaluation still uses `camel_api::SecurityPolicy` and
`camel_auth::enforce_dispatch`; `enforce_dispatch` semantics unchanged.

## Alternatives considered

- Change `WsPathConfig`/`WsAppState` field sets: rejected — external tests
  construct these structs as literals and are outside the allowed scope.
- Event-driven policy notification via a new core hook: rejected — core is
  out of scope and production reload already republishes via `finish_start`;
  the bounded tick observes direct map publication and is deterministic
  under paused time.
- Closing 1008 through the existing data queue: rejected — it would queue
  behind application pushes and could be dropped on a full queue.
- Overwriting the admission binding on an observed Public/absent snapshot:
  rejected — a temporary Public/absent plan would falsely revoke a valid
  carrier when the same protected plan returns.
- Comparing raw audience binding fields: rejected — misses the kernel's
  provider fallback (`Some(empty)` suppresses it, `None` inherits it).
- Checking the authentication binding only when the plan fingerprint
  changes: rejected — provider entries change without touching plan fields
  (republished registry or in-place `register`); the snapshot is checked on
  every protected tick, at registration, and before committing a result.
- Content-comparing provider entries: rejected — `TokenAuthenticator` is
  opaque; entry identity (`Arc::ptr_eq` on a retained `Arc`) is the only
  sound equivalence, and an equal-content rebuild fails closed.
- Per-replacement fresh evaluation deadlines: rejected — repeated swaps
  would extend revocation without bound; one episode budget bounds it.
- Closing unconditionally on any plan change: rejected — an equivalent plan
  must not disturb connections; re-evaluation keeps them.
- Closing on per-frame denial: rejected by the ruling (accepted residual).

## Testing

New integration file `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs`
reuses the real-consumer + bound-listener harness (`start_with_listener`,
`ServerRegistry::new`) and the manual `WsAppState` harness for direct
dispatch-channel control. Deterministic observation uses explicit readiness
barriers, never scheduling assumptions:
- pause only after readiness; advance with `tokio::time::advance` and assert
  the 1 s observation bound on both sides of the tick;
- pending route dispatch: `#[tokio::test]` (current_thread) with a full
  capacity-1 dispatch channel (assert `capacity()==0` from a cloned sender),
  send a frame, and observe the `InFlightGauge` increment after a
  `yield_now`; because the claim is attached synchronously in the same poll
  as the following `env_tx.send(...).await` and the channel stays full, the
  handler is parked on that send;
- pending evaluator: policy signals entry on an unbounded channel and parks
  on a Semaphore gate; gate release proves supersession/timeout paths;
- writer: unit test against a gated `Sink` double (loopback non-reading peer
  is not proof the sink is pending) asserting the no-write-after-decision
  cutoff, idle-1008, and in-flight-write disconnect.
No bare sleeps or free-port helpers.

Tests:
- `ws_exp_deadline_closes_1008_and_removes_registry`
- `ws_max_connection_lifetime_closes_1008_before_exp`
- `ws_no_deadline_keeps_connection_open` (broadcast still delivered)
- `ws_already_expired_admission_not_registered_and_closes_1008`
- `ws_exp_deadline_fires_while_route_channel_blocked` (barrier above)
- `ws_managed_path_missing_plan_rejects_new_admission` (managed flag +
  absent entry → 403, legacy unplanned still passes through)
- `ws_policy_swap_to_stricter_role_closes_1008`
- `ws_policy_swap_public_to_protected_closes_1008`
- `ws_protected_absent_protected_keeps_connection_open`
- `ws_policy_swap_during_pending_eval_uses_latest_plan` (entry barrier;
  stale grant discarded; supersession shares episode budget)
- `ws_policy_eval_timeout_closes_1008` (stuck evaluator; paused time past
  2 s episode)
- `ws_policy_binding_change_closes_1008` (provider or effective audience;
  reordered audience set is equivalent)
- `ws_effective_audience_binding_tightening_closes_1008` (plan `Some(empty)`
  suppresses provider fallback; swap to `None` inherits a non-empty provider
  binding → closes)
- `ws_provider_only_change_identical_plan_closes_1008` (identical plan
  fields republished via `publish_path_policy` with a different
  `ProviderRegistry` whose same-named entry has a tighter audience binding
  → closes; second case: `register` replaces the entry on the SAME registry
  `Arc` with no publication → closes within one tick)
- `ws_provider_change_during_auth_refuses_registration` (evaluator/
  authenticator entry barrier; entry replaced via `register` before
  registration → not inserted, closes 1008)
- `ws_legacy_path_publication_marks_managed` (legacy binding →
  `publish_path_policy` with a protected plan → entry removed directly →
  new upgrade 403; `publish_path_policy` on an unbound path returns `false`
  and writes nothing)
- `ws_policy_admission_snapshot_mismatch_refuses_registration` (publication
  under the dispatch write guard during authentication; registration
  comparison+insert under read guard refuses; no registry insert, close
  1008)
- `ws_equivalent_policy_swap_keeps_connection_open` (push still delivered)
- `ws_absent_policy_entry_does_not_close`
- `ws_per_frame_denial_keeps_socket_open` (evaluates the plan policy on the
  actual routed frame Exchange with `read_carrier`, observes `Denied`, then
  asserts socket registered and receives broadcast)
- Unit tests: gated-sink writer — idle sink receives 1008 within bound;
  in-flight write aborted → sink dropped (disconnect) with no interleaved
  close; queued data dropped after the gate closes; a write started after
  the gate closed never reaches the sink.
- Config unit tests: URI/TOML parsing, metadata count 15, non-integer and
  overflowing `exp` handling (no panic, bound omitted/saturated).
