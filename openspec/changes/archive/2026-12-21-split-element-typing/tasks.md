# Tasks: split-element-typing

Single-phase. Three tasks, executed in order — task 2.1 depends on task 1.1
(the parity test drives the compiled splitter whose element rule task 1.1
consolidates; the negative-control flip edits the helper task 1.1 adds and
reverts to task 1.1's commit), and task 3.1 owns the mission gate sweep
(design §9) after both land.
Spec: `openspec/changes/split-element-typing/design.md` (blessed
sha256:982a6d0e90ad0f4c460c2c528b780aa9f336d4fc504923fea1dca32123ac7fa8).
`skip_specs: true` — there are no spec deltas; the canon requirement
`openspec/specs/eip-splitter/spec.md:86-92` already covers both sites.

## camel-api

### Task 1.1: Canonical `element_body` helper + both call sites + unit test

**Files:**
- `crates/camel-api/src/splitter.rs` (modified)

**Steps:**
1. Add the test FIRST (TDD red): in the existing `mod tests` module of
   `crates/camel-api/src/splitter.rs`, add
   `fn element_body_types_string_elements_as_text_and_other_elements_as_json`
   per the Tests spec below. Run
   `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-api element_body_types` —
   it must FAIL to compile (`element_body` does not exist). Record the
   compile failure.
2. Add the helper beside `fragment_exchange` (after the
   `fragment_exchange` fn, before `split_body_lines`), PRIVATE (no `pub` —
   blessed design §3; the cross-crate consumer is deferred to bd rc-nn982):
   ```rust
   /// Element-driven fragment body typing for JSON array elements.
   ///
   /// Implements the canon requirement "Fragment body typing is
   /// element-driven" (openspec/specs/eip-splitter/spec.md): string
   /// elements produce [`Body::Text`] carrying the raw string (so
   /// `${body}` renders it unquoted); number, boolean, object,
   /// nested-array, and null elements produce [`Body::Json`].
   #[must_use]
   fn element_body(value: Value) -> Body {
       match value {
           Value::String(s) => Body::Text(s),
           other => Body::Json(other),
       }
   }
   ```
   `Value` is the crate-local re-export already used by `derive_fragments`
   (`camel_api::Value` = `serde_json::Value`); no new imports needed.
3. Replace the `derive_fragments` `Value::Array` branch body (the inner
   `match v { Value::String(s) => Body::Text(s), other => Body::Json(other) }`
   at `splitter.rs:84-87`) with
   `fragment.input.body = element_body(v);` — keep the surrounding
   `exchange.clone()` fragment construction and the
   `Value::String`/`Value::Array`/error arms of `derive_fragments`
   unchanged.
4. Replace the `split_body_json_array` element match
   (`arr.iter().map(|val| match val { serde_json::Value::String(s) =>
   fragment_exchange(exchange, Body::Text(s.clone())), other =>
   fragment_exchange(exchange, Body::Json(other.clone())) })` at
   `splitter.rs:609-612`) with
   `arr.iter().map(|val| fragment_exchange(exchange, element_body(val.clone())))`
   — keep `fragment_exchange` (it splits the in-flight claim, headers,
   properties, OTel context) and the array/empty/error arms unchanged.
5. Run the task's Tests commands (below). All must pass.
6. `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo fmt --check --all` and
   `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo clippy -p camel-api --all-targets -- -D warnings` — fix any issue.
7. Commit the task:
   `git -C . add crates/camel-api/src/splitter.rs && git -C . commit -m "refactor(camel-api): single-source element body typing"`.
   This commit is the anchor Task 2.1's negative-control revert restores
   (the flip in Task 2.1 must be the ONLY uncommitted change to this file
   when `git checkout --` runs).

**Tests:** (executable spec — name, arrange, act, assert)
- `element_body_types_string_elements_as_text_and_other_elements_as_json`:
  no setup (pure fn) → call
  `element_body(Value::String("raw-a".into()))`,
  `element_body(serde_json::json!(42))`,
  `element_body(serde_json::json!({"k": 1}))`,
  `element_body(Value::Null)` → assert
  `matches!(element_body(Value::String("raw-a".into())), Body::Text(s) if s == "raw-a")`
  (variant AND payload — a `Body::Json(Value::String)` twin must fail),
  `matches!(element_body(serde_json::json!(42)), Body::Json(v) if v == serde_json::json!(42))`,
  `matches!(element_body(serde_json::json!({"k": 1})), Body::Json(v) if v == serde_json::json!({"k": 1}))`,
  `matches!(element_body(Value::Null), Body::Json(v) if v.is_null())` →
  command: `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-api element_body_types` →
  expected: compile-fail before step 2 (TDD red), pass after.
- Existing green set (must stay green after the refactor):
  `split_body_json_array_string_elements_become_text` (`splitter.rs:697`),
  the number/bool/object/null fragment tests (`splitter.rs:720-735`),
  `fragment_exchange_splits_parent_claim` (`splitter.rs:670`) →
  command: `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-api` →
  expected: all pass, zero regressions.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-api` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- Both hand-maintained matches are gone: `grep -n "Body::Text(s.clone())\|Body::Text(s)," crates/camel-api/src/splitter.rs` returns zero match-arm hits outside `element_body`; `grep -n "fn element_body" crates/camel-api/src/splitter.rs` shows the private (no `pub`) helper.
- No other diff in the file: `git -C . diff --stat crates/camel-api/src/splitter.rs` shows only the helper, the two call sites, and the new test.

- [x] 1.1

## camel-dsl

### Task 2.1: YAML `body_json_array` string-element parity test + negative control

**Files:**
- `crates/camel-dsl/tests/body_json_array_parity.rs` (new)

**Steps:**
1. Create the test file with the test per the Tests spec below. Imports:
   `camel_api::splitter::{SplitSource, SplitterConfig}` (only if needed for
   type annotations), `camel_api::{Body, Exchange, Message}`,
   `camel_core::route::BuilderStep`, `camel_dsl::parse_yaml`,
   `serde_json::json`. Use the YAML document exactly as in the Tests spec
   (the `expression: body_json_array` scalar maps through
   `yaml.rs:1579` to `SplitExpressionDef::BodyJsonArray`).
2. Run
   `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-dsl --test body_json_array_parity` —
   must pass. If the YAML shape fails to parse, compare against
   `crates/camel-dsl/src/parity_tests.rs:449` (`expression: body_lines`
   uses the identical `split:` structure) and fix the test document, not
   the parser.
3. **Negative control** (mission-required evidence): verify Task 1.1 is
   committed (`git -C . status --short -- crates/` shows only the new test
   file). Temporarily edit
   `element_body` in `crates/camel-api/src/splitter.rs` — string arm
   becomes `Value::String(s) => Body::Json(Value::String(s))` — run the
   parity test command again: it MUST FAIL (record the full failure output
   in the task report). Then revert the flip with
   `git -C . checkout -- crates/camel-api/src/splitter.rs` — this restores
   Task 1.1's committed state (the flip is the only uncommitted change to
   that file, so nothing else is lost). Re-run the
   parity test: passes. The flip is NEVER committed — verify with
   `git -C . status --short -- crates/` (only the new test file remains).
4. `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo fmt --check --all` and
   `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo clippy -p camel-dsl --all-targets -- -D warnings` — fix any issue.
5. Commit the task:
   `git -C . add crates/camel-dsl/tests/body_json_array_parity.rs && git -C . commit -m "test(camel-dsl): pin yaml body_json_array string-element parity"`.
   Task 3.1's precondition ("tasks 1.1+2.1 committed") depends on this.

**Tests:** (executable spec — name, arrange, act, assert)
- `yaml_body_json_array_string_elements_arrive_as_raw_text_fragments`:
  setup: none (no infra; YAML document inlined in the test) →
  action: `parse_yaml(r#"
routes:
  - id: "bja-parity"
    from: "direct:start"
    steps:
      - split:
          expression: body_json_array
          steps:
            - to: "mock:out"
"#)` → take `routes[0]`, find the
  `BuilderStep::Split { config, .. }` in `route.steps()` (panic with a
  named message if absent) — `route.steps()` returns a shared slice, so
  the expression pattern MUST borrow: extract with the refutable let-else
  `let SplitSource::Sync(f) = &config.expression else { panic!("body_json_array must compile to the sync splitter") };`
  (matching `config.expression` by value would move the `Arc` out of the
  borrowed config — E0507; `SplitSource` is also `#[non_exhaustive]`, so
  a plain two-arm `match` from outside camel-api fails E0004; the
  let-else on the reference compiles and `f(&exchange)` calls through
  `&Arc` by auto-deref) —
  build
  `Exchange::new(Message::new(Body::Json(json!(["raw-a", 42]))))`, call
  `f(&exchange).expect("split succeeds")` →
  assert: exactly 2 fragments; fragment 0 body is
  `matches!(&fragments[0].input.body, Body::Text(s) if s == "raw-a")`
  (raw string, no JSON quotes — a `Body::Json(Value::String("raw-a"))`
  twin fails this assert); fragment 1 body is
  `matches!(&fragments[1].input.body, Body::Json(v) if *v == json!(42))`
  (matching `&Body` binds `v: &Value`, so deref in the guard) →
  command: `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-dsl --test body_json_array_parity` →
  expected: fails to compile before the file exists; passes after task 1.1
  + this task; MUST fail under the step-3 inverted-rule flip (recorded
  evidence, flip reverted).

**Acceptance:**
- Parity test command exits 0 after the flip revert; the negative-control
  failure output is quoted verbatim in the task report.
- `git -C . status --short -- crates/` after step 3 contains ONLY
  `crates/camel-dsl/tests/body_json_array_parity.rs` (flip fully reverted;
  Task 1.1 work intact in its commit).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target cargo test -p camel-dsl` exits 0
  (existing declarative split compile tests at `compile.rs:7172+` stay
  green).

- [x] 2.1

## mission-gates

### Task 3.1: Mission gate sweep (design §9) — full gate table evidence

**Files:**
- none (verification-only task; every command runs in the worktree
  `/home/shared/rust-camel-worktrees/split-element-typing` with
  `CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target TMPDIR=/home/shared/tmp`)

**Steps:**
1. Disk guard: `df -h /home/shared` — abort/park if free space < 15 G;
   record the figure.
2. Run each gate below as a separate command, in order, and record its exit
   code. `gates-local.sh` runs as a transient unit that blocks the turn
   until completion and prints the service result — the systemd user
   manager does NOT inherit the invoking Nix shell, so the unit enters
   `nix develop` itself (this stays required even when the dispatching
   shell has `$IN_NIX_SHELL` set). Never detach (`nohup`/`setsid` +
   end-of-turn is forbidden); use `--wait` so the exit status is captured
   in-turn (`is-active` only reports liveness; `--collect` without `--wait`
   can unload the unit before inspection):
   `systemd-run --user --wait --unit=gates-split-element-typing --collect bash -c 'cd /home/shared/rust-camel-worktrees/split-element-typing && CARGO_TARGET_DIR=/home/shared/tmp/split-element-typing/target TMPDIR=/home/shared/tmp nix develop -c bash scripts/gates-local.sh'`.
3. Gate list (each: command → expected exit 0; the plain commands below
   wrap in `nix develop -c` when `$IN_NIX_SHELL` is unset in the executing
   shell, per AGENTS.md — only the `gates-local.sh` unit ALWAYS wraps, per
   step 2):
   - `cargo test -p camel-api`
   - `cargo test -p camel-core --lib --features test-support`
   - `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   - `cargo test -p camel-dsl`
   - `cargo test -p camel-processor`
   - `cargo build --workspace`
   - `cargo test --workspace --lib`
   - `cargo clippy -p camel-api -p camel-core -p camel-dsl -p camel-processor --all-targets -- -D warnings`
   - `cargo fmt --check --all`
   - `bash scripts/gates-local.sh` (transient unit, step 2 form)
   - `openspec validate split-element-typing --type change --json` →
     `"valid": true` (skip_specs acknowledged; zero delta-structure errors)
4. Assemble the gate table (gate, command, exit code, N/A enumeration —
   N/A only for gates the mission order explicitly excludes, e.g.
   `lint-commits`) for the park report. Any failure → report the failing
   gate + full output; do NOT mark the task done.

**Tests:** (executable spec — the gates ARE the executable checks)
- `gate-table`: setup: tasks 1.1+2.1 committed → action: run the step-3
  gate list → assert: every exit code 0, `openspec validate` reports
  `"valid": true`, table recorded verbatim in the task report →
  command: the step-3 list → expected: all green (pre-existing-failure
  exemptions require main-branch reproduction + bd follow-up + park note;
  none expected for this change).

**Acceptance:**
- Every step-3 gate exit 0 (or explicitly justified per the
  pre-existing-failure rule), recorded in the gate table with exit codes.
- `openspec validate split-element-typing --type change --json` shows
  `"valid": true`.
- Disk figure recorded; no detached/background process left running when
  the task reports.
- `git -C . status --short` at task end shows only uncommitted openspec
  artifacts (worktree clean of stray edits).

- [x] 3.1
