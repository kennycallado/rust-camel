# cli-dev-watch Specification

## Purpose
TBD - created by archiving change 476-template-proto-dev-reload. Update Purpose after archive.
## Requirements
### Requirement: Dev-watch target derivation

In `camel run --watch` mode only, the watcher SHALL derive file watch targets
from committed per-route reload-target metadata: every exposed template
closure file, every validator protobuf descriptor source (schema file plus
resolved local imports), and every resolved script source file registered by
route discovery. Publication follows the runtime outcome of the reload pass,
not discovery success: successfully added, restarted, or swapped routes
publish their staged script dependencies, failed or skipped routes retain
their previous script dependencies, and routes removed by a committed reload
have their script dependencies deleted. The watcher SHALL NOT watch arbitrary files or
directories, SHALL NOT create targets for gRPC proto references (a documented
non-goal), and SHALL re-derive targets after every route reload pass and
after every committed template/proto reload. A partially failed route reload
SHALL retain the surviving routes' targets.

#### Scenario: targets limited to declared sources

- **GIVEN** a watched route set with one registered template target whose
  closure has three files and one validator target with a schema and one
  local import
- **WHEN** watch targets are derived
- **THEN** exactly the three closure files, the validator schema, and its
  local import form the tracked dispatch set — changes to any other path
  never dispatch a reload

#### Scenario: gRPC proto reference creates no target

- **GIVEN** a gRPC endpoint whose `protoFile` names a local `.proto` file
- **WHEN** watch targets are derived
- **THEN** no watch target is created for that reference

#### Scenario: re-derivation after route reload

- **GIVEN** a watcher with derived targets
- **WHEN** a route hot-reload commits a route set whose registered closure
  now includes a new file
- **THEN** the new file is watched after the reload pass

#### Scenario: failed route reload keeps surviving targets

- **GIVEN** two watched routes, one whose new definition fails to compile
- **WHEN** a route reload pass rebuilds only the valid route and the invalid
  one keeps running its previous generation
- **THEN** the failed route's previously committed targets stay watched

#### Scenario: watched file replaced by atomic save stays watched

- **GIVEN** a watched template file
- **WHEN** an editor replaces the file via delete-and-recreate or
  write-temp-rename, and the file is then edited again
- **THEN** the replacement does not disable observation and the second edit
  still triggers a reload dispatch

#### Scenario: watched file with a route-file extension stays a dev-target event

- **GIVEN** a tracked closure file named with a `.yaml` or `.json` extension
  inside a watched route directory
- **WHEN** that file changes
- **THEN** the event is handled as a dev-target event, not a route-file
  reload

#### Scenario: resolved script files join the tracked set

- **GIVEN** a watched route whose document references
  `source_file: "scripts/enrich.rhai"`
- **WHEN** watch targets are derived after route discovery
- **THEN** the resolved script path is in the tracked dispatch set and an
  edit to it dispatches a reload, while changes to unrelated files dispatch
  nothing

#### Scenario: failed route compile keeps the previous script target

- **GIVEN** a watched route referencing `scripts/enrich.rhai`, and a second
  watch pass whose discovery succeeds but whose route rebuild fails
- **WHEN** the pass commits no swap for the failed route
- **THEN** the failed route keeps its previously published script
  dependency in the tracked set, while successfully swapped routes publish
  their new script dependencies

#### Scenario: changed script path publishes the new target

- **GIVEN** a watched route whose committed generation references
  `source_file: "scripts/old.rhai"`
- **WHEN** the route document is edited to reference
  `source_file: "scripts/new.rhai"` and the reload pass successfully
  restarts the route
- **THEN** `scripts/new.rhai` is in the route's tracked script set and
  `scripts/old.rhai` is no longer tracked for that route

### Requirement: Template and proto change handling

On a template or proto file change, after the configured debounce, the
watcher SHALL dispatch `RuntimeCommand::ReloadTemplates { route_id }` through
the runtime execution handle for each affected route that has at least one
registered reload target. The dispatch SHALL NOT restart the route, change
`RouteStatus`, append journal events, or run a full route reload. When route
files and template/proto files change in the same debounce batch, the
existing route-reload behavior SHALL run first, and template/proto reloads
SHALL still dispatch for affected routes whose generation survived the pass
without a rebuild.

#### Scenario: template edit changes output without restart

