# Proposal: camel-ws-paused-step-io

## Why

bd **rc-4uxhl** (discovered in the mission 795 audit of
`crates/components/camel-ws/src/client_consumer_tests.rs`, fix `ddd5a4e0a`):
the C1/C2 connect-timeout race under paused time was fixed by late
`tokio::time::pause()` + `resume()` around gated reconnect handshakes, but the
C3 class remains: **step-phase loopback frame I/O still settles under
paused-time auto-advance**. After the late `pause()`, server→client frame
deliveries over the real loopback socket are awaited via the paused-clock
`step()` helper, which advances virtual time to the next timer instead of
waiting for real I/O readiness. On a slow runner the real write/read can land
after virtual time crossed an assertion window (3s idle mark, heartbeat
marks), so count/delivery assertions fail — a different failure shape than
795's connect timeout (e.g. macOS CI Weekly). The file's own `step()` doc
comment states it is NOT an I/O-completion guarantee.

## What Changes

- Test-file-only determinism fix in
  `crates/components/camel-ws/src/client_consumer_tests.rs` (single crate,
  no production code): replace the racy step-based settling at the C3 sites
  with **event-gated handshakes** — a server-side write-completion ack
  (`RecordingServer::deliver`) awaited in real time around
  `tokio::time::resume()`, plus a real-clock consumption drain before
  `pause()` where client consumption is the anchor-reset event.
- Add an acked polite-Close variant to `SilentServer` (same gate class).
- Affected tests (located by name; 795 shifted the line numbers):
  `idle_fires_at_mark_despite_own_pings`,
  `control_frames_reset_idle_no_reconnect_no_exchanges`,
  `idle_window_pauses_during_pending_delivery`,
  `idle_expiry_logs_warn_with_interval_and_redacted_url`,
  `pending_delivery_skips_heartbeat_tick`, and the audited neighbour
  `heartbeat_sends_ping_at_interval_and_keeps_reading`.
- **Unchanged:** every test name, every existing assertion, the 795
  late-pause/resume shapes, production code, spec canon (`skip_specs: true`).

## Acceptance criteria

- All C3 sites use event-gated settling: the gate is a client-consumption
  event on the real clock wherever the assertion basis is consumption
  (rows 1, 3-f3, 4, 6), and a server write-completion ack (NARROWED
  residual: kernel loopback handoff, stated in design.md) where no
  client-side event is observable (rows 2, 3-f1/f2, 5). No step/sleep at
  any audited site relies on virtual auto-advance to complete loopback
  frame I/O.
- `cargo test -p camel-component-ws --lib` passes with the same test count
  as baseline (201) — zero renames, zero removals, zero new `#[ignore]`.
- Touched tests survive 20x loop stress with zero failures.
- `cargo test -p camel-component-ws` (lane row), `cargo build --workspace`,
  `cargo test --workspace --lib`, hexagonal boundary test, clippy
  `-D warnings`, fmt, and `bash scripts/gates-local.sh` all pass.

## Risk budget

- Acceptable: test-file-internal helper additions (`oneshot` acks — pattern
  already used in-file), swapping affected sites to the existing
  `spawn_recording_server_nodelay` variant, inserting resume/pause windows
  around real-clock gate awaits.
- Out of bounds: production-code edits, assertion/name changes, spec canon
  deltas, edits outside the single test file (+ openspec change dir).
