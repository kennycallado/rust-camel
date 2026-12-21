# Proposal: validator-reseed-cache-desync

## Why

`XsdBridgeBackend::reseed_with_channel` replays the retained schema cache after a restart or
reconnect and stops at the first failed registration. `launch_and_seed` then stops the failed
process, publishes no generation, and sets `BridgeState::Degraded`, but it leaves the success
cache (`schemas`) intact.

The cache therefore keeps stale entries: the failing schema set and the already-acknowledged
prefix from a process that has been stopped. Every later launch replays that same snapshot, so a
set that failed once can make every recovery attempt fail at the same point, leaving the bridge
`Degraded` even for unrelated schemas. On the reconnect path, entries from the failed snapshot
can also satisfy a local cache hit while the live process does not actually hold that schema.
Bd: rc-c37d1.

## What Changes

- In the existing error branch of `XsdBridgeBackend::reseed_with_channel`, clear the complete
  `schemas` cache before returning the original error.
- Keep the failure contract unchanged: exact error value and source, retryability
  classification, one existing error log, and one `e:validator:reconnect-reseed` metric increment
  when observability is configured. Both reseed paths share the clear, log, and metric; only the
  launch path sets `BridgeState::Degraded`, stops the failed process, leaves the channel
  unpublished, and leaves the generation unchanged. The detached `on_reconnect` path performs no
  lifecycle actions and creates no new generation.
- Leave the refusal memo unchanged across a failed launch/publication; a failed launch preserves
  it until a subsequent successful generation publication or an existing eviction rule clears it.
  Add no locks, retries, or configuration.
- Recovery from a failed launch uses the existing on-demand path: `compiled.rs` calls `register`
  before `validate`. The next generation after a failed launch starts empty and each schema
  registers when first needed. A detached failure keeps the generation published; fresh
  registrations may enter the cache and replay on a later restart.
- Update `crates/components/camel-validator/CONTEXT.md` with the failed-reseed clear rule.

Out of scope: successful reseed behavior, refusal-cache policy, schema discovery, Java bridge
behavior, wire protocol, public API, and configuration.

## Acceptance criteria

- A reseed that fails after at least one acknowledged registration leaves `schemas` empty,
  removing both the acknowledged prefix and the failing set.
- The surfaced error keeps its exact variant, message, source, and transport retryability.
- One error log per failed reseed and one metric increment when observability is configured.
  Launch path only: `Degraded`, failed process stopped, no published channel, generation
  unchanged. Detached `on_reconnect`: no lifecycle action and no new generation.
- A subsequent `ensure_bridge_ready` reaches `Ready` without replaying the failed set; schemas
  register on demand with their complete set (including children) and are acknowledged before
  validation. Failed launches preserve the refusal memo until successful publication clears it.
- Successful reseed, refusal-cache, restart, and transport-retry tests remain unchanged; only
  failed-reseed retention and recovery expectations change.
- Validator tests, `cargo fmt --check --all`, targeted clippy with `-D warnings`, and
  `openspec validate` pass.

## Risk budget

Acceptable: previously warm schemas pay one on-demand register RPC after a failed reseed. A
concurrent acknowledgement on the reconnect path can also be dropped by the clear; it re-registers
on demand. Out of bounds: changing the refusal memo, adding retry loops, adding locks, changing
the Java bridge, or changing successful reseed behavior.