- **GIVEN** a watched route rendering a committed template
- **WHEN** the template file is edited and the debounce window closes
- **THEN** `ReloadTemplates` is dispatched for that route and the next render
  uses the new content
- **THEN** the route keeps running without a restart and `RouteStatus` is
  unchanged

#### Scenario: nested include edit triggers reload

- **GIVEN** a watched route whose template entry includes a child template
- **WHEN** only the child include file is edited
- **THEN** `ReloadTemplates` is dispatched for that route and the next render
  reflects the edited include

#### Scenario: validator proto edit is observed and recompiled

- **GIVEN** a watched route whose validator endpoint compiled a `.proto`
  descriptor
- **WHEN** the `.proto` file is edited and the debounce window closes
- **THEN** the affected route's reload target recompiles the descriptor and
  the next validation uses the recompiled schema

#### Scenario: local import edit triggers reload

- **GIVEN** a watched validator endpoint whose schema imports another local
  `.proto` file
- **WHEN** only the imported file is edited
- **THEN** `ReloadTemplates` is dispatched for the affected route and the
  recompiled descriptor reflects the import change

#### Scenario: debounce coalesces rapid edits

- **GIVEN** a watched template file
- **WHEN** the file is written several times within one debounce window
- **THEN** a single reload dispatch runs for the affected route

#### Scenario: mixed batch still dispatches for surviving unrebuilt routes

- **GIVEN** a debounce batch containing a route-file event for route B and a
  template-file event for route A, where the route pass rebuilds route B but
  not route A
- **WHEN** the debounce window closes and the route reload pass completes
  (including when discovery fails or the pass computes no actions)
- **THEN** route A still receives its `ReloadTemplates` dispatch, and route B
  does not receive a separate one

#### Scenario: route without reload targets is skipped

- **GIVEN** a changed file whose referencing route has no registered reload
  target
- **WHEN** the debounce window closes
- **THEN** no `ReloadTemplates` command is dispatched for that route and the
  watcher continues

### Requirement: Non-watch isolation

File watching for templates and proto descriptors SHALL exist only under
`camel run --watch`. Non-watch runs and compiled artifacts SHALL never watch
any file.

#### Scenario: non-watch mode never watches

- **GIVEN** a route set with template and proto references run without
  `--watch`
- **WHEN** a template or `.proto` file changes
- **THEN** no watcher exists and no reload is dispatched

#### Scenario: compiled artifacts never watch

- **GIVEN** a self-contained compiled artifact executed from `camel run
  <artifact>`
- **WHEN** it runs
- **THEN** no file watcher is created

### Requirement: Watcher failure containment

A failed or timed-out template/proto reload SHALL keep the previously
committed compiled set, log a redacted error, and leave the route running.
Reload dispatches SHALL be bounded by the configured reload timeout, SHALL be
cancellable by shutdown without a later commit, and SHALL NOT block the
watcher loop or its shutdown responsiveness.

#### Scenario: failed template reload keeps prior output

- **GIVEN** a watched route with a committed template set
- **WHEN** the template is edited to invalid syntax and the reload runs
- **THEN** the reload fails, the redacted error is logged, the prior
  template set keeps rendering, the route stays running, and the watcher
  continues processing later events

#### Scenario: timed-out dispatch commits nothing

- **GIVEN** a reload dispatch in flight that exceeds the reload timeout
- **WHEN** the timeout fires
- **THEN** the watcher abandons the dispatch, logs, and continues its loop,
  and the abandoned reload never commits a staged set afterwards

#### Scenario: shutdown stays responsive during a dispatch

- **GIVEN** a reload dispatch in flight
- **WHEN** the shutdown signal arrives before the dispatch completes
- **THEN** the watcher observes the shutdown promptly and no commit happens
  for the abandoned dispatch

#### Scenario: broken proto blocks same-route template reload atomically

- **GIVEN** a route with both a validator target and a template target, and
  a batch editing the validator's `.proto` to invalid syntax together with
  a valid template edit
- **WHEN** the reload dispatch runs
- **THEN** the reload fails all-or-nothing, nothing commits, and BOTH the
  prior descriptor and the prior template set keep serving

### Requirement: Script source change handling

