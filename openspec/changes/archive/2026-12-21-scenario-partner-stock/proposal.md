# Proposal: scenario-partner-stock

## Why

A scenario document's `partners:` script entries each serve a fixed number of
matching requests (`times`, default 1). When the entries are spent, the harness
HTTP partner answers **500** (`UNMATCHED_STATUS`,
`crates/camel-integration-test/src/adapters/http.rs:100`) — correct as a loud
default (a scripting gap is a partner-side defect, never a verdict), but a
scenario whose route legitimately hits a partner an unknown number of times
(retries, polls, repeated sends) cannot express "this entry always serves".
Authors must guess request counts or their scenario fails on the first extra
request. The document grammar has no way to say "unbounded", although the API
layer already has the non-consuming concept (`HttpPartner::start_permissive`).

bd: **rc-r8764** (feature, p3).

## What Changes

- Partner-script grammar (`partner_script.rs`): `times` accepts the YAML scalar
  `unbounded` beside positive integers. New public type
  `Times { Finite(u32), Unbounded }` replaces `Option<u32>` on
  `PartnerScript` and `u32` on the wire form `ScriptedResponse`.
- Runtime serve (`adapters/http.rs`): an `Unbounded` entry is never consumed —
  it serves every matching request and stays in the script. A finite entry's
  semantics are untouched; the unmatched default stays 500; `times: 0` and
  out-of-range integers stay load errors naming the entry key.
- Mapping (`document.rs::partner_scripts_for`): absent `times` maps to
  `Finite(1)` (serve once) — unchanged.
- Docs: crate README `partners:` section; one-sentence XPath-1.0-no-regex note
  in `crates/languages/camel-language-xpath/CONTEXT.md` (bd's doc request;
  `docs/**` disposition recorded in design.md for the master).

Explicitly excluded: per-partner fallback *status* in the document grammar.
It would require `camel-cli` `bind_partners` changes (outside this change's
single-crate constraint) and is subsumed by an `times: unbounded` catch-all
entry, which carries full response semantics. Recorded in design.md.

## Acceptance criteria

- `times: unbounded` parses; `PartnerScript.times` is `Some(Times::Unbounded)`.
- An unbounded entry serves N > 1 matching requests without being consumed;
  an unbounded entry placed after a spent finite entry keeps serving.
- Existing YAML parses unchanged; `times: 2` semantics unchanged; default
  500 on unmatched requests unchanged; `deny_unknown_fields` unchanged.
- Invalid `times` scalars are load errors naming the partner key and `times`.
- `camel-language-xpath/CONTEXT.md` carries the XPath-1.0-no-regex sentence;
  a follow-up bd (discovered-from rc-r8764) tracks mirroring it in
  `docs/src/languages/xpath.md` and adding `times: unbounded` to
  `docs/src/testing/scenario-documents.md` (both write-guarded for missions).
- `cargo test -p camel-integration-test` green (counts recorded); gates per
  mission order.

## Risk budget

Low: single crate, additive grammar on one field. The public type change
(`Option<u32>`/`u32` → `Option<Times>`/`Times`) is breaking for direct
constructors of `ScriptedResponse`, acceptable for a test-harness crate;
all in-repo callers go through `partner_scripts_for` or this crate's tests.
