# allow-deprecated-ratchet Specification

## Purpose
Exact-count control of `allow(deprecated)` and `expect(deprecated)` suppressions. The `lint-no-deprecated` command flags a suppression that has no inline marker with a reason, and it fails when the number of marked suppressions differs from the ratchet value in `scripts/xtask/ratchet-allow-deprecated.max`. Declared `#[deprecated]` attributes stay flagged (ADR-0090).
## Requirements
### Requirement: A suppression needs a marker with a reason

The `lint-no-deprecated` xtask command SHALL flag each `allow(deprecated)`
suppression in the workspace Rust sources that it scans (`crates/`, `bridges/`
when present, `scripts/`, `examples/`, `benchmarks/`, and `fuzz/`) when the
suppression has no valid marker. A root directory that does not exist is
skipped and is not an error. A suppression is an
`allow` attribute or an `expect` attribute that lists the bare path
`deprecated`, or a `cfg_attr` attribute that carries such an attribute after
its condition. The condition of a `cfg_attr` attribute takes any form, a
boolean literal included, and the payload of a `cfg_attr` counts at any
nesting depth of `cfg_attr`. The parser reads the payload of a `cfg_attr`
after its condition, so a `<` inside one payload item is not a separator. An
attribute with a `cfg_attr` payload that does not parse is a violation,
because the lint cannot check it. An attribute in front of an item that the
parser keeps as tokens is checked too. A raw identifier (`r#deprecated`, `r#allow`) is
the same identifier. The scan is a `syn` AST walk, and it covers macro token
streams: the body of a `macro_rules!` definition and the token stream of a
macro invocation, at any node position and at any nesting depth, are scanned
for the attribute spellings the predicates already know. The scan is
token-level: it descends into every nested group, it never enters a string
literal, and a token sequence is an attribute only when a `#` punct is
followed by an optional `!` and a bracket group whose tokens parse as one
`Meta`. A sequence that does not parse as one `Meta` — a matcher pattern, a
token-matching invocation such as `assert_eq!` — yields no finding. An
attribute path or argument substituted from a macro metavariable
(`#[$m]`, `#[allow($l)]`) is not a concrete spelling and is not scanned; a
`cfg_attr` whose payload is a metavariable does not parse and is a
violation. A finding
inside a macro body SHALL report the file and the line of the attribute as it
appears in the macro body and SHALL state that the attribute is inside a
macro body. An attribute text that a string
literal or a doc comment spells is not an attribute, so suppression-shaped
text inside the lint's own fixtures does not self-flag; a doc comment inside
a macro body is a `doc` attribute and matches no predicate. A valid marker is a
line comment `// allow-deprecated: <reason>`
in code context, in one of two positions: on the first source line of the
attribute, or on the line directly above that line as a comment-only line.
Marker text inside a string literal or inside a block comment is not a marker.
A block comment follows Rust's nesting rule: it closes only when the nesting
depth returns to zero, so text after the inner close of a nested block
comment is still comment context until the outer terminator. A lifetime
apostrophe is not a char-literal opener: an apostrophe whose next character
is Unicode-alphabetic, or `_` for the anonymous lifetime, and whose
character after that is neither an apostrophe nor a backslash, keeps the
scanner in code context, whatever the character's script, and a string
literal later on that line stays string context. The predicate is a
practical near-superset of the identifier-start property the Rust reference
defines and differs from it on a few exotic code points. An apostrophe
followed by a backslash opens an escape and is a char-literal opener; an
apostrophe whose next character fails the lifetime predicate opens a char
literal, as before.
A suppression spelled inside a macro body follows the same marker rule: the
marker sits on the attribute's first source line or on the comment-only line
directly above it, at its position in the macro body. A marked macro-body
suppression passes and counts as one marked suppression against the ratchet.
The reason text SHALL contain at least one character that is not whitespace.
One marker line SHALL belong to one suppression. A suppression SHALL take the
marker on its own line first, and then the marker on the line directly above.
Each violation SHALL report the file, the line of the attribute, and the marker
format.

#### Scenario: Marked suppression passes

- **GIVEN** a source file with the lines `// allow-deprecated: legacy re-export` and `#[allow(deprecated)]`, and a second suppression `#[allow(deprecated)] // allow-deprecated: legacy test`
- **WHEN** the lint scans the file
- **THEN** it reports no violation

