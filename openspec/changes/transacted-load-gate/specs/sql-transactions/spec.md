# sql-transactions Specification (delta)

## MODIFIED Requirements

### Requirement: Load-time validation is fail-closed and typed

The system SHALL reject at load, with a typed error asserting its variant,
the offender (route, step), and the datasource: StreamList production inside a
block (unconditional); parallel split, multicast, wiretap, async handoff, and
seda escape each reaching a joined sql step inside a block (each a distinct
case); a sql step on a datasource other than the block's; a sql step without a
named datasource inside a block; a nested `transacted` block; an unknown
datasource with no registered TransactionManager; an unknown block key.
StreamList production inside a block is rejected unconditionally, separate
from the reachability-based cases. Every structural rejection SHALL have a
named test with concrete input asserting the exact error variant and, where
applicable, the route, offender, and datasource; parser-level rejections
(unknown block key) assert only the offending key.

Every STRUCTURAL and per-arm rejection above SHALL hold on EVERY entry point
that admits a
`transacted` block — the declarative compile, the canonical lowering, and
the internal registration seam for an already-lowered `RouteDefinition`
alike — through ONE shared structural walk over the lowered step tree, for
every offence representable as a lowered `BuilderStep` at that entry
(unknown block keys remain parser-only; the canonical form cannot author a
dynamic-routing step); no
entry point may carry a second copy of the list over the lowered step tree,
and a structural rejection on the canonical path SHALL be produced whether
or not a TransactionManager is registered for the block datasource — neither
replaced by the `ManagerMissing` backstop nor skipped when the manager gate
would pass. This every-entry guarantee covers the structural and per-arm
rejections ONLY; manager-existence validation is phase-owned by route build
per the paragraph below. A dynamic-routing step (recipient list, routing slip, or
dynamic router) inside a block SHALL be rejected at load: its target is
chosen by an expression evaluated at exchange time, so membership in the
block cannot be proven statically (fail-closed default); the canonical form
cannot author such a step at all.
The manager-existence check is owned by route build — the load phase that
holds the `TransactionManager` registry (`add_route_definition` through the
internal registration seam) — and fails closed there with the typed
manager-missing error naming the datasource. A parse/lowering entry that
supplies no registry SHALL NOT reject a structurally clean block on the
manager check: it represents "no registry supplied" distinctly from "a
registry was supplied and the datasource is unregistered" (the latter stays a
typed fail-closed error), defers the manager decision to route build, and
keeps every structural and per-arm rejection above firing at parse, still
before route build. The typed manager-missing error and its message are
unchanged; what changes is which load phase consults the registry. The typed
error SHALL cross the `camel run` loader seam without being stringified into
a route error: the run seam's fail-closed route-add path returns it typed
(the datasource in the rendered message), while unrelated route-add failures
keep their existing formatting. Because parse no longer rejects clean blocks
there, a `transacted` block authored inside an inline `on_exceptions` clause
— whose lowering executes only Processor steps and would otherwise silently
drop the block — SHALL be rejected explicitly at parse, after the block's own
structural and per-arm checks, with a typed error pointing at `handled_by`;
handler execution support is not added.

#### Scenario: parallel split reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a parallel-mode split whose fragments contain a sql step on the block datasource
- **WHEN** the route is loaded
- **THEN** the load fails with the typed parallel-inside-block error naming the split and the datasource

#### Scenario: multicast reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a multicast that reaches a sql step on the block datasource
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the multicast step and the datasource

#### Scenario: wiretap reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a wiretap that reaches a sql step on the block datasource
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the wiretap step and the datasource

#### Scenario: async handoff reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing an async handoff that reaches a joined sql step
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the escape and the datasource

#### Scenario: seda escape reaching a joined sql step is rejected

- **GIVEN** a `transacted` block containing a seda endpoint handoff that reaches a joined sql step
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the seda step and the datasource

#### Scenario: StreamList inside a block is rejected unconditionally

