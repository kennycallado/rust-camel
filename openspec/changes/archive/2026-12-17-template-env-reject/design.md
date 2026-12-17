# Design: template-env-reject

## Scan-point audit (deliverable 1 — confirmed in code)

Raw template-body text IS available before pass 1. All discovery loaders funnel
through one seam:

- `crates/camel-dsl/src/discovery.rs::parse_document_routes` (`:815`) receives
  `raw_content` exactly as read from disk and runs pass-1 env interpolation at
  `:833-840` (`interpolate_for_parse`, defined `:636`). The raw text is
  untouched until that call — the scan sits immediately before it.
  - YAML arm: template bodies parsed at `:891`
    (`template::yaml::parse_yaml_templates`) from the INTERPOLATED text today.
  - JSON arm: templates parsed at `:1003` (`template::json::parse_json_templates`)
    from the repaired/spliced text.
- Callers passing raw text into the seam: `discover_routes_inner` (`:647`,
  read via `read_file_capped` `:208`), `discover_embedded_text` (`:430`),
  `discover_virtual_store` (`:515`).
- NOT a scan point: `yaml.rs::load_from_file_with_env` (`:2773`) parses plain
  routes only — templates are a discovery construct. `camel-config` discovery
  and `camel-cli` job documents are separate subsystems. The exported
  `materialize_and_compile` wrappers take already-parsed specs.

Conclusion: raw text is available at the seam; no blocker.

## Pass-1 domains (verified in code)

- YAML: `interpolate_yaml_source_with_provenance` (`env_interpolation.rs:171`)
  tree-walks the parsed document and interpolates DECODED scalar values. The
  walk returns `Fallback` for tagged nodes (`Value::Tagged`, `:496-498`) or a
  failed parse/serialize round-trip; the fallback runs the whole-text splice
  over the RAW SOURCE BYTES.
- JSON: `interpolate_for_parse` (`:641-644`) ALWAYS runs the legacy whole-text
  splice (`interpolate_env_with`) over the RAW SOURCE BYTES;
  `interpolate_json_source_with_provenance` is repair-path only.
- The splice rewrites exactly the `ENV_RE` alternatives
  (`env_interpolation.rs:78`): `$${env:...}`/`$${arg:...}` escape forms, bare
  `$$`, and complete `${env:NAME}`, `${env:NAME:-default}`, `${arg:NAME}`.
  `${env:EMPTY:-}` with `EMPTY` unset substitutes to the empty default in ANY
  textual position incl. member positions (verified `:299-313`).

Scan-domain rule (owner ruling 2026-12-17 applied — Q1/Q2):

- **YAML tree-walk band** (no tagged scalar in the tree): decoded scalar
  values, parity-based rule (odd `$`-run + name + `{{`).
- **YAML tagged/raw-splice band** (any `Value::Tagged` scalar in the tree ⇒
  pass 1 splices raw): PARITY-FREE rule — any decoded `${env:NAME{{` token is
  rejected whatever the `$`-run length, message "tagged scalar: escape parity
  not evaluated; remove the tag or the token". Soundness = LITERAL-TOKEN
  PRESERVATION, not parity preservation: a contiguous literal
  `${env:NAME{{` inside the content of a successfully parsed, located string
  scalar survives YAML decoding; decoding can introduce additional matches or
  change dollar parity (escapes produce `$`/`{` characters) — which is
  exactly why the band rule ignores parity. No wire-authored token escapes
  the decoded view. Accepted cost (owner-accepted, stated in spec):
  even-escaped tokens in tagged documents are over-rejected. No byte-level
  YAML scanning, no exclusion band.
- **JSON**: raw SOURCE BYTES of structurally located string values. Spliceable
  fragments (ENV_RE grammar, matched never resolved) are skipped at any
  structural position. At the FIRST unquoted fragment that is not spliceable
  (e.g. the `$x` in `"$schema": ${env:Q}$x${env:Q}`), the scanner STOPS:
  one `debug!` is emitted, and only strings located before the stop are
  scanned (guaranteed). Strings after the stop are a STATED MISS CLASS — that
  document's load result depends on its env values (when `Q` resolves to a
  double quote, today's splice fences `$x` into a quoted string and the
  document loads). No load-failure claim is made for such documents; the
  false round-2 claim "non-spliceable blob ⇒ load failure" is dropped.

