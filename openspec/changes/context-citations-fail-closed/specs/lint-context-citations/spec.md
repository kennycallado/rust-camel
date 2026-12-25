## MODIFIED Requirements

### Requirement: Cited Rust symbols resolve to a definition in crate source

A backtick-quoted token in CONTEXT.md prose — outside fenced code blocks —
that matches a Rust definition pattern (`fn <ident>`, `struct <Ident>`,
`enum <Ident>`, `trait <Ident>`, `<Type>::<member>`) SHALL resolve to a
matching definition in the CONTEXT.md's crate `src/` or, if not found there,
in any workspace crate `src/` (cross-crate prose references are legitimate).
The root `CONTEXT-MAP.md` validates symbols across all workspace crate `src/`.
For `<Type>::<member>`, the member SHALL appear as an enum variant of `<Type>`,
a method in a trait definition for `<Type>`, or a method inside an `impl`
block whose self-type or trait-type is `<Type>` — a member on a different type
does not satisfy the citation. When `<Type>` is absent from the citation's
existing lookup scope (the owning crate's `src/` for a per-crate CONTEXT.md,
all workspace `src/` for `CONTEXT-MAP.md`) and the workspace scan succeeded —
every crate `src/` directory collected, every `src/*.rs` file read, and every
file parsed without error — the type is treated as external and the citation
is SKIPPED (a known false
negative: a misspelled workspace type is indistinguishable from an external
type and is not flagged; this skip is confined to cleanly-parsed workspaces).
The symbol-table build SHALL be fail-closed in both of its phases: any
directory-walk error while collecting crate `src/` directories, any
directory-walk error while traversing a crate's `src/` tree, any failure to
stat a scan root or a candidate crate `src/` directory (a permission error
MUST NOT masquerade as absence: `exists()`/`is_dir()`-style checks that
collapse stat errors to `false` are forbidden on these paths), any failure
reading a `src/*.rs` file,
and any `syn` parse failure SHALL abort the lint with a hard error naming the
affected path or file. Genuinely absent optional scan roots (`crates/`,
`examples/`, `benchmarks/`, `platforms/` that do not exist) and absent
candidate `src/` subdirectories (a directory without `src/` is not a crate)
remain legitimate skips. An unreadable or unparseable defining crate SHALL NOT
cause a
workspace citation to be silently skipped as external (the workspace
compiles, so a `syn` parse failure means the lint toolchain is behind and
must be fixed by upgrading `syn`, not bypassed). The two collector functions
SHALL expose this contract directly: `parse_crate_items` and
`collect_crate_src_dirs` each return `Result` and `Err` values naming the
affected path, so tests can assert the collector behavior without routing
through the end-to-end lint (the end-to-end path cannot isolate the
collector, because the earlier context-file discovery walk fails first on
the same broken input).

#### Scenario: cited function exists in crate src

- **GIVEN** a CONTEXT.md cites `` `fn process_exchange` `` and the crate
  `src/` contains `fn process_exchange`
- **WHEN** the lint searches the crate source for the definition
- **THEN** the symbol resolves and no violation is emitted

#### Scenario: cited struct that was renamed is flagged

- **GIVEN** a CONTEXT.md cites `` `struct RouteConfig` `` but the struct was
  renamed to `RouteDslConfig` and no `RouteConfig` definition remains
- **WHEN** the lint searches the crate source
- **THEN** a violation tagged `[symbol]` is emitted naming the unresolved
  symbol

#### Scenario: Type::method resolves when the method is on that type

- **GIVEN** a CONTEXT.md cites `` `RouteErrorHandler::handle` `` and the crate
  `src/` contains `impl RouteErrorHandler` with `fn handle` inside it
- **WHEN** the lint confirms the type exists and the method is inside its impl
- **THEN** the symbol resolves and no violation is emitted

#### Scenario: Type::method resolves when the method is in a trait impl for that type

- **GIVEN** a CONTEXT.md cites `` `LazyJmsProducer::poll_ready` `` and the crate
  `src/` contains `impl Service<Exchange> for LazyJmsProducer { ... fn poll_ready ... }`
- **WHEN** the lint checks the brace-bounded impl block whose header mentions
  `LazyJmsProducer`
- **THEN** the symbol resolves and no violation is emitted

#### Scenario: Type::method is flagged when the method is on a different type

- **GIVEN** a CONTEXT.md cites `` `CamelContext::poll_ready` `` but `poll_ready`
  exists only inside `impl RouteChannelService`, not any impl mentioning
  `CamelContext`
- **WHEN** the lint checks the impl association
- **THEN** a violation tagged `[symbol]` is emitted

#### Scenario: external type citation is skipped when all sources parsed cleanly