- **GIVEN** a sql step producing StreamList anywhere inside a `transacted` block
- **WHEN** the route is loaded
- **THEN** the load fails with the typed error naming the step, regardless of whether a later step consumes the stream

#### Scenario: foreign datasource inside a block is rejected

- **GIVEN** a `transacted { datasource: pg }` block containing a sql step on datasource `audit`
- **WHEN** the route is loaded
- **THEN** the load fails with the typed foreign-datasource error naming both datasources (no 2PC)

#### Scenario: unnamed datasource inside a block is rejected

- **GIVEN** a `transacted` block containing a sql step configured only by inline `db_url`
- **WHEN** the route is loaded
- **THEN** the load fails with the typed unnamed-datasource error naming the step

#### Scenario: nested transacted block is rejected

- **GIVEN** a `transacted` block containing another `transacted` block
- **WHEN** the route is loaded
- **THEN** the load fails with the typed nested-block error naming the inner block

#### Scenario: transacted block on an unregistered datasource fails at load

- **GIVEN** a `transacted` block naming a datasource with no registered TransactionManager
- **WHEN** the route is loaded
- **THEN** the load fails with the typed manager-missing error naming the datasource

#### Scenario: canonical lowering rejects a parallel split despite a registered manager

- **GIVEN** a canonical `CanonicalStepSpec::Transacted` block containing a parallel split whose fragments reach a joined sql step, with a TransactionManager registered for the block datasource
- **WHEN** the canonical lowering runs
- **THEN** the lowering fails at load with the typed parallel-inside-block error (never `ManagerMissing`)

#### Scenario: all entries share one structural walk

- **GIVEN** the declarative compile entry, the canonical lowering entry, and the internal registration seam
- **WHEN** any entry loads a block containing the same structural offence
- **THEN** all fail with the same typed error variant produced by the one walk module (source-level assertion that all entries call it)

#### Scenario: dynamic-routing step inside a block is rejected at load

- **GIVEN** a `transacted` block containing a recipient list, routing slip, or dynamic router step
- **WHEN** the route is loaded through the declarative lowering entry (the canonical form cannot author such a step — it is rejected at parse as an unknown variant)
- **THEN** the load fails with the typed dynamic-target-unprovable error naming the step kind

Slice 2 (`sqltrans-runtime`) owns the runtime join-side rejections of
requirement "Join semantics for sql steps on the block datasource"
(`RuntimeSqlInJoinedStep`, `TransactionControlSql`, `JoinSessionMissing`,
`JoinScopeMismatch`, `DialectUnprovable`, `UnsupportedJoinDialect`); this
slice owns every load-time structural rejection above.

#### Scenario: a registered datasource loads through parse and route build

- **GIVEN** a `transacted` block naming a datasource for which a `TransactionManager` is registered and a datasource URL the dialect stage accepts
- **WHEN** the route is parsed through a production parse entry and then added through route build
- **THEN** parse accepts the block with no manager error and route build accepts the route with no error

#### Scenario: a parse entry without a registry defers the manager check

- **GIVEN** a structurally clean `transacted` block naming datasource `pg` and a production parse entry that supplies no registry
- **WHEN** the route is parsed
- **THEN** parsing succeeds, no manager error is produced, and the manager-existence decision is left to route build

#### Scenario: the run seam preserves the typed manager-missing error

- **GIVEN** a parsed route whose `transacted` block names a datasource absent from the registry
- **WHEN** the `camel run` fail-closed route-add path registers it
- **THEN** the returned boot error is the typed `TransactionError::ManagerMissing` naming the datasource (the datasource in the rendered message), not a stringified route error; unrelated route-add failures keep their existing formatting

#### Scenario: a transacted block in an inline on_exceptions clause is rejected at parse

- **GIVEN** an inline `on_exceptions` clause whose steps contain a structurally clean `transacted` block
- **WHEN** the route is parsed
- **THEN** parse fails with a typed error naming the clause and pointing at `handled_by` — the block is neither silently dropped nor left to disappear before route build; a per-arm rejection inside that block (e.g. transaction-control text) still wins first
