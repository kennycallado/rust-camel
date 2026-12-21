## ADDED Requirements

### Requirement: Failed reseed clears the retained schema cache

If re-seeding the retained schema sets fails at any registration, `XsdBridgeBackend` SHALL clear
the entire `schemas` cache — the failed set and every acknowledged prefix entry — before
returning the exact original error unchanged (variant, message, source, and retryability). Both
the launch/restart path and the detached `on_reconnect` path SHALL share that clear, SHALL emit
the existing error log once per failed reseed, and SHALL emit the existing
`e:validator:reconnect-reseed` error metric once when observability is configured. Only the
launch path (`launch_and_seed`) SHALL stop the failed replacement process, set
`BridgeState::Degraded`, leave the channel unpublished, and leave the generation unchanged. The
detached `on_reconnect` path SHALL perform none of those lifecycle actions and SHALL create no
new generation. The refusal memo SHALL remain intact across a failed launch/publication.
Recovery from a failed launch SHALL publish an empty schema cache and register schemas on
demand before validation. A detached failure SHALL discard the failed snapshot but MAY accept
fresh registrations in the still-published generation; those newly acknowledged entries MAY
replay on a later restart. Successful reseed behavior SHALL remain unchanged.

#### Scenario: Partial reseed failure clears acknowledged prefix and failed set

- **GIVEN** two retained schema sets and a reseed where the first registration is acknowledged
  and the second fails, with observability configured
- **WHEN** `reseed_with_channel` returns the failure
- **THEN** the cache is empty — neither the acknowledged first set nor the failing set remains —
  the returned error keeps its original variant, source, and retryability, the error log is
  emitted once, and the reconnect-reseed metric is incremented once

#### Scenario: Detached reconnect failure clears without lifecycle actions

- **GIVEN** a published generation and a detached `on_reconnect` reseed that fails after a
  partial acknowledgement
- **WHEN** the spawned reseed task returns the error
- **THEN** the cache is cleared, the error log is emitted once, the metric is incremented once
  when observability is configured, the published channel and `Ready` state remain unchanged,
  and no process stop, `Degraded` transition, or generation bump occurs

#### Scenario: Launch failure keeps existing state and error effects

- **GIVEN** a restart or startup whose reseed fails after at least one acknowledgement
- **WHEN** `launch_and_seed` handles the reseed error
- **THEN** the original error is returned, the error log is emitted once, the reconnect-reseed
  metric is incremented once when observability is configured, the bridge state is `Degraded`,
  the failed process is stopped, the generation is unchanged, and no channel is published

#### Scenario: Failed launch recovery starts empty and registers on demand

- **GIVEN** a failed launch reseed has cleared the cache and the next `ensure_bridge_ready`
  publishes a new generation
- **WHEN** the new generation starts
- **THEN** no failed-snapshot sets are replayed, registering a schema sends one registration RPC
  with the complete retained schema set, and validation succeeds only after that on-demand
  registration

#### Scenario: Successful reseed and refusal memo are unchanged

- **GIVEN** a reseed where every retained set is acknowledged, or a memoized deterministic
  refusal under the current generation
- **WHEN** the reseed executes or succeeds
- **THEN** successful reseed behavior is unchanged and the refusal memo remains intact until the
  next successful generation publication clears it

## MODIFIED Requirements

### Requirement: Schema cache key includes child digests and replay re-registers the set

The schema-set cache key SHALL be derived from the root systemId, the sorted
virtual keys, each entry's bytes/child digest, and the alias map. A changed
child SHALL yield a new key. While schema sets remain retained, after a bridge
reconnect/restart the component SHALL re-register the full retained schema set.
After a failed reseed clears the retained cache, the failed snapshot SHALL
NOT remain eligible for replay. Each evicted schema set SHALL instead be
registered on demand with its complete set, including every child virtual
path, before validation uses it. Fresh registrations acknowledged after a
detached reseed failure MAY replay on a later restart.

#### Scenario: Changed child yields a new cache key

- **GIVEN** a registered schema set
- **WHEN** a child schema's bytes change
- **THEN** the computed key differs and validation uses the new set

#### Scenario: Restart replay re-registers the whole set

