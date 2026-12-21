# log-redaction-lint Delta

## MODIFIED Requirements

### Requirement: Call-shape redact redemption for identifier references

The `lint-log-redaction` xtask SHALL redeem a sensitive-identifier argument
segment only when the segment contains a redact identifier in call shape: an
identifier whose lowercase form contains `redact` immediately followed by its
parenthesized argument group. Redemption SHALL be span-local — an identifier
merely named like a redact helper (bare `redacted_url`), a function-pointer
reference (`map(redact_url)`), or a redact call in a different argument
segment SHALL NOT redeem. The two source violation reasons — the
segment-reference reason and the message-capture reason — SHALL use the
generalized sensitive-set wording, not the legacy "url/uri/config" subset
wording: "sensitive value identifier not wrapped in a redact_* helper — see
ADR-0076" and "message captures a sensitive value identifier not wrapped in
a redact_* helper — see ADR-0076". This wording mandate applies to those two
source reasons only; allowlist-hygiene findings carry rule tags instead.

#### Scenario: bare redact-named ident no longer redeems

- **GIVEN** a log macro argument `url = %redacted_url` where `redacted_url`
  is a bare identifier (no call) holding an unredacted value
- **WHEN** `lint-log-redaction` scans the segment
- **THEN** it reports a violation ("sensitive value identifier not wrapped
  in a redact_* helper — see ADR-0076")

#### Scenario: function-pointer reference no longer redeems

- **GIVEN** a log macro segment containing `redact_url` passed as a value
  (e.g. inside `map(redact_url)`) with no parenthesized call group adjacent
- **WHEN** the segment references a sensitive identifier
- **THEN** the lint reports a violation

#### Scenario: free-function call shape redeems

- **GIVEN** a segment `url = redact_url(&u)`
- **WHEN** the lint scans the segment
- **THEN** no violation is reported for that segment

#### Scenario: path-qualified call shape redeems

- **GIVEN** a segment `url = camel_api::redact::redact_url(&u)`
- **WHEN** the lint scans the segment
- **THEN** no violation is reported for that segment

#### Scenario: method call shape redeems

- **GIVEN** a segment `url = u.to_redacted_string()`
- **WHEN** the lint scans the segment
- **THEN** no violation is reported for that segment

#### Scenario: pre-redacted local outside the macro is not recognized

- **GIVEN** `let url = redact_url(&u);` followed by `debug!(url = %url)`
- **WHEN** the lint scans the macro
- **THEN** it reports a violation, because redemption is span-local; the call
  site must wrap (`%redact_url(&u)`) or use an escape hatch

## ADDED Requirements

### Requirement: Allowlist entry hygiene

The lint SHALL validate every non-comment entry of
`scripts/xtask/allowlist-log-redaction.txt` on each run. Parsing SHALL trim
each line, skip blank and `#` lines, and split at the last colon; an entry is
valid only when the path part is a nonempty workspace-relative path with
no root, prefix, `.`, `..`, or empty segments (checked on the raw
`/`-separated string, since `Path::components` normalizes interior `.`)
and the line part is a canonical decimal
`usize` (digits only, no leading zeros unless the value is exactly `0`).
`:0` parses but can never match a violation (lines are 1-based). Keys SHALL
NOT be normalized: matching stays exact-string between the entry key
(`<path>:<line>` as written) and the violation key built from the macro's
first argument-token line.

An allowlist read error other than `NotFound` SHALL fail the lint; a missing
allowlist file is equivalent to an empty one.

An entry SHALL be reported as a `log-redaction:allowlist-stale` violation,
at the entry's path and line, when no violation was suppressed by exactly
its key during the run; the cause SHALL be best-effort and content-free:
a missing target file SHALL be reported only when established by a
no-follow existence check on the entry path, an out-of-range line SHALL
be reported only when the line count comes from the file content the
scan pass already read, and every other case SHALL state that the key
suppressed nothing. A key consumed by ANY violation suppressed at that
line SHALL NOT be reported
stale. An entry that does not parse SHALL be reported as a
`log-redaction:allowlist-malformed` violation with the `<allowlist>` sentinel
file value and line 0. Hygiene findings SHALL be emitted in allowlist file
order, and their snippets SHALL start with their rule tags so the reporter
can render an allowlist remedy. An empty, missing, or comment-only allowlist
file SHALL produce no hygiene findings.

#### Scenario: valid entry suppresses and is not reported

- **GIVEN** a workspace file with one unredeemed sensitive-value log call at
  line N and an allowlist entry `<relative path>:N`
- **WHEN** the lint scans the workspace
- **THEN** no violation is reported (the call is suppressed and the entry is
  consumed, so it is not stale)

#### Scenario: stale entry with no violation at the key is reported

- **GIVEN** an allowlist entry `<relative path>:3` whose target is a clean
  three-line file with no unredeemed sensitive-value log call
- **WHEN** the lint scans the workspace
- **THEN** it reports exactly one `log-redaction:allowlist-stale` violation
  at that path and line 3, with a cause stating the key suppressed nothing

#### Scenario: missing target file is stale

- **GIVEN** an allowlist entry whose `<relative path>` does not exist under
  the workspace root
- **WHEN** the lint scans the workspace
- **THEN** it reports a `log-redaction:allowlist-stale` violation with the
  target-file-missing cause

#### Scenario: out-of-range line is stale

- **GIVEN** an allowlist file with entries `src/lib.rs:999` and
  `src/lib.rs:0` where `src/lib.rs` is a scanned source file with fewer
  than 999 lines
- **WHEN** the lint scans the workspace
- **THEN** it reports two `log-redaction:allowlist-stale` violations with
  the out-of-range cause (`:0` parses but can never match)

#### Scenario: excluded target is stale with the suppressed-nothing cause

- **GIVEN** `tests/foo.rs` exists and contains an unredeemed
  sensitive-value log call, and an allowlist entry `tests/foo.rs:1`
- **WHEN** the lint scans the workspace
- **THEN** it reports a `log-redaction:allowlist-stale` violation at that
  entry with the suppressed-nothing cause — the file exists, but the lint
  never scans `tests/`, so the key can never be consumed and no
  out-of-range diagnosis is available (the target was never read)

#### Scenario: malformed entries are reported

- **GIVEN** allowlist entries `src/lib.rs` (no colon),
  `src/lib.rs:notanumber`, `src/lib.rs:01`, `src/lib.rs:+1`, `:5` (empty
  path), `src/./lib.rs:5` (interior dot segment), and a line value that
  overflows `usize`
- **WHEN** the lint scans the workspace
- **THEN** each is reported as a `log-redaction:allowlist-malformed`
  violation with file `<allowlist>` and line 0

#### Scenario: key is the first argument-token line of a multiline macro

- **GIVEN** the same unmarked multiline log macro scanned in two separate
  workspaces, one with an allowlist entry on the macro opener line and one
  with an entry on the first argument-token line
- **WHEN** the lint scans each workspace
- **THEN** the opener-line workspace reports the source violation plus one
  stale finding for the unconsumed entry, while the first-argument-line
  workspace reports zero violations (the key line is the first
  argument-token line, not the macro opener or a continuation line)

#### Scenario: empty or missing allowlist is clean; unreadable allowlist fails

- **GIVEN** an empty (comment-only or zero-length) or missing allowlist file
- **WHEN** the lint scans the workspace
- **THEN** no stale or malformed violation is reported
- **GIVEN** instead a non-allowlist read failure at the allowlist path (e.g.
  the path exists as a directory)
- **WHEN** the lint scans the workspace
- **THEN** the lint fails with an error naming the allowlist path