## Approach

New module `crates/camel-dsl/src/template/env_scan.rs`. NO raw-text prefilter:
every yaml/yml/json document at the seam is scanned (escaped spellings like
`${\u0065nv:` must be caught; behavior must not be comment-dependent). Cost:
one linear structure scan (JSON) or tree parse (YAML) per document, on files
already capped at 16 MiB.

- `find_unescaped_templated_env_token(body) -> Option<(usize, String)>`: for
  each `{env:` occurrence, count the maximal run of `$` immediately before
  `{`; plus `find_templated_env_token_any_parity(body)` for the tagged band
  (same grammar, run length ignored). Read-only — never rewrites text.
- **JSON structure scanner**: raw-byte recursive-descent over
  strings/escapes/containers/numbers/literals building a lightweight tree of
  `templates[*]` entries — decoded `id`, decoded keys, each string VALUE's
  source byte range — skipping spliceable fragments (ENV_RE grammar, SYNC
  note to `env_interpolation.rs:78`) at ANY structural position, and
  STOPPING at the first non-spliceable unquoted fragment: emit one `debug!`,
  return the strings collected so far (the caller scans them; the miss class
  is the ruling's). Escapes (`\"`, `\\`, `\uXXXX`) handled byte-exactly;
  string ranges are the wire bytes between the quotes. Mapping keys decoded
  for path matching, never scanned.
- **YAML tree walk**: `serde_yml::from_str::<serde_yml::Value>`, walked
  DIRECTLY (no JSON conversion): Mapping → recurse values (keys skipped),
  Sequence → recurse, String → scan the decoded scalar, Tagged → set the
  band flag and descend into the inner value, other scalars → skip. Band
  flag ⇒ parity-free rule for the whole document. Raw tree that cannot be
  parsed → scan skipped, no guarantee claimed (ruling: that band's load
  behavior is not provable and is not claimed).
- **Temporary ranges, not provenance**: byte ranges exist only inside the
  scan call to locate strings at collection time. Nothing crosses pass-1
  interpolation; the scanner never resolves env values and never reads
  pass-1 output.
- **Minijinja exemption** mirrored from `materializer.rs::is_minijinja_source`
  (`:147`), field-scoped: `language == "minijinja"` + string `source` skips
  only the `source` value; siblings of the same mapping are scanned
  (`LanguageExpressionDef` ignores unknown fields, `declarative.rs:12-21`).

Rejection surface, in `parse_document_routes` before `interpolate_for_parse`:
one `DiscoveryError::MaterializationFailures { failures }` — one
`MaterializationFailure` per offending string: `path` = file, `template_ref`
= raw template id, `route_id` = `None`, `error` = nested
`TemplateError::InvalidBody` naming the route position, the token, and (in
the tagged band) the ruling's message. No new variant; `class()` stays
`"materialization_failures"` (`:136-155` untouched); the aggregate display
(`:197-205`) renders `"<file> (template '<id>'): <detail>"`.

Precedence: the scan fires before pass-1 interpolation, so a raw-body
rejection preempts `DiscoveryError::Env` for the same document. First-abort
at document granularity is canon-sanctioned (route-templates spec, "Complete
fail-closed template diagnostics": Pass-1 parse-level failures remain
first-abort).

## Affected crates

- camel-dsl: `template/env_scan.rs` (new), `discovery.rs` (seam call +
  tests), `template/mod.rs` (module decl). No other crate changes.

## Architecture boundaries

DSL/data-plane load-time validation only. No camel-api surface change. No
runtime, component, or language changes. Read-only scan: no interpolation
added or altered; pass 1 and the materializer untouched; pass-1 output never
scanned for the reject decision.

## Alternatives rejected (rulings + mission-734 park + rounds 1-3)

- Byte-level YAML scanning or a tagged-band exclusion: rejected by owner
  ruling Q1 (option (c) — parity-free rule in the band).
- Per-fragment attribution past unknown JSON fragments: rejected by owner
  ruling Q2 (too much for a p3). Failing the whole document: rejected (would
  change load behavior for documents that load today).
- Decoded-value scanning for JSON: dollar parity changes under `\u0024`
  escapes (round 1). Source bytes only.
- Skipping splice-repairable documents: value/member spliceable fragments
  let offending URIs load (round 2). Skip fragments, keep scanning.
- A `{env:` raw-text prefilter: comment-dependent, misses escaped spellings
  (round 2). Scan every yaml/yml/json document.
- Rejecting on post-pass-1 text: byte-identical after normalization — the
  blocked tension; do not retry.
- A new `DiscoveryError` variant: unnecessary; the ruling names the
  aggregate shape, which exists.

## Tests (executable — named, with exact assertions)

In `discovery.rs` test module (tempfile + `discover_routes` pattern;
`discover_routes_with_threshold_security_and_env` (`:337`) for injected
lookups). Gate: `cargo test -p camel-dsl`.

1. `yaml_template_unescaped_templated_env_rejected` — `tpl-a`, route
   `from: "timer:${env:X_{{p}}}"`, instance `p: svc` → one
   `MaterializationFailures` failure, `template_ref == "tpl-a"`, `path` ==
   file, nested `TemplateError::InvalidBody`, message names route position
   and token.
2. `json_template_unescaped_templated_env_rejected` — same fixture in JSON.
3. `json_dollar_parity_is_source_bytes` — `"\u0024${env:X_{{p}}}"` rejected;
   `"\u0024{env:X_{{p}}}"` loads (today's behavior).
4. `even_dollar_runs_pass_unchanged` — `$${env:X_{{p}}}` + `p: svc` → loads,
   URI `timer:${env:X_svc}`; `$$$${env:X_{{p}}}` → loads, URI
   `timer:$${env:X_svc}` (untagged document).
5. `plain_env_token_without_mustache_keeps_behavior` — `from:
   "timer:${env:OK}"`, injected lookup `OK -> "svc"` → loads, URI `timer:svc`.
6. `minijinja_source_exempt_sibling_in_same_mapping_not` — mapping
   `{language: "minijinja", source: "<clean>", note: "<token>"}` → rejected,
   failure names the `note` sibling; token only in `source` → loads.
7. `rejection_is_aggregate_not_env` — variant `MaterializationFailures`,
   `class() == "materialization_failures"`, nested `TemplateError::InvalidBody`,
   negative assert not `DiscoveryError::Env`.
8. `plain_route_document_not_rejected` — no `templates` section, route URI
   with the token → loads (YAML and JSON).
9. `one_failure_per_offending_string` — two tokens in one string → one
   failure; plus a second offending string → exactly two.
10. `splice_compatible_json_mixed_document_rejected` — unquoted
    `"port": ${env:PORT:-8084}` beside an offending template URI → rejected.
11. `json_spliceable_member_position_fragment_still_scanned` —
    `{ ${env:EMPTY:-} "templates": [...offending...] }`, `EMPTY` unset →
    rejected.
12. `yaml_escaped_env_spelling_rejected_marker_independent` —
    `from: "timer:${\u0065nv:X_{{p}}}"` → rejected; same doc + unrelated
    `{env:` comment → same rejection.
13. `yaml_tagged_scalar_rejects_any_parity` — `from: !custom
    "timer:\u0024${env:X_{{p}}}"` (wire-odd, decoded-even) → rejected with
    the parity-free band message "tagged scalar: escape parity not
    evaluated; remove the tag or the token". This is an INTENDED rejection
    (the token is wire-odd), not the owner-accepted over-rejection case.
14. `json_miss_class_after_first_non_spliceable_fragment` — executable with
    the recognized top-level `"$schema": ${env:Q}$x${env:Q}` member in BOTH
    orders (the root denies unknown fields, `route_ast.rs:149-163`, so a
    made-up member would fail the typed parse; `Q` -> `"` injected, `p: svc`):
    - order A (`$schema` fragment BEFORE `templates`): scan stops at `$x`
      (one `debug!`), the splice repairs the document, discovery returns
      `Ok` and the materialized URI is `timer:${env:X_svc}` — the miss
      class, pinned to this fixture, promising nothing for other inputs;
    - order B (`templates` BEFORE `$schema`): `MaterializationFailures`
      (the guarantee half).
