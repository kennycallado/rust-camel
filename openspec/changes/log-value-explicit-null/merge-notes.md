# Merge notes — log-value-explicit-null (bd rc-16tpl)

Task 2 step 5 records (ruling 745 §3/§5). The squash-merge commit and PR
body MUST carry these.

## Squash-merge subject

Breaking marker REQUIRED (public-field constructor migration):

```
fix(dsl)!: reject explicit `value: null` in `log.message` configs
```

## BREAKING line (commit body / changelog)

```
BREAKING: LogMessageExpr.value Option<String> -> Option<Option<String>>
```

In-crate constructors migrate `Some(s)` → `Some(Some(s))`; no external
construction sites exist in this repo (Task 2 sweep: `git grep -n -w -e
LogMessageExpr -e LogMessageData -e LogBody -- '*.rs'` → definitions in
route_ast.rs, single lowering consumer in yaml.rs, ts_export! type exports
in xtask only).

## PR-body disclosure (ruling 745 §5)

The generated schema stays permissive: `schemas/dsl/route-schema.json`
keeps `LogMessageExpr.value` as `type: ["string","null"]` (probe-verified
zero diff; schemars `with = "Option<String>"` + `!skip_serializing_if`,
ts-rs `optional = false`). Schema-only validation still admits `null`;
route loading owns the rejection with the specific error
`log.message: \`value: null\` is not a valid log message value; set
\`value\` to a string or remove it`.

## Other records

- Squash-merge must NOT run before the merge-gate review (mission session
  parks; master conductor or human merges).
- bd rc-16tpl closes only after archive succeeds.
- Lanes run: camel-dsl (exit 0). camel-api/camel-lsp skipped — untouched
  (verified by git status).
