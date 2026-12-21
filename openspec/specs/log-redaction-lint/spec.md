# log-redaction-lint Specification

## Purpose
The `lint-log-redaction` check. It redeems sensitive identifier arguments only
in redact call shape, documents its detection blind spots, keeps a fixed
sensitive-name set and its escape hatches, and detects terminal value-exposing
call chains.
## Requirements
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

### Requirement: Binding-local redemption for message captures

For a sensitive identifier capture (`{url}` and peers) inside a log macro
message literal, the lint SHALL redeem the capture only when the argument
segment that binds the captured identifier (`url = <expr>`) itself satisfies
the call-shape redemption predicate. A redact identifier or call anywhere else
in the macro SHALL NOT redeem the capture. A sensitive capture with no binding
segment in the macro (implicit capture of a local) SHALL be a violation.

#### Scenario: capture redeemed by its own binding segment

- **GIVEN** `debug!("at {url}", url = redact_url(&u))`
- **WHEN** the lint scans the macro
- **THEN** no violation is reported

#### Scenario: capture not redeemed by unrelated redact call

- **GIVEN** `debug!("at {url}", url = raw, other = redact_seed(x))` — a
  redact call in a segment that does not bind `url`
- **WHEN** the lint scans the macro
- **THEN** it reports a message-capture violation

#### Scenario: implicit capture is unredeemable

- **GIVEN** `debug!("at {url}")` with no `url = ...` binding segment in the
  macro (implicit capture of the raw local) and a redact call in an unrelated
  argument
- **WHEN** the lint scans the macro
- **THEN** it reports a message-capture violation

#### Scenario: prose words in message literals do not fire

- **GIVEN** a message literal `"direct endpoint created"` (English prose, no
  `{ident}` capture)
- **WHEN** the lint scans the macro
- **THEN** no violation is reported — message-literal detection is
  `{ident}`-capture-regex only, never substring word matching

### Requirement: Sensitive identifier set