- **GIVEN** a CONTEXT.md cites `` `DynamicMessage::decode` `` and
  `DynamicMessage` is absent from the citation's lookup scope and not defined
  in any workspace crate (it is a prost type)
  and every workspace `src/` directory was collected and every `src/` file
  was read and parsed successfully
- **WHEN** the lint searches for the type definition
- **THEN** the type is treated as external and no violation is emitted

#### Scenario: root CONTEXT-MAP.md validates symbols against all workspace crates

- **GIVEN** `CONTEXT-MAP.md` cites `` `fn compile_declarative_route_to_canonical` ``
  which lives in `crates/camel-builder/src/`
- **WHEN** the lint scopes the symbol search
- **THEN** the search covers all workspace crate `src/` directories (not a
  single crate) and the symbol resolves

#### Scenario: non-symbol backtick token is not validated

- **GIVEN** a CONTEXT.md contains `` `config.watch` `` (a config key, not a
  Rust definition pattern)
- **WHEN** the lint evaluates the token
- **THEN** no violation is emitted because the token does not match a Rust
  definition pattern

#### Scenario: backtick tokens inside fenced code blocks are ignored

- **GIVEN** a CONTEXT.md contains a fenced code block with `` `struct Demo` ``
  as example text
- **WHEN** the lint scans
- **THEN** no symbol validation runs on the code-block content

#### Scenario: unparseable crate source file fails the lint naming the file

- **GIVEN** a workspace crate `src/lib.rs` contains content `syn::parse_file`
  rejects (e.g. trailing garbage after a valid item)
- **WHEN** the lint builds the workspace symbol table
- **THEN** the lint aborts with a hard error whose message names
  `src/lib.rs`, and no OK result is printed

#### Scenario: unreadable crate source file fails the lint

- **GIVEN** a workspace crate `src/secret.rs` exists but is not readable by
  the process (mode 000; the scenario is skipped when running as root or on
  a mode-insensitive filesystem)
- **WHEN** the lint builds the workspace symbol table
- **THEN** the lint aborts with a hard error whose message names
  `src/secret.rs`

#### Scenario: stale Type::method citation does not pass when the defining crate is unparseable

- **GIVEN** `CONTEXT-MAP.md` cites `` `AlphaWidget::render` ``, `render` is
  absent (the method was removed), and the only definition of `AlphaWidget`
  lives in a crate whose `src/lib.rs` fails to parse
- **WHEN** the lint builds the symbol table
- **THEN** the lint aborts with a hard error naming the unparseable
  `src/lib.rs` before any citation is evaluated — the citation is never
  skipped as external and no OK result is printed (fail-closed replaces the
  former silent false green; with the file parseable, the same citation
  yields a `[symbol]` violation instead)

#### Scenario: walk error while collecting crate src directories fails the lint

- **GIVEN** a directory under `crates/` is unreadable by the process (mode
  000; skipped when running as root or on a mode-insensitive filesystem)
- **WHEN** `collect_crate_src_dirs` collects crate `src/` directories
  (asserted directly on the collector, because the end-to-end path cannot
  isolate it: the earlier context-file discovery walk fails first on the
  same input)
- **THEN** the collector returns `Err` naming the affected path, and the
  end-to-end lint aborts with a hard error carrying that message

#### Scenario: walk error while traversing a crate src tree fails the lint

- **GIVEN** a directory inside a crate's `src/` tree is unreadable by the
  process (mode 000; skipped when running as root or on a mode-insensitive
  filesystem)
- **WHEN** `parse_crate_items` parses that `src/` tree (asserted directly on
  the collector for the same isolation reason)
- **THEN** the collector returns `Err` naming the affected path (its
  `cannot walk` message), and the end-to-end lint aborts with a hard error
  carrying that message

#### Scenario: inaccessible scan root or crate src directory fails the lint

- **GIVEN** a scan root such as `crates/` is made unstatable by locking an
  ANCESTOR of it (mode 000 on the ancestor; mode 000 on `crates/` itself
  does not block `stat("…/crates")`), or a candidate crate `src/` path
  resolves through an unreadable ancestor (both
  skipped when running as root or on a mode-insensitive filesystem) so an
  `exists()`/`is_dir()` probe returns `false` on a permission error rather
  than on genuine absence
- **WHEN** `collect_crate_src_dirs` collects crate `src/` directories
  (asserted directly on the collector, with an end-to-end walk-error test
  owning the discovery-path abort)
- **THEN** the collector returns `Err` naming the affected path instead of
  silently shrinking the symbol table; a genuinely absent scan root or a
  directory without `src/` is still skipped without error

#### Scenario: clean workspace still passes

- **GIVEN** a workspace where every crate `src/` file parses and the cited
  symbols resolve
- **WHEN** the lint runs end to end
- **THEN** it completes without error and reports zero violations