#### Scenario: Unmarked suppression fails naming file and line

- **GIVEN** a source file with `fn a() {}` on line 1 and `#[allow(deprecated)]` on line 2, with no marker on line 1 or line 2
- **WHEN** the lint scans the file
- **THEN** it reports one violation with the file name, line 2, and a snippet that contains `// allow-deprecated: <reason>`

#### Scenario: Empty reason fails

- **GIVEN** a source file with `#[allow(deprecated)] // allow-deprecated:` and no reason text
- **WHEN** the lint scans the file
- **THEN** it reports one violation for that attribute

#### Scenario: `cfg_attr` form follows the same rules

- **GIVEN** a marked `#[cfg_attr(feature = "x", allow(deprecated))]` and, in a separate scan, the same attribute with no marker
- **WHEN** the lint scans each source
- **THEN** the marked form reports no violation and the unmarked form reports one violation

#### Scenario: `expect` form follows the same rules

- **GIVEN** a source file with `#[expect(deprecated)]` and no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation

#### Scenario: `cfg_attr` with a boolean condition follows the same rules

- **GIVEN** a source file with `#[cfg_attr(true, allow(deprecated))]` and no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation

#### Scenario: A marked `cfg_attr` with a boolean condition counts

- **GIVEN** a source file with the lines `// allow-deprecated: legacy` and `#[cfg_attr(false, allow(deprecated))]`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: A marker directly after a block comment is a marker

- **GIVEN** a source file with the line `#[allow(deprecated)] /*x*/// allow-deprecated: real`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: Raw identifier spellings follow the same rules

- **GIVEN** a source file with `#[allow(r#deprecated)]` and, in a separate scan, a source file with `#[r#allow(deprecated)]`, with no marker
- **WHEN** the lint scans each source
- **THEN** it reports one violation for each source, on line 1

#### Scenario: A marked raw identifier suppression counts

- **GIVEN** a source file with the lines `// allow-deprecated: legacy` and `#[r#expect(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: Nested `cfg_attr` follows the same rules

- **GIVEN** a source file with `#[cfg_attr(all(), cfg_attr(all(), allow(deprecated)))]` and no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1
- **GIVEN** the same attribute with the line `// allow-deprecated: legacy` directly above it
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: A `cfg_attr` payload with commas inside angle brackets follows the same rules

- **GIVEN** a source file with `#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]` and no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1
- **GIVEN** the same attribute with the line `// allow-deprecated: legacy` directly above it
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: A comparison inside a `cfg_attr` payload item is not a separator

- **GIVEN** a source file with `#[cfg_attr(any(), doc = 1 < 2, allow(deprecated))]` and no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1
- **GIVEN** the same attribute with the line `// allow-deprecated: legacy` directly above it
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: A `cfg_attr` payload that does not parse is a violation

- **GIVEN** a source file with `#[cfg_attr(any(), allow(deprecated) junk)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation whose snippet states that the payload does not parse

#### Scenario: A marker after a byte-order mark or a shebang is a marker

- **GIVEN** a source file that starts with a byte-order mark (U+FEFF), then the line `// allow-deprecated: external API`, then `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression
- **GIVEN** a source file that starts with a shebang line, then the line `// allow-deprecated: external API`, then `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: An attribute on an item that the parser keeps as tokens follows the same rules

- **GIVEN** a source file with `#[allow(deprecated)]` on line 1 and `pub use {::std::sync::ONCE_INIT};` on line 2, an item that `syn` keeps as tokens
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1
- **GIVEN** the same item with the line `// allow-deprecated: legacy` directly above the attribute
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression
- **GIVEN** a scanned tree with four marked suppressions and this unmarked suppression, and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** it reports one violation, on line 13

#### Scenario: A suppression inside a `macro_rules!` body is flagged

- **GIVEN** a source file whose `macro_rules! helper` body spells `#[allow(deprecated)]` on the attribute's own line, with no marker on that line or the line directly above
- **WHEN** the lint scans the file
- **THEN** it reports one violation naming the file and the line of the attribute as it appears in the macro body, and the snippet states that the attribute is inside a macro body

