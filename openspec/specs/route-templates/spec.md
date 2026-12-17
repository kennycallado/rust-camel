# route-templates Specification

## Purpose
Route templates and their materialization. Templated routes compile with the
same security context and stream-cache threshold as direct routes, support
typed parameters and per-instance identity, hash their resolved parameters,
and fail closed with complete diagnostics.
## Requirements
### Requirement: Security context parity for templated routes

The system SHALL compile routes materialized from templates with the same
`SecurityCompileContext` as direct routes in the same discovery run, and
SHALL fail closed when no authenticator is available for a templated route's
`security_policy`.

#### Scenario: secured templated route compiles with real context

- **GIVEN** a template whose route declares `security_policy` with roles and a `templated_routes` instantiation, and a discovery run with a `SecurityCompileContext` containing the authenticator from Camel.toml `[security.native]`
- **WHEN** discovery materializes and compiles the template
- **THEN** the route compiles and exposes a security authenticator

#### Scenario: secured templated route fails closed without context

- **GIVEN** the same template instantiated without any configured authenticator
- **WHEN** discovery materializes and compiles the template
- **THEN** compilation fails with the authenticator-required error

#### Scenario: mixed direct and templated secured routes in one file

- **GIVEN** a file containing a direct secured route and a templated secured route, and a discovery run with a real security context
- **WHEN** discovery completes
- **THEN** both routes are materialized and compiled

### Requirement: Stream-cache threshold parity for templated routes

The system SHALL compile materialized routes with the configured
`stream_cache_threshold`, identical to direct routes.

#### Scenario: configured threshold reaches materialized route steps

- **GIVEN** a template whose route contains a stream-cache step and a discovery run with a non-default threshold
- **WHEN** the template is materialized and compiled
- **THEN** the stream-cache step observes the configured threshold, not the default

### Requirement: Uniform context threading for threshold-less discovery

The system SHALL route threshold-less discovery through the same
security-aware compile path as threshold-carrying discovery, so direct and
templated routes share one default-context semantics.

#### Scenario: threshold-less direct route uses security-aware path

- **GIVEN** a discovery run without an explicit stream-cache threshold
- **WHEN** routes are parsed and compiled
- **THEN** they compile through the security-aware entrypoint with the default threshold and the provided or empty security context

### Requirement: Complete fail-closed template diagnostics

The system SHALL keep startup fail-closed when any templated spec fails
materialization, and SHALL report every materialization failure in the same
run with its error class, template id, and file location preserved.
Parse-level failures of template definitions or templated specs during
template collection (Pass 1) remain first-abort.

#### Scenario: two failing specs both reported

- **GIVEN** a file with two templated specs, both invalid for different reasons
- **WHEN** discovery runs
- **THEN** the run fails and the error output names both specs with their distinct error causes

#### Scenario: distinct error classes for security and body failures

- **GIVEN** one templated spec that fails materialization because its `security_policy` requires an authenticator and none is configured, and another templated spec in the same run whose materialized body is malformed
- **WHEN** discovery reports both failures
- **THEN** the two failures carry distinct error classes (security-required vs invalid-body) instead of both being flattened to invalid-body

### Requirement: Typed template parameters

The system SHALL support declared parameter types (`string`, `number`,
`boolean`, default `string`) where a placeholder occupying a whole scalar
node substitutes with the declared type, and SHALL reject non-coercible
parameter values at resolution time.

#### Scenario: numeric parameter populates numeric field

- **GIVEN** a template parameter declared `type: number` with value `5000`, used as the whole value of a numeric DSL field
- **WHEN** the template is materialized
- **THEN** the field deserializes as the number `5000`

#### Scenario: embedded placeholder remains string-typed

- **GIVEN** a placeholder embedded in a longer string inside the template body
- **WHEN** the template is materialized with a string parameter
- **THEN** the result is textual interpolation

#### Scenario: non-coercible value rejected loudly

- **GIVEN** a parameter declared `type: number` whose provided value is `abc`
- **WHEN** parameters are resolved
- **THEN** resolution fails with an error naming the parameter and the declared type

