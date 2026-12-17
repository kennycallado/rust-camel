## ADDED Requirements

### Requirement: Unsupported template env syntax is rejected at load

Discovery SHALL scan template-body text (`templates[*].routes` in YAML and
JSON documents) at every yaml/yml/json document it loads, BEFORE pass-1 env
interpolation, without any raw-text prefilter. The scan reads:

- YAML: the decoded scalar values of the raw document tree, descending into
  tagged nodes. Its soundness rests on LITERAL-TOKEN PRESERVATION under
  decoding, not parity preservation: a contiguous literal `${env:NAME{{`
  inside the content of a successfully parsed, located string scalar
  survives decoding, while decoding can introduce additional matches or
  change dollar parity (escapes produce `$`/`{` characters). The tree-walk
  band rule is therefore parity-based, and the tagged band rule is
  parity-free.
- JSON: the raw source bytes of string values located structurally — the
  bytes pass 1 splices (decoded views change dollar parity under escapes).

The reject rules per band:

- YAML tree-walk band (the default): `${env:` where the run of `$`
  immediately before `{` has odd length (an unescaped token) followed by a
  name segment matching the env-name grammar followed by `{{`.
- YAML tagged/raw-splice fallback band: when the document contains any
  tagged scalar (pass 1 sends the whole text to the raw whole-text splice),
  the rule is parity-FREE — any decoded `${env:` token with the name segment
  followed by `{{` is rejected whatever the `$`-run length, with error
  message "tagged scalar: escape parity not evaluated; remove the tag or the
  token". The parity-free rule follows from literal-token preservation: no
  token authored on the wire escapes the decoded view, so the band rule
  misses nothing wire-authored. The accepted cost, stated here as
  owner-accepted: an intentionally even-escaped token inside a tagged
  document is over-rejected (decoding-created matches).
- JSON: the raw source bytes of string values located structurally (decoded
  views change dollar parity under escapes). Unquoted fragments matching the
  pass-1 splice grammar are skipped (never resolved) at any structural
  position. GUARANTEE: every offending string located BEFORE the first
  unquoted fragment that is not spliceable is rejected. STATED MISS CLASS:
  strings after such a fragment (e.g. `${env:Q}$x${env:Q}`) are not scanned;
  that document's load result then depends on its env values. When the
  scanner stops at a non-spliceable fragment it emits one `debug!` message;
  no new error variant is introduced.

The rejection SHALL be reported as one `MaterializationFailures` aggregate
error — one failure per offending string, each carrying the template id, the
file, and the nested `TemplateError::InvalidBody` variant — and SHALL NOT
surface as top-level `DiscoveryError::Env`. Even `$` runs (outside the YAML
tagged band), plain `${env:X}` tokens without `{{`, and minijinja `source`
values keep today's behavior; a minijinja `source` value is exempt only in
its own expression mapping — sibling values of that mapping are scanned.
Mapping keys are out of scope. The scan is read-only: byte ranges are
temporary, exist only to locate strings at collection time, and no scan
state is carried across pass-1 interpolation; pass-1 output is never scanned
for the reject decision.

Out of scope, and still unsupported: env tokens created by parameter values
(e.g. `dollar: "$"`), resolving templated env names (the token is rejected,
never resolved), and tokens occurring outside template bodies. The full
origin-aware post-materialization interpolation remains out of scope.

> Owner ruling 2026-12-17 (e_opus): settled surface ratified, do not
> redesign. Review only (1) the parity-free reject rule in the YAML tagged
> fallback band and its decoded ⊇ wire argument, and (2) the JSON miss class
> at the first non-spliceable fragment, stated as a non-guarantee.
> Over-rejection in (1) and the fail-open miss in (2) are owner-accepted and
> are not findings.

#### Scenario: unescaped token in a YAML template body is rejected naming template and file

- **GIVEN** a YAML document whose template `tpl-a` has a route
  `from: "timer:${env:X_{{p}}}"` and an instance supplying `p`
- **WHEN** discovery loads the file
- **THEN** loading fails with a `MaterializationFailures` error whose single
  failure names template `tpl-a` and the file, with the nested
  `TemplateError::InvalidBody` variant

#### Scenario: unescaped token in a JSON template body is rejected the same way

- **GIVEN** a JSON document whose template `tpl-j` carries the same token in a
  route URI
- **WHEN** discovery loads the file
- **THEN** loading fails with the same aggregate shape naming `tpl-j` and the file

#### Scenario: JSON dollar parity is counted on source bytes

- **GIVEN** a JSON template body whose URI string is written as
  `"\u0024${env:X_{{p}}}"` (one literal `$` on the wire)
- **WHEN** discovery loads the document
- **THEN** loading fails — the decoded two-`$` view does not mask the single
  unescaped wire dollar

