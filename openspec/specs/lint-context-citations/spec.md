# lint-context-citations Specification

## Purpose
Citation linting for CONTEXT.md files. Cited file paths and anchors must
resolve, backtick-quoted Rust symbols must resolve to a definition, line
numbers alone are flagged, glossary terms have one owner, and the lint runs as
a CI quality gate.
## Requirements
### Requirement: Cited file paths and anchors in CONTEXT.md resolve

A CONTEXT.md that cites a file path — as a markdown link `[text](path)` or as
an inline workspace path — SHALL reference a file that exists. When the link
carries a `#anchor`, that anchor SHALL correspond to a heading in the target
markdown file. External links (`http://`, `https://`, `mailto:`) and
fragment-only links (`#section`) are excluded from validation.

#### Scenario: markdown link target exists

- **GIVEN** a CONTEXT.md contains a markdown link `[config module](./src/config.rs)`
- **WHEN** the lint resolves the link target relative to the CONTEXT.md directory
- **THEN** the file `./src/config.rs` exists and no violation is emitted

#### Scenario: dangling path reference is flagged

- **GIVEN** a CONTEXT.md cites a path `./src/old_module.rs` that no longer exists
- **WHEN** the lint resolves the path
- **THEN** a violation tagged `[path]` is emitted naming the CONTEXT.md file
  and the dangling reference

#### Scenario: anchor resolves to a heading in the target file

- **GIVEN** a CONTEXT.md links to `[errors](./error.md#not-found-variant)` and
  `error.md` contains a heading `## Not Found Variant`
- **WHEN** the lint normalizes the heading to anchor form and checks membership
- **THEN** the anchor resolves and no violation is emitted

#### Scenario: dangling anchor is flagged

- **GIVEN** a CONTEXT.md links to `[errors](./error.md#removed-section)` but
  `error.md` has no heading matching `removed-section`
- **WHEN** the lint checks the anchor
- **THEN** a violation tagged `[anchor]` is emitted naming the missing anchor
  and target file

#### Scenario: external and fragment-only links are excluded

- **GIVEN** a CONTEXT.md contains `[docs](https://example.com/docs)` and
  `[local](#section)`
- **WHEN** the lint evaluates the links
- **THEN** no path or anchor validation runs on either (external scheme;
  same-document fragment)

#### Scenario: path traversal is rejected

- **GIVEN** a CONTEXT.md links to `[secret](../../../etc/passwd)`
- **WHEN** the lint resolves the path
- **THEN** a violation tagged `[path]` is emitted because `..` escapes the
  workspace boundary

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

#### Scenario: external type citation is skipped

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

### Requirement: Line numbers are not used as the sole citation locator

A line-number reference of the form `<file>.rs:<digits>` (or `:L<digits>`) in
CONTEXT.md prose SHALL be flagged as a violation when it is the sole locator
on that line — i.e. no accompanying symbol citation matching a Rule-B
recognized pattern (`fn <ident>`, `struct <Ident>`, `enum <Ident>`,
`trait <Ident>`, `<Type>::<method>`). A reference that pairs a stable symbol
with a supplemental line number is allowed. Fenced code blocks and table rows
are excluded.

#### Scenario: symbol citation with no line number passes

- **GIVEN** a CONTEXT.md cites `` `fn run_steps` `` (no line number)
- **WHEN** the lint scans the prose
- **THEN** no line-number violation is emitted

#### Scenario: bare line-number citation is flagged

- **GIVEN** a CONTEXT.md prose line reads "see config.rs:80 for the field"
  with no backtick symbol on that line
- **WHEN** the lint scans the prose (outside code blocks and tables)
- **THEN** a violation tagged `[line-ref]` is emitted

#### Scenario: symbol plus supplemental line number is allowed

- **GIVEN** a CONTEXT.md prose line reads "see `` `fn foo` `` at config.rs:80"
- **WHEN** the lint scans the prose
- **THEN** no violation is emitted because the line carries a stable symbol
  locator alongside the line number

#### Scenario: line numbers inside code blocks are ignored

- **GIVEN** a CONTEXT.md contains a fenced code block with `error.rs:42` as
  example output
- **WHEN** the lint scans
- **THEN** no violation is emitted because the reference is inside a code
  block

### Requirement: Glossary terms are owned by at most one context file

Glossary terms — `**<Term>:**` bold-colon headings inside an explicit
`Glossary` / `Key Terms` / `Terminology` section — SHALL be owned by at most
one context file across the workspace (including the root `CONTEXT-MAP.md`).
Bold labels outside glossary sections are not tracked. Terms are compared in
normalized form (lowercase, trimmed, internal whitespace collapsed, trailing
colon stripped).

#### Scenario: unique glossary term passes

- **GIVEN** only `crates/camel-api/CONTEXT.md` defines `**Exchange:**` in its
  Glossary section
- **WHEN** the lint collects all glossary-section terms across the workspace
- **THEN** no collision violation is emitted

#### Scenario: term owned by two files is flagged

- **GIVEN** both `crates/camel-builder/CONTEXT.md` and `CONTEXT-MAP.md` define
  `**Canonical Route Spec:**` in their glossary sections
- **WHEN** the lint detects the normalized duplicate
- **THEN** a violation tagged `[glossary-collision]` is emitted on the second
  owner (by sorted path) naming the first owner for triage

#### Scenario: bold label outside a glossary section is not tracked