#### Scenario: typed parameter used whole-node and embedded in the same template

- **GIVEN** a `type: number` parameter used as the entire string value `"{{p}}"` of one field and embedded as `"x{{p}}"` in another string field of the same template
- **WHEN** the template is materialized
- **THEN** the whole-node field deserializes as a JSON number and the embedded field yields a string containing the parameter's textual form

### Requirement: Per-instance route identity

The system SHALL reject a `route_id` override on a multi-route template, and
SHALL allow distinct overrides per instantiation of a single-route template.

#### Scenario: multi-route template with override fails

- **GIVEN** a template producing two routes and an instantiation with `route_id` set
- **WHEN** the template is materialized
- **THEN** materialization fails with a configuration error directing the author to per-route ids

#### Scenario: single-route template instantiated N times

- **GIVEN** a single-route template instantiated three times with distinct `route_id` overrides
- **WHEN** discovery completes
- **THEN** three routes exist with the three distinct ids

### Requirement: Parameter-sensitive source hash

The system SHALL compute the source hash of a materialized route from the
template body, the resolved parameter map, and the effective route id (the
id after any `route_id` override is applied), so reload detection observes
parameter-value and identity changes per instance.

#### Scenario: parameter change triggers reload

- **GIVEN** a running templated route whose instantiation parameter value changes on disk
- **WHEN** the reload diff runs
- **THEN** the instance is detected as changed and reloaded

#### Scenario: unrelated instance untouched

- **GIVEN** two instantiations of the same template where only one parameter value changes
- **WHEN** the reload diff runs
- **THEN** only the affected instance reloads

#### Scenario: override-only instances hash distinctly

- **GIVEN** a single-route template instantiated three times with byte-identical parameters and distinct `route_id` overrides
- **WHEN** the source hash is computed for each materialized route
- **THEN** all three hashes are distinct

### Requirement: Minijinja sources are exempt from route-template placeholder substitution

The system SHALL detect expression objects carrying `language: "minijinja"`
and a string `source` while walking template JSON for placeholder
substitution, and SHALL leave that `source` value byte-identically
unchanged by the route-template placeholder engine. A declared
route-template parameter SHALL NOT be substituted inside a minijinja
source, including on exact name collision with a minijinja variable.
Expression sources of other languages (`rhai`, `simple`, `jsonpath`,
`xpath`) and plain template strings SHALL keep the existing substitution
and unknown/missing-parameter validation unchanged.

#### Scenario: minijinja source compiles with literal braces

- **GIVEN** a template whose route contains a script step with
  `language: "minijinja"` and source `{{ headers.name }}`, declared with no
  route-template parameters, and a `templated_routes` instantiation
- **WHEN** the template is materialized and compiled
- **THEN** the script source reaches the DSL compiler byte-identically and
  no `UnknownParameter` error is raised

#### Scenario: colliding parameter name not substituted inside minijinja

- **GIVEN** a template declaring the parameter `body` and a minijinja
  source containing `{{ body }}`
- **WHEN** the template is materialized with a value for `body`
- **THEN** the minijinja source is unchanged, while the same parameter
  still substitutes in plain template strings outside the minijinja node

#### Scenario: normal placeholders still substitute and validate

- **GIVEN** a template with `{{param}}` in plain strings (embedded and
  whole-node typed forms) and an `{{unknown}}` occurrence
- **WHEN** templates are materialized
- **THEN** declared parameters substitute as before and the unknown
  occurrence still fails with `UnknownParameter`

### Requirement: Escaped braces render literally in normal template strings

The system SHALL treat the sequence `\{{` in a normal template string as an
escape that renders a literal `{{`, and the escaped text SHALL NOT be
subject to parameter substitution or whole-node typed substitution.

#### Scenario: escaped braces render literally and block substitution

- **GIVEN** a template declaring the parameter `body` with a plain string
  containing `\{{body}}`
- **WHEN** the template is materialized with a value for `body`
- **THEN** the output contains the literal text `{{body}}` and the
  parameter value is not substituted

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