#### Scenario: a JSON string with no literal wire dollar is not rejected

- **GIVEN** a JSON template body whose URI string is written as
  `"\u0024{env:X_{{p}}}"` (no literal `$` before `{` on the wire)
- **WHEN** discovery loads the document
- **THEN** loading keeps today's behavior (the odd decoded dollar is not
  scanned as an authored escape)

#### Scenario: splice-compatible value position still scanned

- **GIVEN** a JSON document that is not valid strict JSON because of an
  unquoted `"port": ${env:PORT:-8084}` value, beside a template URI carrying
  the unescaped token
- **WHEN** discovery loads the document (the splice repairs the port value today)
- **THEN** loading fails with the aggregate rejection — the scan is not
  skipped for splice-repairable documents

#### Scenario: spliceable fragment in a member position still scanned

- **GIVEN** a JSON document shaped `{ ${env:EMPTY:-} "templates": [ ... ] }`
  with `EMPTY` unset and a template URI carrying the unescaped token
- **WHEN** discovery loads the document (the splice erases the member-position
  fragment today and the document loads)
- **THEN** loading fails with the aggregate rejection naming the template and
  the file

#### Scenario: escaped YAML spelling is rejected without a raw marker

- **GIVEN** a YAML template body whose URI is written
  `from: "timer:${\u0065nv:X_{{p}}}"` — it decodes to the offending token and
  carries no literal `{env:` bytes on disk
- **WHEN** discovery loads the document
- **THEN** loading fails with the aggregate rejection, and adding an
  unrelated comment containing `{env:` to the document does not change the
  outcome

#### Scenario: tagged YAML scalar rejects a wire-odd, decoded-even token

- **GIVEN** a YAML template body whose URI is written
  `from: !custom "timer:\u0024${env:X_{{p}}}"` — the tag sends pass 1 to the
  raw-splice band, and the token is wire-odd (one literal wire dollar) but
  decoded-even
- **WHEN** discovery loads the document
- **THEN** loading fails with the parity-free band rejection ("tagged
  scalar: escape parity not evaluated; remove the tag or the token") — an
  intended rejection, since the token is wire-odd

#### Scenario: JSON strings after the first non-spliceable fragment are a stated miss class

- **GIVEN** a JSON document whose top-level `"$schema":
  ${env:Q}$x${env:Q}` fragment (injected lookup `Q` resolving to a double
  quote, so the splice repairs it) precedes the `templates` section, whose
  template URI carries the unescaped token
- **WHEN** discovery loads the document
- **THEN** the scan stops at the fragment (one `debug!` emitted) and the
  document's load result is whatever today's splice produces — the miss is
  the owner-accepted non-guarantee, and no assertion of load failure is made

#### Scenario: JSON strings before the first non-spliceable fragment are still guaranteed

- **GIVEN** the same top-level `"$schema": ${env:Q}$x${env:Q}` fragment
  placed AFTER the `templates` section whose template URI carries the
  unescaped token
- **WHEN** discovery loads the document
- **THEN** loading fails with the aggregate rejection — the guarantee covers
  every offending string before the stop

#### Scenario: even dollar runs pass unchanged

- **GIVEN** template bodies containing `$${env:X_{{p}}}` and `$$$${env:X_{{p}}}`
  with an instance supplying `p: svc`, in a document without tagged scalars
- **WHEN** discovery loads the document
- **THEN** loading succeeds and the materialized routes keep today's byte
  behavior: `timer:${env:X_svc}` and `timer:$${env:X_svc}` respectively

#### Scenario: plain env token without mustache keeps current behavior

- **GIVEN** a template body containing `${env:OK}` with no `{{` in the token
  and an injected lookup resolving `OK`
- **WHEN** discovery loads the document
- **THEN** loading succeeds and the resolved value lands exactly as today

#### Scenario: minijinja source is exempt but a sibling in the same mapping is not

- **GIVEN** a template whose route step is an expression object with
  `language: minijinja`, a clean `source`, and a sibling string value in the
  same mapping carrying the unescaped token
- **WHEN** discovery loads the document
- **THEN** the `source` value is not scanned, and the failure names the
  sibling string

#### Scenario: rejection goes through the materialization aggregate

- **GIVEN** a document with an offending template body
- **WHEN** discovery reports the failure
- **THEN** the error variant is `MaterializationFailures` with class
  `materialization_failures` and the nested `TemplateError::InvalidBody`
  variant, and the variant is not `DiscoveryError::Env`

#### Scenario: tokens outside template bodies are not rejected

- **GIVEN** a plain route document (no `templates` section) whose route URI
  contains the same unescaped token
- **WHEN** discovery loads the file
- **THEN** loading keeps today's behavior (no load-time rejection)