- **GIVEN** a CONTEXT.md Q&A block contains `**Questions generated:**` and
  `**Outcome:**` outside any Glossary/Key Terms heading
- **WHEN** the lint collects glossary terms
- **THEN** those labels are ignored (not treated as glossary terms)

#### Scenario: normalized term collision is detected

- **GIVEN** one file defines `**Exchange:**` and another defines
  `**exchange :**` (differing in case and spacing)
- **WHEN** the lint normalizes both to `exchange` and compares
- **THEN** a collision violation is emitted

#### Scenario: prefix-heading does not open a glossary section

- **GIVEN** a CONTEXT.md contains `## Glossary conventions` (not an exact
  `Glossary` title) followed by `**Term:**`
- **WHEN** the lint evaluates the heading
- **THEN** the section is NOT treated as a glossary section and `**Term:**` is
  not collected

#### Scenario: glossary section terminates at the next same-level heading

- **GIVEN** a CONTEXT.md has `## Glossary` with `**Foo:**`, then later `## Notes`
  with `**Foo:**` outside any glossary section
- **WHEN** the lint collects terms
- **THEN** only the `**Foo:**` under `## Glossary` is collected; the one under
  `## Notes` is ignored

#### Scenario: bold labels inside fenced code blocks are ignored

- **GIVEN** a glossary section contains a fenced code block with `**FakeTerm:**`
  inside it
- **WHEN** the lint collects glossary terms
- **THEN** the fenced `**FakeTerm:**` is not collected

### Requirement: lint-context-citations is a CI quality gate

`cargo xtask lint-context-citations` SHALL be registered as a quality gate in
`AGENTS.md ## QUALITY GATES` and as a step in `.github/workflows/ci.yml`,
alongside the existing lint-unwrap, lint-log-levels, lint-secrets, and
lint-non-exhaustive gates. The gate SHALL run on every CI build.

#### Scenario: gate appears in AGENTS.md

- **GIVEN** the QUALITY GATES block in AGENTS.md lists the lint commands
- **WHEN** a reader scans the gate list
- **THEN** a `lint-context-citations` entry is present with its
  `cargo xtask lint-context-citations` invocation

#### Scenario: gate runs in CI

- **GIVEN** the CI workflow file `.github/workflows/ci.yml` defines the
  quality-gate job
- **WHEN** CI runs
- **THEN** a step executes `cargo xtask lint-context-citations` and fails the
  build on any violation

### Requirement: Discovery stat probes fail closed

The lint's context-file discovery SHALL distinguish `ErrorKind::NotFound` (legitimate
absence) from any other stat error on the root `CONTEXT-MAP.md` probe and on each
`SCAN_DIRS` root probe, and SHALL fail the lint with an error naming the offending path
when a stat error other than `NotFound` occurs, instead of treating the path as absent.
A successful stat SHALL behave exactly as before this change: a root `CONTEXT-MAP.md`
statable as a regular file is pushed, any other successful root-map stat is skipped,
and every scan root with a successful stat enters the walk unchanged regardless of
file type (only `NotFound` skips). Symlink resolution semantics of the replaced
`is_file()`/`exists()` probes SHALL be preserved.

#### Scenario: unstatable root CONTEXT-MAP.md fails the lint naming the path

- **GIVEN** a tempdir workspace with a statable scan root and a root `CONTEXT-MAP.md`
  whose stat fails with a permission error (a symlink into a `0o000` directory; skipped
  gracefully when running as root or on a mode-insensitive filesystem)
- **WHEN** the lint runs over the workspace
- **THEN** it returns `Err` whose message contains `Cannot stat`, the workspace path of
  `CONTEXT-MAP.md`, and the permission-denied cause — not a green pass with the map
  silently omitted

#### Scenario: unstatable scan root fails the lint naming the path

- **GIVEN** a tempdir workspace with a statable root `CONTEXT-MAP.md`, a first scan root
  whose stat fails with a permission error (a symlink into a `0o000` directory), and a
  second scan root containing an unreadable `0o000` subdirectory (both denied setups
  skipped gracefully when running as root or on a mode-insensitive filesystem)
- **WHEN** the lint runs over the workspace
- **THEN** it returns `Err` whose message contains `Cannot stat` and the workspace path
  of the unstatable first scan root — not the walker's `cannot walk` error for the
  unreadable subdirectory — proving the discovery probe itself failed closed rather
  than the pre-existing collector backstop firing

#### Scenario: absent root context map and scan roots still pass

- **GIVEN** a tempdir workspace with no `CONTEXT-MAP.md` and no `SCAN_DIRS` directories
- **WHEN** the lint runs over the workspace
- **THEN** it returns `Ok` with no violations — `NotFound` remains legitimate absence

#### Scenario: symlinked root context map to a readable file is discovered

- **GIVEN** a tempdir workspace whose root `CONTEXT-MAP.md` is a symlink to a readable
  markdown file containing a dangling markdown link
- **WHEN** the lint runs over the workspace
- **THEN** it returns `Ok` with a `[path]` violation attributed to the root
  `CONTEXT-MAP.md`, proving the symlinked map was discovered and processed

#### Scenario: clean workspace still passes

- **GIVEN** a tempdir workspace with a statable root `CONTEXT-MAP.md` and a clean crate
  source tree
- **WHEN** the lint runs over the workspace
- **THEN** it returns `Ok` with no violations

