# Tasks: cron-dow-parse-pin-tests

> Environment note for workers: run all cargo/openspec commands per AGENTS.md
> `## DEV ENVIRONMENT (NIX)` — wrap with `nix develop -c` when `$IN_NIX_SHELL`
> is unset. This mission runs with `CARGO_TARGET_DIR=/home/shared/tmp/cron-dow-parse-pin-tests/target`
> and `TMPDIR=/home/shared/tmp` set in the worktree.

## camel-component-cron

### Task 1.1: Pin the plain invalid-value dow branch (`-1`)

**Files:**
- `crates/components/camel-cron/src/lib.rs` (modified — `mod tests` only, no production code)

**Steps:**
1. In `mod tests` of `crates/components/camel-cron/src/lib.rs`, immediately after `test_rejects_mixed_dow_endpoints` (lib.rs:636-641), add `#[test] fn test_rejects_negative_dow_endpoint` with body:
   ```rust
   let err = CronConfig::from_uri("cron:test?schedule=0%202%20*%20*%20-1").unwrap_err();
   let msg = err.to_string();
   assert!(msg.contains("day-of-week"), "unexpected error: {msg}");
   assert!(
       msg.contains("expected a number 0-7"),
       "unexpected error: {msg}"
   );
   ```
   The second assert MUST use the broken-line layout above: the one-line form spans 66 columns, above rustfmt `fn_call_width` 60 (rustfmt.toml pins only `max_width = 100`), and fails `cargo fmt --check`. Precedent: lib.rs:620-623, 629-632. The `"day-of-week"` assert stays one line (54 columns).
2. The test entry uses `CronConfig::from_uri` — same URI entry and percent-encoded-schedule form as the sibling pins (`test_rejects_dow_8`, `test_rejects_mixed_dow_endpoints`); imports already in scope via `use super::*`.
3. Assert the class substring `day-of-week` and the branch-identifying substring `expected a number 0-7` (unique to the plain branch, lib.rs:233). Do NOT assert full Display equality and do NOT assert the `-1` interpolation.
4. Run `cargo test -p camel-component-cron` with `CARGO_TARGET_DIR=/home/shared/tmp/cron-dow-parse-pin-tests/target` and confirm 49 passed / 0 failed.

**Tests:** (executable spec — name, arrange, act, assert)
- `test_rejects_negative_dow_endpoint`: existing `CronConfig`/`UriConfig` imports already in `mod tests` → call `CronConfig::from_uri("cron:test?schedule=0%202%20*%20*%20-1")`, expect `Err` → assert `err.to_string()` contains both `"day-of-week"` and `"expected a number 0-7"`; probed exact message: `Endpoint creation failed: invalid day-of-week value in '-1': expected a number 0-7` (design.md §Empirical probe).
- command: `cargo test -p camel-component-cron test_rejects_negative_dow_endpoint`
- expected: passes after this task (pins existing behavior; it is NOT a red-green task — no production change is in scope)

**Acceptance:**
- `cargo test -p camel-component-cron` exits 0 with 49 passed / 0 failed
- `cargo fmt --check -p camel-component-cron` exits 0
- `cargo clippy -p camel-component-cron --all-targets -- -D warnings` exits 0
- No line outside `mod tests` changed: from the worktree root run `git diff -U0 -- crates/components/camel-cron/src/lib.rs` and check additions are inside the tests module only

- [x] 1.1

### Task 1.2: Pin the crate-parse rejection for `1,,2`

**Files:**
- `crates/components/camel-cron/src/lib.rs` (modified — `mod tests` only, no production code)

**Steps:**
1. In `mod tests`, directly after the new `test_rejects_negative_dow_endpoint`, add `#[test] fn test_rejects_empty_dow_list_token` with body:
   ```rust
   let err = CronConfig::from_uri("cron:test?schedule=0%202%20*%20*%201,,2").unwrap_err();
   let msg = err.to_string();
   assert!(
       msg.contains("invalid cron expression"),
       "unexpected error: {msg}"
   );
   ```
   The assert MUST use the broken-line layout above (rustfmt `fn_call_width` 60; one-line form fails `cargo fmt --check`). Precedent: lib.rs:620-623, 629-632.
2. The empty middle token takes PassThrough (lib.rs:189), so rejection surfaces via the crate-parse wrapper in `validate` (lib.rs:125-130).
3. Assert ONLY our stable wrapper substring `invalid cron expression` (lib.rs:127) — do NOT assert the cron crate's own message text (`0 0 2 * * 2,,3` is third-party output and may change with a crate upgrade). A `day-of-week` substring assertion is NOT added: the wrapper error does not name the field (canon-neutral, design.md §Canon check).
4. Run `cargo test -p camel-component-cron` with `CARGO_TARGET_DIR=/home/shared/tmp/cron-dow-parse-pin-tests/target` and confirm 50 passed / 0 failed.

**Tests:** (executable spec — name, arrange, act, assert)
- `test_rejects_empty_dow_list_token`: existing imports → call `CronConfig::from_uri("cron:test?schedule=0%202%20*%20*%201,,2")`, expect `Err` → assert `err.to_string()` contains `"invalid cron expression"`; probed exact message: `Endpoint creation failed: invalid cron expression '0 2 * * 1,,2': 0 0 2 * * 2,,3` (design.md §Empirical probe).
- command: `cargo test -p camel-component-cron test_rejects_empty_dow_list_token`
- expected: passes after this task (pins existing behavior)

**Acceptance:**
- `cargo test -p camel-component-cron` exits 0 with 50 passed / 0 failed (baseline 48)
- `cargo fmt --check -p camel-component-cron` exits 0
- `cargo clippy -p camel-component-cron --all-targets -- -D warnings` exits 0
- `openspec validate cron-dow-parse-pin-tests --type change --json` still passes (valid: true)
- No line outside `mod tests` changed: from the worktree root run `git diff -U0 -- crates/components/camel-cron/src/lib.rs` and check additions are inside the tests module only

- [x] 1.2