On a script source file change, after the configured debounce, the watcher
SHALL run the full route reload pass (re-discovery plus source-hash diff) for
the watched route set. It SHALL NOT dispatch `ReloadTemplates` for a script
change. When script files and route files change in the same debounce batch,
exactly one reload pass SHALL run. A script edit that reproduces identical
content SHALL keep the route running without a swap.

#### Scenario: script edit swaps the route

- **GIVEN** a watched route whose document references
  `source_file: "scripts/enrich.rhai"`
- **WHEN** the script file is edited and the debounce window closes
- **THEN** the route reload pass runs, the route's new source hash differs
  from the committed hash, and the route swaps to the generation built from
  the new script contents

#### Scenario: script and route file edits in one batch run a single pass

- **GIVEN** a watched route document and its referenced script file
- **WHEN** both files are edited within one debounce window
- **THEN** exactly one reload pass runs for the batch

#### Scenario: script restored to identical content does not swap

- **GIVEN** a watched route referencing a script file
- **WHEN** the script file is edited and restored to its previous content
  before one debounce window closes, without an intervening reload commit
- **THEN** the reload pass skips the route because the folded source hash,
  compared against the currently committed generation, is unchanged

### Requirement: Route-file reload failure logging

When route discovery fails during the `camel run --watch` route-reload pass,
the watch boundary flattens the typed `DiscoveryError` at the CLI flattening
point (`flatten_discovery_error`) before it reaches the reload pass: the full,
unredacted error text SHALL be logged at DEBUG once, at that flattening point
(DEBUG carries the unredacted text by policy, mission 713 C3), and the
returned `CamelError::RouteError` SHALL carry only the operator route file
path (when the variant names one; the aggregate and no-file variants render
`<multiple files>`) and the variant's fixed snake_case failure class from the
closed `DiscoveryError::class()` set — never `var_name`, `route_id`,
`pattern`, `extension`, error, or source text. The reload-pass WARN SHALL
therefore contain only the abort report plus that flattened text: WARN SHALL
NOT carry document bytes in any shape, and no redaction heuristics run at the
watch boundary. The WARN SHALL be emitted on every discovery failure (actual
visibility remains subject to the operator's log-level filters), and the
reload pass SHALL abort without applying a diff when discovery fails — a
previously applied route set survives an aborted pass, and no reload outcome
is published from an aborted pass.

#### Scenario: credential-bearing fixtures flatten to the class-only shape

- **GIVEN** the ten credential-bearing discovery fixtures — namespace
  `https://user:pa${body}@host/x`, mustache `https://user:{{secret-sentinel}}@host/x`,
  mustache padded past the redaction output cap, `?`-inside-slot
  `https://user:{{secret-sentinel?x}}@host/x`, credential bytes before a
  clipped slot (`https://user:secret-sentinel{{tenant?x}}@host/x`), an `@`
  inside the slot (`https://user:{{piece@slot-tail-sentinel}}/x`), query
  credentials in scheme-less URIs (`kafka:orders?…&password=hunter2&topic={{topic}}`,
  `mcp:call?…&password=hunter2&tool={{tool}}`), a protocol-relative authority
  (`//user:secret-sentinel{{x}}@host/x`), and a backslash-window authority
  (`foo:\u:secret-sentinel{{x}}@e/`) — each embedded as the `error` text of a
  `DiscoveryError::Yaml { path: "routes/api.yaml", … }`
- **WHEN** each fixture goes through `flatten_discovery_error` and the reload
  pass logs the failure
- **THEN** the WARN line equals exactly
  `hot-reload: route discovery failed (reload aborted): Route error: routes/api.yaml (yaml_parse)`
  and contains no fixture sentinel beyond the class token (`hunter2`,
  `secret-sentinel`, `slot-tail-sentinel`, `pa${`, `${`, `{{` — the bare
  password prefix `pa` cannot appear because the equality pins the whole
  line)

#### Scenario: full load error text stays at debug

- **GIVEN** the same credential-bearing fixtures
- **WHEN** `flatten_discovery_error` runs
- **THEN** the full unredacted error text appears under a DEBUG-level capture
  and is absent under an INFO-floor capture (level-aware proof)

#### Scenario: credential-free failing document keeps the fixed shape

- **GIVEN** a failing route document whose flattened load error carries no
  credential bytes and no template slots
  (`DiscoveryError::Yaml { path: "routes/broken.yaml", error: "unknown field 'mode'" }`)
- **WHEN** `flatten_discovery_error` runs
- **THEN** the returned text is exactly
  `Route error: routes/broken.yaml (yaml_parse)` — the same fixed shape as the
  credential-bearing case, with no detail text

#### Scenario: aborted pass keeps the seeded route and publishes nothing

- **GIVEN** a watcher with a seeded route already applied and a stub
  `discover_fn` that fails discovery on the pass after the seed
- **WHEN** the failing pass runs
- **THEN** the WARN carries only the abort report and the flattened
  `Route error: <path> (<class>)` text, the seeded route still runs
  (`runtime_route_ids()` contains it), and no reload outcome is published

### Requirement: Bounded watcher event delivery

Ordinary template-only, script-only, and mixed-batch handling (including
debounce coalescing and the single-pass rule for combined script and
route-file edits) is unchanged by this requirement's event-delivery
contract.

The watcher's event channel SHALL be bounded, and the notify callback SHALL
deliver events without waiting for queue capacity or for the consumer to
drain: when the channel is full, the callback SHALL coalesce the overflow
into a pending-rescan flag plus a stored wake that survives the consumer
draining the channel and parking, and the consumer SHALL observe the flag
after finishing its current batch or on its next wake, whichever comes
first. A wake with no pending overflow SHALL NOT discard in-flight work: the
current batch and its deadline survive it. A confirmed overflow SHALL
independently trigger one conservative recovery pass, even when no queued
event starts a batch. The recovery SHALL run the full reload pass and SHALL
attempt one reload dispatch for every surviving route with a registered
template/proto reload target that the pass did not rebuild, so an overflow
alone cannot skip a reload attempt; recovery guarantees an attempt, not a
commit, and existing pass-abort, dispatch-failure, and timeout behavior
applies unchanged. Watching, unwatching, reload, and shutdown SHALL stay
responsive at any queue depth.

The notify callback SHALL apply the reload classification gate at the
source: an event whose kind no reload classification can accept (any kind
outside create, modify, and remove) SHALL NOT enter the channel and SHALL
NOT arm the pending-rescan flag, so reads of watched files (route
discovery, template reloads) and watch registration of a directory tree
cannot by themselves overflow the channel. The rescan check SHALL precede
the kind filter: a producer rescan notice (an event flagged as a
missed-events/rescan signal, e.g. notify's mapping of a kernel queue
overflow) SHALL arm the pending-rescan flag and wake instead of being
delivered as a classifiable event, because it reports dropped events.
Recovery SHALL remain unconditional: recovery passes with no classified
batch processed between them SHALL be counted, and from the sixth
consecutive recovery on, each next recovery SHALL be deferred by at least
one debounce interval — and never less than a positive floor, so a
zero-debounce configuration still rate-limits — while the pending-rescan
flag stays armed, so sustained overflow recovers at a bounded rate instead
of hot-spinning and recovery is never permanently deferred; a notice
arriving during the backoff SHALL NOT restart that recovery's interval;
the watcher SHALL warn once when the threshold is first reached, and a
classified batch SHALL reset the
counter. A ready watcher with more than 64 watched folders, a reload pass
that reads every route file, and neither a create/modify/remove event nor
a producer rescan/overflow notice in a two-second quiet observation
window that begins only after all prior edit and recovery work has
drained — no queued or debouncing edit events, no armed pending-rescan
flag, and no recovery deferred by the backoff — SHALL run zero reload
passes in that window.

#### Scenario: callback send never blocks on a full channel

- **GIVEN** the event channel is filled to capacity with delivery-eligible
  events (create, modify, or remove kinds) and its receiver is not drained
- **WHEN** the producer-side send helper is invoked for additional
  delivery-eligible events, with the invocation bounded by a timeout
  independent of the sender
- **THEN** every invocation returns without blocking, sets the pending-rescan
  flag, stores a wake that survives the drain-and-park race, and the queued
  events remain readable in order

#### Scenario: overflow during registration stays responsive

- **GIVEN** a starting watcher whose event channel is driven to capacity by
  callback deliveries that occur BEFORE a remaining `watch()` registration
  call completes
- **WHEN** that registration call runs against a full channel and one more
  delivery-eligible event is delivered with the receiver still held (its
  send fails and arms the flag) before the receiver is released
- **THEN** the registration completes without blocking, the ready barrier
  fires within a bounded timeout, the overflow is coalesced into recovery,
  and a distinct later tracked edit triggers its reload within a bounded
  timeout

#### Scenario: post-ready burst stays responsive

- **GIVEN** a ready watcher watching more than 64 folders whose contents
  change in a burst
- **WHEN** the burst is delivered and a tracked file is edited afterwards
- **THEN** the later edit triggers its reload within a bounded timeout

#### Scenario: shutdown completes while the channel is full

- **GIVEN** a watcher whose event channel is full of undelivered events at
  the moment shutdown is requested
- **WHEN** shutdown is requested and the watcher is dropped or stopped,
  bounded by a watchdog that does not depend on the watcher itself
- **THEN** the watcher task completes within the bound without draining the
  queue instead of hanging

#### Scenario: a wake with no pending overflow preserves the in-flight batch

- **GIVEN** the consumer has already recovered from one overflow, and a
  stored wake from that overflow arrives only after the consumer has started
  batching a later edit
- **WHEN** the wake fires during the later batch
- **THEN** the pending overflow flag is absent, the later batch is kept with
  its original deadline, and its edit triggers its own reload normally

#### Scenario: dropped dev-target edit behind ignored events is recovered

- **GIVEN** an overflow whose per-route path identity is dropped, followed
  by a dev-target edit for a surviving route that arrives behind
  events the consumer ignores
- **WHEN** the consumer processes the batch and then observes the pending-
  rescan flag
- **THEN** it runs one full reload pass and attempts one reload dispatch for
  that route, and a distinct later edit still triggers its own reload

#### Scenario: a single overflow runs recovery exactly once

- **GIVEN** a ready watcher whose receiver is held so the channel can fill
- **WHEN** delivery-eligible events fill the channel to capacity, one more
  delivery-eligible event is sent (its send fails and arms the flag), and
  the receiver is then released
- **THEN** exactly one recovery pass runs for that overflow (observable as
  exactly one reload pass with no classified batch in between), the
  pending-rescan flag does not re-arm afterwards, and the watcher settles
  with no further recovery passes

#### Scenario: reload passes that read more than 64 watched route files settle

- **GIVEN** a ready watcher watching more than 64 folders of route files
  whose reload pass reads every route file, with all prior edit and
  recovery work drained at window start — no queued or debouncing edit
  events, no armed pending-rescan flag, and no recovery deferred by the
  backoff
- **WHEN** neither a create/modify/remove event nor a producer rescan/
  overflow notice occurs over a two-second quiet observation window
- **THEN** the watcher runs zero reload passes in that window (the read-
  generated events never reach the channel) instead of sustaining a
  recovery loop

#### Scenario: classification-rejected events never enter the channel nor arm overflow

- **GIVEN** a watcher whose watched tree is read by discovery or template
  reloads and whose tree has just been registered recursively
- **WHEN** the notify callback receives the resulting access-kind events
- **THEN** none of them are delivered to the channel, the pending-rescan
  flag stays unset, and no recovery pass is triggered by them

#### Scenario: a rescan notice arms recovery instead of entering the channel

- **GIVEN** the producer reports a missed-events/rescan signal (for example
  a kernel queue overflow mapped by notify)
- **WHEN** the callback receives that notice
- **THEN** the pending-rescan flag and wake are set (one conservative
  recovery pass follows) and the notice itself is not queued as a
  classifiable event

#### Scenario: sustained overflow recovers at a bounded rate while pressure continues

- **GIVEN** overflow arming repeatedly while no classified batch is
  processed between recoveries, past the five-recovery threshold, with
  notices still arriving
- **WHEN** the sixth consecutive overflow arms the flag
- **THEN** the watcher warns once at the threshold, the sixth recovery runs
  once its defer interval (one debounce interval, floored positive) has
  expired while notices are still arriving, notices arriving during that
  interval do not restart it, and that recovery picks up an edit whose
  event was dropped during the pressure (its full pass diffs every route
  file); when the pressure eventually stops, the next armed recovery still
  runs and the watcher settles

#### Scenario: one pass per settled edit with more than 64 folders

- **GIVEN** a settled watcher watching more than 64 folders of route files
- **WHEN** exactly one route file is edited and no further edits occur
- **THEN** exactly one reload pass runs and the loop settles with no
  further passes