The lint's sensitive value-identifier set SHALL contain exactly the
workspace-sensitive names: `url`, `uri`, `base_url`, `db_url`,
`jdbc_url`, `broker_url`, `connection_string`, `dsn`, `config`,
`endpoint`, `address`, `host`, `remote`. Matching SHALL be
exact-identifier and leaf-or-standalone: object position
(`config.topic`) is not a hit — unless the chain terminates in a
value-exposing method call (see "Terminal value-exposing method calls
are detected"); standalone (`%host`), field name (`address = ...`),
and leaf (`self.remote`) are. The message-capture regex alternation
SHALL contain the same names.

#### Scenario: endpoint field name is caught

- **GIVEN** a log macro argument `endpoint = %value` with no redact call
- **WHEN** the lint scans the segment
- **THEN** it reports a violation

#### Scenario: host leaf access is caught

- **GIVEN** a log macro argument `host = %self.host` with no redact call
- **WHEN** the lint scans the segment
- **THEN** it reports a violation

#### Scenario: suffixed variants are not caught

- **GIVEN** log macro arguments referencing `remote_addr`, `host_name`, or
  `endpoint_id`
- **WHEN** the lint scans the segments
- **THEN** no violation is reported (exact-identifier matching)

#### Scenario: qualified sensitive leaf is caught

- **GIVEN** a log macro argument `host = %config.host` — `config` merely
  qualifies the leaf, and `host` is the sensitive leaf identifier
- **WHEN** the lint scans the segment
- **THEN** it reports a violation

#### Scenario: object position is not caught

- **GIVEN** a log macro argument referencing `config.topic` (sensitive
  identifier in object position qualifying a benign leaf)
- **WHEN** the lint scans the segment
- **THEN** no violation is reported

#### Scenario: captures resolve independently

- **GIVEN** `debug!("{url} {uri}", url = redact_url(&u), uri = raw)` — the
  `url` binding is redeemed but the `uri` binding is not
- **WHEN** the lint scans the macro
- **THEN** it reports a violation for the `uri` capture only; each matched
  sensitive capture is resolved against its own binding segment
  independently

#### Scenario: capture of an extended name is caught

- **GIVEN** a message literal `"bound to {address}"` with no redeeming
  binding segment
- **WHEN** the lint scans the macro
- **THEN** it reports a message-capture violation

### Requirement: Escape hatches and corpus state preserved

The escape hatches SHALL keep their semantics: `// allow-log-redaction` on
the macro's start line, and `scripts/xtask/allowlist-log-redaction.txt`
entries (`<relative path>:<line>`). After this change lands, the lint SHALL
report zero violations on the workspace corpus; every allowlist entry added
by this change SHALL carry a justification comment stating why the logged
value is credential-free.

#### Scenario: inline escape hatch still suppresses

- **GIVEN** a macro with a sensitive argument and `// allow-log-redaction`
  on its start line
- **WHEN** the lint scans the file
- **THEN** no violation is reported

#### Scenario: full corpus is clean after remediation

- **GIVEN** the workspace source corpus (non-test `src/**/*.rs`, excluding
  `scripts/xtask`, `target`, `.worktrees`)
- **WHEN** `cargo xtask lint-log-redaction` runs after this change and its
  corpus remediation
- **THEN** it reports OK (0 violations)

### Requirement: Terminal value-exposing method calls are detected

The lint SHALL treat a sensitive identifier in object position of a
terminal value-exposing call chain as a hit. A call is value-exposing
when the method returns or exposes the value itself — the bounded set
`clone`, `to_owned`, `into_owned`, `to_string`, `as_str`, `as_bytes`,
`to_vec`, `as_ref`, `borrow`, `deref`, `into` (a copy, a content view,
a handle/reference, or a direct conversion; never a transformation or
an aggregate). The chain is terminal when every `.`-link after the
sensitive identifier is an exposing method call and the final call's
argument group ends the argument segment — the logged value is then
the chain's return, i.e. the sensitive value. Such a segment SHALL be
a violation unless redeemed by a redact call shape (existing
redemption rules apply). The set stays bounded by design:
value-transforming methods (`url.to_lowercase()`), non-exposing
queries (`config.len()`), and chains broken by a non-exposing link
(`url.as_str().len()` — derived aggregates) SHALL NOT be hits, nor
SHALL turbofish call forms (`url.into::<String>()`, where the `::Ty`
tokens sit between method and group).

#### Scenario: clone exposure is caught

- **GIVEN** a log macro argument `location = %self.url.clone()` with no
  redact call (benign binding key; the sensitive identifier is in
  object position of a terminal clone call)
- **WHEN** the lint scans the segment
- **THEN** it reports a violation — the clone returns the value itself,
  so the sensitive value flows to the sink

#### Scenario: to_string on a bare argument is caught

- **GIVEN** `info!("connecting {}", url.to_string())` — the exposure is
  the entire bare argument value
- **WHEN** the lint scans the segment
- **THEN** it reports a violation

#### Scenario: as_str exposure is caught

- **GIVEN** a log macro argument `location = %url.as_str()` with no
  redact call
- **WHEN** the lint scans the segment
- **THEN** it reports a violation

#### Scenario: chained exposure is caught

- **GIVEN** a log macro argument `location = %self.url.clone().as_str()`
  — every `.`-link is an exposing call and the final group ends the
  segment
- **WHEN** the lint scans the segment
- **THEN** it reports a violation — the chain returns the sensitive
  value itself

#### Scenario: benign query method on sensitive object is not caught

- **GIVEN** a log macro argument `count = %config.len()` — `len` is not
  in the value-exposing set; the logged value is a count, not the
  config
- **WHEN** the lint scans the segment
- **THEN** no violation is reported

#### Scenario: chain broken by a non-exposing link is not caught

- **GIVEN** a log macro argument `len = %url.as_str().len()` — the
  non-exposing `len` link breaks the chain; the logged value is the
  derived length
- **WHEN** the lint scans the segment
- **THEN** no violation is reported

#### Scenario: redact call shape still redeems an exposed value

- **GIVEN** a log macro argument `location = %redacted_url(self.url.clone())`
- **WHEN** the lint scans the segment
- **THEN** no violation is reported — existing redemption rules apply

### Requirement: Documented detection blind spots

The lint's span-local token-walk contract SHALL document (not detect)
the following consumption shapes, which can carry a sensitive value
without a violation: a sensitive value nested inside a parenthesized
group (`(url)`, `helper(url)`); a `{ident}` capture nested inside a
`format!` argument passed to the log macro; dotted captures
(`{conn.url}`); and redemption breadth — any identifier containing
`redact` followed by a parenthesized group redeems its segment,
including boolean predicates such as `should_redact(x)`. The
pre-existing structural blind spots (`span!` / `*_span!` field sets,
aliased macro imports, non-tracing sinks) remain documented in the
lint's module documentation. Terminal value-exposing call chains
(`self.url.clone()`, `url.as_str().to_string()`) are DETECTED
(see "Terminal value-exposing method calls are detected"); the
remaining method-chain blind spots are value-transforming calls
(`url.to_lowercase()`), chains broken by a non-exposing link
(`url.as_str().len()`), turbofish call forms
(`url.into::<String>()`), and exposure chains continued by further
segment tokens (binary-operator continuation, e.g.
`self.url.clone() + "/health"`). Tracked as bd rc-cgen3.

#### Scenario: redact-named boolean predicate redeems

- **GIVEN** a log macro argument
  `location = if should_redact(&u) { u.clone() } else { u.clone() }` (a
  non-sensitive binding key whose segment contains a redact-named call
  that is only a boolean predicate)
- **WHEN** the lint scans the segment
- **THEN** no violation is reported (any redact-named identifier in call
  shape redeems the segment — documented redemption breadth)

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