- **GIVEN** a retained schema set with child schemas
- **WHEN** the bridge restarts and the reconnect handler replays registrations
- **THEN** every virtual path in the set is re-registered, including children

#### Scenario: Process death recovery registers the full set on demand

- **GIVEN** a failed launch reseed has cleared the retained cache and a later generation becomes ready
- **WHEN** validation first needs a schema set containing children
- **THEN** registration sends the complete set including every child virtual path before
  validation, with no failed-snapshot replay

### Requirement: Deterministic bridge refusals are memoized per generation and bounded

The bridge backend SHALL memoize a deterministic schema refusal — a
registration response error of kind `COMPILATION_FAILED` mapped to
`ValidatorError::CompilationFailed` — in a negative cache keyed by the
stable schema-set identity (cache key) and the bridge generation, and
SHALL return the memoized typed error for subsequent registrations of the
identical set without hashing, encoding, transmitting or recompiling it.
The backend SHALL NOT memoize transient failures: transport and I/O
errors, timeouts, channel or generation loss, and response errors of any
other kind SHALL be retried on the next registration attempt. The
negative cache SHALL be cleared on successful generation publication
(including restart or first start), and SHALL remain intact while a
replacement fails before publication, and a refusal response belonging to
a retired generation SHALL NOT enter it. The negative cache SHALL share
the `schema_cache_max_entries` budget with the success cache under a
documented combined eviction policy, and success-cache insertion and
successful-reseed semantics SHALL remain unchanged; a failed reseed SHALL
clear the retained success cache as specified by the failed-reseed
requirement.

<!-- openspec-scenario-ops
renamed: Restart clears the negative cache -> Successful generation publication clears the negative cache
-->

#### Scenario: First refusal costs one RPC, repeats cost none

- **GIVEN** a schema set that the bridge deterministically refuses with kind
  `COMPILATION_FAILED`
- **WHEN** the set is registered once and then registered N more times
  against the same bridge generation
- **THEN** the first registration performs exactly one register RPC and
  every subsequent registration performs zero register RPCs while
  returning the same typed `CompilationFailed` error

#### Scenario: Transient transport failure is not memoized

- **GIVEN** a register RPC that fails with a transport error
- **WHEN** the registration is attempted again after the failure
- **THEN** the backend performs the register RPC again instead of
  returning a memoized error

#### Scenario: Non-refusal response error is not memoized

- **GIVEN** a register RPC that returns a response error of a kind other
  than `COMPILATION_FAILED` (for example `INTERNAL`)
- **WHEN** the same set is registered again after the failed attempt
- **THEN** the backend performs the register RPC again instead of
  returning a memoized error

#### Scenario: Successful generation publication clears the negative cache

- **GIVEN** a deterministic refusal memoized under generation G
- **WHEN** the bridge restarts and a new generation G+1 is successfully published
- **THEN** the next registration of the same set performs the register
  RPC again against the new generation

#### Scenario: Failed replacement preserves the negative cache

- **GIVEN** a deterministic refusal memoized under the published generation G
- **WHEN** a replacement launch fails before successful generation publication
- **THEN** direct inspection of the refusal memo finds the same typed refusal under G;
  after explicitly publishing G+1, the memo is empty and the next registration sends one RPC

#### Scenario: Stale-generation refusal is not memoized

- **GIVEN** a register RPC whose refusal response arrives after the
  bridge generation has advanced past the generation the request was
  sent on
- **WHEN** the same set is registered against the current generation
- **THEN** the backend performs the register RPC again because the stale
  refusal was not memoized

#### Scenario: Combined cache respects the configured bound

- **GIVEN** `schema_cache_max_entries` is set to N and the combined
  success and refusal cache holds N entries
- **WHEN** a new deterministic refusal is memoized
- **THEN** the refusal cache is cleared under the documented combined
  full-clear policy before the new entry is inserted, so the combined
  size stays within the bound and previously memoized refusals are
  re-attempted on their next registration

#### Scenario: Different schema identities do not collide

- **GIVEN** a deterministic refusal memoized for one schema-set identity
- **WHEN** a different schema set (different cache key) is registered
- **THEN** the new set is registered over the wire normally and the
  memoized refusal of the first set does not affect it
