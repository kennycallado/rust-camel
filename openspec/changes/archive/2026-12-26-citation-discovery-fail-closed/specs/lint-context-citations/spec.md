## ADDED Requirements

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
