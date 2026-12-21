# Proposal: xtask-log-redaction-followups

## Why

Three follow-ups from the mission 122 redactstrict park (bd rc-lbv7m), all inside
`scripts/xtask/`:

1. **Stale violation wording.** The two violation-reason strings
   (`main.rs:4933`, `main.rs:4961`) still say "sensitive url/uri/config value"
   while `LOG_REDACTION_SENSITIVE` holds 13 names (`url, uri, base_url,
   db_url, jdbc_url, broker_url, connection_string, dsn, config, endpoint,
   address, host, remote`). The message under-reports what the lint enforces,
   and the canon spec (`openspec/specs/log-redaction-lint/spec.md`) quotes the
   old wording in one scenario.
2. **Allowlist rot.** `allowlist-log-redaction.txt` keys are
   `<relative path>:<line>`; they silently rot when code is inserted above or
   fixed at source. There is no orphan/stale detection (a dead entry suppresses
   nothing and is never reported), no malformed-entry diagnostics, and the file
   header still says "unredacted url/uri/config log". Sibling precedent
   (`lint-ignore`, `main.rs:3773+`) already reports stale allowlist entries —
   log-redaction lacks the same hygiene.
3. **Monolith.** `lint_log_redaction` (~370 lines incl. constants) and its
   `#[cfg(test)] mod lint_log_redaction_tests` (~527 lines, 44 tests) sit
   inline in the 10,489-line `main.rs` while every sibling lint lives in its
   own `lint_*.rs` module.

## What Changes

- Generalize both reason strings to the full sensitive set (chosen wording in
  design.md), keep the ADR-0076 pointer, and amend the canon scenario via a
  MODIFIED delta requirement.
- Add allowlist hygiene to `lint_log_redaction`: stale/orphan entries and
  malformed lines become violations (`log-redaction:allowlist-stale`,
  `log-redaction:allowlist-malformed`), following the `lint-ignore`
  sentinel precedent. Refresh the allowlist header wording.
- Extract `lint_log_redaction` + constants + helpers + tests into
  `scripts/xtask/src/lint_log_redaction.rs`, mirroring sibling modules
  (`lint_cancel_tokens.rs` et al.). Pure move otherwise.

## Acceptance Criteria

- `cargo xtask lint-log-redaction` on the workspace still reports 0 violations,
  exit 0 (allowlist file stays empty).
- All 44 existing redaction tests pass after the move (exact-string asserts
  updated only if they pinned the old wording); new fixture tests cover:
  suppression by a valid entry, stale entry, missing-file entry, out-of-range
  line, malformed entry, and the generalized reason string in a real violation.
- `openspec validate xtask-log-redaction-followups --type change --json` passes;
  `skip_specs` stays false.
- No production crate (`crates/**`) is touched.

## Risk Budget

Low: dev-tool-only change (xtask crate + openspec change dir + allowlist
header). The lint's detection semantics for project sources are unchanged;
hygiene only adds violations for allowlist files, which is empty today.
Worst case is a wording-driven test assertion fix inside the moved module.