#### Scenario: A suppression inside a macro invocation is flagged

- **GIVEN** a source file with a macro invocation whose token stream spells `#[allow(deprecated)]` in front of an item, with no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation naming the file and the line of the attribute as it appears in the invocation, and the snippet states that the attribute is inside a macro body

#### Scenario: An inner suppression inside a macro body is flagged

- **GIVEN** a source file whose `macro_rules!` body spells `mod m { #![allow(deprecated)] }`, with no marker
- **WHEN** the lint scans the file
- **THEN** it reports one violation on the line of `#![allow(deprecated)]`, and the snippet states that the attribute is inside a macro body

#### Scenario: A marked suppression inside a macro body passes and counts

- **GIVEN** a source file whose `macro_rules!` body holds the lines `// allow-deprecated: legacy Foo::bar` and `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression against the ratchet

#### Scenario: An attribute text inside a string literal in a macro body stays invisible

- **GIVEN** a source file whose `macro_rules!` body assigns the string `"#[allow(deprecated)]"` to a variable
- **WHEN** the lint scans the file
- **THEN** it reports no violation and counts no suppression

#### Scenario: A token-matching macro invocation is not flagged

- **GIVEN** a source file whose body invokes a token-matching macro such as `assert_eq!(1 + 1, 2)` and defines no attribute spelling
- **WHEN** the lint scans the file
- **THEN** it reports no violation

#### Scenario: A doc comment inside a macro body is not flagged

- **GIVEN** a source file whose `macro_rules!` body holds a doc comment line above a function the macro defines
- **WHEN** the lint scans the file
- **THEN** it reports no violation

#### Scenario: A clippy-namespaced allow inside a macro body is not a suppression

- **GIVEN** a source file whose `macro_rules!` body spells `#[allow(clippy::deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports no violation and counts no suppression

#### Scenario: The lint's own tree does not self-flag after the macro scan

- **GIVEN** the lint's own workspace tree, whose fixtures spell attribute text inside string literals and doc comments
- **WHEN** the lint scans the whole tree
- **THEN** it reports no violation, and the marked count equals the ratchet value

#### Scenario: Marker above marks only the next suppression

- **GIVEN** the lines `// allow-deprecated: first`, `#[allow(deprecated)]`, `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the third line

#### Scenario: One marker line does not mark two suppressions

- **GIVEN** the lines `// allow-deprecated: first` and `#[allow(deprecated)] #[cfg_attr(feature = "x", allow(deprecated))]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the second line

#### Scenario: Two markers on one line mark two suppressions

- **GIVEN** the lines `// allow-deprecated: first` and `#[allow(deprecated)] #[cfg_attr(feature = "x", allow(deprecated))] // allow-deprecated: second`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, because each suppression holds one marker

#### Scenario: Marker text in a string literal is not a marker

- **GIVEN** a source file with `#[expect(deprecated, reason = "// allow-deprecated: fake")]` on line 1
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1

#### Scenario: Marker text in a block comment is not a marker

- **GIVEN** the lines `/*`, `// allow-deprecated: fake`, `*/`, `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the fourth line

#### Scenario: Marker text in a nested block comment is not a marker

- **GIVEN** the lines `/* /* inner */`, `// allow-deprecated: fake */`, `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the third line — the second line starts inside the outer block comment, which closes only at that line's `*/`, so its marker-shaped text is not a marker

#### Scenario: Text after an inner block-comment close stays in comment context

- **GIVEN** the lines `/* outer /* inner */ // allow-deprecated: fake */` and `#[allow(deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the second line — the marker-shaped text sits after the inner `*/` but inside the outer comment, which closes only at the final `*/` of the first line

#### Scenario: A marker directly after a nested block comment is a marker

- **GIVEN** a source file with the line `#[allow(deprecated)] /* /*x*/ */ // allow-deprecated: real`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression — the nested comment's depth returns to zero mid-line and the following line comment is code context again

#### Scenario: Marker-shaped text after a non-ASCII lifetime stays inside the string literal

- **GIVEN** a source file with the line `#[allow(deprecated)] fn f<'αβ>() { let _ = "'// allow-deprecated: fake"; }`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1 — the apostrophe of `'αβ` opens a lifetime, not a char literal, so the string literal that follows stays string context and its marker-shaped content is not a marker

