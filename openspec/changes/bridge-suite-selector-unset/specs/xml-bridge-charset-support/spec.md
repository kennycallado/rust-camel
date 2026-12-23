## MODIFIED Requirements

### Requirement: Native image charset registry opt-in

The xml bridge native image SHALL register all standard JDK charsets (and
their aliases) by declaring `QUARKUS_NATIVE_ADD_ALL_CHARSETS="true"` in
`bridges/xml/native-build-args.env` (an `export` line, so the shell
consumer picks it up directly), which maps to the Quarkus build-time
property `quarkus.native.add-all-charsets` and makes Quarkus emit
`-H:+AddAllCharsets` itself, so that documents whose XML declaration
names any Xerces-mapped IANA encoding (Xerces' `EncodingMap` sits in front of
the JDK registry on the input side) parse correctly and stylesheets whose
`xsl:output @encoding` names any standard JDK charset or alias serialize
correctly.

Reason for mechanism (observed 2026-10-24): Quarkus 3.39.1's
`NativeImageBuildStep` unconditionally appends `-H:-AddAllCharsets` AFTER
the `additional-build-args` list, so a `-H:+AddAllCharsets` token placed
there is always cancelled (build #2: +0 bytes, probe unchanged). The
Quarkus build-time property replaces the cancelling flag instead of
fighting it (verified in quarkus-core-deployment-3.39.1 bytecode).

#### Scenario: both native build consumers propagate the charset opt-in

- **GIVEN** `native-build-args.env` declares
  `export QUARKUS_NATIVE_ADD_ALL_CHARSETS="true"`
- **WHEN** the linux/docker build runs (`build-native.sh` sources the
  whole file) AND the windows/macos build runs (xtask
  `build_bridge_native` parses the file)
- **THEN** both gradle invocations see `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true`,
  and the xtask path fails closed on a MALFORMED declaration (non-boolean
  value, or the unexported assignment form that a shell would keep as a
  local and never hand to gradle); an ABSENT declaration is valid for the
  other bridges (jms/cxf share the parser) and the xml bridge's own
  declaration is pinned by a real-file unit test asserting `Some("true")`

#### Scenario: ISO-8859-15 declaration with ASCII-only content parses in native

- **GIVEN** the xml bridge native runner built with
  `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true` declared in
  `native-build-args.env`
- **WHEN** a transform request carries a document whose declaration is
  `<?xml version="1.0" encoding="ISO-8859-15"?>` with pure-ASCII content
- **THEN** the transform succeeds AND the output bytes equal the exact
  expected serialized document (non-empty, byte-compared)

#### Scenario: ISO-8859-15 input side decoded as Latin-9 not Latin-1

- **GIVEN** the xml bridge native runner built with
  `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true` declared in
  `native-build-args.env`
- **WHEN** a document declared `encoding="ISO-8859-15"` contains byte `0xA4`
  (euro, U+20AC, in Latin-9) and the stylesheet output encoding is UTF-8
- **THEN** the output bytes contain the euro as the UTF-8 sequence
  `E2 82 AC` (proving the parser decoded U+20AC, not Latin-1 `¤` / `C2 A4`)

#### Scenario: ISO-8859-15 output side serialized byte-exact

- **GIVEN** the xml bridge native runner built with
  `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true` declared in
  `native-build-args.env`
- **WHEN** a UTF-8 document containing the euro (`E2 82 AC`) is transformed by
  a stylesheet whose `xsl:output` declares `encoding="ISO-8859-15"`
- **THEN** the output bytes contain `encoding="ISO-8859-15"` AND the euro as
  the single byte `0xA4` (never the UTF-8 sequence `E2 82 AC`, never the
  entity form `&#8364;`)

#### Scenario: ISO-8859-15 round trip in and out

- **GIVEN** the xml bridge native runner built with
  `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true` declared in
  `native-build-args.env`
- **WHEN** a document declared `encoding="ISO-8859-15"` containing byte
  `0xA4` is transformed by a stylesheet whose `xsl:output` also declares
  `encoding="ISO-8859-15"`
- **THEN** the output bytes contain the declaration
  `encoding="ISO-8859-15"` AND the euro as the single byte `0xA4`

#### Scenario: controls stay green

- **GIVEN** the xml bridge native runner built with
  `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true` declared in
  `native-build-args.env`
- **WHEN** equivalent requests are sent with ISO-8859-1 and UTF-8 documents
  (declaration-side and output-side variants; ISO-8859-1 `0xA4` is `¤` U+00A4
  and must round trip as `C2 A4` in UTF-8 output, never `0xA4`-as-euro)
- **THEN** all control transforms succeed with byte-exact expected output

#### Scenario: charset alias resolution

- **GIVEN** the xml bridge native runner built with
  `QUARKUS_NATIVE_ADD_ALL_CHARSETS=true` declared in
  `native-build-args.env`
- **WHEN** a document declared with the Xerces-mapped alias `LATIN-9`
  contains byte `0xA4` (euro, U+20AC) and the stylesheet output encoding is
  UTF-8
- **THEN** the transform succeeds AND the output bytes contain the euro as
  the UTF-8 sequence `E2 82 AC` (a Latin-1 `¤` misdecode would produce
  `C2 A4` and must not pass)

#### Scenario: native-only evidence

- **GIVEN** the probe cases are gated by `require_worktree_native_bridge()`
  in the camel-test harness, which keeps the set-selector same-file check
  against the worktree-native build
- **WHEN** the workspace is unprovisioned, or the only xml-bridge binary
  other than one at the worktree-native path is a JVM bridge, a stale
  build, or a downloaded artifact — whether offered through the selector
  or the cache path
- **THEN** the probe never runs against it: with the worktree-native build
  present, a selector override that is not that build fails loudly (panic
  naming both paths); with no worktree-native build and no selector set the
  suite exits with exactly one loud actionable `SKIP` line, and with no
  worktree-native build but a selector set it fails hard instead of
  skipping — the probe is never silently skipped and never substituted
  with a JVM run, and every case that executes runs against the
  worktree-native binary
