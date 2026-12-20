# WITHDRAWN — split into two changes (e_opus ruling 773, 2026-12-20)

Verdict: REJECTED at the spec-bless cap (4 dispatches, all REJECTED).
Closed by: e_opus-split (ruling at .opencode/fleet/inbox/reference/ruling-eopus-773-2026-12-20.md).
Closed hash: sha256:60ecb9dfb44bdbe273381524c818a6282ba49db95ff53c4d4e2971a9e2c58a24 (post-cap fix, unblessed).
No .bless.json exists; no BLESS verdict was recorded.

Successors (each with a fresh 3-round spec-bless budget):
- A `simple-template-escapes` (camel-language-simple only): template-mode escapes
  `\\` -> `\` and the 3-character `\${` -> literal `${`; predicate mode unchanged;
  `$$` stays non-escape; spec states the compatibility break (authored `\\` in a template
  now collapses to `\`).
- B `dsl-literal-placeholder-preserve` (camel-dsl only, depends on A): encoder in the tree walks
  (escape inserted env/arg text only), protected positions matching the gate decoder, mask exactly
  `\${`, literal branch decodes the escapes.

Follow-up: bd issue (discovered-from:rc-luew6, blocked on B) for the camel-cli document.rs job
path and the legacy whole-text splice.

The artifacts here (proposal.md, design.md, specs/, this file) are kept as reference on this
branch; the change is not archived. Bd: rc-luew6.