#### Scenario: A suppression after a non-ASCII lifetime still takes a marker

- **GIVEN** the lines `// allow-deprecated: legacy Greek lifetime test` and `#[allow(deprecated)] fn g<'α>() {}`
- **WHEN** the lint scans the file
- **THEN** it reports no violation, and the suppression counts as one marked suppression

#### Scenario: The walk covers the workspace

- **GIVEN** a scanned tree with one marked suppression in each of the six root directories `crates/`, `bridges/`, `scripts/`, `examples/`, `benchmarks/`, and `fuzz/`, and a ratchet value equal to their total
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits 0, because the marked count across all roots equals the ratchet value

#### Scenario: A suppression outside `crates/` is flagged

- **GIVEN** a source file under `examples/` with `#[allow(deprecated)]` and no marker
- **WHEN** the lint scans the tree
- **THEN** it reports one violation with that file name and the line of the attribute

#### Scenario: A declared `deprecated` outside `crates/` is flagged

- **GIVEN** a source file under `scripts/` with `#[deprecated]`
- **WHEN** the lint scans the tree
- **THEN** it reports one violation, on the line of `#[deprecated]`

#### Scenario: The lint's own fixtures do not self-flag

- **GIVEN** the lint's own source file under `scripts/xtask/src/`, whose test fixtures spell `#[allow(deprecated)]`-shaped attribute text inside string literals and doc comments
- **WHEN** the lint scans that file
- **THEN** it reports no violation for the literal and prose spellings

#### Scenario: A missing root directory is not an error

- **GIVEN** a scanned tree where `bridges/` and `fuzz/` do not exist and the marked count equals the ratchet value
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits 0

### Requirement: The marked count must equal the ratchet value

The file `scripts/xtask/ratchet-allow-deprecated.max` SHALL hold exactly one
integer line, the ratchet value. After the rc-rgajy audit (2026-11-28) the
value is 1: exactly one marked suppression remains, the
`resources_subscribe_declines` test that calls the deprecated rmcp
`subscribe` method on purpose. When the scan reports no violation, the
command SHALL compare the marked count across all scanned roots with the
ratchet value.
The command SHALL exit non-zero when the two numbers differ. A missing ratchet
file, a ratchet file without an integer line, and a ratchet file with more than
one data line SHALL also exit non-zero. The command SHALL report per-site
violations before it reports a ratchet mismatch. The command SHALL count marked
suppressions. It SHALL NOT compare their locations with the site list in the
header of the ratchet file.

#### Scenario: Count above ratchet fails naming the file

- **GIVEN** five marked suppressions in the scanned tree and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits non-zero, and the message contains `ratchet-allow-deprecated.max` and `suppressions: 5; ratchet value: 4`

#### Scenario: Count below ratchet fails as stale

- **GIVEN** three marked suppressions in the scanned tree and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits non-zero, the message contains `ratchet-allow-deprecated.max` and `suppressions: 3; ratchet value: 4`, and it tells the reader to shrink the file to 3

#### Scenario: Count equal to ratchet passes

- **GIVEN** four marked suppressions in the scanned tree and ratchet value 4
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits 0

#### Scenario: Missing ratchet file fails

- **GIVEN** a scanned tree with no violation and no `scripts/xtask/ratchet-allow-deprecated.max`
- **WHEN** the lint runs
- **THEN** it returns an error that names `ratchet-allow-deprecated.max`

#### Scenario: Ratchet file without an integer fails

- **GIVEN** a `scripts/xtask/ratchet-allow-deprecated.max` that contains comment lines only
- **WHEN** the lint runs
- **THEN** it returns an error that names `ratchet-allow-deprecated.max`

#### Scenario: Ratchet file with more than one data line fails

- **GIVEN** a `scripts/xtask/ratchet-allow-deprecated.max` whose data lines are `4` and `5`
- **WHEN** the lint runs
- **THEN** it returns an error that names `ratchet-allow-deprecated.max`

#### Scenario: The ratchet counts suppressions across all roots

- **GIVEN** one marked suppression in `crates/` and one marked suppression in `fuzz/`, and ratchet value 2
- **WHEN** `cargo xtask lint-no-deprecated` runs
- **THEN** the command exits 0, and a ratchet value of 3 fails it as stale

### Requirement: Declared deprecated attributes stay flagged

The command SHALL continue to flag each declared `#[deprecated]` attribute in
the bare form, in the `deprecated(since = "..")` form, and in the `cfg_attr`
form of each. A raw identifier spelling (`r#deprecated`) and a `cfg_attr`
payload at any nesting depth follow the same rule. The macro-body token scan
follows the same rule: a `#[deprecated]` spelling inside a `macro_rules!`
definition body or inside a macro invocation token stream is flagged like any
other declaration, on the line where the attribute appears in the macro body.
A marker SHALL NOT suppress
a declaration. The declaration check and the suppression check SHALL run
independently. An attribute that is both a declaration and a suppression SHALL
report one violation for each.

#### Scenario: Declaration forms stay flagged

- **GIVEN** a source file with `#[deprecated]`, `#[deprecated(since = "0.1.0")]`, and `#[cfg_attr(feature = "x", deprecated)]`, each on a different item
- **WHEN** the lint scans the file
- **THEN** it reports one violation for each of the three attributes, on the line of that attribute

#### Scenario: A declaration inside a `macro_rules!` body is flagged

- **GIVEN** a source file whose `macro_rules!` body spells `#[deprecated]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the line of the attribute as it appears in the macro body, with a snippet that holds the source line and states that the attribute is inside a macro body

#### Scenario: Marker does not suppress a declaration

- **GIVEN** the lines `// allow-deprecated: keep` and `#[deprecated]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the line of `#[deprecated]`

#### Scenario: An attribute that declares and suppresses reports both

- **GIVEN** a source file with `#[cfg_attr(unix, deprecated, allow(deprecated))]` and no marker
- **WHEN** the lint scans the file
- **THEN** it reports two violations on the line of that attribute: one for the declaration with the source line as snippet, and one for the suppression with the marker format in the snippet

#### Scenario: `cfg_attr` with a boolean condition declares

- **GIVEN** a source file with `#[cfg_attr(true, deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on the line of that attribute

#### Scenario: Raw identifier and nested `cfg_attr` declarations are flagged

- **GIVEN** a source file with `#[r#deprecated]` and, in a separate scan, a source file with `#[cfg_attr(all(), cfg_attr(all(), deprecated))]`
- **WHEN** the lint scans each source
- **THEN** it reports one violation for each source, on line 1, with the source line as snippet

#### Scenario: A declaration in a `cfg_attr` payload with angle brackets is flagged

- **GIVEN** a source file with `#[cfg_attr(any(), deprecated, doc = f::<u8, u16>())]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1, with the source line as snippet

#### Scenario: A declaration after a comparison in a `cfg_attr` payload is flagged

- **GIVEN** a source file with `#[cfg_attr(any(), doc = 1 < 2, deprecated)]`
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1, with the source line as snippet

#### Scenario: A declaration on an item that the parser keeps as tokens is flagged

- **GIVEN** a source file with `#[deprecated]` on line 1 and `pub use {::std::sync::ONCE_INIT};` on line 2
- **WHEN** the lint scans the file
- **THEN** it reports one violation, on line 1, with the source line as snippet

### Requirement: A marker's reason names the deprecated item

A valid marker's reason SHALL name the deprecated item the suppression
silences: the item, method, or trait whose deprecation would otherwise
produce the warning. A placeholder reason that names no deprecated item —
such as a seed marker that defers the choice to a future audit — SHALL NOT
be kept: the site is deleted, or the reason is rewritten to name the item
when the audit proves the warning is real. The lint does not parse the
reason for a name; this requirement is enforced at audit and review time.

#### Scenario: A marker that names the deprecated item conforms

- **GIVEN** the marked suppression `resources_subscribe_declines`, whose marker reason names the rmcp `subscribe` method as the deprecated item it silences
- **WHEN** the site is audited
- **THEN** the marker conforms and the suppression stays marked

#### Scenario: A placeholder reason does not conform

- **GIVEN** a suppression whose marker reason is a seed placeholder that names no deprecated item
- **WHEN** the site is audited and the owning crate compiles with no deprecation warning
- **THEN** the attribute and the marker are deleted, and the ratchet is shrunk by one

